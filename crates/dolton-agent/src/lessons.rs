//! What the calls of an application taught (17 Nov 2026).
//!
//! Dolton keeps each call of an agent in an application (`connector::record`): the tool,
//! the names of the inputs, if it ran, and the first words of the refusal. This module
//! reads those calls and finds the patterns that cost the team work:
//!
//! 1. An input that the tool refused, and the input that worked for the same agent in its
//!    next call of the tool.
//! 2. A tool that fails now: its last calls failed, and no call worked after them.
//!
//! The lessons go to each agent where it uses the application: at the end of `app_tools`,
//! and in the refusal of a call that fails in a known way. Nothing is proposed to a
//! person and no model reads the calls. A lesson names an input and never gives its value.

use serde_json::Value;
use std::collections::BTreeMap;

/// The most lessons that one application gives.
const MOST: usize = 6;
/// The fails in a row that make "fails now".
const FAILS_NOW: usize = 3;
/// The most characters of a refusal in a lesson.
pub const ERROR_MOST: usize = 160;

/// The names of the inputs of a call, in order: `(owner, title)`.
fn keys(deed: &Value) -> String {
    let names: Vec<&str> = deed["keys"]
        .as_array()
        .map(|l| l.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if names.is_empty() {
        "no input".into()
    } else {
        names.join(", ")
    }
}

fn error(deed: &Value) -> &str {
    deed["error"].as_str().unwrap_or("").trim()
}

/// The lessons of the calls of one application, the oldest call first. Each lesson names
/// its tool first, so that `of_tool` finds it.
pub fn lessons(deeds: &[Value]) -> Vec<String> {
    let mut by_tool: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    for d in deeds {
        if let Some(tool) = d["tool"].as_str() {
            by_tool.entry(tool).or_default().push(d);
        }
    }
    let mut out = Vec::new();
    for (tool, calls) in by_tool {
        // a tool that fails now: say that first, and nothing else about it
        let tail = calls.iter().rev().take_while(|d| d["ok"] == false).count();
        if tail >= FAILS_NOW {
            let why = error(calls[calls.len() - 1]);
            out.push(format!(
                "{tool}: its last {tail} calls failed{}. Do not call it again with the same input: use another way, or say it to the person.",
                if why.is_empty() { String::new() } else { format!(" (\"{why}\")") }
            ));
            continue;
        }
        // an input that was refused, and the input that worked next for the same agent:
        // the newest pair of each refusal
        let mut pairs: BTreeMap<String, String> = BTreeMap::new();
        for (i, bad) in calls.iter().enumerate() {
            if bad["ok"] != false || error(bad).is_empty() {
                continue;
            }
            let Some(good) = calls[i + 1..]
                .iter()
                .find(|d| d["agent"] == bad["agent"])
                .filter(|d| d["ok"] == true)
            else {
                continue;
            };
            let (was, now) = (keys(bad), keys(good));
            let fix = if was == now {
                format!("It worked with other values of the same input ({now}).")
            } else {
                format!("It worked with the input: {now}.")
            };
            pairs.insert(
                error(bad).to_string(),
                format!(
                    "{tool}: the input ({was}) was refused: \"{}\". {fix}",
                    error(bad)
                ),
            );
        }
        out.extend(pairs.into_values());
    }
    out.truncate(MOST);
    out
}

/// The lessons that are about one tool.
pub fn of_tool(lessons: &[String], tool: &str) -> Vec<String> {
    let head = format!("{tool}: ");
    lessons
        .iter()
        .filter(|l| l.starts_with(&head))
        .cloned()
        .collect()
}

/// The lessons as the last part of the tools of an application.
pub fn words(lessons: &[String]) -> Option<String> {
    (!lessons.is_empty()).then(|| {
        format!(
            "What earlier calls of the team taught here:\n{}",
            lessons
                .iter()
                .map(|l| format!("- {l}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn deed(agent: &str, tool: &str, ok: bool, keys: &[&str], error: &str) -> Value {
        json!({"agent": agent, "tool": tool, "ok": ok, "keys": keys, "error": error})
    }

    #[test]
    fn a_refused_input_and_the_input_that_worked_make_one_lesson() {
        let deeds = vec![
            deed("a", "save_issue", false, &["name"], "title is required"),
            deed("a", "save_issue", true, &["title", "team"], ""),
            deed("b", "list_issues", true, &[], ""),
        ];
        let l = lessons(&deeds);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].starts_with("save_issue: the input (name) was refused"));
        assert!(l[0].contains("title is required"));
        assert!(l[0].ends_with("It worked with the input: title, team."));
        assert_eq!(of_tool(&l, "save_issue").len(), 1);
        assert!(of_tool(&l, "list_issues").is_empty());
    }

    #[test]
    fn the_same_input_names_say_that_the_values_were_wrong() {
        let deeds = vec![
            deed("a", "get_issue", false, &["id"], "not found"),
            deed("a", "get_issue", true, &["id"], ""),
        ];
        let l = lessons(&deeds);
        assert!(
            l[0].contains("other values of the same input (id)"),
            "{l:?}"
        );
    }

    #[test]
    fn a_fix_of_another_agent_is_no_lesson_and_the_same_refusal_is_said_once() {
        let deeds = vec![
            deed("a", "t", false, &["x"], "bad x"),
            deed("b", "t", true, &["y"], ""),
            deed("a", "t", false, &["x"], "bad x"),
            deed("a", "t", true, &["z"], ""),
            deed("a", "t", false, &["x"], "bad x"),
            deed("a", "t", true, &["z"], ""),
        ];
        let l = lessons(&deeds);
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].ends_with("It worked with the input: z."));
    }

    #[test]
    fn a_tool_whose_last_calls_failed_fails_now() {
        let mut deeds = vec![deed("a", "send", true, &["to"], "")];
        for _ in 0..3 {
            deeds.push(deed("a", "send", false, &["to"], "401 the sign-in ended"));
        }
        let l = lessons(&deeds);
        assert_eq!(l.len(), 1);
        assert!(l[0].starts_with("send: its last 3 calls failed (\"401 the sign-in ended\")"));
        // a call that works after them ends it
        deeds.push(deed("a", "send", true, &["to"], ""));
        assert!(lessons(&deeds).iter().all(|l| !l.contains("calls failed")));
    }

    #[test]
    fn no_call_gives_no_words() {
        assert!(words(&lessons(&[])).is_none());
        assert!(words(&["t: x".to_string()])
            .unwrap()
            .starts_with("What earlier calls"));
    }
}
