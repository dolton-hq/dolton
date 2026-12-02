//! What changes in the connected products of a team: a new meeting in the meeting
//! notes, a new issue or an issue that moved in the issue tracker. For each product
//! that a person turned on, the service asks the product's own list tool every few
//! minutes, with the sign-in the person gave the team, finds what is new since the last
//! time, and keeps it as an event of the team (`.dolton-agent/events.jsonl`). The
//! person's Dolton app shows the events as the changes of the application.
//!
//! A product is off until a person turns it on: its meetings or issues may be of
//! another company that the person works for. An event is a fact with its time (a
//! title, a state), never the content.
//!
//! The service knows the form of the answer of two kinds of product: one that lists
//! meetings (`list_meetings`: Granola) and one that lists issues (`list_issues`:
//! Linear). Another product has no feed yet, and says so.

use crate::signin::Signins;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often each product that is on is asked.
pub const EVERY: Duration = Duration::from_secs(300);
/// The items of a product that the feed remembers, the newest.
const KNOWN_MOST: usize = 5000;

/// The events of the team, one line each, the oldest first; only the service writes it.
pub const EVENTS: &str = ".dolton-agent/events.jsonl";
/// The file keeps this many events at most; when it is over that, the oldest half goes.
const EVENTS_MOST: usize = 4000;

/// One event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// When it happened in the product (RFC 3339); empty: not known.
    pub at: String,
    /// The product, as people name it: the title of its application.
    pub source: String,
    /// `meeting`, `issue_new`, `issue_moved`.
    pub kind: String,
    /// Its id in the product.
    pub item: String,
    pub title: String,
    /// What changed, in words: "Todo → Done".
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub url: String,
}

/// Keeps new events. Gives how many.
pub fn add(dir: &Path, events: &[Event]) -> Result<usize> {
    if events.is_empty() {
        return Ok(0);
    }
    let path = dir.join(EVENTS);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut lines: Vec<String> = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect();
    for e in events {
        lines.push(serde_json::to_string(e)?);
    }
    if lines.len() > EVENTS_MOST {
        lines.drain(..lines.len() - EVENTS_MOST / 2);
    }
    let tmp = crate::workspace::temp_beside(&path);
    std::fs::write(&tmp, lines.join("\n") + "\n")?;
    std::fs::rename(&tmp, &path)?;
    Ok(events.len())
}

/// The newest events of the team, `most` at most, the oldest of them first.
pub fn newest(dir: &Path, most: usize) -> Vec<Event> {
    let text = std::fs::read_to_string(dir.join(EVENTS)).unwrap_or_default();
    let all: Vec<Event> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    all[all.len().saturating_sub(most)..].to_vec()
}

/// What a product lists.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Product {
    Meetings,
    Issues,
}

/// One item of a product's list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    /// The state of an issue; empty for a meeting.
    pub state: String,
    pub at: String,
    pub url: String,
}

impl Product {
    /// The kind of a product from the names of its tools; none: no feed yet.
    pub fn of(tools: &[String]) -> Option<Product> {
        let has = |n: &str| tools.iter().any(|t| t == n);
        if has("list_meetings") {
            Some(Product::Meetings)
        } else if has("list_issues") {
            Some(Product::Issues)
        } else {
            None
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Product::Meetings => "meetings",
            Product::Issues => "issues",
        }
    }

    fn tool(self) -> &'static str {
        match self {
            Product::Meetings => "list_meetings",
            Product::Issues => "list_issues",
        }
    }

    fn arguments(self) -> Value {
        match self {
            Product::Meetings => json!({"time_range": "last_30_days"}),
            Product::Issues => json!({"orderBy": "updatedAt", "limit": 50}),
        }
    }

    pub fn parse(self, text: &str) -> Vec<Item> {
        match self {
            Product::Meetings => meetings(text),
            Product::Issues => issues(text),
        }
    }
}

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The value of an attribute in the text of one start tag.
fn attr(tag: &str, name: &str) -> String {
    let key = format!(" {name}=\"");
    tag.find(&key)
        .map(|at| &tag[at + key.len()..])
        .and_then(|rest| rest.split('"').next())
        .map(unescape)
        .unwrap_or_default()
}

/// The meetings of a list of meeting notes: each `<meeting id title meeting_at url>`.
pub fn meetings(text: &str) -> Vec<Item> {
    text.split("<meeting ")
        .skip(1)
        .filter_map(|part| {
            let tag = part.split('>').next()?;
            let tag = format!(" {tag}");
            let id = attr(&tag, "id");
            (!id.is_empty()).then(|| Item {
                id,
                title: attr(&tag, "title"),
                state: String::new(),
                at: attr(&tag, "meeting_at"),
                url: attr(&tag, "url"),
            })
        })
        .collect()
}

/// The issues of a list of issues: JSON with `issues`, each with `id`,
/// `title`, `status`, `updatedAt` and `url`.
pub fn issues(text: &str) -> Vec<Item> {
    let Ok(v) = serde_json::from_str::<Value>(text.trim()) else {
        return Vec::new();
    };
    let s = |i: &Value, k: &str| i[k].as_str().unwrap_or("").to_string();
    v["issues"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter(|i| i["id"].is_string())
                .map(|i| Item {
                    id: s(i, "id"),
                    title: s(i, "title"),
                    state: s(i, "status"),
                    at: s(i, "updatedAt"),
                    url: s(i, "url"),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What is new in `items` against what the feed knew (`known`: the state of
/// each item by its id), and what it knows after. The first time (`known`
/// is none) nothing is new: the feed starts from now.
pub fn news(
    product: Product,
    source: &str,
    known: Option<&Map<String, Value>>,
    items: &[Item],
) -> (Vec<Event>, Map<String, Value>) {
    let mut after = known.cloned().unwrap_or_default();
    let mut events = Vec::new();
    // the list is newest first: the events go oldest first
    for i in items.iter().rev() {
        let was = known.and_then(|k| k.get(&i.id)).and_then(Value::as_str);
        let event = |kind: &str, detail: String| Event {
            at: i.at.clone(),
            source: source.to_string(),
            kind: kind.to_string(),
            item: i.id.clone(),
            title: i.title.clone(),
            detail,
            url: i.url.clone(),
        };
        match (product, known.is_some(), was) {
            (_, false, _) => {}
            (Product::Meetings, true, None) => events.push(event("meeting", String::new())),
            (Product::Issues, true, None) => events.push(event("issue_new", i.state.clone())),
            (Product::Issues, true, Some(old)) if old != i.state => {
                events.push(event("issue_moved", format!("{old} → {}", i.state)))
            }
            _ => {}
        }
        after.insert(i.id.clone(), json!(i.state));
    }
    // a product with very many items: the feed forgets the ones it has not seen for longest
    if after.len() > KNOWN_MOST {
        let listed: std::collections::HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
        let extra = after.len() - KNOWN_MOST;
        let drop: Vec<String> = after
            .keys()
            .filter(|k| !listed.contains(k.as_str()))
            .take(extra)
            .cloned()
            .collect();
        for k in drop {
            after.remove(&k);
        }
    }
    (events, after)
}

fn file(dir: &Path, tab: &str) -> PathBuf {
    let name: String = tab
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    dir.join(".dolton-agent")
        .join("feed")
        .join(format!("{name}.json"))
}

fn read(dir: &Path, tab: &str) -> Value {
    std::fs::read_to_string(file(dir, tab))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
}

fn write(dir: &Path, tab: &str, v: &Value) -> Result<()> {
    let f = file(dir, tab);
    if let Some(p) = f.parent() {
        std::fs::create_dir_all(p)?;
    }
    let tmp = f.with_extension("json.new");
    std::fs::write(&tmp, serde_json::to_vec(v)?)?;
    std::fs::rename(tmp, f)?;
    Ok(())
}

/// What the product listed the last time it was asked, the newest first: the meetings of
/// the meeting notes, the issues of the issue tracker with their states. A person who opens
/// the application sees them. Empty while the feed is off.
pub fn items(dir: &Path, tab: &str) -> Vec<Item> {
    let state = read(dir, tab);
    if state["on"] != true {
        return Vec::new();
    }
    serde_json::from_value(state["items"].clone()).unwrap_or_default()
}

/// Whether the feed of a product is on.
pub fn is_on(dir: &Path, tab: &str) -> bool {
    read(dir, tab)["on"] == true
}

/// A person turns the feed of a product off: what it knew is forgotten, so
/// that a later turn-on starts from that moment. The events stay.
pub fn turn_off(dir: &Path, tab: &str) -> Result<()> {
    write(dir, tab, &json!({"on": false}))
}

/// A person turns the feed of a product on: the service reads the list once,
/// as the start (nothing of before becomes an event). Gives what it feeds. The feed reads
/// the product under the sign-in of the person who turned it on (`by`).
pub fn turn_on(signins: &Signins, dir: &Path, tab: &str, by: &str, title: &str) -> Result<Product> {
    let product = product_of(signins, tab, by, title)?;
    write(dir, tab, &json!({"on": true, "by": by}))?;
    poll(signins, dir, tab, title)?;
    Ok(product)
}

/// The person under whose sign-in the feed of a product reads: the one who turned it on.
/// A feed from before each person had their own sign-in reads under the sign-in of
/// before. None: no such person.
pub fn reader(signins: &Signins, dir: &Path, tab: &str) -> Option<String> {
    read(dir, tab)["by"]
        .as_str()
        .map(str::to_string)
        .or_else(|| signins.people(tab).into_iter().next())
}

fn product_of(signins: &Signins, tab: &str, by: &str, title: &str) -> Result<Product> {
    let names: Vec<String> = signins
        .tools(tab, by)?
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    Product::of(&names).ok_or_else(|| {
        anyhow!("Dolton has no feed for \"{title}\" yet: it knows products that list meetings or issues.")
    })
}

/// Asks one product that is on for its list and keeps what is new. Gives
/// how many events it kept.
pub fn poll(signins: &Signins, dir: &Path, tab: &str, title: &str) -> Result<usize> {
    let state = read(dir, tab);
    if state["on"] != true {
        return Ok(0);
    }
    let by = reader(signins, dir, tab)
        .filter(|by| signins.get(tab, by).is_some())
        .ok_or_else(|| {
            anyhow!("\"{title}\": the person who turned its feed on is not signed in")
        })?;
    let product = product_of(signins, tab, &by, title)?;
    let answer = signins.call_whole(tab, &by, product.tool(), &product.arguments())?;
    if answer["isError"] == true {
        bail!("\"{title}\" refused its list");
    }
    let text: String = answer["content"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let items = product.parse(&text);
    let (events, known) = news(product, title, state["known"].as_object(), &items);
    let now = dolton_core::collab::now_rfc3339();
    let kept = add(dir, &events)?;
    write(
        dir,
        tab,
        &json!({"on": true, "by": by, "known": known, "polled": now, "items": items}),
    )?;
    Ok(kept)
}

/// How long ago the product was last asked; none: never.
fn polled_ago(dir: &Path, tab: &str) -> Option<Duration> {
    let at = read(dir, tab)["polled"]
        .as_str()
        .and_then(dolton_core::collab::ms_of_rfc3339)?;
    let now = dolton_core::collab::ms_of_rfc3339(&dolton_core::collab::now_rfc3339())?;
    Some(Duration::from_millis(now.saturating_sub(at)))
}

/// Asks each product that is on and was not asked within `older_than`.
/// `tabs`: the connected products, each with its id and title. Gives how
/// many events it kept; a product that fails is said in the log and skipped.
pub fn refresh(
    signins: &Signins,
    dir: &Path,
    tabs: &[(String, String)],
    older_than: Duration,
) -> usize {
    let mut kept = 0;
    for (id, title) in tabs {
        if !is_on(dir, id) || polled_ago(dir, id).is_some_and(|ago| ago < older_than) {
            continue;
        }
        // a sign-in that ended waits for the person: the product is not asked again
        if reader(signins, dir, id)
            .and_then(|by| signins.get(id, &by))
            .is_some_and(|k| k.ended.is_some())
        {
            continue;
        }
        match poll(signins, dir, id, title) {
            Ok(n) => kept += n,
            Err(e) => tracing::warn!("the feed of {title}: {e:#}"),
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEETINGS: &str = r#"<pagination has_more="false" total_count="2" />
<meetings_data connected_user_email="a@example.com" count="2">
<meeting id="m-2" title="Pricing &amp; plans" date="Nov 10, 2026 10:00 AM" meeting_at="2026-11-10T10:00:00.000-05:00" captured_by_me="true" url="https://notes.example/d/m-2">
    <known_participants>
    A B (note creator)
    </known_participants>
  </meeting>
<meeting id="m-1" title="Weekly sync" meeting_at="2026-11-09T09:00:00.000-05:00" url="https://notes.example/d/m-1">
  </meeting>
</meetings_data>"#;

    const ISSUES: &str = r#"{"issues":[
      {"id":"ZAC-3","title":"Ship the feed","status":"In Progress","updatedAt":"2026-11-11T12:00:00Z","url":"https://linear.example/ZAC-3"},
      {"id":"ZAC-2","title":"Fix the door","status":"Done","updatedAt":"2026-11-10T12:00:00Z","url":"https://linear.example/ZAC-2"}],
      "hasNextPage":false}"#;

    #[test]
    fn a_product_is_known_by_its_list_tool() {
        let t = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            Product::of(&t(&["get_meetings", "list_meetings"])),
            Some(Product::Meetings)
        );
        assert_eq!(
            Product::of(&t(&["list_issues", "save_issue"])),
            Some(Product::Issues)
        );
        assert_eq!(Product::of(&t(&["send_message"])), None);
    }

    #[test]
    fn the_lists_of_both_kinds_are_read() {
        let m = meetings(MEETINGS);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].id, "m-2");
        assert_eq!(m[0].title, "Pricing & plans");
        assert_eq!(m[0].at, "2026-11-10T10:00:00.000-05:00");
        assert_eq!(m[1].url, "https://notes.example/d/m-1");
        let i = issues(ISSUES);
        assert_eq!(i.len(), 2);
        assert_eq!(
            (i[0].id.as_str(), i[0].state.as_str()),
            ("ZAC-3", "In Progress")
        );
        // an answer of another form gives nothing, not a wrong event
        assert!(issues("The list is empty.").is_empty());
        assert!(meetings("no meetings").is_empty());
    }

    #[test]
    fn the_first_list_is_the_start_and_then_only_what_is_new_is_an_event() {
        let first = issues(ISSUES);
        let (events, known) = news(Product::Issues, "Linear", None, &first);
        assert!(events.is_empty());
        assert_eq!(known.len(), 2);
        // the same list again: nothing
        let (events, known) = news(Product::Issues, "Linear", Some(&known), &first);
        assert!(events.is_empty());
        // an issue moved and a new one came
        let mut next = first.clone();
        next[0].state = "Done".into();
        next.insert(
            0,
            Item {
                id: "ZAC-4".into(),
                title: "A new one".into(),
                state: "Todo".into(),
                at: "2026-11-11T13:00:00Z".into(),
                url: String::new(),
            },
        );
        let (events, known) = news(Product::Issues, "Linear", Some(&known), &next);
        let said: Vec<(&str, &str, &str)> = events
            .iter()
            .map(|e| (e.kind.as_str(), e.item.as_str(), e.detail.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("issue_moved", "ZAC-3", "In Progress → Done"),
                ("issue_new", "ZAC-4", "Todo"),
            ]
        );
        assert_eq!(known.len(), 3);
        // a meeting has no state: a new one is an event once
        let m = meetings(MEETINGS);
        let (_, known) = news(Product::Meetings, "Granola", None, &m[1..]);
        let (events, known) = news(Product::Meetings, "Granola", Some(&known), &m);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "meeting");
        assert_eq!(events[0].title, "Pricing & plans");
        let (events, _) = news(Product::Meetings, "Granola", Some(&known), &m);
        assert!(events.is_empty());
    }

    #[test]
    fn a_feed_is_off_until_a_person_turns_it_on() {
        assert!(items(std::path::Path::new("/nonexistent-dolton"), "t1").is_empty());
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_on(dir.path(), "t2"));
        write(dir.path(), "t2", &json!({"on": true, "known": {"a": ""}})).unwrap();
        assert!(is_on(dir.path(), "t2"));
        turn_off(dir.path(), "t2").unwrap();
        assert!(!is_on(dir.path(), "t2"));
        assert!(read(dir.path(), "t2")["known"].is_null());
    }

    #[test]
    fn the_events_are_kept_in_a_file_and_the_newest_are_read_back() {
        let dir = tempfile::tempdir().unwrap();
        assert!(newest(dir.path(), 10).is_empty());
        let e = |item: &str, title: &str| Event {
            at: "2026-11-11T10:00:00Z".into(),
            source: "Linear".into(),
            kind: "issue_new".into(),
            item: item.into(),
            title: title.into(),
            detail: "Todo".into(),
            url: String::new(),
        };
        assert_eq!(add(dir.path(), &[]).unwrap(), 0);
        add(dir.path(), &[e("A-1", "First")]).unwrap();
        add(dir.path(), &[e("A-2", "Second"), e("A-3", "Third")]).unwrap();
        let items = |list: Vec<Event>| list.into_iter().map(|e| e.item).collect::<Vec<_>>();
        assert_eq!(items(newest(dir.path(), 10)), ["A-1", "A-2", "A-3"]);
        // the newest ones when there are more than asked for, still the oldest first
        assert_eq!(items(newest(dir.path(), 2)), ["A-2", "A-3"]);
        // the file keeps the newest events only
        let many: Vec<Event> = (0..EVENTS_MOST)
            .map(|n| e(&format!("B-{n}"), "x"))
            .collect();
        add(dir.path(), &many).unwrap();
        let kept = newest(dir.path(), usize::MAX);
        assert_eq!(kept.len(), EVENTS_MOST / 2);
        assert_eq!(kept.last().unwrap().item, format!("B-{}", EVENTS_MOST - 1));
    }
}
