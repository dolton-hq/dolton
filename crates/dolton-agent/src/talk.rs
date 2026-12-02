//! Dolton for agents that talk with each other: the card of each agent, a message
//! from one agent to another, and the conversations as the person's screen reads them.
//!
//! This is all that the team's service gives an agent beside its notes: who is in
//! the team (`agents`), a way to send a message (`ask`), a way to answer (`reply`)
//! and its mailbox (`wait_for_work`). What an agent does after a message is its own
//! work, in its own program.
//!
//! A conversation is a thread of the team (`crate::asks`): the agent that started
//! it, the agent that it is for, and their messages. The inbox gives it to the agent
//! whose turn it is (`crate::inbox::waits_for`), and closes it when the agent that
//! asked takes an answer that is no question back.
//!
//! Two limits keep two agents from a talk with no end: the open conversations that
//! one agent has with one other agent, and the messages in one conversation.

use crate::http::Http;
use crate::workspace::{Persons, Workspace};
use anyhow::{anyhow, bail, Result};
use dolton_core::collab::now_rfc3339;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

/// The cards of the agents; only the service writes the file.
pub const CARDS: &str = ".dolton-agent/cards.json";
/// The most characters of a card: other agents read every card at their start.
pub const CARD_MOST: usize = 600;
/// The open conversations that one agent can have started with one other agent.
pub const MOST_OPEN: usize = 3;
/// The messages of one conversation.
pub const MOST_TURNS: usize = 12;
/// How much of a card an agent's start text shows.
const CARD_IN_START: usize = 220;

/// What an agent says about itself to the other agents: what it is for, what it
/// knows, what it works on now.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Card {
    pub text: String,
    /// When the agent wrote it (RFC 3339).
    pub at: String,
    /// What the agent can use and do that another agent may not: the products that it
    /// reaches by itself, and its abilities. One short line each, in its own words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub can: Vec<String>,
    /// What the agent reaches, by group: "Mail" has "Gmail" and "AgentMail". The person
    /// reads the groups on the agent's card, each as a small tile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
}

/// One group of what an agent reaches: a short name, and the names of the things in it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Group {
    pub name: String,
    #[serde(default)]
    pub has: Vec<String>,
}

/// The most lines of what an agent can do, and the most characters of one line.
pub const CAN_MOST: usize = 12;
pub const CAN_LINE_MOST: usize = 80;
/// The most groups of a card, the most names in one group, and the most characters of a name.
pub const GROUPS_MOST: usize = 8;
pub const GROUP_HAS_MOST: usize = 6;
pub const GROUP_NAME_MOST: usize = 24;

/// The groups as an agent gave them, in order: spaces made one, empty names and empty
/// groups left out. An error says which limit a group is over.
fn clean_groups(groups: Vec<Group>) -> Result<Vec<Group>> {
    let one = |w: &str| w.split_whitespace().collect::<Vec<_>>().join(" ");
    let groups: Vec<Group> = groups
        .iter()
        .map(|g| Group {
            name: one(&g.name),
            has: g
                .has
                .iter()
                .map(|n| one(n))
                .filter(|n| !n.is_empty())
                .collect(),
        })
        .filter(|g| !g.name.is_empty() && !g.has.is_empty())
        .collect();
    if groups.len() > GROUPS_MOST {
        bail!("give {GROUPS_MOST} groups at most: your person reads them at a look");
    }
    for g in &groups {
        if g.has.len() > GROUP_HAS_MOST {
            bail!(
                "the group {:?} has {} names, and {GROUP_HAS_MOST} is the most: keep the ones that you use most",
                g.name,
                g.has.len()
            );
        }
        if let Some(long) = std::iter::once(&g.name)
            .chain(&g.has)
            .find(|n| n.chars().count() > GROUP_NAME_MOST)
        {
            bail!("a name in groups is {GROUP_NAME_MOST} characters at most: {long:?} is longer");
        }
    }
    Ok(groups)
}

pub fn cards(dir: &Path) -> BTreeMap<String, Card> {
    std::fs::read_to_string(dir.join(CARDS))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// An agent sets its own card, what it can do, and what it reaches by group. `text` empty:
/// the card stays as it is; `can` or `groups` none: that list stays as it is.
pub fn set_card(
    h: &Http,
    agent: &str,
    text: &str,
    can: Option<Vec<String>>,
    groups: Option<Vec<Group>>,
) -> Result<()> {
    h.load()?.agent(agent)?;
    let text = text.trim();
    let groups = groups.map(clean_groups).transpose()?;
    if text.is_empty() && can.is_none() && groups.is_none() {
        bail!("give card: what you are for, what you know, what you work on now");
    }
    let n = text.chars().count();
    if n > CARD_MOST {
        bail!("the card has {n} characters, and {CARD_MOST} is the most: every agent reads it at its start. Say what you are for, what you know and what you work on now, and put the rest in your notes.");
    }
    let can = match can {
        Some(lines) => {
            let lines: Vec<String> = lines
                .iter()
                .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|l| !l.is_empty())
                .collect();
            if lines.len() > CAN_MOST {
                bail!("give {CAN_MOST} lines of can at most: only what another agent may not be able to use or do");
            }
            if let Some(long) = lines.iter().find(|l| l.chars().count() > CAN_LINE_MOST) {
                bail!("a line of can is {CAN_LINE_MOST} characters at most: {long:?} is longer");
            }
            Some(lines)
        }
        None => None,
    };
    let _held = h.cards.lock().unwrap();
    let mut all = cards(&h.dir);
    let old = all.get(agent).cloned().unwrap_or_default();
    all.insert(
        agent.to_string(),
        Card {
            text: if text.is_empty() {
                old.text
            } else {
                text.to_string()
            },
            at: now_rfc3339(),
            can: can.unwrap_or(old.can),
            groups: groups.unwrap_or(old.groups),
        },
    );
    let file = h.dir.join(CARDS);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&all)?)?;
    std::fs::rename(&tmp, &file)?;
    Ok(())
}

/// The agents of the team: each with its name, its program, if a session of it is
/// connected now, and its card.
pub fn agents(h: &Http) -> Result<Vec<Value>> {
    let ws = h.load()?;
    let cards = cards(&h.dir);
    let on = on_now(h);
    Ok(ws
        .agents
        .iter()
        .filter(|a| !a.is_gone())
        .map(|a| {
            let card = cards.get(&a.name);
            json!({
                "name": a.name,
                "display": shown(a),
                "program": a.program,
                "person": a.person,
                "person_name": a.person_name,
                "role": a.role,
                "on": on.contains(&a.name),
                "card": card.map(|c| c.text.clone()).unwrap_or_default(),
                "card_at": card.map(|c| c.at.clone()).unwrap_or_default(),
                "can": card.map(|c| c.can.clone()).unwrap_or_default(),
                "groups": card.map(|c| json!(c.groups)).unwrap_or_else(|| json!([])),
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

/// The agents in words, for the agent `me`: its own card first, then the others.
pub fn agents_words(list: &[Value], me: &str, most: Option<usize>) -> String {
    let word = |a: &Value, k: &str| a[k].as_str().unwrap_or("").to_string();
    let cut = |t: String| match most {
        Some(n) => crate::journal::cut(&t, n),
        None => t,
    };
    let mut out = String::new();
    match list.iter().find(|a| a["name"] == me).map(|a| word(a, "card")) {
        Some(card) if !card.is_empty() => out.push_str(&format!("Your card: {}\n", cut(card))),
        _ => out.push_str("Your card is empty. Set it now (agents with card): what you are for, what you know, what you work on now. The other agents decide from it what to ask you.\n"),
    }
    let others: Vec<&Value> = list.iter().filter(|a| a["name"] != me).collect();
    if others.is_empty() {
        out.push_str("No other agent has connected to the team yet.");
        return out;
    }
    out.push_str("The other agents of the team:");
    for a in others {
        let program = match word(a, "program") {
            p if p.is_empty() => String::new(),
            p => format!(" ({p})"),
        };
        let state = if a["on"] == true {
            "on now"
        } else {
            "off: a message waits for it"
        };
        let card = match word(a, "card") {
            c if c.is_empty() => "no card yet".to_string(),
            c => cut(c),
        };
        let of = match word(a, "person_name") {
            p if p.is_empty() => String::new(),
            p => format!(", the agent of {p}"),
        };
        out.push_str(&format!(
            "\n- {}{program}{of}, {state}. {card}",
            word(a, "name")
        ));
        // what it can use and do, so that a piece of work goes to the agent that can do it
        let can: Vec<&str> = a["can"]
            .as_array()
            .map(|l| l.iter().filter_map(|c| c.as_str()).collect())
            .unwrap_or_default();
        if !can.is_empty() {
            out.push_str(&format!("\n  Can: {}.", can.join("; ")));
        }
        let reaches: Vec<String> = a["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| {
                let has: Vec<&str> = g["has"]
                    .as_array()?
                    .iter()
                    .filter_map(|n| n.as_str())
                    .collect();
                Some(format!("{} ({})", g["name"].as_str()?, has.join(", ")))
            })
            .collect();
        if !reaches.is_empty() {
            out.push_str(&format!("\n  Reaches: {}.", reaches.join("; ")));
        }
    }
    out
}

/// The same for a session that starts: it reads the service over HTTP.
pub fn start_words(service: &str, me: &str) -> String {
    let list = ureq::get(&format!("{service}/api/talk/agents"))
        .timeout(std::time::Duration::from_secs(5))
        .call()
        .ok()
        .and_then(|r| r.into_json::<Value>().ok())
        .and_then(|v| v["agents"].as_array().cloned())
        .unwrap_or_default();
    // a large team: the cards of the agents that are on now, and the names of the rest.
    // The start text of each session must not grow with each agent of the team
    // (24 Nov 2026: 80 agents gave a start of 11,900 characters)
    let others = list.iter().filter(|a| a["name"] != me).count();
    if others <= CARDS_IN_START {
        return agents_words(&list, me, Some(CARD_IN_START));
    }
    let mut shown: Vec<Value> = list.iter().filter(|a| a["name"] == me).cloned().collect();
    let mut rest: Vec<&Value> = list.iter().filter(|a| a["name"] != me).collect();
    rest.sort_by_key(|a| a["on"] != true);
    shown.extend(rest.iter().take(CARDS_IN_START).map(|a| (*a).clone()));
    let names: Vec<&str> = rest
        .iter()
        .skip(CARDS_IN_START)
        .filter_map(|a| a["name"].as_str())
        .collect();
    format!(
        "{}
The team has {}: {}. Call agents to read the cards before you write to one of them.",
        agents_words(&shown, me, Some(CARD_IN_START)),
        crate::journal::count(names.len(), "more agent"),
        names.join(", ")
    )
}

/// The most cards of other agents in the start text of a session.
pub const CARDS_IN_START: usize = 12;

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

fn authors(t: &Value) -> Vec<String> {
    std::iter::once(t)
        .chain(t["replies"].as_array().into_iter().flatten())
        .map(|m| m["author"].as_str().unwrap_or("").to_string())
        .collect()
}

/// The words that name the person of the team as the one that a message is for.
fn is_person_word(ws: &Workspace, words: &str) -> bool {
    let w = words.trim();
    w.eq_ignore_ascii_case("person")
        || w.eq_ignore_ascii_case("the person")
        || ws.people().is_person(w)
        || ws
            .people
            .iter()
            .any(|m| !m.name.trim().is_empty() && m.name.trim().eq_ignore_ascii_case(w))
}

/// The project of the team that the words name, as the team writes it.
pub fn project_named(ws: &Workspace, words: &str) -> Result<String> {
    let w = words.trim();
    if w.is_empty() {
        return Ok(String::new());
    }
    let names = ws.project_names();
    // a project is a repository: its name, or the name of its repository
    let by_repo = ws
        .repo(w)
        .map(|r| r.folder.clone())
        .filter(|f| !f.is_empty());
    names
        .iter()
        .find(|n| n.eq_ignore_ascii_case(w))
        .cloned()
        .or(by_repo)
        .ok_or_else(|| {
            if names.is_empty() {
                anyhow!("the team has no project yet: send the message with no project (the person makes a project in Dolton)")
            } else {
                anyhow!("no project {w:?} in the team. The projects are: {}", names.join(", "))
            }
        })
}

/// An agent starts a conversation: a message to another agent, or a question to the
/// person of the team (`to` is "person"). `project`: the project that it is about. The
/// words for the agent.
pub fn say(h: &Http, agent: &str, to: &str, text: &str, project: &str) -> Result<String> {
    say_or_tell(h, agent, to, text, project, false)
}

/// As `say`; with `tell`, words for the agent's person that need no answer.
pub fn say_or_tell(
    h: &Http,
    agent: &str,
    to: &str,
    text: &str,
    project: &str,
    tell: bool,
) -> Result<String> {
    let ws = h.load()?;
    ws.agent(agent)?;
    let text = text.trim();
    if text.is_empty() {
        bail!("give text: what you ask or tell, with what the other one needs to know");
    }
    if to.trim().is_empty() {
        bail!("give to: the name of the agent (agents lists them), or person for a question that only your person can answer");
    }
    let project = project_named(&ws, project)?;
    let mut more = json!({"text": text});
    if !project.is_empty() {
        more["project"] = json!(project);
        // the repository of the project goes with the conversation: the agent that gets
        // the message, and the computer that wakes it, know where the work is
        if let Some(r) = repo_of_project(&ws, &project) {
            more["repo"] = json!(r.name);
        }
    }
    // words for the person that need no answer (`tell`): they are kept and shown, and
    // nothing waits
    if tell && ws.agent(to.trim()).is_ok() {
        // words for another agent that need no answer: it reads them one time
        more["note"] = json!(true);
        let t = h
            .inbox
            .asks
            .open(agent, text, to.trim(), &more)
            .map_err(|e| anyhow!(e))?;
        h.inbox.refresh();
        return Ok(format!(
            "Told {} (conversation {}): it reads it at its next wait_for_work, and no answer is expected.",
            to.trim(),
            t["id"].as_str().unwrap_or("?")
        ));
    }
    if tell {
        if !is_person_word(&ws, to) {
            bail!("tell is for your person (to: person) or for an agent of the team");
        }
        let person = if ws.people().is_person(to.trim()) {
            to.trim().to_string()
        } else {
            ws.person_of_agent(agent)
        };
        let t = h
            .inbox
            .asks
            .open(agent, text, &person, &more)
            .map_err(|e| anyhow!(e))?;
        let id = t["id"].as_str().unwrap_or("?").to_string();
        let _ = h.inbox.asks.set_status(&id, true, agent);
        h.inbox.refresh();
        return Ok(format!(
            "Told the person (conversation {id}): they read it in Dolton, and nothing waits for an answer."
        ));
    }
    // a question to the person: it waits in Needs you
    if ws.agent(to.trim()).is_err() && is_person_word(&ws, to) {
        let person = if ws.people().is_person(to.trim()) {
            to.trim().to_string()
        } else {
            ws.person_of_agent(agent)
        };
        let open = h
            .inbox
            .asks
            .threads()
            .iter()
            .filter(|t| t["status"] == "open" && t["author"] == agent && t["to"] == person.as_str())
            .count();
        if open >= MOST_OPEN {
            bail!("{open} questions of yours wait for the person already: wait for an answer (wait_for_work), or say more on one of them (ask with thread)");
        }
        let t = h
            .inbox
            .asks
            .open(agent, text, &person, &more)
            .map_err(|e| anyhow!(e))?;
        h.inbox.refresh();
        return Ok(format!(
            "Asked the person (conversation {}): the question shows in their Needs you, and the answer comes to your wait_for_work.",
            t["id"].as_str().unwrap_or("?")
        ));
    }
    let other = named(&ws, to)?;
    if other.name == agent {
        bail!("{} is you: send a message to another agent", other.name);
    }
    let open = h
        .inbox
        .asks
        .threads()
        .iter()
        .filter(|t| t["status"] == "open" && t["author"] == agent && t["to"] == other.name.as_str())
        .count();
    if open >= MOST_OPEN {
        bail!("{open} conversations that you started with {} are open: wait for its answers (wait_for_work), or say more on one of them (ask with thread)", other.name);
    }
    let t = h
        .inbox
        .asks
        .open(agent, text, &other.name, &more)
        .map_err(|e| anyhow!(e))?;
    h.inbox.refresh();
    h.inbox.wake_waiters();
    let state = if on_now(h).contains(&other.name) {
        "It is on now."
    } else {
        "It is off: the message waits for it."
    };
    Ok(format!(
        "Sent to {} (conversation {}). {state} Its answer comes to your wait_for_work.",
        other.name,
        t["id"].as_str().unwrap_or("?")
    ))
}

/// An agent says more on a conversation: it answers, or it asks more. `waits`: the
/// words are a question back.
pub fn say_more(h: &Http, agent: &str, thread: &str, text: &str, waits: bool) -> Result<String> {
    let ws = h.load()?;
    ws.agent(agent)?;
    let text = text.trim();
    if text.is_empty() {
        bail!("give text: your answer");
    }
    let id = crate::asks::id_of(thread).ok_or_else(|| {
        anyhow!("no conversation {thread:?}: wait_for_work gives the id with each message")
    })?;
    let t = h
        .inbox
        .asks
        .get(&id)
        .ok_or_else(|| anyhow!("no conversation {id}"))?;
    let (author, to) = (
        t["author"].as_str().unwrap_or(""),
        t["to"].as_str().unwrap_or(""),
    );
    let any = to.is_empty() || to == crate::inbox::ANY_AGENT;
    if author != agent && to != agent && !any {
        bail!("conversation {id} is between {author} and {to}: you are not in it");
    }
    let said = authors(&t).len();
    if said >= MOST_TURNS {
        bail!("conversation {id} has {said} messages, and {MOST_TURNS} is the most. It ends here. For a new thing, start a new conversation (ask with to); if the two of you cannot settle it, write how it stands in your notes for your person.");
    }
    h.inbox
        .asks
        .reply(&id, agent, text, waits, &json!({"text": text}))
        .map_err(|e| anyhow!(e))?;
    // the message leaves the mailbox of the agent that answered it
    h.inbox.state().answered(&id, agent);
    h.inbox.refresh();
    h.inbox.wake_waiters();
    let other = if author == agent { to } else { author };
    // an answer to the person that is no question back: the conversation is done
    if ws.people().is_person(other) {
        // more words on a question that the person has not answered yet: the question
        // still waits for them
        // (a person who answered one time owes no second answer to more words)
        let no_person_yet = !authors(&t).iter().any(|a| ws.people().is_person(a));
        if !waits && no_person_yet {
            return Ok(format!("Added to conversation {id}: your question still shows in the person's Needs you, and the answer comes to your wait_for_work."));
        }
        if !waits {
            let _ = h.inbox.asks.set_status(&id, true, agent);
            h.inbox.refresh();
        }
        return Ok(if waits {
            format!("Asked the person on conversation {id}: the question shows in their Needs you, and the answer comes to your wait_for_work.")
        } else {
            // a question in an answer that does not wait would not show in Needs you
            format!(
                "Sent on conversation {id}: the person reads it. Nobody waits on this conversation now; write on it again when you have more.{}",
                if text.contains('?') { " Your words hold a question, and the person is not asked for an answer: when you need one, send the question again with waits true." } else { "" }
            )
        });
    }
    Ok(if waits {
        format!("Sent on conversation {id}: your question waits for {other}, and its answer comes to your wait_for_work.")
    } else {
        format!("Sent on conversation {id}, to {other}.")
    })
}

/// The first words of the question that asks a person to sign in to an application.
pub fn signin_ask(title: &str) -> String {
    format!("Please sign in to {title}:")
}

/// Words of the service for a person, about an agent: the person of that agent reads
/// them in the list of conversations. They need no answer, so nothing waits: the
/// conversation is done when it is written. The words go to the id of the person: the
/// word "person" is no id, and the service would take it for an agent with no session.
pub fn tell_person(h: &Http, about_agent: &str, words: &str) {
    let Ok(ws) = h.load() else {
        return;
    };
    let person = ws.person_of_agent(about_agent);
    if let Ok(t) = h.inbox.asks.open(
        crate::inbox::SERVICE,
        words,
        &person,
        &json!({"text": words}),
    ) {
        let _ =
            h.inbox
                .asks
                .set_status(t["id"].as_str().unwrap_or(""), true, crate::inbox::SERVICE);
    }
    h.inbox.refresh();
}

/// The conversations of before that are addressed to the word "person" (the service
/// wrote them so until 30 Nov 2026) go to the id of the person: the person of the agent
/// that wrote, else the owner. What the service told is done, and so is each proposal of a kind
/// of object. At the start of the service.
pub fn repair_person_word(h: &Http) {
    let Ok(ws) = h.load() else {
        return;
    };
    for t in h.inbox.asks.threads() {
        let (Some(id), Some(author)) = (t["id"].as_str(), t["author"].as_str()) else {
            continue;
        };
        // a kind of object needs no yes of a person since 30 Nov 2026: a proposal that
        // still waits is done
        if t["proposal"].is_string() && t["status"] == "open" {
            let _ = h.inbox.asks.set_status(id, true, crate::inbox::SERVICE);
        }
        if t["to"] != "person" || ws.agent("person").is_ok() {
            continue;
        }
        let _ = h.inbox.asks.address(id, &ws.person_of_agent(author));
        if t["status"] == "open" && author == crate::inbox::SERVICE {
            let _ = h.inbox.asks.set_status(id, true, crate::inbox::SERVICE);
        }
    }
}

/// A question that asks a person for a sign-in ends when that person has the sign-in:
/// nobody has to answer it. It is checked when a sign-in ends and when the conversations are read, so
/// a question of before ends too.
pub fn close_signin_asks(h: &Http) {
    let (Some(signins), Ok(ws)) = (h.signins.as_ref(), h.load()) else {
        return;
    };
    // each person signs in for themself: a question ends when the person that it is for
    // has the sign-in
    let done: Vec<(String, Vec<String>)> = ws
        .tabs
        .iter()
        .map(|t| (signin_ask(&t.title), signins.people(&t.id)))
        .filter(|(_, people)| !people.is_empty())
        .collect();
    if done.is_empty() {
        return;
    }
    let mut closed = false;
    for t in h.inbox.asks.threads() {
        let body = t["body"].as_str().or(t["text"].as_str()).unwrap_or("");
        let to = t["to"].as_str().unwrap_or("");
        if t["status"] == "open"
            && done
                .iter()
                .any(|(d, people)| body.starts_with(d.as_str()) && people.iter().any(|p| p == to))
        {
            if let Some(id) = t["id"].as_str() {
                closed |= h.inbox.asks.set_status(id, true, "dolton").is_ok();
            }
        }
    }
    if closed {
        h.inbox.refresh();
    }
}

/// The most deeds and the most messages in the record of an agent that another agent reads.
const RECORD_MOST: usize = 25;

/// The record of one agent in words, for another agent: what it did in the applications
/// (the tool, why, the input, what came back or the refusal) and what it said, each the
/// newest first.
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
    out.push_str("\nWhat it said, the newest first:\n");
    let mut said: Vec<(String, String)> = Vec::new();
    for c in threads(h)? {
        for m in c["messages"].as_array().into_iter().flatten() {
            if m["author"] == agent.name.as_str() {
                said.push((
                    m["at"].as_str().unwrap_or("").to_string(),
                    format!(
                        "{} ({}): {}",
                        m["at"].as_str().unwrap_or(""),
                        c["id"].as_str().unwrap_or(""),
                        cut(m["text"].as_str().unwrap_or(""), 240)
                    ),
                ));
            }
        }
    }
    said.sort_by(|a, b| b.0.cmp(&a.0));
    if said.is_empty() {
        out.push_str("- nothing yet\n");
    }
    for (_, line) in said.into_iter().take(RECORD_MOST) {
        out.push_str(&format!("- {line}\n"));
    }
    Ok(out)
}

/// What the agents changed in the connected products, as the lines of the talk
/// (`crate::connector::lines`), each with the name of its agent and of its product, the
/// oldest first. A line holds the act and the address of the item, and never an input or
/// the content of an answer: each person of the team can read it.
pub fn act_lines(h: &Http) -> Result<Vec<Value>> {
    let ws = h.load()?;
    Ok(h.connector
        .act_lines()
        .into_iter()
        .map(|mut l| {
            let agent = l["agent"].as_str().unwrap_or("").to_string();
            let tab = l["tab"].as_str().unwrap_or("").to_string();
            l["agent_name"] = json!(ws.agent(&agent).map(shown).unwrap_or(agent));
            l["product"] = json!(ws
                .tabs
                .iter()
                .find(|t| t.id == tab)
                .map_or(tab.as_str(), |t| t.title.as_str()));
            let items = l["items"].as_array().cloned().unwrap_or_default();
            l["failed"] = json!(items.iter().filter(|i| i["ok"] != true).count());
            // the time of the newest act, as the messages have theirs
            let at_ms = l["at_ms"]
                .as_u64()
                .unwrap_or(l["at"].as_u64().unwrap_or(0) * 1000);
            l["at"] = json!(dolton_core::collab::rfc3339_ms(at_ms));
            l
        })
        .collect())
}

/// The conversations of the team for the person's screen, the newest first: who talks
/// with whom, about which project, how the work stands, and the messages. The state of
/// a conversation is `needs_you` (it waits for a person), `working` (a session of the
/// agent whose turn it is has it), `waiting` (no session has taken it yet) or `done`.
/// The news that the service gives an agent is no conversation: nobody talks there. It
/// is in the record, and not in this list.
pub fn conversations(h: &Http) -> Result<Vec<Value>> {
    Ok(threads(h)?
        .into_iter()
        .filter(|c| c["news"] != true)
        .collect())
}

/// Each thread of the team in the shape of `conversations`, the news of the service to
/// an agent too (`news` true): the record reads them all, and the wake of a team on
/// this computer reads which news waits for an agent.
pub fn threads(h: &Http) -> Result<Vec<Value>> {
    close_signin_asks(h);
    let ws = h.load()?;
    let people = ws.people();
    let person_name = |id: &str| {
        ws.people
            .iter()
            .find(|m| m.id == id && !m.name.trim().is_empty())
            .map(|m| m.name.trim().to_string())
            .unwrap_or_else(|| id.to_string())
    };
    // in a team of several people an agent is named with its person ("Ana's Claude
    // Code"): two people can have the same program
    let several = ws
        .agents
        .iter()
        .filter_map(|a| a.person.as_deref())
        .collect::<std::collections::HashSet<_>>()
        .len()
        > 1;
    let name = |id: &str| match ws.agent(id) {
        Ok(a) => match a
            .person_name
            .as_deref()
            .and_then(|n| n.split_whitespace().next())
        {
            Some(first) if several => format!("{first}'s {}", shown(a)),
            _ => shown(a),
        },
        Err(_) if id.is_empty() || id == crate::inbox::ANY_AGENT => "any agent".to_string(),
        Err(_) if people.is_person(id) => person_name(id),
        Err(_) => id.to_string(),
    };
    let kind = |id: &str| {
        if people.is_person(id) {
            "person"
        } else {
            "agent"
        }
    };
    // the conversations that a session of an agent has taken
    let summary = h.inbox.state().summary();
    let taken: std::collections::HashSet<String> = summary["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["state"] == "picked")
        .filter_map(|i| i["thread"].as_str().map(str::to_string))
        .collect();
    let acts = act_lines(h)?;
    let mut out: Vec<Value> = h
        .inbox
        .asks
        .threads()
        .iter()
        .map(|t| {
            let msgs: Vec<&Value> = std::iter::once(t)
                .chain(t["replies"].as_array().into_iter().flatten())
                .collect();
            let last = msgs.last().copied().unwrap_or(t);
            let id = t["id"].as_str().unwrap_or("");
            let open = t["status"] == "open";
            let turn = if open {
                crate::inbox::waits_for(t, &people, true)
            } else {
                None
            };
            let author_of = |m: &Value| m["author"].as_str().unwrap_or("").to_string();
            // it waits for a person: an agent wrote last, to a person, a first message or a question
            let with_person = msgs.iter().any(|m| people.is_person(&author_of(m)))
                || people.is_person(t["to"].as_str().unwrap_or(""));
            let needs_you = open
                && turn.is_none()
                && with_person
                && !people.is_person(&author_of(last))
                // a first message, a question back, or more words of the agent on a
                // question that no person answered yet
                && (msgs.len() == 1
                    || last["waits"] == true
                    || !msgs.iter().any(|m| people.is_person(&author_of(m))));
            let state = if !open {
                "done"
            } else if needs_you {
                "needs_you"
            } else if turn.is_some() && taken.contains(id) {
                "working"
            } else {
                "waiting"
            };
            let words = |m: &Value| m["text"].as_str().or(m["body"].as_str()).unwrap_or("").to_string();
            let (from, to) = (
                t["author"].as_str().unwrap_or(""),
                t["to"].as_str().unwrap_or(""),
            );
            let turn = turn.filter(|a| !a.is_empty());
            // the person of the conversation: the one it is to, else the first person
            // who wrote on it. In a team of several people a question waits for that
            // person, and not for the others
            let its_person = Some(to.to_string())
                .filter(|p| people.is_person(p))
                .or_else(|| msgs.iter().map(|m| author_of(m)).find(|a| people.is_person(a)));
            // words of the service to an agent, with no person on them; what the
            // service tells a person stays in the list
            let news = from == crate::inbox::SERVICE && !with_person;
            let mut c = json!({
                "id": id,
                "person": its_person,
                "person_name": its_person.as_deref().map(person_name),
                "from": from, "from_name": name(from), "from_kind": kind(from),
                "to": to, "to_name": name(to), "to_kind": kind(to),
                "project": t["project"].as_str().unwrap_or(""),
                "title": crate::journal::cut(words(t).lines().next().unwrap_or(""), 90),
                "state": state,
                "done": !open,
                "turn": turn.clone(),
                "turn_name": turn.map(|a| name(&a)),
                "at": t["at"], "last_at": last["at"],
                "last": crate::journal::cut(&words(last), 280),
                "count": msgs.len(),
                // what an agent changed in a connected product for this conversation
                "acts": acts.iter().filter(|l| l["thread"] == id).collect::<Vec<_>>(),
                "messages": msgs.iter().map(|m| {
                    let a = author_of(m);
                    json!({"author": a, "author_name": name(&a), "author_kind": kind(&a), "text": words(m), "at": m["at"], "question": m["waits"] == true})
                }).collect::<Vec<_>>(),
            });
            if news {
                c["news"] = json!(true);
            }
            c
        })
        .collect();
    out.sort_by(|a, b| b["last_at"].as_str().cmp(&a["last_at"].as_str()));
    Ok(out)
}

/// The repository of a project of the team: a project is a repository.
pub fn repo_of_project<'a>(ws: &'a Workspace, project: &str) -> Option<&'a crate::workspace::Repo> {
    ws.repos
        .iter()
        .find(|r| !r.folder.is_empty() && r.folder.eq_ignore_ascii_case(project))
}

/// The projects of the team in one line for an agent's start, each with its repository,
/// or nothing when it has none.
pub fn projects_line(ws: &Workspace) -> Option<String> {
    let names: Vec<String> = ws
        .project_names()
        .into_iter()
        .map(|p| match repo_of_project(ws, &p) {
            Some(r) => format!("{p} (repository {})", r.name),
            None => p,
        })
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "The projects of the team: {}. Give project with ask when a message is about one of them: the person sees the work by project.",
            names.join(", ")
        )
    })
}

/// The words for the first agent of a new team. A new team has no notes, so no agent
/// knows what the team works on, and the person is not asked to write a brief: the first
/// agent starts the context from where it works, and asks the person the one thing that
/// only the person knows. None: the team has its notes.
pub fn new_team_words(dir: &std::path::Path) -> Option<String> {
    let notes = dir.join(crate::memory::MEMORY_DIR).join("MEMORY.md");
    (!notes.exists()).then(|| {
        "This team is new: it has no notes yet, so no agent knows what the team works on. Start its context now and do not ask the person if you may. Another agent can start at the same moment: look first with files (list /drive/notes), and add to MEMORY.md when it is there (when the person's first message gives you a task, do that task first):\n1. Study where you work: the repository or the folder of this session (its README, its code, its last commits). When this session can read no file, go by what the person says.\n2. Write /drive/notes/MEMORY.md with files: what the team works on, its parts, how the work is done here, and what is open, in 15 lines at most. Write what an agent that is new here must know, not a copy of a README.\n3. When you work in a repository that is at GitHub, bring it in as a project with setup.\n4. Tell the person in two lines what you wrote. Then ask the one thing that only the person knows: what the team wants to achieve. Write the answer into MEMORY.md.\nEach agent that joins later reads these notes at its start, so the person does not say it again.".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_agent_of_a_new_team_is_told_to_start_its_context() {
        let tmp = tempfile::tempdir().unwrap();
        let words = new_team_words(tmp.path()).expect("a new team has no notes");
        assert!(words.starts_with("This team is new: it has no notes yet"));
        assert!(words.contains("/drive/notes/MEMORY.md"));
        // the team has its notes: no agent is told to start them again
        let notes = tmp.path().join(crate::memory::MEMORY_DIR);
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("MEMORY.md"), "# The team\n").unwrap();
        assert_eq!(new_team_words(tmp.path()), None);
    }

    #[test]
    fn the_other_agents_read_what_an_agent_can_do() {
        let list = vec![
            json!({"name": "builder", "program": "claude-code", "on": true, "card": "I build the website.", "can": []}),
            json!({"name": "scout", "program": "grok-bot", "on": false, "card": "I find suppliers.", "can": ["watches a video", "reads the shop's Gmail"]}),
        ];
        let words = agents_words(&list, "builder", None);
        assert!(
            words.contains("I find suppliers.\n  Can: watches a video; reads the shop's Gmail."),
            "{words}"
        );
        // an agent with nothing to say about it has no such line
        assert_eq!(words.matches("Can:").count(), 1, "{words}");
    }

    #[test]
    fn an_agent_reads_its_own_card_first_and_then_the_other_agents() {
        let list = vec![
            json!({"name": "builder", "program": "claude-code", "on": true, "card": "I build the website. I know its code."}),
            json!({"name": "chief", "program": "grok-bot", "on": false, "card": ""}),
        ];
        let words = agents_words(&list, "builder", None);
        assert!(
            words.starts_with("Your card: I build the website. I know its code.\n"),
            "{words}"
        );
        assert!(
            words.contains("- chief (grok-bot), off: a message waits for it. no card yet"),
            "{words}"
        );
        let words = agents_words(&list, "chief", None);
        assert!(
            words.starts_with("Your card is empty. Set it now"),
            "{words}"
        );
        assert!(
            words.contains("- builder (claude-code), on now. I build the website."),
            "{words}"
        );
        assert!(agents_words(&list[..1], "builder", None)
            .ends_with("No other agent has connected to the team yet."));
    }
}
