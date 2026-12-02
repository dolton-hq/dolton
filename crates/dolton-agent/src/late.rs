//! A wake that does not land is shown (30 Nov 2026).
//!
//! A message for an agent that no session of it took in `LATE_MINUTES` is listed for the
//! person (`late`), with the agent's name, and kept once in the record. After
//! `LATE_TOLD_MINUTES` the person of the agent is told, one time a day for each agent.
//! So "sent" is never the last word when nothing happened.
//!
//! The state is `.dolton-agent/late.json`: what was kept and told already.

use crate::http::Http;
use crate::journal::{cut, local_text, now_ms};
use serde_json::{json, Value};

const FILE: &str = ".dolton-agent/late.json";
/// Where the same list was kept before 30 Nov 2026 (the field `late`).
const FILE_BEFORE: &str = ".dolton-agent/jobs.json";
/// After this long a message that no session took is shown as a wake that did not land.
pub const LATE_MINUTES: i64 = 5;
/// After this long the person of the agent is told, one time for each message.
pub const LATE_TOLD_MINUTES: i64 = 60;

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn load(h: &Http) -> Vec<String> {
    let read = |file: &str, field: &str| -> Option<Vec<String>> {
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(h.dir.join(file)).ok()?).ok()?;
        Some(
            v[field]
                .as_array()?
                .iter()
                .filter_map(|k| k.as_str().map(str::to_string))
                .collect(),
        )
    };
    read(FILE, "told")
        .or_else(|| read(FILE_BEFORE, "late"))
        .unwrap_or_default()
}

/// The messages that no session took: each is kept once in the record, and after an
/// hour the person of the agent is told. `now` in milliseconds.
pub fn tick(h: &Http, now: i64) {
    let _guard = LOCK.lock().unwrap();
    let mut done = load(h);
    let today = local_text(now)[..10].to_string();
    let mut dirty = false;
    for l in late_at(h, now) {
        let key = l["key"].as_str().unwrap_or("").to_string();
        if !done.contains(&key) {
            crate::record::note(&h.dir, "Dolton", "wake", "Conversations", &format!("a message for {} waits {} minutes and no session of it took it: the wake did not land", l["agent"].as_str().unwrap_or(""), l["minutes"]), false, l["thread"].as_str().unwrap_or(""));
            done.push(key);
            dirty = true;
        }
        // after an hour the person of the agent is told, one time: work that waits for
        // an agent that is not there must not wait with no sign
        let agent = l["agent"].as_str().unwrap_or("");
        let told = format!("told:{agent}:{today}");
        if l["minutes"].as_i64().unwrap_or(0) >= LATE_TOLD_MINUTES && !done.contains(&told) {
            let words = format!(
                "A message for {agent} waits since {} minutes, and no session of {agent} took it: \"{}\". Work that needs {agent} stands still. Start {agent}, or give the work to another agent. Dolton says this one time a day for each agent; the page Objects lists each message that waits.",
                l["minutes"], l["words"].as_str().unwrap_or("")
            );
            crate::talk::tell_person(h, agent, &words);
            done.push(told);
            dirty = true;
        }
    }
    if done.len() > 2000 {
        done.drain(..1000);
    }
    if dirty {
        let path = h.dir.join(FILE);
        let tmp = crate::workspace::temp_beside(&path);
        if std::fs::write(&tmp, json!({"told": done}).to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// As `late`, at the time `now`.
pub fn late_at(h: &Http, now: i64) -> Vec<Value> {
    let st = h.inbox.state();
    st.items
        .iter()
        .filter(|i| !i.agent.is_empty() && i.lease.is_none())
        .filter_map(|i| {
            let since = dolton_core::collab::ms_of_rfc3339(&i.since)? as i64;
            let minutes = (now - since) / 60_000;
            (minutes >= LATE_MINUTES).then(|| {
                json!({
                    "agent": i.agent, "thread": i.thread, "minutes": minutes,
                    "since": since, "key": format!("{}#{}", i.thread, i.rev),
                    "words": cut(&i.new.last().map_or_else(|| i.root.body.clone(), |m| m.body.clone()).replace('\n', " "), 160),
                })
            })
        })
        .collect()
}

/// The wakes that did not land, for the person's screen: each message for an agent that
/// no session of it took in `LATE_MINUTES`.
pub fn late(h: &Http) -> Vec<Value> {
    late_at(h, now_ms())
}

impl Http {
    /// While the service runs: the wakes that did not land.
    pub fn follow_late(&self) {
        let h = self.clone();
        let _ = std::thread::Builder::new()
            .name("late".into())
            .spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(30));
                tick(&h, now_ms());
            });
    }
}
