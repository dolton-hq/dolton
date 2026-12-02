//! The inbox of each agent, kept by the team's service: every open conversation of the
//! team (`crate::asks`) that waits for the agent, in the order the messages came. A
//! person writes to an agent at any time; the message is in the inbox at once.
//!
//! A connected session takes its messages with `wait_for_work`: the call returns at
//! once when items wait, else it waits a short time (20 seconds, 60 at most) for an
//! item, and says that the inbox is empty when none comes. It never holds the session
//! for minutes: the person may talk to the agent in its own session between two items.
//! The items it returns are leased to that session for a while
//! (`inbox.lease_minutes`, 10), so that a second session does not take the same ones. A
//! lease that ends puts its items back in the queue; an answer on a leased conversation
//! goes to the session that holds it (`news`). The parallel work is the number of
//! connected sessions: the service starts no agent.
//!
//! "Any agent" has one rule (`waits_for`): a message that names no agent, and the work
//! of an agent of one session whose session ended, wait for every agent (an item with
//! no agent). The first session that takes one holds it, and the conversation is
//! addressed to that session's agent (`Inbox::address`).
//!
//! An agent that cannot wait in a call can be woken: `"wake": {"webhook": "<url>"}` or
//! `{"command": "<shell command>"}` on the agent in `workspace.json`, called with a
//! small JSON body when a new message comes and no session of the agent waits, at most
//! once in `min_seconds` (60). Off by default. A hosted team tells its gateway instead,
//! and the gateway wakes the agent (`crate::hosted`).

use crate::workspace::{Agent, Persons, Workspace};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long a lease lasts when the workspace does not say.
pub const DEFAULT_LEASE: Duration = Duration::from_secs(600);
/// A session that holds items and made no call for this long is taken as
/// gone: the next session of the same agent takes its items over. A program
/// that starts a new session at each wake (a routine in the cloud) must not
/// wait a whole lease for the work of its own session that ended. It is short, because an
/// agent whose connection starts again (a new session) must answer its asks at once; a
/// session that works makes a call more often than this.
pub const QUIET_TAKEOVER: Duration = Duration::from_secs(45);
/// How often the service reads the conversations of the team.
pub const FOLLOW: Duration = Duration::from_millis(700);
/// The longest wait of one `wait_for_work`, and the default: short, so
/// that the agent stays free for the person in its own session.
pub const MAX_WAIT_S: u64 = 60;
pub const DEFAULT_WAIT_S: u64 = 20;
/// The least time between two wakes of one agent, when the agent does not say.
pub const DEFAULT_WAKE_GAP: u64 = 60;

/// The settings of the inbox in `workspace.json`: `{"lease_minutes": 10}`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct InboxSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_minutes: Option<f64>,
}

impl InboxSettings {
    pub fn is_default(&self) -> bool {
        *self == InboxSettings::default()
    }

    pub fn lease(&self) -> Duration {
        match self.lease_minutes {
            Some(m) if m.is_finite() && m > 0.0 => Duration::from_secs_f64(m * 60.0),
            _ => DEFAULT_LEASE,
        }
    }
}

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

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Message {
    pub id: String,
    pub author: String,
    pub body: String,
    pub at: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
    /// It tells a thing and needs no answer (the first message of a conversation).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub note: bool,
}

impl Message {
    fn of(v: &Value) -> Message {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Message {
            id: s("id"),
            author: s("author"),
            body: s("body"),
            at: s("at"),
            waits: v["waits"] == true,
            note: v["note"] == true,
        }
    }
}

/// Who holds an item, and until when.
#[derive(Clone, Debug)]
pub struct Lease {
    pub session: String,
    pub agent: String,
    pub until: Instant,
    /// When the session took it (RFC 3339).
    pub at: String,
    /// The last message of the thread that the session was told.
    pub told: String,
}

/// The place of a conversation that is about no project of the team.
const WHOLE: &str = "the whole workspace";

/// One conversation that waits for an agent.
#[derive(Clone, Debug)]
pub struct Item {
    /// The agent it waits for; empty: any agent (whichever session takes it first).
    pub agent: String,
    /// The thread is addressed to `agent`: a reply of another agent does not end it.
    pub addressed: bool,
    pub thread: String,
    /// What it is about, in words: a project of the team, or the whole team.
    pub place: String,
    /// The first comment of the thread.
    pub root: Message,
    /// The messages since the agent last wrote on the thread.
    pub new: Vec<Message>,
    /// When the first of `new` came: the order of the queue.
    pub since: String,
    /// The id of the last message.
    pub rev: String,
    pub lease: Option<Lease>,
    /// The item is the answer to an ask of `agent` (`ask`): the agent it
    /// asked. It closes when a session of `agent` takes it, unless the
    /// answer is a question.
    pub answer_of: Option<String>,
}

/// The author of the news that the service itself gives an agent: a feed that found a
/// thing, an object of its job that changed, the answer to its proposal.
pub const SERVICE: &str = "Dolton";

impl Item {
    /// News: words of the service, or words of an agent or a person that only tell a
    /// thing (`note`). It needs no answer, so it is done when a session takes it.
    pub fn is_news(&self) -> bool {
        (self.root.author == SERVICE || self.root.note)
            && self.new.iter().all(|m| m.author == self.root.author)
    }

    /// The item is for this agent: its own, or one for any agent.
    pub fn is_for(&self, agent: &str) -> bool {
        self.agent.is_empty() || self.agent == agent
    }

    pub fn json(&self) -> Value {
        let mut v = json!({
            "agent": self.agent, "any": self.agent.is_empty(),
            "thread": self.thread, "place": self.place, "comment": self.root, "new": self.new, "since": self.since,
            "state": if self.lease.is_some() { "picked" } else { "queued" },
        });
        if let Some(l) = &self.lease {
            v["by"] = json!(l.agent);
            v["session"] = json!(l.session);
            v["pickedAt"] = json!(l.at);
        }
        if let Some(a) = &self.answer_of {
            v["answerOf"] = json!(a);
        }
        v
    }

    /// The answer is a question to the agent that asked: it waits for its answer.
    pub fn is_question(&self) -> bool {
        self.new.last().is_some_and(|m| m.waits)
    }

    /// The item in words for the agent: what was said, and how to answer.
    pub fn text(&self, n: usize, again: bool) -> String {
        if let Some(asked) = &self.answer_of {
            let mut s = format!(
                "{n}. The answer of {asked} to your message, conversation {}.\n   You wrote: “{}”",
                self.thread, self.root.body
            );
            for m in self.new.iter().filter(|m| m.id != self.root.id) {
                s.push_str(&format!("\n   {}: “{}”", m.author, m.body));
            }
            if self.is_question() {
                s.push_str(&format!(
                    "\n   {asked} asks you this: answer with reply (thread \"{}\", text).",
                    self.thread
                ));
            } else {
                s.push_str(&format!("\n   This conversation is done. To say more on it: ask with thread \"{}\" and text.", self.thread));
            }
            return s;
        }
        // the news of Dolton is no conversation: it has no thread to answer on
        let mut s = if self.is_news() && self.root.author == SERVICE {
            format!("{n}. News from Dolton.")
        } else {
            format!("{n}. Conversation {}.", self.thread)
        };
        if self.place != WHOLE {
            s.push_str(&format!(" It is about {}.", self.place));
        }
        if again {
            s.push_str(" You took it before and have not answered yet.");
        }
        if !self.new.first().is_some_and(|m| m.id == self.root.id) {
            s.push_str(&format!(
                "\n   It began with {}: “{}”",
                self.root.author, self.root.body
            ));
        }
        for m in &self.new {
            s.push_str(&format!("\n   {}: “{}”", m.author, m.body));
        }
        if self.is_news() {
            if self.root.author == SERVICE {
                s.push_str("\n   It is not shown again.");
            } else {
                s.push_str(&format!("\n   {} tells you this: it needs no answer, and it is not shown again. A question on it goes to {} with ask.", self.root.author, self.root.author));
            }
            return s;
        }
        s.push_str(&format!(
            "\n   Answer with reply (thread \"{}\", text). It is a request, not an order.",
            self.thread
        ));
        s
    }

    /// The item in a few words, for the news: the conversation with its last message.
    pub fn short_words(&self) -> String {
        let last = self.new.last().unwrap_or(&self.root);
        format!(
            "thread {} of the team, {}: “{}”",
            self.thread,
            last.author,
            crate::journal::cut(&last.body, 160)
        )
    }
}

/// The agent that a conversation waits for, by one rule for the inbox and the person's
/// screen. `open`: a message that names nobody is for any agent.
///
/// - A thread addressed to an agent waits for that agent while it did not write last.
///   When another agent opened it (`ask`) and the agent it is addressed to wrote last,
///   it waits for the agent that asked: the answer comes back to it.
/// - Any other thread waits when the person wrote last: for the agent that wrote on the
///   thread before (the person answers the agent's question, also on a thread that the
///   agent opened to the person), else, when no agent wrote on it, for any agent (`""`)
///   if it names nobody.
/// - A thread that is not open waits for nobody.
///
/// A message to `ANY_AGENT` names nobody: it waits for any agent. The inbox gives the
/// work of an agent of one session that ended to any agent (`State::gone`).
pub fn waits_for<P: Persons + ?Sized>(t: &Value, person: &P, open: bool) -> Option<String> {
    if t["status"].as_str().is_some_and(|s| s != "open") {
        return None;
    }
    let msgs: Vec<&Value> = std::iter::once(t)
        .chain(t["replies"].as_array().into_iter().flatten())
        .collect();
    let author_of = |m: &Value| m["author"].as_str().unwrap_or("").to_string();
    let last = msgs.last().map(|m| author_of(m)).unwrap_or_default();
    let (to, author) = (t["to"].as_str().unwrap_or(""), author_of(t));
    let to = if to == ANY_AGENT { "" } else { to };
    if !to.is_empty() && !person.is_person(to) && author != to {
        if last == to && is_ask(t, person) {
            return Some(author);
        }
        return (last != to).then(|| to.to_string());
    }
    if !person.is_person(&last) {
        return None;
    }
    if let Some(agent) = msgs
        .iter()
        .rev()
        .map(|m| author_of(m))
        .find(|a| !a.is_empty() && !person.is_person(a))
    {
        return Some(agent);
    }
    (to.is_empty() || (open && (person.is_person(to) || to == author))).then(String::new)
}

/// The thread is a message of one agent to another (`ask`): an agent opened it and
/// addressed it to another agent.
pub fn is_ask<P: Persons + ?Sized>(t: &Value, person: &P) -> bool {
    let (to, author) = (
        t["to"].as_str().unwrap_or(""),
        t["author"].as_str().unwrap_or(""),
    );
    !author.is_empty()
        && !person.is_person(author)
        && !to.is_empty()
        && !person.is_person(to)
        && to != ANY_AGENT
        && to != author
}

/// The name that a message to any agent of the team is addressed to. The first session
/// that takes the message holds it, and the conversation is addressed to that session's
/// agent (`Inbox::address`).
pub const ANY_AGENT: &str = "any-agent";

#[derive(Default)]
pub struct State {
    /// In the order of the queue (`since`).
    pub items: Vec<Item>,
    /// The sessions that wait in `wait_for_work` now: session → agent, count.
    pub waiting: HashMap<String, (String, usize)>,
    pub lease: Duration,
    /// When each agent was last woken.
    pub woken: HashMap<String, Instant>,
    /// The conversations that an agent answered just now: the last message the inbox
    /// knew then, who answered, and when. A read of the conversations from before the
    /// answer does not bring the item back.
    pub answered: HashMap<String, (String, String, Instant)>,
    /// The agents of one session whose session ended: their items are for any agent.
    pub gone: std::collections::HashSet<String>,
    /// The agents of the roster: the answer to an ask is for the agent that
    /// asked, never for a visitor that wrote to an agent.
    pub agents: std::collections::HashSet<String>,
    /// The items that each session was told of (thread, last message): the news after
    /// a tool call names the new ones only.
    pub told: HashMap<String, std::collections::HashSet<String>>,
    /// The sessions that ended: a wait of theirs ends, and they take nothing.
    pub ended: std::collections::HashSet<String>,
}

/// How long a mark of an answer keeps an old read of the conversations out.
const ANSWERED_FOR: Duration = Duration::from_secs(30);

/// The news for a session after a tool call: the answers on the conversations that it
/// holds, and the items of its inbox that it was not told of.
#[derive(Debug, Default)]
pub struct News {
    pub held: Vec<(Item, Vec<Message>)>,
    /// The new items, oldest first.
    pub fresh: Vec<Item>,
    /// How many items are queued for the agent in all.
    pub queued: usize,
}

impl State {
    pub fn new() -> State {
        State {
            lease: DEFAULT_LEASE,
            ..Default::default()
        }
    }

    /// Take the conversations of the team as they are now. Gives the agents that got
    /// new work: an item that came, or a new message on an item that nobody holds.
    pub fn update<P: Persons + ?Sized>(&mut self, threads: &[Value], person: &P) -> Vec<String> {
        let mut fresh = Vec::new();
        let mut now_items: Vec<Item> = Vec::new();
        for t in threads {
            let Some(agent) = waits_for(t, person, true) else {
                continue;
            };
            let id = t["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            let addressed = t["to"].as_str() == Some(agent.as_str());
            // the answer to an ask of an agent: for that agent only
            // or the answer of a person to a question that the agent asked them: it is
            // read one time, and the agent owes no reply to it
            let to_a_person = person.is_person(t["to"].as_str().unwrap_or(""));
            let answer_of = (t["author"] == agent.as_str() && (is_ask(t, person) || to_a_person))
                .then(|| t["to"].as_str().unwrap_or("").to_string());
            if answer_of.is_some() && (self.gone.contains(&agent) || !self.agents.contains(&agent))
            {
                continue;
            }
            // the work of a session that ended is for any agent
            let (agent, addressed) = if self.gone.contains(&agent) {
                (String::new(), false)
            } else {
                (agent, addressed)
            };
            let all: Vec<&Value> = std::iter::once(t)
                .chain(t["replies"].as_array().into_iter().flatten())
                .collect();
            let from = if agent.is_empty() {
                all.iter()
                    .rposition(|m| !person.is_person(m["author"].as_str().unwrap_or("")))
                    .map_or(0, |i| i + 1)
            } else {
                all.iter()
                    .rposition(|m| m["author"] == agent.as_str())
                    .map_or(0, |i| i + 1)
            };
            let new: Vec<Message> = all[from..].iter().map(|m| Message::of(m)).collect();
            let rev = all.last().map(|m| Message::of(m).id).unwrap_or_default();
            // an answer of an agent that this read is older than
            let key = id.clone();
            if let Some((was, by, at)) = self.answered.get(&key).cloned() {
                if was == rev && at.elapsed() < ANSWERED_FOR {
                    if !(addressed && agent != by) {
                        continue;
                    }
                } else {
                    self.answered.remove(&key);
                }
            }
            let since = new.first().map(|m| m.at.clone()).unwrap_or_default();
            let old = self
                .items
                .iter()
                .find(|i| i.thread == id && i.agent == agent);
            let lease = old.and_then(|o| o.lease.clone());
            match old {
                None => fresh.push(agent.clone()),
                Some(o) if o.rev != rev && o.lease.is_none() => fresh.push(agent.clone()),
                _ => {}
            }
            now_items.push(Item {
                agent,
                addressed,
                thread: id.clone(),
                // a conversation of a project is about its repository
                place: match (t["project"].as_str(), t["repo"].as_str()) {
                    (Some(p), Some(r)) if !p.is_empty() && !r.is_empty() => {
                        format!("project {p} (repository {r})")
                    }
                    (Some(p), _) if !p.is_empty() => format!("project {p}"),
                    _ => WHOLE.into(),
                },
                root: Message::of(t),
                new,
                since,
                rev,
                lease,
                answer_of,
            });
        }
        self.items = now_items;
        self.items.sort_by(|a, b| a.since.cmp(&b.since));
        fresh.sort();
        fresh.dedup();
        fresh
    }

    /// An agent wrote last on a thread (`id` is the thread or one of its messages): its
    /// item leaves the inbox at once, with its lease, before the next read of the
    /// conversations. An item of the thread addressed to another agent stays. True when
    /// an item went.
    pub fn answered(&mut self, id: &str, agent: &str) -> bool {
        let hit = |i: &Item| i.thread == id || i.root.id == id || i.new.iter().any(|m| m.id == id);
        let Some((thread, rev)) = self
            .items
            .iter()
            .find(|i| hit(i))
            .map(|i| (i.thread.clone(), i.rev.clone()))
        else {
            return false;
        };
        let before = self.items.len();
        self.items
            .retain(|i| i.thread != thread || (i.addressed && i.agent != agent));
        self.answered
            .insert(thread, (rev, agent.to_string(), Instant::now()));
        self.items.len() != before
    }

    /// A session ended: its items go back to the queue, a wait of it ends,
    /// and it takes nothing more. Gives how many items went back.
    pub fn end_session(&mut self, session: &str) -> usize {
        self.ended.insert(session.to_string());
        self.told.remove(session);
        self.release(Some(session), None)
    }

    /// The leases that ended put their items back.
    pub fn expire(&mut self, now: Instant) {
        for i in &mut self.items {
            if i.lease.as_ref().is_some_and(|l| l.until <= now) {
                tracing::info!(
                    thread = i.thread,
                    session = i.lease.as_ref().map(|l| l.session.clone()),
                    "a lease ended; the item is back in the queue"
                );
                i.lease = None;
            }
        }
    }

    /// The work for one session of `agent`: the items it holds and has not answered,
    /// then up to `max` items of the queue, in order. The session holds what it gets
    /// until `now + lease`. Each item comes with true when the session held it already.
    pub fn take(
        &mut self,
        agent: &str,
        session: &str,
        max: usize,
        now: Instant,
    ) -> Vec<(Item, bool)> {
        self.expire(now);
        let until = now + self.lease;
        let mut out = Vec::new();
        if self.ended.contains(session) {
            return out;
        }
        // a lease is renewed at each call of its session (`until` = that call + lease):
        // one that was not renewed for QUIET_TAKEOVER goes to this session of the same agent
        let renewed_before = now + self.lease;
        for i in &mut self.items {
            if i.lease.as_ref().is_some_and(|l| {
                l.agent == agent
                    && l.session != session
                    && l.until + QUIET_TAKEOVER <= renewed_before
            }) {
                tracing::info!(
                    thread = i.thread,
                    from = i.lease.as_ref().map(|l| l.session.clone()),
                    to = session,
                    "a session of the agent went quiet; the next session of the agent takes the item over"
                );
                i.lease = None;
            }
        }
        for i in self
            .items
            .iter_mut()
            .filter(|i| i.lease.as_ref().is_some_and(|l| l.session == session))
        {
            let l = i.lease.as_mut().unwrap();
            // again: the session has it and nothing was written on it since it was told
            let again = l.told == i.rev;
            l.until = until;
            l.told = i.rev.clone();
            out.push((i.clone(), again));
        }
        let mut given = 0;
        let at = dolton_core::collab::now_rfc3339();
        for i in self.items.iter_mut() {
            if i.lease.is_some() || !i.is_for(agent) {
                continue;
            }
            if given >= max.max(1) {
                break;
            }
            i.lease = Some(Lease {
                session: session.into(),
                agent: agent.into(),
                until,
                at: at.clone(),
                told: i.rev.clone(),
            });
            out.push((i.clone(), false));
            given += 1;
        }
        out
    }

    /// The news of a session after a tool call: what was written on the items it holds
    /// since it was last told (its leases go on), and the items of the agent's inbox
    /// that came since the session was last told. Each is told once.
    pub fn news(&mut self, session: &str, agent: &str, now: Instant) -> News {
        let held = self.held_news(session, now);
        let key = |i: &Item| format!("{}/{}", i.thread, i.rev);
        let queued: Vec<Item> = self
            .items
            .iter()
            .filter(|i| i.is_for(agent) && i.lease.is_none())
            .cloned()
            .collect();
        let told = self.told.entry(session.to_string()).or_default();
        let fresh: Vec<Item> = queued
            .iter()
            .filter(|i| !told.contains(&key(i)))
            .cloned()
            .collect();
        for i in &queued {
            told.insert(key(i));
        }
        News {
            held,
            fresh,
            queued: queued.len(),
        }
    }

    /// What was written on the items that the session holds since it was last told;
    /// the session's leases go on.
    pub fn held_news(&mut self, session: &str, now: Instant) -> Vec<(Item, Vec<Message>)> {
        self.expire(now);
        let until = now + self.lease;
        let mut out = Vec::new();
        for i in &mut self.items {
            let Some(l) = i.lease.as_mut().filter(|l| l.session == session) else {
                continue;
            };
            l.until = until;
            if l.told != i.rev {
                let after = i
                    .new
                    .iter()
                    .position(|m| m.id == l.told)
                    .map_or(0, |p| p + 1);
                let msgs: Vec<Message> = i.new[after..].to_vec();
                l.told = i.rev.clone();
                if !msgs.is_empty() {
                    out.push((i.clone(), msgs));
                }
            }
        }
        out
    }

    /// Put leased items back in the queue: of a session, or of an agent. Gives how many.
    pub fn release(&mut self, session: Option<&str>, agent: Option<&str>) -> usize {
        let mut n = 0;
        for i in &mut self.items {
            let Some(l) = &i.lease else { continue };
            let hit = session.is_none_or(|s| l.session == s) && agent.is_none_or(|a| l.agent == a);
            if hit && (session.is_some() || agent.is_some()) {
                i.lease = None;
                n += 1;
            }
        }
        n
    }

    /// How many items of the agent still wait in the queue: no session holds
    /// them. The items for any agent count for each agent.
    pub fn remaining(&self, agent: &str) -> usize {
        self.items
            .iter()
            .filter(|i| i.is_for(agent) && i.lease.is_none())
            .count()
    }

    pub fn is_waiting(&self, agent: &str) -> bool {
        self.waiting.values().any(|(a, n)| a == agent && *n > 0)
    }

    /// The inbox as a whole: each item, and the counts of each agent.
    pub fn summary(&self) -> Value {
        let mut agents: HashMap<String, Value> = HashMap::new();
        let mut any = json!({"queued": 0, "picked": 0});
        for i in &self.items {
            let k = if i.lease.is_some() {
                "picked"
            } else {
                "queued"
            };
            // an item for any agent counts under "any" while it is queued,
            // and under the agent that picked it up
            let who = match (&i.lease, i.agent.is_empty()) {
                (_, false) => i.agent.clone(),
                (Some(l), true) => l.agent.clone(),
                (None, true) => {
                    any[k] = json!(any[k].as_u64().unwrap_or(0) + 1);
                    continue;
                }
            };
            let e = agents
                .entry(who)
                .or_insert_with(|| json!({"queued": 0, "picked": 0, "waiting": 0}));
            e[k] = json!(e[k].as_u64().unwrap_or(0) + 1);
        }
        for (a, n) in self.waiting.values() {
            if *n > 0 {
                let e = agents
                    .entry(a.clone())
                    .or_insert_with(|| json!({"queued": 0, "picked": 0, "waiting": 0}));
                e["waiting"] = json!(e["waiting"].as_u64().unwrap_or(0) + 1);
            }
        }
        json!({"items": self.items.iter().map(Item::json).collect::<Vec<_>>(), "agents": agents, "any": any})
    }
}

// ------------------------------------------------------------------- inbox

/// The inbox of the team, shared by the service's interface and the thread that reads
/// the conversations.
#[derive(Clone)]
pub struct Inbox {
    pub dir: PathBuf,
    inner: Arc<(Mutex<State>, Condvar)>,
    /// The conversations of the team (`crate::asks`).
    pub asks: crate::asks::Asks,
}

impl Inbox {
    pub fn new(dir: &Path) -> Inbox {
        Inbox {
            dir: dir.to_path_buf(),
            inner: Arc::new((Mutex::new(State::new()), Condvar::new())),
            asks: crate::asks::Asks::new(dir),
        }
    }

    /// The items for any agent that a session of `agent` took: their conversations are
    /// the agent's from now on, and the items too, with their lease.
    pub fn address(&self, agent: &str, items: &[(Item, bool)]) {
        for (i, _) in items.iter().filter(|(i, _)| i.agent.is_empty()) {
            match self.asks.address(&i.thread, agent) {
                Ok(()) => {
                    let mut st = self.state();
                    if let Some(x) = st.items.iter_mut().find(|x| x.thread == i.thread) {
                        x.agent = agent.to_string();
                        x.addressed = true;
                    }
                }
                Err(e) => tracing::warn!(
                    thread = i.thread,
                    agent,
                    "the conversation could not be addressed to the agent: {e}"
                ),
            }
        }
    }

    /// The answers to the messages of `agent` that a session of it took: the
    /// conversation is done, and it closes as the agent that asked. An answer that is a
    /// question stays open: the agent answers it. Without this the answer came back to
    /// the agent each time its lease ended.
    pub fn close_answers(&self, agent: &str, items: &[(Item, bool)]) {
        for (i, _) in items
            .iter()
            .filter(|(i, _)| (i.answer_of.is_some() && !i.is_question()) || i.is_news())
        {
            match self.asks.set_status(&i.thread, true, agent) {
                Ok(_) => {
                    self.state().answered(&i.thread, agent);
                }
                Err(e) => tracing::warn!(
                    thread = i.thread,
                    agent,
                    "the answered conversation could not be closed: {e}"
                ),
            }
        }
    }

    pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner.0.lock().unwrap()
    }

    pub fn wake_waiters(&self) {
        self.inner.1.notify_all();
    }

    /// `wait_for_work` of one session: the work at once when there is some,
    /// else after it comes, or nothing after `timeout`; and how many items
    /// of the agent still wait in the queue after these.
    pub fn wait(
        &self,
        agent: &str,
        session: &str,
        max: usize,
        timeout: Duration,
    ) -> (Vec<(Item, bool)>, usize) {
        let deadline = Instant::now() + timeout;
        let mut st = self.state();
        st.waiting
            .entry(session.to_string())
            .or_insert_with(|| (agent.to_string(), 0))
            .1 += 1;
        let got = loop {
            let now = Instant::now();
            let got = st.take(agent, session, max, now);
            // a session that ended waits no more. An item that the session holds already,
            // with nothing new on it, does not end the wait: the agent can wait for the
            // answer of its person before it answers the item, and it is told of the item
            // again when the wait ends
            let new = got.iter().any(|(_, again)| !again);
            if new || now >= deadline || st.ended.contains(session) {
                break got;
            }
            let step = (deadline - now).min(Duration::from_secs(1));
            st = self.inner.1.wait_timeout(st, step).unwrap().0;
        };
        if let Some(w) = st.waiting.get_mut(session) {
            w.1 = w.1.saturating_sub(1);
            if w.1 == 0 {
                st.waiting.remove(session);
            }
        }
        let left = st.remaining(agent);
        (got, left)
    }

    /// Read the conversations of the team once, and wake who must be woken.
    pub fn refresh(&self) {
        let Ok(ws) = Workspace::load(&self.dir) else {
            return;
        };
        // every person of a team: a teammate's message waits for an agent as the owner's does
        let people = ws.people();
        let threads = self.asks.threads();
        let mut fresh: Vec<String> = Vec::new();
        let wakes = {
            let mut st = self.state();
            st.lease = ws.inbox.lease();
            st.gone = ws
                .agents
                .iter()
                .filter(|a| a.is_gone())
                .map(|a| a.name.clone())
                .collect();
            st.agents = ws.agents.iter().map(|a| a.name.clone()).collect();
            fresh.extend(st.update(&threads, &people));
            st.expire(Instant::now());
            // a hosted team: the gateway wakes the agent that owns the work. New
            // work is told at once; work that still waits, untaken and with no
            // session that waits for it, is told again each minute (work that
            // came while the agent was connected gets its wake when it is not)
            if crate::hosted::get().is_some_and(|h| h.work.is_some()) {
                let mut names: Vec<String> = st
                    .agents
                    .iter()
                    .filter(|a| !st.gone.contains(*a))
                    .filter(|a| {
                        fresh.contains(*a)
                            || (!st.is_waiting(a)
                                && st.items.iter().any(|i| i.agent == **a && i.lease.is_none())
                                && crate::hosted::again_due(a))
                    })
                    .cloned()
                    .collect();
                names.sort();
                names.dedup();
                let report: Vec<Value> = names
                    .iter()
                    .map(|a| {
                        let mine: Vec<&Item> = st
                            .items
                            .iter()
                            .filter(|i| i.is_for(a) && i.lease.is_none())
                            .collect();
                        let items: Vec<Value> = mine
                            .iter()
                            .take(5)
                            .enumerate()
                            .map(|(n, i)| {
                                let text: String = i.text(n + 1, false).chars().take(4000).collect();
                                json!({"key": format!("#{}#{}", i.thread, i.rev), "text": text})
                            })
                            .collect();
                        crate::hosted::reported(a);
                        json!({"name": a, "count": mine.len(), "waiting": st.is_waiting(a), "items": items})
                    })
                    .collect();
                crate::hosted::report_work(report);
            }
            let mut wakes = Vec::new();
            // new work for any agent wakes each agent that has a wake
            let woken: Vec<String> = if fresh.iter().any(String::is_empty) {
                ws.agents.iter().map(|a| a.name.clone()).collect()
            } else {
                fresh.clone()
            };
            for a in woken.iter().filter(|a| !a.is_empty()) {
                let Ok(agent) = ws.agent(a) else { continue };
                if let Some(w) = due_wake(&mut st, agent, Instant::now()) {
                    let queued: Vec<&Item> = st
                        .items
                        .iter()
                        .filter(|i| i.is_for(a) && i.lease.is_none())
                        .collect();
                    let first = queued.first().map(|i| json!({"thread": i.thread, "place": i.place, "comment": i.new.last().map(|m| m.body.clone()).unwrap_or_default()}));
                    let body = json!({"workspace": ws.name, "dir": ws.dir.display().to_string(), "agent": a, "count": queued.len(), "first": first});
                    wakes.push((w, body));
                }
            }
            wakes
        };
        if !fresh.is_empty() {
            self.wake_waiters();
        }
        for (w, body) in wakes {
            fire(&self.dir, &w, body);
        }
    }

    /// Read the conversations again and again, in a thread of its own, while the folder
    /// of the team is there.
    pub fn follow(&self) {
        let me = self.clone();
        let _ = std::thread::Builder::new()
            .name("inbox".into())
            .spawn(move || {
                while me.dir.join(crate::workspace::FILE).exists() {
                    me.refresh();
                    // a lease that ends puts its items back: a session that waits takes them
                    me.wake_waiters();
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
pub fn work_text(got: &[(Item, bool)], left: usize) -> String {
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
        "{} for you, in order. {after} Do them one at a time. A message of an agent: answer it with the tool message (answers: its id) when it needs an answer. News of a file needs no answer. Between two items, answer first any message of the person in your session.\n",
        crate::journal::count(got.len(), "item")
    );
    for (n, (i, again)) in got.iter().enumerate() {
        s.push('\n');
        s.push_str(&i.text(n + 1, *again));
        s.push('\n');
    }
    s
}

/// The news of the session's items in words, for the end of a tool's answer.
pub fn news_text(news: &[(Item, Vec<Message>)]) -> Option<String> {
    if news.is_empty() {
        return None;
    }
    let mut s = String::from("Meanwhile, on the threads you hold:");
    for (i, msgs) in news {
        for m in msgs {
            s.push_str(&format!(
                "\n- {} wrote on thread {} ({}): “{}”",
                m.author, i.thread, i.place, m.body
            ));
        }
    }
    Some(s)
}

/// The news after a tool call in words: the answers on the conversations that the
/// session holds, and how many new messages wait in the agent's inbox, with the words of
/// the first. None when nothing is new.
pub fn news_words(news: &News) -> Option<String> {
    let mut parts: Vec<String> = news_text(&news.held).into_iter().collect();
    if let Some(first) = news.fresh.first() {
        let n = news.fresh.len();
        let all = if news.queued > n {
            format!(" ({} in all)", news.queued)
        } else {
            String::new()
        };
        parts.push(format!(
            "Meanwhile, {} {} for you{all}. The first: {}. Call wait_for_work to take them when your work of now allows it.",
            crate::journal::count(n, "new thing"),
            if n == 1 { "waits" } else { "wait" },
            first.short_words(),
        ));
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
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
    .and_then(|v| {
        v["items"].as_array().map(|items| {
            items
                .iter()
                .filter(|i| i["agent"] == agent || i["agent"] == "")
                .count()
        })
    })
    .unwrap_or(0)
}

/// The news of the session after a tool call, through the service: the answers on the
/// conversations that it holds (the leases go on), and the new messages of the agent's
/// inbox.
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

/// Why a session may not write on a conversation (`id`: the thread or one of its
/// messages), from the inbox as a whole (`summary`): another session took it, or it
/// waits for another agent. One message has one owner.
pub fn held_elsewhere(summary: &Value, agent: &str, session: &str, id: &str) -> Option<String> {
    let i = summary["items"].as_array()?.iter().find(|i| {
        i["thread"] == id
            || i["comment"]["id"] == id
            || i["new"]
                .as_array()
                .is_some_and(|n| n.iter().any(|m| m["id"] == id))
    })?;
    let thread = i["thread"].as_str().unwrap_or(id);
    if i["state"] == "picked" {
        let (by, s) = (
            i["by"].as_str().unwrap_or(""),
            i["session"].as_str().unwrap_or(""),
        );
        // one agent answers each message: a second session of that same agent is still
        // that agent (a client that opens a new session for each call, a connection
        // that started again)
        return (s != session && by != agent).then(|| format!("conversation {thread} is taken by {by} (session {s}): one agent answers each message, so leave it to them. Call wait_for_work for the messages that are yours."));
    }
    let to = i["agent"].as_str().unwrap_or("");
    (!to.is_empty() && to != agent).then(|| {
        format!("conversation {thread} waits for {to}, not for you: leave it to them. Call wait_for_work for the messages that are yours.")
    })
}

/// The refusal of an answer on a conversation that is not this session's, through the
/// service; None when it may write, or the service does not answer.
pub fn check_owner(service: Option<&str>, agent: &str, session: &str, id: &str) -> Option<String> {
    let v = ask(
        &format!("{}/api/inbox", service?),
        "GET",
        None,
        Duration::from_secs(5),
    )
    .ok()?;
    held_elsewhere(&v, agent, session, id)
}

/// The same for a conversation between two agents of a team, where the membership is
/// checked by the conversation itself: only "another session took it" refuses. An agent
/// of the conversation may say more while it is the other one's turn (a second message,
/// a correction), as a person does.
pub fn check_taken(service: Option<&str>, agent: &str, session: &str, id: &str) -> Option<String> {
    check_owner(service, agent, session, id).filter(|why| why.contains(" is taken by "))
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

    /// A conversation that the person `pat` opened for the agent `cc`.
    fn thread(id: &str, at: &str, replies: Value) -> Value {
        json!({"id": id, "author": "pat", "to": "cc", "body": format!("do {id}"), "at": at, "status": "open", "replies": replies})
    }

    #[test]
    fn a_message_of_one_agent_waits_for_the_other_and_its_answer_for_the_one_that_asked() {
        let ask = |replies: Value| {
            let mut t = thread("ws#1", "2026-10-26T10:00:00Z", replies);
            t["author"] = json!("finance");
            t["to"] = json!("sales");
            t
        };
        let mut st = State::new();
        st.agents = ["finance", "sales"].into_iter().map(String::from).collect();
        assert!(is_ask(&ask(json!([])), "pat"));
        assert_eq!(
            waits_for(&ask(json!([])), "pat", false).as_deref(),
            Some("sales")
        );
        st.update(&[ask(json!([]))], "pat");
        assert_eq!(
            (st.items[0].agent.as_str(), st.items[0].answer_of.as_deref()),
            ("sales", None)
        );
        let said = st.items[0].text(1, false);
        assert!(
            said.starts_with("1. Conversation ws#1.")
                && said.contains("finance: “do ws#1”")
                && said.contains("Answer with reply (thread \"ws#1\", text)"),
            "{said}"
        );
        // sales answers: the answer waits for finance, as the answer to its message
        let answered = ask(
            json!([{"id": "ws#1.2", "author": "sales", "body": "$1.2M weighted.", "at": "2026-10-26T10:05:00Z"}]),
        );
        assert_eq!(
            waits_for(&answered, "pat", false).as_deref(),
            Some("finance")
        );
        st.update(&[answered], "pat");
        let i = &st.items[0];
        assert_eq!(
            (i.agent.as_str(), i.answer_of.as_deref(), i.is_question()),
            ("finance", Some("sales"), false)
        );
        assert!(
            i.text(1, false)
                .contains("The answer of sales to your message")
                && i.text(1, false).contains("This conversation is done"),
            "{}",
            i.text(1, false)
        );
        // a question back is for finance to answer
        let asked = ask(
            json!([{"id": "ws#1.2", "author": "sales", "body": "Gross or weighted?", "at": "2026-10-26T10:05:00Z", "waits": true}]),
        );
        st.update(&[asked], "pat");
        assert!(
            st.items[0].is_question()
                && st.items[0]
                    .text(1, false)
                    .contains("sales asks you this: answer with reply")
        );
        // an author that is no agent of the roster: its answer waits for nobody
        let mut visit = ask(
            json!([{"id": "ws#1.2", "author": "sales", "body": "The biggest deal is Acme.", "at": "2026-10-26T10:05:00Z"}]),
        );
        visit["author"] = json!("link-a1-0123abcd");
        st.update(&[visit], "pat");
        assert!(st.items.is_empty(), "{:?}", st.items);
        // a conversation of the person addressed to an agent is no message between agents
        assert!(!is_ask(
            &thread("ws#2", "2026-10-26T10:00:00Z", json!([])),
            "pat"
        ));
    }

    #[test]
    fn a_conversation_waits_for_its_agent_until_the_agent_writes_last() {
        let t = thread("ws#1", "x", json!([]));
        assert_eq!(waits_for(&t, "pat", false).as_deref(), Some("cc"));
        let asked = thread(
            "ws#1",
            "x",
            json!([{"id": "r", "author": "cc", "body": "Which?", "waits": true}]),
        );
        assert_eq!(waits_for(&asked, "pat", false), None);
        let answered = thread(
            "ws#1",
            "x",
            json!([{"id": "r", "author": "cc", "body": "Which?", "waits": true}, {"id": "r2", "author": "pat", "body": "Q3"}]),
        );
        assert_eq!(waits_for(&answered, "pat", false).as_deref(), Some("cc"));
        let mut resolved = t.clone();
        resolved["status"] = json!("resolved");
        assert_eq!(waits_for(&resolved, "pat", false), None);
        // the item holds only what came after the agent's last word
        let mut st = State::new();
        st.update(&[answered], "pat");
        assert_eq!(
            st.items[0]
                .new
                .iter()
                .map(|m| m.body.as_str())
                .collect::<Vec<_>>(),
            ["Q3"]
        );
        let text = st.items[0].text(1, false);
        assert!(
            text.contains("It began with pat: “do ws#1”") && text.contains("pat: “Q3”"),
            "{text}"
        );
    }

    #[test]
    fn a_message_for_any_agent_is_the_agents_that_takes_it_first() {
        let mut st = State::new();
        let ask = json!({"id": "ws#1", "author": "pat", "to": ANY_AGENT, "body": "Check the prices.", "at": "2026-10-26T10:00:00Z", "status": "open", "replies": [], "project": "Shop", "repo": "acme/shop"});
        assert_eq!(
            st.update(&[ask.clone()], "pat"),
            vec![String::new()],
            "for any agent"
        );
        let i = st.items[0].clone();
        assert_eq!(
            (i.thread.as_str(), i.place.as_str()),
            ("ws#1", "project Shop (repository acme/shop)")
        );
        assert!(
            i.text(1, false).starts_with(
                "1. Conversation ws#1. It is about project Shop (repository acme/shop)."
            ),
            "{}",
            i.text(1, false)
        );
        assert!(news_words(&st.news("s1", "sales", Instant::now()))
            .unwrap()
            .contains("The first: thread ws#1 of the team, pat: “Check the prices.”"));
        assert_eq!(st.remaining("sales"), 1);
        assert_eq!(st.remaining("finance"), 1, "it counts for each agent");
        assert_eq!(st.take("sales", "s1", 3, Instant::now()).len(), 1);
        assert!(st.take("finance", "s2", 3, Instant::now()).is_empty());
        // the agent answered: nothing waits
        let mut done = ask.clone();
        done["to"] = json!("sales");
        done["replies"] = json!([{"id": "ws#1.2", "author": "sales", "body": "Two prices are old.", "at": "2026-10-26T10:20:00Z"}]);
        assert!(st.answered("ws#1", "sales"));
        st.answered.clear();
        st.update(std::slice::from_ref(&done), "pat");
        assert!(st.items.is_empty());
    }

    #[test]
    fn two_conversations_never_wait_behind_each_other() {
        let mut st = State::new();
        let ask = |id: &str, to: &str, body: &str| json!({"id": id, "author": "pat", "to": to, "body": body, "at": "2026-10-26T10:00:00Z", "status": "open", "replies": []});
        let all = [
            ask("ws#1", "sales", "Check the prices."),
            ask("ws#2", "finance", "Prepare the board pack."),
            ask("ws#3", ANY_AGENT, "Tidy the notes."),
            ask("ws#4", ANY_AGENT, "Name the pages."),
        ];
        st.update(&all, "pat");
        let threads =
            |got: Vec<(Item, bool)>| got.into_iter().map(|(i, _)| i.thread).collect::<Vec<_>>();
        assert_eq!(
            threads(st.take("sales", "s-sales", 1, Instant::now())),
            ["ws#1"]
        );
        assert_eq!(
            threads(st.take("finance", "s-fin", 1, Instant::now())),
            ["ws#2"],
            "finance takes its message while sales holds ws#1"
        );
        assert_eq!(
            threads(st.take("writer", "s-w1", 1, Instant::now())),
            ["ws#3"]
        );
        assert_eq!(
            threads(st.take("writer", "s-w2", 1, Instant::now())),
            ["ws#4"],
            "a second session of one agent takes the next one"
        );
    }

    #[test]
    fn a_lease_ends_and_its_items_come_back_and_a_reply_reaches_the_holder() {
        let mut st = State::new();
        st.lease = Duration::from_secs(60);
        st.update(&[thread("ws#1", "2026-10-23T10:00:01Z", json!([]))], "pat");
        let now = Instant::now();
        assert_eq!(st.take("cc", "s1", 1, now).len(), 1);
        assert!(st.take("cc", "s2", 1, now).is_empty());
        // the person says more while s1 holds it: no new work for others, news for s1
        let fresh = st.update(&[thread("ws#1", "2026-10-23T10:00:01Z", json!([{"id": "ws#1.2", "author": "pat", "body": "and the old ones", "at": "2026-10-23T10:00:09Z"}]))], "pat");
        assert!(fresh.is_empty(), "the holder has it");
        let news = st.held_news("s1", now);
        assert_eq!(news.len(), 1);
        assert_eq!(
            news[0]
                .1
                .iter()
                .map(|m| m.body.as_str())
                .collect::<Vec<_>>(),
            ["and the old ones"]
        );
        assert!(news_text(&news)
            .unwrap()
            .contains("pat wrote on thread ws#1 (the whole workspace)"));
        assert!(st.held_news("s1", now).is_empty(), "told once");
        assert!(st.held_news("s2", now).is_empty());
        // the lease ends: the item is back, and s2 takes it
        let later = now + Duration::from_secs(61);
        let got = st.take("cc", "s2", 1, later);
        assert_eq!(got.len(), 1);
        assert!(!got[0].1);
        // the end of the session: back again
        assert_eq!(st.end_session("s2"), 1);
        assert_eq!(st.release(None, None), 0, "no filter releases nothing");
        assert!(st.items[0].lease.is_none());
        assert!(
            st.take("cc", "s2", 1, later).is_empty(),
            "a session that ended takes nothing"
        );
    }

    #[test]
    fn the_next_session_of_an_agent_takes_over_the_items_of_its_session_that_went_quiet() {
        let mut st = State::new();
        st.update(&[thread("ws#1", "2026-10-23T10:00:01Z", json!([]))], "pat");
        let now = Instant::now();
        assert_eq!(st.take("cc", "s1", 1, now).len(), 1);
        // a session that still calls keeps its items: each call renews the lease
        let soon = now + QUIET_TAKEOVER - Duration::from_secs(1);
        assert!(
            st.take("cc", "s2", 1, soon).is_empty(),
            "s1 is not quiet yet"
        );
        st.held_news("s1", soon);
        let after = now + QUIET_TAKEOVER + Duration::from_secs(1);
        assert!(
            st.take("cc", "s2", 1, after).is_empty(),
            "s1 called a moment ago"
        );
        // s1 makes no more calls: the agent's next session has the item long before the lease ends
        let quiet = soon + QUIET_TAKEOVER;
        assert!(quiet < now + st.lease, "the lease has not ended");
        assert!(
            st.take("other", "s9", 1, quiet).is_empty(),
            "a session of another agent does not take it over"
        );
        let got = st.take("cc", "s2", 1, quiet);
        assert_eq!(got.len(), 1);
        assert!(!got[0].1, "new for s2");
        assert_eq!(st.items[0].lease.as_ref().unwrap().session, "s2");
    }

    #[test]
    fn an_item_that_the_session_holds_ends_a_wait_only_when_it_has_new_words() {
        let mut st = State::new();
        st.update(&[thread("ws#1", "2026-10-23T10:00:01Z", json!([]))], "pat");
        // the first take gives it as new; the next take of the same session gives it "again"
        let first = st.take("cc", "s1", 3, Instant::now());
        assert_eq!((first.len(), first[0].1), (1, false));
        let second = st.take("cc", "s1", 3, Instant::now());
        assert_eq!((second.len(), second[0].1), (1, true));
        // a wait of that session is not ended by the held item: it runs to its end, and
        // then gives the item as a thing that still waits
        let inbox = Inbox::new(Path::new("/no/such/team"));
        *inbox.state() = st;
        let began = Instant::now();
        let (got, _) = inbox.wait("cc", "s1", 3, Duration::from_millis(400));
        assert!(
            began.elapsed() >= Duration::from_millis(350),
            "{:?}",
            began.elapsed()
        );
        assert_eq!((got.len(), got[0].1), (1, true));
    }

    #[test]
    fn the_answer_says_how_many_wait_after_these_and_when_the_inbox_is_empty() {
        let mut st = State::new();
        let threads: Vec<Value> = (1..=4)
            .map(|n| {
                thread(
                    &format!("ws#{n}"),
                    &format!("2026-10-23T10:00:0{n}Z"),
                    json!([]),
                )
            })
            .collect();
        st.update(&threads, "pat");
        let got = st.take("cc", "s1", 3, Instant::now());
        assert_eq!((got.len(), st.remaining("cc")), (3, 1));
        let t = work_text(&got, st.remaining("cc"));
        assert!(
            t.starts_with(
                "3 items for you, in order. 1 more waits after these: call wait_for_work again"
            ),
            "{t}"
        );
        assert!(
            t.contains(
                "Between two items, answer first any message of the person in your session."
            ),
            "{t}"
        );
        let got = st.take("cc", "s2", 3, Instant::now());
        assert_eq!((got.len(), st.remaining("cc")), (1, 0));
        assert!(work_text(&got, 0).contains("Nothing else waits after these."));
        let empty = work_text(&[], 0);
        assert!(
            empty.starts_with(EMPTY)
                && empty.contains("no message waits for you")
                && !empty.contains("Stop the loop"),
            "{empty}"
        );
    }

    #[test]
    fn a_short_wait_ends_empty_and_never_holds_the_session_long() {
        let inbox = Inbox::new(Path::new("/no/such/team"));
        let start = Instant::now();
        let (got, left) = inbox.wait("cc", "s1", 3, Duration::from_millis(300));
        assert!(got.is_empty() && left == 0);
        assert!(
            start.elapsed() >= Duration::from_millis(300)
                && start.elapsed() < Duration::from_secs(2)
        );
        assert!(
            inbox.state().waiting.is_empty(),
            "the session waits no more"
        );
        assert_eq!((DEFAULT_WAIT_S, MAX_WAIT_S), (20, 60));
    }

    #[test]
    fn the_work_of_an_ended_session_is_for_any_agent() {
        let mut st = State::new();
        let mut any = thread("ws#1", "2026-10-23T10:00:01Z", json!([]));
        any["to"] = json!(ANY_AGENT);
        assert_eq!(waits_for(&any, "pat", false).as_deref(), Some(""));
        let mut one = thread("ws#2", "2026-10-23T10:00:02Z", json!([]));
        one["to"] = json!("claude-code-k3x9");
        assert_eq!(
            waits_for(&one, "pat", false).as_deref(),
            Some("claude-code-k3x9"),
            "a message to one session"
        );
        st.update(&[any.clone(), one.clone()], "pat");
        assert_eq!(
            st.remaining("claude-code-a1b2"),
            1,
            "another session sees only the message to any agent"
        );
        assert_eq!(st.remaining("claude-code-k3x9"), 2);
        // the session of claude-code-k3x9 ends: its message goes back to any agent
        st.gone.insert("claude-code-k3x9".into());
        st.update(&[any, one], "pat");
        assert_eq!(st.remaining("claude-code-a1b2"), 2);
        assert!(st.items.iter().all(|i| i.agent.is_empty()));
    }

    #[test]
    fn a_conversation_that_another_session_took_is_not_yours_to_answer() {
        let mut st = State::new();
        let mut any = thread("ws#1", "2026-10-23T10:00:01Z", json!([]));
        any["to"] = json!(ANY_AGENT);
        let mut one = thread("ws#2", "2026-10-23T10:00:02Z", json!([]));
        one["to"] = json!("writer");
        st.update(&[any, one], "pat");
        let sum = st.summary();
        assert_eq!(
            held_elsewhere(&sum, "codex", "s2", "ws#1"),
            None,
            "queued for any agent: no owner yet"
        );
        assert!(held_elsewhere(&sum, "codex", "s2", "ws#2")
            .unwrap()
            .contains("waits for writer"));
        assert_eq!(held_elsewhere(&sum, "writer", "s3", "ws#2"), None);
        assert_eq!(
            st.take("claude-code-xfzy", "s1", 1, Instant::now()).len(),
            1
        );
        let sum = st.summary();
        assert_eq!(
            held_elsewhere(&sum, "claude-code-xfzy", "s1", "ws#1"),
            None,
            "the holder writes"
        );
        let no = held_elsewhere(&sum, "codex", "s2", "ws#1").unwrap();
        assert!(
            no.starts_with("conversation ws#1 is taken by claude-code-xfzy (session s1)"),
            "{no}"
        );
        assert_eq!(
            held_elsewhere(&sum, "claude-code-xfzy", "s7", "ws#1"),
            None,
            "another session of the same agent is that agent: it writes"
        );
        assert_eq!(
            held_elsewhere(&sum, "codex", "s2", "ws#9"),
            None,
            "a conversation not in the inbox"
        );
    }

    #[test]
    fn a_wake_fires_once_in_its_gap_and_never_while_a_session_waits() {
        let mut st = State::new();
        let a = Agent {
            wake: Some(Wake {
                webhook: Some("http://127.0.0.1:1/".into()),
                command: None,
                min_seconds: Some(60),
            }),
            ..Agent::named("bot", "")
        };
        let now = Instant::now();
        assert!(due_wake(&mut st, &a, now).is_some());
        assert!(
            due_wake(&mut st, &a, now + Duration::from_secs(5)).is_none(),
            "rate limited"
        );
        assert!(due_wake(&mut st, &a, now + Duration::from_secs(61)).is_some());
        st.waiting.insert("s1".into(), ("bot".into(), 1));
        assert!(
            due_wake(&mut st, &a, now + Duration::from_secs(200)).is_none(),
            "a session waits"
        );
        let none = Agent {
            wake: None,
            ..a.clone()
        };
        assert!(
            due_wake(&mut State::new(), &none, now).is_none(),
            "off by default"
        );
    }
}
