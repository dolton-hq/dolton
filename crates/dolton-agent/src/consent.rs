//! What an agent reaches, on one page (24 Nov 2026), and the mark on a tool that deletes.
//!
//! **One page for one agent.** When an agent joins the team, a person picks the
//! applications that it uses and, for each, if it only reads or also changes things.
//! `state` gives the page its data (each application that the agents use through
//! Dolton, with the level of this agent and the tools that delete), and `set` takes the
//! person's choices in one step. A new agent starts with read only access in each
//! connected product until a person chooses (`Tab::start`).
//!
//! **A tool that deletes is marked.** What is deleted may not come back, so the list of
//! tools says which tools delete, and a call of one runs only when the agent says that
//! its person said yes (`person_said_yes`). The first call is refused with these words
//! and is kept in the record. The mark makes the agent ask; it is no lock: a person who
//! wants a tool closed turns it off with a rule of the team (`crate::rules`) or with the
//! level Read.

use crate::applications::{self, Kind};
use crate::http::Http;
use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

/// The words in the name of a tool that say that it deletes.
const DELETES: [&str; 8] = [
    "delete", "remove", "destroy", "purge", "erase", "wipe", "trash", "archive",
];

/// True when a tool deletes a thing, by its name: one of its words is a word of
/// `DELETES` (`delete_issue`, `removeRecord`, `issues.purge`).
pub fn deletes_by_name(tool: &str) -> bool {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for c in tool.chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && word.chars().last().is_some_and(|l| l.is_ascii_lowercase())
            {
                words.push(std::mem::take(&mut word));
            }
            word.push(c.to_ascii_lowercase());
        } else if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
    }
    words.push(word);
    words.iter().any(|w| DELETES.contains(&w.as_str()))
}

/// True when a tool deletes a thing: the product says so itself (`destructiveHint`), or
/// its name does. A tool that only reads deletes nothing.
pub fn deletes(tool: &Value) -> bool {
    if tool["annotations"]["readOnlyHint"] == true || tool["reads"] == true {
        return false;
    }
    tool["annotations"]["destructiveHint"] == true
        || tool["deletes"] == true
        || deletes_by_name(tool["name"].as_str().unwrap_or(""))
}

/// The applications that the agents use through Dolton, each with the level of this
/// agent: the data of the page on which a person picks what the agent reaches.
pub fn state(h: &Http, agent: &str) -> Result<Value> {
    let ws = h.load()?;
    let a = ws.agent(agent)?;
    let apps: Vec<Value> = ws
        .tabs
        .iter()
        .filter(|t| applications::through_dolton(h, t))
        .filter_map(|t| {
            let kind = applications::kind_of(t)?;
            Some(json!({
                "id": t.id, "title": t.title, "kind": kind.as_str(),
                "level": t.level(agent, true),
                // a plain website has one tool, which reads its page
                "levels": if kind == Kind::Web && t.repo.is_empty() { json!(["off", "read"]) } else { json!(["off", "read", "write"]) },
            }))
        })
        .collect();
    Ok(json!({
        "agent": a.name, "name": a.name_for_people(), "program": a.program,
        "person": ws.person_of_agent(agent),
        "applications": apps,
        "chosen": chosen(&h.dir).get(agent).cloned().unwrap_or(Value::Null),
    }))
}

const FILE: &str = ".dolton-agent/consent.json";

fn chosen(dir: &std::path::Path) -> Map<String, Value> {
    std::fs::read_to_string(dir.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// A person sets the level of one agent in several applications in one step:
/// `{"t1": "read", "t2": "off"}`. All of it is checked first, so that a wrong line
/// changes nothing.
pub fn set(h: &Http, agent: &str, levels: &Map<String, Value>, by: &str) -> Result<Value> {
    let ws = h.load()?;
    ws.agent(agent)?;
    for (id, level) in levels {
        let tab = ws
            .tabs
            .iter()
            .find(|t| &t.id == id && applications::through_dolton(h, t));
        if tab.is_none() {
            bail!("no application {id:?} that the agents use through Dolton");
        }
        if !matches!(level.as_str(), Some("off" | "read" | "write")) {
            bail!("A level is off, read or write.");
        }
    }
    for (id, level) in levels {
        applications::set_level(h, id, agent, level.as_str().unwrap_or("read"))?;
    }
    let mut all = chosen(&h.dir);
    all.insert(
        agent.to_string(),
        json!({"by": by, "at": dolton_core::collab::now_rfc3339()}),
    );
    let path = h.dir.join(FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(&all)?)?;
    crate::record::note(
        &h.dir,
        by,
        "access",
        "Applications",
        &format!(
            "set what {agent} reaches: {}",
            levels
                .iter()
                .map(|(id, l)| {
                    let title = ws
                        .tabs
                        .iter()
                        .find(|t| &t.id == id)
                        .map_or(id.as_str(), |t| t.title.as_str());
                    format!("{title} {}", l.as_str().unwrap_or(""))
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        true,
        agent,
    );
    state(h, agent)
}

/// The line for the start of an agent that no person chose for yet: what it reaches now.
pub fn start_line(
    dir: &std::path::Path,
    ws: &crate::workspace::Workspace,
    agent: &str,
) -> Option<String> {
    if chosen(dir).contains_key(agent) {
        return None;
    }
    let read: Vec<&str> = ws
        .tabs
        .iter()
        .filter(|t| applications::kind_of(t) == Some(Kind::Mcp) && t.level(agent, true) == "read")
        .map(|t| t.title.as_str())
        .collect();
    (!read.is_empty()).then(|| format!(
        "You have read only access in {} until your person chooses: your person sets what you reach, for each application, on your page in Dolton. When your work needs more, say so to your person; do not try the call again and again.",
        read.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_that_deletes_is_known_by_its_name_or_by_the_product() {
        for name in [
            "delete_issue",
            "removeRecord",
            "issues.purge",
            "trash_message",
            "archive_project",
            "DeleteFile",
        ] {
            assert!(deletes_by_name(name), "{name}");
        }
        for name in [
            "list_issues",
            "save_issue",
            "undeleted",
            "get_archives",
            "removed_count",
            "delete",
        ] {
            assert_eq!(deletes_by_name(name), name == "delete", "{name}");
        }
        assert!(deletes(
            &json!({"name": "close_account", "annotations": {"destructiveHint": true}})
        ));
        // a tool that only reads deletes nothing, whatever its name
        assert!(!deletes(
            &json!({"name": "list_deleted", "annotations": {"readOnlyHint": true}})
        ));
        assert!(!deletes(
            &json!({"name": "save_issue", "annotations": {"readOnlyHint": false}})
        ));
    }
}
