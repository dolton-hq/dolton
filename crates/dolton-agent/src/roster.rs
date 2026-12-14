//! Who is in the team: each agent with its name, its program and if it is on now, and
//! the record of what one agent did in the applications.

use crate::http::Http;
use crate::workspace::Workspace;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};

/// The agents of the team: each with its name, its program, and if a session of it is
/// connected now.
pub fn agents(h: &Http) -> Result<Vec<Value>> {
    let ws = h.load()?;
    let on = on_now(h);
    Ok(ws
        .agents
        .iter()
        .filter(|a| !a.is_gone())
        .map(|a| {
            json!({
                "name": a.name,
                "display": shown(a),
                "program": a.program,
                "person": a.person,
                "person_name": a.person_name,
                "role": a.role,
                "on": on.contains(&a.name),
            })
        })
        .collect())
}

/// The name of an agent for people: the name that the team gave it, else its own name in
/// words ("claude-code" is "Claude Code", "chief-of-staff" is "Chief of Staff"). An agent
/// keeps the name of what it is: Dolton gives it no other name and no role.
pub fn shown(a: &crate::workspace::Agent) -> String {
    let given = a.display();
    if given != a.name {
        return given;
    }
    // the second agent of one program in a team is `<program>-<person>`: for people it
    // is the program, and the person's name stands beside it
    let own = a
        .person
        .as_deref()
        .and_then(|p| a.name.strip_suffix(&format!("-{p}")))
        .filter(|n| !n.is_empty())
        .unwrap_or(&a.name);
    own.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(i, w)| {
            if i > 0 && ["of", "the", "and", "for", "in"].contains(&w) {
                w.to_string()
            } else {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The agents that are on now: a session of the agent is connected, or it made a
/// request over HTTP in the last quarter of an hour.
pub fn on_now(h: &Http) -> std::collections::HashSet<String> {
    let mut on: std::collections::HashSet<String> = h
        .sessions
        .list()
        .into_iter()
        .map(|(_, c)| c.agent)
        .collect();
    on.extend(h.mcp.agents_on(std::time::Duration::from_secs(900)));
    on
}

/// The agents in words, for the agent `me`.
pub fn agents_words(list: &[Value], me: &str) -> String {
    let word = |a: &Value, k: &str| a[k].as_str().unwrap_or("").to_string();
    let others: Vec<&Value> = list.iter().filter(|a| a["name"] != me).collect();
    if others.is_empty() {
        return "No other agent has connected to the team yet.".into();
    }
    let mut out = String::from("The other agents of the team:");
    for a in others {
        let program = match word(a, "program") {
            p if p.is_empty() => String::new(),
            p => format!(" ({p})"),
        };
        let state = if a["on"] == true { "on now" } else { "off" };
        let of = match word(a, "person_name") {
            p if p.is_empty() => String::new(),
            p => format!(", the agent of {p}"),
        };
        out.push_str(&format!("\n- {}{program}{of}, {state}.", word(a, "name")));
    }
    out
}

/// The agent that the words name: its name, or the name that people read.
fn named<'a>(ws: &'a Workspace, words: &str) -> Result<&'a crate::workspace::Agent> {
    let w = words.trim();
    ws.agents
        .iter()
        .filter(|a| !a.is_gone())
        .find(|a| a.name == w || a.name_for_people().eq_ignore_ascii_case(w))
        .ok_or_else(|| {
            let names: Vec<&str> = ws
                .agents
                .iter()
                .filter(|a| !a.is_gone())
                .map(|a| a.name.as_str())
                .collect();
            anyhow!(
                "no agent {w:?} in the team. The agents are: {}",
                names.join(", ")
            )
        })
}

/// The most deeds in the record of an agent that another agent reads.
const RECORD_MOST: usize = 25;

/// The record of one agent in words, for another agent: what it did in the applications
/// (the tool, why, the input, what came back or the refusal), the newest first.
pub fn record_words(h: &Http, of: &str) -> Result<String> {
    let ws = h.load()?;
    let agent = named(&ws, of)?;
    let cut = |t: &str, n: usize| crate::journal::cut(&t.replace('\n', " "), n);
    let mut out = format!(
        "The record of {}.\n\nWhat it did in the applications, the newest first:\n",
        shown(agent)
    );
    let did = h.connector.record_of(&agent.name, RECORD_MOST);
    if did.is_empty() {
        out.push_str("- nothing through Dolton yet\n");
    }
    for d in &did {
        let tab = d["tab"].as_str().unwrap_or("");
        let title = ws
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .map_or(tab, |t| t.title.as_str());
        let end = if d["ok"] == true {
            format!("it gave: {}", cut(d["result"].as_str().unwrap_or(""), 200))
        } else {
            format!("refused: {}", cut(d["error"].as_str().unwrap_or(""), 200))
        };
        let task = d["task"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(|t| format!(" (for {t})"))
            .unwrap_or_default();
        out.push_str(&format!(
            "- {}, {title}, {}{task}: {}. Input: {}. Then {end}\n",
            dolton_core::collab::rfc3339_ms(d["at"].as_u64().unwrap_or(0) * 1000),
            d["tool"].as_str().unwrap_or("?"),
            cut(d["why"].as_str().unwrap_or(""), 120),
            cut(d["arguments"].as_str().unwrap_or(""), 200),
        ));
    }
    Ok(out)
}
