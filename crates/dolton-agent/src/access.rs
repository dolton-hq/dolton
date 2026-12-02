//! What one agent reaches (30 Nov 2026): the applications with its level in each, the
//! paths of the drive. One answer, in words, for the agent
//! itself (`agents` with `access`, and `dolton whoami` / `dolton access` at the command
//! line).
//!
//! Nothing is decided here: each part reads the rule where it is kept (the level of an
//! agent in an application, the rule of a path of the drive). A person sets them on the
//! pages of the workspace; no agent sets its own access.

use crate::drive::Who;
use crate::http::Http;
use anyhow::Result;

/// Read and write of one path of the drive for an agent, in words.
fn reach(
    h: &Http,
    ws: &crate::workspace::Workspace,
    rules: &[crate::drive::Rule],
    who: &Who,
    path: &str,
) -> Option<&'static str> {
    let place = h.drive.place(ws, who, path).ok().flatten()?;
    Some(
        match (
            h.drive.may(rules, who, &place, false),
            h.drive.may(rules, who, &place, true),
        ) {
            (true, true) => "read and write",
            (true, false) => "read only",
            _ => "no access",
        },
    )
}

pub fn words(h: &Http, agent: &str) -> Result<String> {
    let ws = h.load()?;
    let a = ws.agent(agent)?;
    let who = Who::Agent(agent.to_string());
    let rules = h.drive.rules();
    let mut out = format!(
        "You are the agent {agent}{}{}, in the workspace {}.\n\nWhat you reach:\n",
        a.program
            .as_deref()
            .map(|p| format!(" ({p})"))
            .unwrap_or_default(),
        a.person_name
            .as_deref()
            .or(a.person.as_deref())
            .map(|p| format!(", the agent of {p}"))
            .unwrap_or_default(),
        ws.name
    );
    // the applications: the level of this agent in each
    let apps: Vec<String> = ws
        .tabs
        .iter()
        .filter(|t| crate::applications::kind_of(t).is_some())
        .map(|t| {
            format!(
                "- {}: {}",
                t.title,
                match t.level(agent, true) {
                    "off" => "off (you have no tool of it)",
                    "read" => "read (the tools that only read)",
                    _ => "write (each tool)",
                }
            )
        })
        .collect();
    out.push_str(&format!(
        "Applications:\n{}\n",
        if apps.is_empty() {
            "- none is connected".to_string()
        } else {
            apps.join("\n")
        }
    ));
    // the drive: its two shared folders, and each path that has a rule
    let mut paths: Vec<String> = vec!["/drive/team".into(), "/drive/notes".into()];
    for r in &rules {
        if !paths.contains(&r.path) {
            paths.push(r.path.clone());
        }
    }
    let files: Vec<String> = paths
        .iter()
        .filter_map(|p| reach(h, &ws, &rules, &who, p).map(|r| format!("- {p}: {r}")))
        .collect();
    out.push_str(&format!(
        "Files:\n{}\n- /drive/me: your own notes\n",
        files.join("\n")
    ));
    out.push_str("\nA person of the team sets each of these, on the pages Applications and Files of the workspace. You do not change your own access.");
    Ok(out)
}
