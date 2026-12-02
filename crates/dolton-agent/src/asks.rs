//! The conversations of a team: a message of an agent to another agent, a question of
//! an agent to the person, a message of a person to an agent (`crate::talk`). The
//! service keeps them itself, in `.dolton-agent/asks.jsonl`, one line per step: opened,
//! a reply, given to an agent, closed or opened again. The inbox gives each one to the
//! session whose turn it is (`crate::inbox`). A conversation has an id (`ws#3`), and a
//! message of it the id of the conversation with its number (`ws#3.2`).
//!
//! A step of a kind that this program does not know (the file of a team may hold steps
//! from before) changes nothing.

use dolton_core::collab::now_rfc3339;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The steps of the conversations of the team; only the service writes it.
pub const FILE: &str = ".dolton-agent/asks.jsonl";
/// The id of a conversation starts with this: `ws#3`.
pub const PREFIX: &str = "ws#";

/// The id of a conversation from what names it: `ws#3`, a message of it (`ws#3.2`), or
/// the number alone. None for anything else.
pub fn id_of(words: &str) -> Option<String> {
    let w = words.trim();
    let n = w.strip_prefix(PREFIX).unwrap_or(w);
    let n = n.split('.').next().unwrap_or(n);
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && (w.starts_with(PREFIX) || w == n))
        .then(|| format!("{PREFIX}{n}"))
}

/// The conversations of the team, from the steps of the file.
pub fn replay(text: &str) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for step in text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        apply(&mut out, &step);
    }
    out
}

/// One step on the conversations.
fn apply(out: &mut Vec<Value>, step: &Value) {
    let id = step["thread"]
        .as_str()
        .or(step["id"].as_str())
        .unwrap_or("")
        .to_string();
    if step["op"] == "open" {
        let mut t = json!({
            "id": id, "author": step["author"], "to": step["to"], "body": step["body"], "at": step["at"],
            "status": "open", "replies": [],
        });
        // `text`: the words as they were typed; `project` and `repo`: what it is about;
        // `note`: it tells a thing and needs no answer; `proposal`: the proposal of a
        // kind of object that it asks the person about
        for k in ["text", "project", "repo", "note", "proposal"] {
            if !step[k].is_null() {
                t[k] = step[k].clone();
            }
        }
        out.push(t);
        return;
    }
    let Some(t) = out.iter_mut().find(|t| t["id"] == id.as_str()) else {
        return;
    };
    match step["op"].as_str().unwrap_or("") {
        "reply" => {
            let mut m = json!({"id": step["id"], "parent": id, "author": step["author"], "body": step["body"], "at": step["at"]});
            if step["waits"] == true {
                m["waits"] = json!(true);
            }
            if !step["text"].is_null() {
                m["text"] = step["text"].clone();
            }
            if let Some(r) = t["replies"].as_array_mut() {
                r.push(m);
            }
        }
        "to" => t["to"] = step["to"].clone(),
        "status" => t["status"] = step["status"].clone(),
        _ => {}
    }
}

/// The conversations of the team, in memory and in their file.
#[derive(Clone)]
pub struct Asks {
    dir: PathBuf,
    inner: Arc<Mutex<Option<Vec<Value>>>>,
}

impl Asks {
    pub fn new(dir: &Path) -> Asks {
        Asks {
            dir: dir.to_path_buf(),
            inner: Arc::default(),
        }
    }

    fn with<T>(&self, f: impl FnOnce(&mut Vec<Value>) -> T) -> T {
        let mut g = self.inner.lock().unwrap();
        let list = g.get_or_insert_with(|| {
            replay(&std::fs::read_to_string(self.dir.join(FILE)).unwrap_or_default())
        });
        f(list)
    }

    /// Add a step to the file, and to the conversations in memory: under the lock of
    /// the list, so that two steps at once never take one id.
    fn step(&self, l: &mut Vec<Value>, step: Value) -> Result<(), String> {
        let path = self.dir.join(FILE);
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(path.parent().unwrap())?;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            writeln!(f, "{step}")
        };
        write().map_err(|e| format!("{FILE} could not be written: {e}"))?;
        apply(l, &step);
        Ok(())
    }

    /// Every conversation of the team, the oldest first.
    pub fn threads(&self) -> Vec<Value> {
        self.with(|l| l.clone())
    }

    /// One conversation, by its id or the id of a message of it.
    pub fn get(&self, words: &str) -> Option<Value> {
        let id = id_of(words)?;
        self.with(|l| find(l, &id).cloned())
    }

    /// A person or an agent opens a conversation, for `to` (an agent, a person, or ""
    /// for any agent: `inbox::ANY_AGENT`). `more`: more fields of its first step
    /// (`text`, `project`, `repo`).
    pub fn open(&self, author: &str, body: &str, to: &str, more: &Value) -> Result<Value, String> {
        let body = body.trim();
        if body.is_empty() {
            return Err("write the message first".into());
        }
        let to = if to.trim().is_empty() {
            crate::inbox::ANY_AGENT
        } else {
            to.trim()
        };
        self.with(|l| {
            let id = format!("{PREFIX}{}", l.len() + 1);
            let mut step = json!({"op": "open", "id": id, "author": author, "to": to, "body": body, "at": now_rfc3339()});
            merge(&mut step, more);
            self.step(l, step)?;
            Ok(find(l, &id).cloned().unwrap_or(Value::Null))
        })
    }

    /// A reply on a conversation; `waits`: it is a question back. A reply on a closed
    /// conversation opens it again. `more`: more fields of its step (`text`).
    pub fn reply(
        &self,
        words: &str,
        author: &str,
        body: &str,
        waits: bool,
        more: &Value,
    ) -> Result<Value, String> {
        let body = body.trim();
        if body.is_empty() {
            return Err("write the reply first".into());
        }
        let id = id_of(words).ok_or_else(|| format!("no conversation {words:?}"))?;
        self.with(|l| {
            let t = find(l, &id)
                .cloned()
                .ok_or_else(|| format!("no conversation {words:?}"))?;
            if t["status"] != "open" {
                self.step(l, json!({"op": "status", "thread": id, "status": "open", "by": author, "at": now_rfc3339()}))?;
            }
            let n = t["replies"].as_array().map_or(0, Vec::len) + 2;
            let mut step = json!({"op": "reply", "thread": id, "id": format!("{id}.{n}"), "author": author, "body": body, "at": now_rfc3339()});
            if waits {
                step["waits"] = json!(true);
            }
            merge(&mut step, more);
            self.step(l, step)?;
            Ok(find(l, &id).cloned().unwrap_or(Value::Null))
        })
    }

    /// The conversation is the agent's from now on: a session of it took it.
    pub fn address(&self, words: &str, to: &str) -> Result<(), String> {
        let id = id_of(words).ok_or_else(|| format!("no conversation {words:?}"))?;
        self.with(|l| {
            if find(l, &id).is_none_or(|t| t["to"] == to) {
                return Ok(());
            }
            self.step(
                l,
                json!({"op": "to", "thread": id, "to": to, "at": now_rfc3339()}),
            )
        })
    }

    /// The words of these conversations leave the file and the memory: each keeps its id,
    /// its writer, its time and its state, and `words` in place of what was said. One
    /// that is open is closed. Gives how many conversations lost their words.
    pub fn forget(&self, ids: &[String], words: &str) -> Result<usize, String> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut g = self.inner.lock().unwrap();
        let path = self.dir.join(FILE);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut seen: Vec<String> = Vec::new();
        let mut out = String::with_capacity(text.len());
        for line in text.lines() {
            let Ok(mut step) = serde_json::from_str::<Value>(line) else {
                out.push_str(line);
                out.push('\n');
                continue;
            };
            let id = step["thread"]
                .as_str()
                .or(step["id"].as_str())
                .unwrap_or("")
                .to_string();
            if ids.contains(&id) && step.get("body").is_some() {
                step["body"] = json!(words);
                if let Some(o) = step.as_object_mut() {
                    o.remove("text");
                }
                if !seen.contains(&id) {
                    seen.push(id);
                }
            }
            out.push_str(&step.to_string());
            out.push('\n');
        }
        // one that no session took: it is closed, so no agent gets words that are gone
        for t in replay(&out).iter().filter(|t| t["status"] == "open") {
            if let Some(id) = t["id"].as_str().filter(|id| seen.iter().any(|s| s == id)) {
                out.push_str(&json!({"op": "status", "thread": id, "status": "resolved", "by": "Dolton", "at": now_rfc3339()}).to_string());
                out.push('\n');
            }
        }
        let tmp = crate::workspace::temp_beside(&path);
        std::fs::write(&tmp, &out)
            .and_then(|_| std::fs::rename(&tmp, &path))
            .map_err(|e| format!("{FILE} could not be written: {e}"))?;
        *g = Some(replay(&out));
        Ok(seen.len())
    }

    /// Close a conversation (it is done), or open it again.
    pub fn set_status(&self, words: &str, resolved: bool, by: &str) -> Result<Value, String> {
        let id = id_of(words).ok_or_else(|| format!("no conversation {words:?}"))?;
        self.with(|l| {
            let t = find(l, &id)
                .cloned()
                .ok_or_else(|| format!("no conversation {words:?}"))?;
            let status = if resolved { "resolved" } else { "open" };
            if t["status"] != status {
                self.step(l, json!({"op": "status", "thread": id, "status": status, "by": by, "at": now_rfc3339()}))?;
            }
            Ok(find(l, &id).cloned().unwrap_or(Value::Null))
        })
    }
}

/// The fields of `more` on a step, but never its op, id or thread.
fn merge(step: &mut Value, more: &Value) {
    for (k, v) in more.as_object().into_iter().flatten() {
        if !["op", "id", "thread"].contains(&k.as_str()) {
            step[k] = v.clone();
        }
    }
}

/// A conversation of the list by its id.
fn find<'a>(l: &'a [Value], id: &str) -> Option<&'a Value> {
    l.iter().find(|t| t["id"] == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_is_kept_in_the_file_of_the_team() {
        let dir = tempfile::tempdir().unwrap();
        let asks = Asks::new(dir.path());
        let none = Value::Null;
        assert!(asks.open("pat", "  ", "", &none).is_err());
        let t = asks
            .open("pat", "Check the price list.", "", &none)
            .unwrap();
        assert_eq!(
            (t["id"].as_str(), t["status"].as_str(), t["to"].as_str()),
            (Some("ws#1"), Some("open"), Some("any-agent"))
        );
        // it names no agent: it waits for any agent
        assert_eq!(
            crate::inbox::waits_for(&t, "pat", true).as_deref(),
            Some("")
        );
        asks.address("ws#1", "sales").unwrap();
        let r = asks
            .reply(
                "ws#1",
                "sales",
                "Checked: two prices are old.",
                false,
                &none,
            )
            .unwrap();
        assert_eq!(
            (r["to"].as_str(), r["replies"][0]["id"].as_str()),
            (Some("sales"), Some("ws#1.2"))
        );
        assert_eq!(
            crate::inbox::waits_for(&r, "pat", true),
            None,
            "the agent wrote last: it waits for the person"
        );
        // it is done; a reply opens it again
        assert_eq!(
            asks.set_status("1", true, "pat").unwrap()["status"],
            "resolved"
        );
        let again = asks
            .reply("ws#1.2", "pat", "And the new ones?", false, &none)
            .unwrap();
        assert_eq!(
            (
                again["status"].as_str(),
                again["replies"].as_array().unwrap().len()
            ),
            (Some("open"), 2)
        );
        assert_eq!(
            crate::inbox::waits_for(&again, "pat", true).as_deref(),
            Some("sales")
        );
        assert!(asks.reply("ws#9", "pat", "x", false, &none).is_err());
        // a second service reads the same conversations from the file
        let back = Asks::new(dir.path()).threads();
        assert_eq!(back, asks.threads());
        let about = json!({"text": "The footer.", "project": "Website", "repo": "lakeside/site"});
        let second = asks
            .open("sales", "The footer.", "builder", &about)
            .unwrap();
        assert_eq!(
            (second["id"].as_str(), second["project"].as_str()),
            (Some("ws#2"), Some("Website"))
        );
    }

    #[test]
    fn a_step_from_before_that_this_program_does_not_know_changes_nothing() {
        let text = r#"{"op":"open","id":"ws#1","author":"chief","to":"builder","body":"Fix the footer.","at":"2026-11-12T10:00:00Z","work":{"what":"Fix the footer."}}
{"op":"state","thread":"ws#1","state":"working","by":"builder","at":"2026-11-12T10:01:00Z"}
{"op":"run","thread":"ws#1","end":"done","at":"2026-11-12T10:02:00Z"}
{"op":"reply","thread":"ws#1","id":"ws#1.2","author":"builder","body":"Done.","at":"2026-11-12T10:03:00Z","report":{"state":"done"},"tabs":["t1"]}"#;
        let threads = replay(text);
        assert_eq!(threads.len(), 1);
        let t = &threads[0];
        assert_eq!(
            (t["status"].as_str(), t["replies"].as_array().unwrap().len()),
            (Some("open"), 1)
        );
        assert!(t["work"].is_null() && t["replies"][0]["report"].is_null());
    }

    #[test]
    fn a_conversation_is_named_ws_and_its_number() {
        assert_eq!(id_of("ws#3").as_deref(), Some("ws#3"));
        assert_eq!(id_of("ws#3.4").as_deref(), Some("ws#3"));
        assert_eq!(id_of("3").as_deref(), Some("ws#3"));
        assert_eq!(id_of("c_12"), None);
        assert_eq!(id_of("ws#"), None);
    }
}
