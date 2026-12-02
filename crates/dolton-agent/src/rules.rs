//! The rules of a team at the door to its tools (16 Nov 2026).
//!
//! A team has rules of its business that no model knows: "never send a refund before the
//! workshop inspected the bike". Such a rule belongs to the team's world, not to a model
//! and not to a prompt. It is one line of the page `rules.md` of the shared notes:
//!
//! ```text
//! - never create_refund in Shop system: the workshop inspects the bike first
//! - never delete_issue: issues are closed, not deleted
//! ```
//!
//! Dolton refuses a call of that tool at its own door (`app_call`), with the reason, for
//! each worker of the team. Each worker also reads the rules: an own model in each
//! request, a rented harness at its start. An agent adds a rule on the word of its person.
//! No agent changes or removes one: a rule that a worker could take away is no rule.

use serde_json::Value;
use std::path::Path;

/// The page of the shared notes that holds the rules.
pub const PAGE: &str = "rules.md";
const PATH: &str = "/memories/workspace/rules.md";

/// One rule: never this tool (in this application, or in any), and why.
#[derive(Debug, PartialEq)]
pub struct Rule {
    pub tool: String,
    /// The title of the application; empty: each application.
    pub app: String,
    pub why: String,
}

/// The rules of a page: each line of the form `- never <tool>[ in <application>]: <why>`.
pub fn rules_of(page: &str) -> Vec<Rule> {
    page.lines()
        .filter_map(|line| {
            let line = line.trim().trim_start_matches(['-', '*']).trim();
            let rest = line
                .strip_prefix("never ")
                .or_else(|| line.strip_prefix("Never "))?;
            let (what, why) = rest.split_once(':')?;
            let (tool, app) = match what.split_once(" in ") {
                Some((tool, app)) => (tool.trim(), app.trim()),
                None => (what.trim(), ""),
            };
            (!tool.is_empty() && !tool.contains(char::is_whitespace)).then(|| Rule {
                tool: tool.to_string(),
                app: app.to_string(),
                why: why.trim().to_string(),
            })
        })
        .collect()
}

fn page(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(crate::memory::MEMORY_DIR).join(PAGE)).unwrap_or_default()
}

/// The reason why a call of `tool` in the application `app` is refused; none: no rule.
pub fn against(dir: &Path, app: &str, tool: &str) -> Option<String> {
    rules_of(&page(dir))
        .into_iter()
        .find(|r| {
            r.tool.eq_ignore_ascii_case(tool)
                && (r.app.is_empty() || r.app.eq_ignore_ascii_case(app))
        })
        .map(|r| r.why)
}

/// The rules in words, for each worker of the team; none: the team has no rule.
pub fn words(dir: &Path) -> Option<String> {
    let rules = rules_of(&page(dir));
    (!rules.is_empty()).then(|| {
        let lines: Vec<String> = rules
            .iter()
            .map(|r| {
                if r.app.is_empty() {
                    format!("- never {}: {}", r.tool, r.why)
                } else {
                    format!("- never {} in {}: {}", r.tool, r.app, r.why)
                }
            })
            .collect();
        format!(
            "The rules of this team. Do not make these calls; Dolton refuses them at its own door:\n{}",
            lines.join("\n")
        )
    })
}

/// A change of the rules page by an agent: an agent adds a rule, and it does not change or
/// remove one. Gives the words of the refusal; none: the change goes on.
pub fn guard(args: &Value, exists: bool) -> Option<&'static str> {
    let on_rules = |key: &str| args[key].as_str().is_some_and(|p| p.trim() == PATH);
    let command = args["command"].as_str().unwrap_or("");
    let refused = match command {
        "create" => on_rules("path") && exists,
        "str_replace" | "delete" => on_rules("path"),
        "rename" => on_rules("old_path") || on_rules("new_path"),
        _ => false,
    };
    refused.then_some("The rules of the team only grow by an agent: add a line with the command insert. A rule is changed or removed by a person only, so that no worker takes away a rule that holds for it.")
}

/// The page of what the team learned about its work, in the notes of the team.
pub const LEARNINGS: &str = "learnings.md";
/// The line of the start text that says how the page is kept.
pub const LEARN_LINE: &str = "One page of the team's notes is given to each agent of the team at its start: /drive/notes/learnings.md (the page is not there until its first line: make it with that line). When the person corrects your work, or you find a fact of the work the hard way (the right tool, the right input, a check that was missing), add one line for it to that page and not to a page of its own: one line, about the work, with the date.";

/// What the team learned about its work, for the start text of each agent: the lines
/// of the page that are items of a list.
pub fn start_learnings(dir: &Path) -> Option<String> {
    let page = std::fs::read_to_string(dir.join(crate::memory::MEMORY_DIR).join(LEARNINGS))
        .unwrap_or_default();
    let lines: Vec<&str> = page
        .lines()
        .filter(|l| l.trim_start().starts_with(['-', '*']))
        .collect();
    (!lines.is_empty()).then(|| {
        format!(
            "What the team learned about its work (each agent follows it):\n{}",
            crate::journal::cut(&lines.join("\n"), 1500)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_rule_is_one_line_with_its_tool_its_application_and_its_reason() {
        let page = "# Rules\n\nWhat no worker of the shop does.\n\n- never create_refund in Shop system: the workshop inspects the bike first\n* Never delete_issue: issues are closed, not deleted\n- never two words tool: no\n- be kind\n";
        assert_eq!(
            rules_of(page),
            [
                Rule {
                    tool: "create_refund".into(),
                    app: "Shop system".into(),
                    why: "the workshop inspects the bike first".into()
                },
                Rule {
                    tool: "delete_issue".into(),
                    app: "".into(),
                    why: "issues are closed, not deleted".into()
                },
            ]
        );
    }

    #[test]
    fn a_call_against_a_rule_is_refused_with_the_reason_and_each_worker_reads_the_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = tmp.path().join("memory");
        std::fs::create_dir_all(&notes).unwrap();
        assert_eq!(against(tmp.path(), "Shop system", "create_refund"), None);
        assert_eq!(words(tmp.path()), None);
        std::fs::write(
            notes.join(PAGE),
            "- never create_refund in Shop system: the workshop inspects the bike first\n- never delete_issue: issues are closed\n",
        )
        .unwrap();
        assert_eq!(
            against(tmp.path(), "shop system", "CREATE_REFUND").as_deref(),
            Some("the workshop inspects the bike first")
        );
        // the rule names one application: the same tool name in another is free
        assert_eq!(against(tmp.path(), "Other shop", "create_refund"), None);
        assert_eq!(
            against(tmp.path(), "Linear", "delete_issue").as_deref(),
            Some("issues are closed")
        );
        assert_eq!(against(tmp.path(), "Shop system", "open_return"), None);
        let said = words(tmp.path()).unwrap();
        assert!(
            said.contains(
                "- never create_refund in Shop system: the workshop inspects the bike first"
            ),
            "{said}"
        );
    }

    #[test]
    fn an_agent_adds_a_rule_and_takes_none_away() {
        let rules = "/memories/workspace/rules.md";
        assert!(guard(&json!({"command": "create", "path": rules}), false).is_none());
        assert!(guard(&json!({"command": "insert", "path": rules}), true).is_none());
        assert!(guard(&json!({"command": "view", "path": rules}), true).is_none());
        assert!(guard(&json!({"command": "create", "path": rules}), true).is_some());
        assert!(guard(&json!({"command": "str_replace", "path": rules}), true).is_some());
        assert!(guard(&json!({"command": "delete", "path": rules}), true).is_some());
        assert!(guard(&json!({"command": "rename", "old_path": rules, "new_path": "/memories/workspace/x.md"}), true).is_some());
        assert!(guard(
            &json!({"command": "rename", "old_path": "/memories/agent/x.md", "new_path": rules}),
            true
        )
        .is_some());
        // any other page is free
        assert!(guard(
            &json!({"command": "delete", "path": "/memories/workspace/prices.md"}),
            true
        )
        .is_none());
    }
}
