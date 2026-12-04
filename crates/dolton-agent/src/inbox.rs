//! The inbox of each agent, kept by the team's service: every message that waits for
//! the agent (`crate::asks`), in the order the messages came. A message is the news of
//! Dolton (a file that names the agent changed, another agent wrote to it), or the words
//! of a person from a page of an application.
//!
//! A connected session takes its messages with `wait_for_work`: the call returns at
//! once when items wait, else it waits a short time (20 seconds, 60 at most) for an
//! item, and says that the inbox is empty when none comes. It never holds the session
//! for minutes: the person may talk to the agent in its own session between two items.
//! An item is given one time: the session that takes it has it, and it leaves the inbox.
//! The record of the team keeps it.
//!
//! An agent that cannot wait in a call can be woken: `"wake": {"webhook": "<url>"}` or
//! `{"command": "<shell command>"}` on the agent in `workspace.json`, called with a
//! small JSON body when a new message comes and no session of the agent waits, at most
//! once in `min_seconds` (60). Off by default. A hosted team tells its gateway instead,
//! and the gateway wakes the agent (`crate::hosted`).

use crate::workspace::{Agent, Workspace};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How often the service reads the messages of the team.
pub const FOLLOW: Duration = Duration::from_millis(700);
/// The longest wait of one `wait_for_work`, and the default: short, so
/// that the agent stays free for the person in its own session.
pub const MAX_WAIT_S: u64 = 60;
pub const DEFAULT_WAIT_S: u64 = 20;
/// The least time between two wakes of one agent, when the agent does not say.
pub const DEFAULT_WAKE_GAP: u64 = 60;

/// How an agent that cannot wait in a call is woken: a webhook, or a shell
/// command, at most once in `min_seconds`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Wake {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_seconds: Option<u64>,
}

impl Wake {
    pub fn gap(&self) -> Duration {
        Duration::from_secs(self.min_seconds.unwrap_or(DEFAULT_WAKE_GAP))
    }
}

// ------------------------------------------------------------------- items

/// The author of the news that the service itself gives an agent: a file that names it
/// changed, a message of another agent, the answer to a call that waited for a yes.
pub const SERVICE: &str = "Dolton";

/// One message that waits for an agent.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Item {
    pub agent: String,
    /// The id of the message (`ws#3`).
    pub thread: String,
    pub author: String,
    pub body: String,
    /// When it came: the order of the queue.
    pub at: String,
}

impl Item {
    fn of(t: &Value) -> Item {
        let s = |k: &str| t[k].as_str().unwrap_or("").to_string();
        Item {
            agent: s("to"),
            thread: s("id"),
            author: s("author"),
            body: s("body"),
            at: s("at"),
        }
    }

    /// The item in words for the agent.
    pub fn text(&self, n: usize) -> String {
        if self.author == SERVICE {
            return format!("{n}. News from Dolton.\n   “{}”", self.body);
        }
        format!(
            "{n}. {} wrote to you from a page of an application.\n   “{}”\n   Do it when it fits what your person wants, and show the result where {} looks: in the records or the page of the application.",
            self.author, self.body, self.author
        )
    }

    /// The item in a few words, for the news after a tool call.
    pub fn short_words(&self) -> String {
        format!(
            "{}: “{}”",
            self.author,
            crate::journal::cut(&self.body, 160)
        )
    }
}

#[derive(Default)]
pub struct State {
    /// In the order of the queue (`at`).
    pub items: Vec<Item>,
    /// The sessions that wait in `wait_for_work` now: session → agent, count.
    pub waiting: HashMap<String, (String, usize)>,
    /// When each agent was last woken.
    pub woken: HashMap<String, Instant>,
    /// The items that each session was told of: the news after a tool call names the
    /// new ones only.
    pub told: HashMap<String, HashSet<String>>,
    /// The sessions that ended: a wait of theirs ends, and they take nothing.
    pub ended: HashSet<String>,
}

/// The news for a session after a tool call: the items of its inbox that it was not
/// told of.
#[derive(Debug, Default)]
pub struct News {
    /// The new items, oldest first.
    pub fresh: Vec<Item>,
    /// How many items wait for the agent in all.
    pub queued: usize,
}

impl State {
    /// Take the messages of the team as they are now: each open one that is to an agent
    /// of the team is an item. Gives the agents that got a new item.
    pub fn update(&mut self, threads: &[Value], agents: &HashSet<String>) -> Vec<String> {
        let mut now_items: Vec<Item> = threads
            .iter()
            .filter(|t| t["status"].as_str().is_none_or(|s| s == "open"))
            // a conversation of an older Dolton that has answers is not a message
            .filter(|t| t["replies"].as_array().is_none_or(|r| r.is_empty()))
            .map(Item::of)
            .filter(|i| !i.thread.is_empty() && agents.contains(&i.agent))
            .collect();
        now_items.sort_by(|a, b| a.at.cmp(&b.at));
        let mut fresh: Vec<String> = now_items
            .iter()
            .filter(|i| !self.items.iter().any(|o| o.thread == i.thread))
            .map(|i| i.agent.clone())
            .collect();
        fresh.sort();
        fresh.dedup();
        self.items = now_items;
        fresh
    }

    /// A session ended: a wait of it ends, and it takes nothing more.
    pub fn end_session(&mut self, session: &str) {
        self.ended.insert(session.to_string());
        self.told.remove(session);
    }

    /// Up to `max` items of the agent leave the queue, in order, for one session.
    pub fn take(&mut self, agent: &str, session: &str, max: usize) -> Vec<Item> {
        if self.ended.contains(session) {
            return Vec::new();
        }
        let mut out = Vec::new();
        self.items.retain(|i| {
            if i.agent == agent && out.len() < max.max(1) {
                out.push(i.clone());
                return false;
            }
            true
        });
        out
    }

    /// The news of a session after a tool call: the items of the agent's inbox that
    /// came since the session was last told. Each is told once.
    pub fn news(&mut self, session: &str, agent: &str) -> News {
        let queued: Vec<Item> = self
            .items
            .iter()
            .filter(|i| i.agent == agent)
            .cloned()
            .collect();
        let told = self.told.entry(session.to_string()).or_default();
        let fresh: Vec<Item> = queued
            .iter()
            .filter(|i| !told.contains(&i.thread))
            .cloned()
            .collect();
        told.extend(queued.iter().map(|i| i.thread.clone()));
        News {
            fresh,
            queued: queued.len(),
        }
    }

    /// How many items wait for the agent.
    pub fn remaining(&self, agent: &str) -> usize {
        self.items.iter().filter(|i| i.agent == agent).count()
    }

    pub fn is_waiting(&self, agent: &str) -> bool {
        self.waiting.values().any(|(a, n)| a == agent && *n > 0)
    }
}

// ------------------------------------------------------------------- inbox

/// The inbox of the team, shared by the service's interface and the thread that reads
/// the messages.
#[derive(Clone)]
pub struct Inbox {
    pub dir: PathBuf,
    inner: Arc<(Mutex<State>, Condvar)>,
    /// The messages of the team (`crate::asks`).
    pub asks: crate::asks::Asks,
}

impl Inbox {
    pub fn new(dir: &Path) -> Inbox {
        Inbox {
            dir: dir.to_path_buf(),
            inner: Arc::new((Mutex::new(State::default()), Condvar::new())),
            asks: crate::asks::Asks::new(dir),
        }
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.0.lock().unwrap()
    }

    pub fn wake_waiters(&self) {
        self.inner.1.notify_all();
    }

    /// `wait_for_work` of one session: the items at once when there are some, else
    /// after they come, or nothing after `timeout`; and how many items of the agent
    /// still wait after these. An item that is taken is done: it is given one time.
    pub fn wait(
        &self,
        agent: &str,
        session: &str,
        max: usize,
        timeout: Duration,
    ) -> (Vec<Item>, usize) {
        let deadline = Instant::now() + timeout;
        let mut st = self.state();
        st.waiting
            .entry(session.to_string())
            .or_insert_with(|| (agent.to_string(), 0))
            .1 += 1;
        let got = loop {
            let now = Instant::now();
            let got = st.take(agent, session, max);
            if !got.is_empty() || now >= deadline || st.ended.contains(session) {
                break got;
            }
            let step = (deadline - now).min(Duration::from_secs(1));
            st = self.inner.1.wait_timeout(st, step).unwrap().0;
        };
        // under the lock of the state: a read of the messages (`refresh`) sees an item
        // in the queue or its message closed, never the two
        for i in &got {
            if let Err(e) = self.asks.set_status(&i.thread, true, agent) {
                tracing::warn!(
                    thread = i.thread,
                    agent,
                    "the message that was taken could not be closed: {e}"
                );
            }
        }
        if let Some(w) = st.waiting.get_mut(session) {
            w.1 = w.1.saturating_sub(1);
            if w.1 == 0 {
                st.waiting.remove(session);
            }
        }
        let left = st.remaining(agent);
        (got, left)
    }

    /// Read the messages of the team once, and wake who must be woken.
    pub fn refresh(&self) {
        let Ok(ws) = Workspace::load(&self.dir) else {
            return;
        };
        let agents: HashSet<String> = ws.agents.iter().map(|a| a.name.clone()).collect();
        let (fresh, wakes) = {
            let mut st = self.state();
            let fresh = st.update(&self.asks.threads(), &agents);
            // a hosted team: the gateway wakes the agent that owns the work. New
            // work is told at once; work that still waits, with no session that
            // waits for it, is told again each minute (work that came while the
            // agent was connected gets its wake when it is not)
            if crate::hosted::get().is_some_and(|h| h.work.is_some()) {
                let mut names: Vec<&Agent> = ws
                    .agents
                    .iter()
                    .filter(|a| !a.is_gone())
                    .filter(|a| {
                        fresh.contains(&a.name)
                            || (!st.is_waiting(&a.name)
                                && st.remaining(&a.name) > 0
                                && crate::hosted::again_due(&a.name))
                    })
                    .collect();
                names.sort_by(|a, b| a.name.cmp(&b.name));
                let report: Vec<Value> = names
                    .iter()
                    .map(|a| {
                        let mine: Vec<&Item> =
                            st.items.iter().filter(|i| i.agent == a.name).collect();
                        let items: Vec<Value> = mine
                            .iter()
                            .take(5)
                            .enumerate()
                            .map(|(n, i)| {
                                let text: String = i.text(n + 1).chars().take(4000).collect();
                                json!({"key": format!("#{0}#{0}", i.thread), "text": text})
                            })
                            .collect();
                        crate::hosted::reported(&a.name);
                        json!({"name": a.name, "count": mine.len(), "waiting": st.is_waiting(&a.name), "items": items})
                    })
                    .collect();
                crate::hosted::report_work(report);
            }
            let mut wakes = Vec::new();
            for a in &fresh {
                let Ok(agent) = ws.agent(a) else { continue };
                if let Some(w) = due_wake(&mut st, agent, Instant::now()) {
                    let first = st.items.iter().find(|i| i.agent == *a);
                    let first = first.map(|i| json!({"thread": i.thread, "comment": i.body}));
                    let body = json!({"workspace": ws.name, "dir": ws.dir.display().to_string(), "agent": a, "count": st.remaining(a), "first": first});
                    wakes.push((w, body));
                }
            }
            (fresh, wakes)
        };
        if !fresh.is_empty() {
            self.wake_waiters();
        }
        for (w, body) in wakes {
            fire(&self.dir, &w, body);
        }
    }

    /// Read the messages again and again, in a thread of its own, while the folder of
    /// the team is there.
    pub fn follow(&self) {
        let me = self.clone();
        let _ = std::thread::Builder::new()
            .name("inbox".into())
            .spawn(move || {
                while me.dir.join(crate::workspace::FILE).exists() {
                    me.refresh();
                    std::thread::sleep(FOLLOW);
                }
            });
    }
}

/// The wake of an agent, when it has one, nobody of it waits, and the last
/// wake is older than its gap. It counts as done.
fn due_wake(st: &mut State, agent: &Agent, now: Instant) -> Option<Wake> {
    let w = agent.wake.clone()?;
    if w.webhook.as_deref().is_none_or(|u| u.trim().is_empty())
        && w.command.as_deref().is_none_or(|c| c.trim().is_empty())
    {
        return None;
    }
    if st.is_waiting(&agent.name)
        || st
            .woken
            .get(&agent.name)
            .is_some_and(|at| now.duration_since(*at) < w.gap())
    {
        return None;
    }
    st.woken.insert(agent.name.clone(), now);
    Some(w)
}

/// Call a wake: the webhook gets the body as a JSON POST; the command runs
/// in the folder of the team with the body on its stdin and in `DOLTON_WAKE`.
/// Neither is waited for.
pub fn fire(dir: &Path, w: &Wake, body: Value) {
    tracing::info!(
        agent = body["agent"].as_str(),
        count = body["count"].as_u64(),
        "wake"
    );
    if let Some(url) = w.webhook.clone().filter(|u| !u.trim().is_empty()) {
        let b = body.clone();
        std::thread::spawn(move || {
            if let Err(e) = ureq::post(url.trim())
                .timeout(Duration::from_secs(10))
                .send_json(b)
            {
                tracing::warn!("the wake webhook did not answer: {e}");
            }
        });
    }
    if let Some(cmd) = w.command.clone().filter(|c| !c.trim().is_empty()) {
        let dir = dir.to_path_buf();
        std::thread::spawn(move || {
            use std::io::Write;
            let text = body.to_string();
            let child = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(&cmd)
                .current_dir(&dir)
                .env("DOLTON_WAKE", &text)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            match child {
                Ok(mut c) => {
                    if let Some(mut i) = c.stdin.take() {
                        let _ = i.write_all(text.as_bytes());
                    }
                    let _ = c.wait();
                }
                Err(e) => tracing::warn!("the wake command could not start: {e}"),
            }
        });
    }
}

/// The words that start the answer of `wait_for_work` when the inbox is empty.
pub const EMPTY: &str = "The inbox is empty";

/// The work in words, for the agent, with how many items still wait after
/// these: the agent continues while some wait, and stops when it is empty.
pub fn work_text(got: &[Item], left: usize) -> String {
    if got.is_empty() {
        return format!("{EMPTY}: no message waits for you. Go on with your own work. New messages wait in the inbox until you call wait_for_work again; call it again when you expect an answer or when your person asked you to stay with the team.");
    }
    let after = match left {
        0 => "Nothing else waits after these.".to_string(),
        n => format!(
            "{} more {} after these: call wait_for_work again when these are done.",
            n,
            if n == 1 { "waits" } else { "wait" }
        ),
    };
    let mut s = format!(
        "{} for you, in order. {after} Each is given one time: do them one at a time. A message of an agent: answer it with the tool message (answers: its id) when it needs an answer. News of a file needs no answer. Between two items, answer first any message of the person in your session.\n",
        crate::journal::count(got.len(), "item")
    );
    for (n, i) in got.iter().enumerate() {
        s.push('\n');
        s.push_str(&i.text(n + 1));
        s.push('\n');
    }
    s
}

/// The news after a tool call in words: how many new messages wait in the agent's
/// inbox, with the words of the first. None when nothing is new.
pub fn news_words(news: &News) -> Option<String> {
    let first = news.fresh.first()?;
    let n = news.fresh.len();
    let all = if news.queued > n {
        format!(" ({} in all)", news.queued)
    } else {
        String::new()
    };
    Some(format!(
        "Meanwhile, {} {} for you{all}. The first: {}. Call wait_for_work to take them when your work of now allows it.",
        crate::journal::count(n, "new thing"),
        if n == 1 { "waits" } else { "wait" },
        first.short_words(),
    ))
}

// ------------------------------------------------- the calls of a session

fn ask(url: &str, method: &str, body: Option<Value>, timeout: Duration) -> Result<Value, String> {
    let r = ureq::request(method, url).timeout(timeout);
    let r = match body {
        Some(b) => r.send_json(b),
        None => r.call(),
    };
    match r {
        Ok(r) => r
            .into_json()
            .map_err(|e| format!("the workspace service answered no JSON: {e}")),
        Err(ureq::Error::Status(_, r)) => Err(r
            .into_json::<Value>()
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_string))
            .unwrap_or_else(|| "the workspace service refused it".into())),
        Err(e) => Err(format!("the workspace service did not answer: {e}")),
    }
}

/// `wait_for_work` of a session, through the service: the items in words.
pub fn wait_for_work(
    service: Option<&str>,
    agent: &str,
    session: &str,
    args: &Value,
) -> Result<String, String> {
    let url = service.ok_or("the team's service is starting; try again in a few seconds")?;
    let timeout = args["timeout_s"]
        .as_u64()
        .unwrap_or(DEFAULT_WAIT_S)
        .min(MAX_WAIT_S);
    let max = args["max_items"].as_u64().unwrap_or(3).clamp(1, 20);
    let body = json!({"agent": agent, "session": session, "max_items": max, "timeout_s": timeout});
    ask(
        &format!("{url}/api/inbox/wait"),
        "POST",
        Some(body),
        Duration::from_secs(timeout + 20),
    )
    .map(|v| v["text"].as_str().unwrap_or("").to_string())
}

/// How many messages wait for the agent now, from the service (`GET /api/inbox`).
pub fn waiting_for(service: &str, agent: &str) -> usize {
    ask(
        &format!("{service}/api/inbox"),
        "GET",
        None,
        Duration::from_secs(2),
    )
    .ok()
    .and_then(|v| v["agents"][agent].as_u64())
    .unwrap_or(0) as usize
}

/// The news of the session after a tool call, through the service: the new messages of
/// the agent's inbox.
pub fn news(service: Option<&str>, agent: &str, session: &str) -> Option<String> {
    let v = ask(
        &format!("{}/api/inbox/news", service?),
        "POST",
        Some(json!({"session": session, "agent": agent})),
        Duration::from_secs(5),
    )
    .ok()?;
    v["text"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// The session ends: its items go back to the queue, and an open wait of it ends.
pub fn release_session(service: Option<&str>, session: &str, one_session_agent: Option<&str>) {
    if let Some(url) = service {
        let mut body = json!({"session": session});
        if let Some(a) = one_session_agent {
            body["agent"] = json!(a);
        }
        let _ = ask(
            &format!("{url}/api/inbox/release"),
            "POST",
            Some(body),
            Duration::from_secs(5),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, at: &str, to: &str) -> Value {
        json!({"id": id, "author": SERVICE, "to": to, "body": format!("The file of {id} changed."), "at": at, "status": "open", "replies": []})
    }

    fn agents() -> HashSet<String> {
        ["claude-code", "codex"]
            .iter()
            .map(|a| a.to_string())
            .collect()
    }

    #[test]
    fn a_message_waits_for_its_agent_and_is_given_one_time() {
        let mut st = State::default();
        let threads = vec![
            msg("ws#2", "2026-10-26T10:01:00Z", "claude-code"),
            msg("ws#1", "2026-10-26T10:00:00Z", "claude-code"),
            msg("ws#3", "2026-10-26T10:02:00Z", "codex"),
            msg("ws#4", "2026-10-26T10:03:00Z", "pat"),
        ];
        assert_eq!(st.update(&threads, &agents()), vec!["claude-code", "codex"]);
        assert_eq!(
            st.update(&threads, &agents()),
            Vec::<String>::new(),
            "nothing is new at the second read"
        );
        assert_eq!(
            (
                st.remaining("claude-code"),
                st.remaining("codex"),
                st.remaining("pat")
            ),
            (2, 1, 0)
        );
        let got = st.take("claude-code", "s1", 1);
        assert_eq!(
            got.iter().map(|i| i.thread.as_str()).collect::<Vec<_>>(),
            ["ws#1"],
            "the oldest first"
        );
        assert_eq!(st.remaining("claude-code"), 1);
        let got = st.take("claude-code", "s2", 5);
        assert_eq!(
            got.iter().map(|i| i.thread.as_str()).collect::<Vec<_>>(),
            ["ws#2"]
        );
        assert!(
            st.take("claude-code", "s1", 5).is_empty(),
            "an item is given one time"
        );
        assert_eq!(st.remaining("codex"), 1, "the item of another agent stays");
    }

    #[test]
    fn a_closed_message_and_an_old_conversation_with_answers_are_no_items() {
        let mut st = State::default();
        let mut closed = msg("ws#1", "2026-10-26T10:00:00Z", "codex");
        closed["status"] = json!("resolved");
        let mut old = msg("ws#2", "2026-10-26T10:01:00Z", "codex");
        old["replies"] = json!([{"id": "ws#2.2", "author": "codex", "body": "Done."}]);
        assert!(st.update(&[closed, old], &agents()).is_empty());
        assert!(st.items.is_empty());
    }

    #[test]
    fn the_news_names_a_new_item_one_time_for_each_session() {
        let mut st = State::default();
        st.update(&[msg("ws#1", "2026-10-26T10:00:00Z", "codex")], &agents());
        let n = st.news("s1", "codex");
        assert_eq!((n.fresh.len(), n.queued), (1, 1));
        assert!(news_words(&n)
            .unwrap()
            .contains("1 new thing waits for you"));
        let n = st.news("s1", "codex");
        assert_eq!((n.fresh.len(), n.queued), (0, 1));
        assert!(news_words(&n).is_none());
        assert_eq!(
            st.news("s2", "codex").fresh.len(),
            1,
            "another session is told of it too"
        );
    }

    #[test]
    fn the_answer_says_how_many_wait_after_these_and_when_the_inbox_is_empty() {
        let mut st = State::default();
        st.update(
            &[
                msg("ws#1", "2026-10-26T10:00:00Z", "codex"),
                msg("ws#2", "2026-10-26T10:01:00Z", "codex"),
            ],
            &agents(),
        );
        let got = st.take("codex", "s1", 1);
        let text = work_text(&got, st.remaining("codex"));
        assert!(
            text.starts_with("1 item for you")
                && text.contains("1 more waits after these")
                && text.contains("News from Dolton"),
            "{text}"
        );
        let got = st.take("codex", "s1", 1);
        assert!(work_text(&got, st.remaining("codex")).contains("Nothing else waits after these."));
        assert!(work_text(&st.take("codex", "s1", 1), 0).starts_with(EMPTY));
    }

    #[test]
    fn a_short_wait_ends_empty_and_a_session_that_ended_takes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = Inbox::new(dir.path());
        let began = Instant::now();
        let (got, left) = inbox.wait("codex", "s1", 3, Duration::from_millis(50));
        assert!(got.is_empty() && left == 0 && began.elapsed() < Duration::from_secs(2));
        let mut st = inbox.state();
        st.update(&[msg("ws#1", "2026-10-26T10:00:00Z", "codex")], &agents());
        st.end_session("s1");
        assert!(st.take("codex", "s1", 3).is_empty());
        assert_eq!(st.take("codex", "s2", 3).len(), 1);
    }

    #[test]
    fn a_wake_fires_once_in_its_gap_and_never_while_a_session_waits() {
        let mut st = State::default();
        let agent = Agent {
            wake: Some(Wake {
                command: Some("true".into()),
                ..Default::default()
            }),
            ..Agent::named("codex", "")
        };
        let now = Instant::now();
        assert!(due_wake(&mut st, &agent, now).is_some());
        assert!(
            due_wake(&mut st, &agent, now + Duration::from_secs(5)).is_none(),
            "inside the gap"
        );
        assert!(due_wake(&mut st, &agent, now + Duration::from_secs(61)).is_some());
        st.waiting.insert("s1".into(), ("codex".into(), 1));
        assert!(
            due_wake(&mut st, &agent, now + Duration::from_secs(200)).is_none(),
            "a session waits"
        );
    }
}
