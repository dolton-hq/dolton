//! The one record of a team (24 Nov 2026): each call in an application, each message,
//! each change of a file and each step of a piece of work, in the order of their time.
//!
//! The parts of Dolton keep their own logs (the calls in `deeds.jsonl`, the conversations,
//! the history of the drive). The record reads them as one list, so that one question has
//! one answer: "what did this agent do today?", "what was done in this system?", "what
//! was done for this person?". Nothing is written twice: a line of the record is a line
//! of one of the logs. What has no log of its own (a step of a task, a feed that woke an
//! agent, a grade) is kept in `.dolton-agent/record.jsonl` (`note`).
//!
//! A line holds who, when, in which system, what was done in a few words, and if it ran.
//! It holds no content of a message beyond its first words and no content of a file.

use crate::drive::Who;
use crate::http::Http;
use crate::journal::{cut, local_text};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

const NOTES: &str = ".dolton-agent/record.jsonl";
/// The most lines that one read gives.
pub const MOST: usize = 200;

/// One line of the record.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Entry {
    /// When, in milliseconds.
    pub at: u64,
    /// The agent or the person that did it.
    pub who: String,
    /// `call`, `message`, `file`, `task`, `feed` or `grade`.
    pub act: String,
    /// Where: the title of an application, `Drive`, `Conversations`, `Tasks`, `Feeds`.
    pub system: String,
    /// What was done, in a few words.
    pub words: String,
    /// False when it was refused or it failed.
    #[serde(default = "yes")]
    pub ok: bool,
    /// What it is about: a conversation (ws#5), a path, a task (k3), an address.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// The task that it was done for (k3), when the one who did it named the task.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task: String,
    /// For a call in an application: the id of the call, to read its input and what came
    /// back (`call`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
}

fn yes() -> bool {
    true
}

/// Which lines a read gives. An empty field is no limit.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub agent: String,
    pub system: String,
    /// The lines of this person and of the agents of this person.
    pub person: String,
    /// A day in local time, as `2026-11-24`, or `today`.
    pub day: String,
    /// The lines of one task (k3): its steps, and each call and each write that named it.
    pub task: String,
}

impl Filter {
    pub fn of(v: &Value) -> Filter {
        let s = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
        Filter {
            agent: s("agent"),
            system: s("system"),
            person: s("person"),
            day: s("day"),
            task: s("task"),
        }
    }
}

/// Keep a line for a thing that has no log of its own.
pub fn note(dir: &Path, who: &str, act: &str, system: &str, words: &str, ok: bool, about: &str) {
    use std::io::Write;
    let e = Entry {
        at: crate::journal::now_ms().max(0) as u64,
        who: who.into(),
        act: act.into(),
        system: system.into(),
        words: cut(&words.replace('\n', " "), 300),
        ok,
        about: about.into(),
        task: String::new(),
        id: String::new(),
    };
    let path = dir.join(NOTES);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let (Ok(mut f), Ok(line)) = (
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path),
        serde_json::to_string(&e),
    ) {
        let _ = writeln!(f, "{line}");
    }
}

/// The record that `reader` may see, the oldest first, at most `MOST` of the newest
/// lines that the filter lets through.
pub fn read(h: &Http, reader: &Who, f: &Filter) -> Result<Vec<Entry>> {
    let ws = h.load()?;
    let mut all: Vec<Entry> = Vec::new();
    // the calls in the applications
    for d in h.connector.deeds() {
        let tab = d["tab"].as_str().unwrap_or("");
        let title = ws
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .map_or(tab, |t| t.title.as_str());
        let ok = d["ok"] == true;
        let why = d["why"].as_str().unwrap_or("");
        all.push(Entry {
            at: d["at_ms"]
                .as_u64()
                .unwrap_or(d["at"].as_u64().unwrap_or(0) * 1000),
            who: d["agent"].as_str().unwrap_or("").into(),
            act: "call".into(),
            system: title.into(),
            words: format!(
                "{}{}{}",
                d["tool"].as_str().unwrap_or("?"),
                if why.is_empty() {
                    String::new()
                } else {
                    format!(": {}", cut(why, 160))
                },
                if ok {
                    String::new()
                } else {
                    format!(
                        " (refused: {})",
                        cut(d["error"].as_str().unwrap_or(""), 120)
                    )
                },
            ),
            ok,
            about: d["url"]
                .as_str()
                .or(d["task"].as_str())
                .unwrap_or("")
                .into(),
            task: d["task"].as_str().unwrap_or("").into(),
            id: format!(
                "call:{}:{}",
                d["at_ms"].as_u64().unwrap_or(0),
                d["seq"].as_u64().unwrap_or(0)
            ),
        });
    }
    // the messages
    for c in crate::talk::threads(h)? {
        for m in c["messages"].as_array().into_iter().flatten() {
            let Some(at) = m["at"]
                .as_str()
                .and_then(dolton_core::collab::ms_of_rfc3339)
            else {
                continue;
            };
            all.push(Entry {
                at,
                who: m["author"].as_str().unwrap_or("").into(),
                act: "message".into(),
                system: "Conversations".into(),
                words: cut(&m["text"].as_str().unwrap_or("").replace('\n', " "), 160),
                ok: true,
                about: c["id"].as_str().unwrap_or("").into(),
                task: String::new(),
                id: String::new(),
            });
        }
    }
    // the changes of the files that the reader may read
    for c in h.drive.changes_for(&ws, reader) {
        // a message between agents: who sent it to whom, and its id; its words are in the conversation
        if let Some((to, file)) = c
            .path
            .strip_prefix(&format!("{}/inbox/", crate::drive::ROOT))
            .and_then(|r| r.split_once('/'))
        {
            // (Dolton removed an old message: the line of the day it was sent stays)
            if c.op == "delete" {
                continue;
            }
            all.push(Entry {
                at: c.at.max(0) as u64,
                who: c.by.clone(),
                act: "message".into(),
                system: "Messages".into(),
                words: format!("sent a message to {to}"),
                ok: true,
                about: crate::drive::id_of_message(file).to_string(),
                task: c.task.clone(),
                id: String::new(),
            });
            continue;
        }
        all.push(Entry {
            at: c.at.max(0) as u64,
            who: c.by.clone(),
            act: "file".into(),
            system: "Drive".into(),
            words: format!(
                "{} version {}{}",
                match c.op.as_str() {
                    "write" => "wrote",
                    "edit" => "changed a part of",
                    "append" => "added lines to",
                    "move" => "moved a file to",
                    "delete" => "deleted",
                    "restore" => "put an earlier version back of",
                    _ => "changed with no word to the drive:",
                },
                c.version,
                if c.why.is_empty() {
                    String::new()
                } else {
                    format!(": {}", c.why)
                }
            ),
            ok: true,
            about: c.path.clone(),
            task: c.task.clone(),
            id: String::new(),
        });
    }
    // what has no log of its own
    all.extend(
        std::fs::read_to_string(h.dir.join(NOTES))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Entry>(l).ok()),
    );
    let day = match f.day.as_str() {
        "today" => local_text(crate::journal::now_ms())[..10].to_string(),
        d => d.to_string(),
    };
    let of_person = |who: &str| {
        who.eq_ignore_ascii_case(&f.person)
            || (ws.agent(who).is_ok() && ws.person_of_agent(who).eq_ignore_ascii_case(&f.person))
    };
    all.retain(|e| {
        (f.agent.is_empty() || e.who.eq_ignore_ascii_case(&f.agent))
            && (f.system.is_empty() || e.system.eq_ignore_ascii_case(&f.system))
            && (f.person.is_empty() || of_person(&e.who))
            && (day.is_empty() || local_text(e.at as i64).starts_with(&day))
            && (f.task.is_empty()
                || e.task.eq_ignore_ascii_case(&f.task)
                || about_work(&e.about, &f.task))
    });
    all.sort_by_key(|e| e.at);
    let skip = all.len().saturating_sub(MOST);
    Ok(all.split_off(skip))
}

/// The record in words, for an agent, the newest first.
pub fn words(h: &Http, reader: &Who, f: &Filter) -> Result<String> {
    let list = read(h, reader, f)?;
    let mut head = String::from("The record of the team");
    for (k, v) in [
        ("of", &f.agent),
        ("in", &f.system),
        ("for", &f.person),
        ("on", &f.day),
        ("for the task", &f.task),
    ] {
        if !v.is_empty() {
            head.push_str(&format!(" {k} {v}"));
        }
    }
    if list.is_empty() {
        return Ok(format!("{head}: nothing is kept."));
    }
    let mut out = format!("{head}, the newest first ({} lines):\n", list.len());
    for e in list.iter().rev() {
        out.push_str(&format!(
            "- {} {} in {}: {}{}{}\n",
            local_text(e.at as i64),
            e.who,
            e.system,
            e.words,
            if e.about.is_empty() {
                String::new()
            } else {
                format!(" [{}]", e.about)
            },
            if e.ok { "" } else { " (did not run)" },
        ));
    }
    Ok(out)
}

/// The record as data, for the person's screen: the lines, and a count for each agent
/// and each system.
pub fn json_of(h: &Http, reader: &Who, f: &Filter) -> Result<Value> {
    let list = read(h, reader, f)?;
    let mut by_agent = std::collections::BTreeMap::<String, usize>::new();
    let mut by_system = std::collections::BTreeMap::<String, usize>::new();
    for e in &list {
        *by_agent.entry(e.who.clone()).or_default() += 1;
        *by_system.entry(e.system.clone()).or_default() += 1;
    }
    Ok(json!({"entries": list, "by_who": by_agent, "by_system": by_system}))
}

/// One call in an application, by the id of its line of the record: who called which tool
/// of which application, for what, with which input, and what came back or why it did
/// not run. The input and the answer are kept cut (`crate::connector`).
pub fn call(h: &Http, id: &str) -> Result<Value> {
    let mut parts = id.strip_prefix("call:").unwrap_or("").split(':');
    let (at, seq) = (
        parts.next().and_then(|v| v.parse::<u64>().ok()),
        parts.next().and_then(|v| v.parse::<u64>().ok()),
    );
    let d = h
        .connector
        .deeds()
        .into_iter()
        .find(|d| d["at_ms"].as_u64() == at && d["seq"].as_u64() == seq)
        .context("This call is not kept any more: the record keeps the newest calls.")?;
    let ws = h.load()?;
    let tab = d["tab"].as_str().unwrap_or("");
    Ok(json!({
        "agent": d["agent"], "tool": d["tool"], "why": d["why"], "ok": d["ok"], "at": d["at_ms"], "ms": d["ms"],
        "application": ws.tabs.iter().find(|t| t.id == tab).map_or(tab, |t| t.title.as_str()),
        "arguments": d["arguments"], "result": d["result"], "error": d["error"], "url": d["url"], "task": d["task"],
    }))
}

/// A line that is about the piece of work itself: the work is an object (Task/weekly-brief),
/// and the line is a change of that object, or names it. So the record of a piece of
/// work holds the changes of its own object and each call that named it.
fn about_work(about: &str, work: &str) -> bool {
    if !work.contains('/') {
        return false;
    }
    let about = about.to_ascii_lowercase();
    let work = work.to_ascii_lowercase();
    about == work
        || about.ends_with(&format!("/objects/{work}"))
        || about.ends_with(&format!("/objects/{work}.json"))
}
