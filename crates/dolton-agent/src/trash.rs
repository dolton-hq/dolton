//! What a team keeps of its changes besides its file: the record of the team, the one
//! writer of `workspace.json`, and the trash of the agents that a person removed.
//!
//! An agent that a person removes leaves the roster. Its folder `agents/<name>/` (its
//! own notes) goes to `.dolton/trash/<name>.agent-<time>/agent/`, with a
//! `manifest.json` that says who removed it and when, and with its line of the roster.
//! The service deletes such an entry after `trash.days` of `workspace.json` (30). Each
//! removal and each purge is one line in the record of the team,
//! `.dolton-agent/log.jsonl`.

use crate::workspace::{Agent, Workspace};
use anyhow::{Context, Result};
use dolton_core::collab::now_rfc3339;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The trash folder of a team.
pub const DIR: &str = ".dolton/trash";
/// The record of the team: one line for each change that a person or an agent made to
/// the team itself (a repository, a removal).
pub const LOG: &str = ".dolton-agent/log.jsonl";

/// Who acts: a person (through the Dolton app) or an agent (through its tool).
#[derive(Clone, Debug, PartialEq)]
pub struct Who {
    pub actor: String,
    pub agent: bool,
}

impl Who {
    pub fn person(actor: &str) -> Who {
        Who {
            actor: actor.to_string(),
            agent: false,
        }
    }
    pub fn agent(name: &str) -> Who {
        Who {
            actor: name.to_string(),
            agent: true,
        }
    }
}

/// One agent in the trash: its `manifest.json`.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Entry {
    /// The folder of the entry under `.dolton/trash/`.
    pub id: String,
    /// `agent`.
    pub what: String,
    /// The name of the agent.
    pub name: String,
    /// The name people read of the agent.
    pub title: String,
    pub by: String,
    pub by_agent: bool,
    pub at: String,
    /// Its line of `workspace.json`.
    pub agent_line: Agent,
}

/// The trash, and the lock of `workspace.json` that it shares with the service's
/// interface: one writer at a time.
#[derive(Clone)]
pub struct Trash {
    pub dir: PathBuf,
    /// One writer of `workspace.json` at a time.
    pub lock: Arc<Mutex<()>>,
}

impl Trash {
    pub fn new(dir: &Path) -> Trash {
        Trash {
            dir: dir.to_path_buf(),
            lock: Arc::new(Mutex::new(())),
        }
    }

    fn root(&self) -> PathBuf {
        self.dir.join(DIR)
    }

    /// Add one line to the record of the team; the line, with its number.
    pub fn record(&self, mut line: Value) -> Result<Value> {
        let path = self.dir.join(LOG);
        std::fs::create_dir_all(path.parent().unwrap())?;
        let seq = std::fs::read_to_string(&path)
            .map(|t| t.lines().filter(|l| !l.trim().is_empty()).count())
            .unwrap_or(0)
            + 1;
        line["seq"] = json!(seq);
        if line.get("at").is_none() {
            line["at"] = json!(now_rfc3339());
        }
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        writeln!(f, "{}", serde_json::to_string(&line)?)?;
        Ok(line)
    }

    /// A new id for the entry of an agent: `<name>.agent-<time>`, unique.
    fn new_id(&self, name: &str) -> String {
        let at = now_rfc3339();
        let stamp: String = at
            .chars()
            .take(19)
            .filter(|c| c.is_ascii_digit() || *c == 'T')
            .collect::<String>()
            + "Z";
        let mut id = format!("{name}.agent-{stamp}");
        let mut n = 2;
        while self.root().join(&id).exists() {
            id = format!("{name}.agent-{stamp}-{n}");
            n += 1;
        }
        id
    }

    /// Remove an agent from the roster: its folder goes to the trash.
    pub fn remove_agent(&self, name: &str, who: &Who) -> Result<(Entry, Value)> {
        let _guard = self.lock.lock().unwrap();
        let mut ws = Workspace::load(&self.dir)?;
        let line = ws.agent(name)?.clone();
        ws.agents.retain(|a| a.name != name);
        let e = Entry {
            id: self.new_id(name),
            what: "agent".into(),
            name: name.to_string(),
            title: line.display(),
            by: who.actor.clone(),
            by_agent: who.agent,
            at: now_rfc3339(),
            agent_line: line,
        };
        ws.save()?;
        let entry_dir = self.root().join(&e.id);
        std::fs::create_dir_all(&entry_dir)?;
        let folder = ws.agent_dir(name);
        if folder.exists() {
            std::fs::rename(&folder, entry_dir.join("agent"))
                .with_context(|| format!("moving the folder of {name} to the trash"))?;
        }
        std::fs::write(
            entry_dir.join("manifest.json"),
            serde_json::to_string_pretty(&e)?,
        )?;
        let record = self.record(json!({"op": "remove_agent", "by": who.actor, "by_agent": who.agent, "entry": e.id, "what": e.what, "name": e.name, "title": e.title}))?;
        tracing::info!(agent = name, by = who.actor, "an agent left the roster");
        Ok((e, record))
    }

    /// Delete the agents that went to the trash more than `days` ago. Gives how many
    /// went. An entry of another kind (from before, when the trash took more than
    /// agents) stays as it is.
    pub fn purge(&self, days: u64, now_ms: i64) -> Result<usize> {
        let _guard = self.lock.lock().unwrap();
        let Ok(read) = std::fs::read_dir(self.root()) else {
            return Ok(0);
        };
        let mut gone = 0;
        for dir in read.flatten() {
            let manifest: Value = match std::fs::read_to_string(dir.path().join("manifest.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
            {
                Some(m) => m,
                None => continue,
            };
            let at = manifest["at"]
                .as_str()
                .and_then(dolton_core::collab::ms_of_rfc3339);
            let (Some(at), true) = (at, manifest["what"] == "agent") else {
                continue;
            };
            if now_ms - (at as i64) < days as i64 * 86_400_000 {
                continue;
            }
            if std::fs::remove_dir_all(dir.path()).is_ok() {
                let _ = self.record(json!({"op": "purge", "by": "service", "by_agent": false, "entry": manifest["id"], "what": "agent", "name": manifest["name"], "title": manifest["title"], "days": days}));
                tracing::info!(
                    entry = manifest["id"].as_str(),
                    days,
                    "the trash deleted an old entry"
                );
                gone += 1;
            }
        }
        Ok(gone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_agent_goes_to_the_trash_with_its_notes_and_leaves_it_after_its_days() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(
            d.join("workspace.json"),
            r#"{"name": "w", "person": "pat", "agents": [{"name": "builder", "displayName": "Builder"}, {"name": "writer"}], "tabs": []}"#,
        )
        .unwrap();
        std::fs::create_dir_all(d.join("agents/builder/memory")).unwrap();
        std::fs::write(d.join("agents/builder/memory/MEMORY.md"), "my notes").unwrap();
        let trash = Trash::new(d);
        assert!(trash.remove_agent("nobody", &Who::person("pat")).is_err());
        let (e, record) = trash.remove_agent("builder", &Who::person("pat")).unwrap();
        assert_eq!(
            (e.what.as_str(), e.title.as_str(), record["op"].as_str()),
            ("agent", "Builder", Some("remove_agent"))
        );
        let ws = Workspace::load(d).unwrap();
        assert_eq!(ws.agents.len(), 1, "the agent left the roster");
        let kept = d.join(DIR).join(&e.id);
        assert_eq!(
            std::fs::read_to_string(kept.join("agent/memory/MEMORY.md")).unwrap(),
            "my notes"
        );
        // an entry of another kind, from before, with an old date
        let old = d.join(DIR).join("crm.site-20261001T000000Z");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            old.join("manifest.json"),
            r#"{"id": "crm.site-20261001T000000Z", "what": "artifact", "at": "2026-10-01T00:00:00Z"}"#,
        )
        .unwrap();
        let now = crate::journal::now_ms();
        assert_eq!(trash.purge(30, now).unwrap(), 0, "not yet");
        assert_eq!(trash.purge(30, now + 31 * 86_400_000).unwrap(), 1);
        assert!(!kept.exists() && old.exists(), "only the agent went");
    }
}
