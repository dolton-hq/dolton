//! Connector apps: an app of the hub that is another product, through that
//! product's own MCP server (an MCP App). The Dolton app on the person's
//! computer connects to the server with the person's sign-in and shows the
//! product's interface. An agent works in the same app through the service:
//! its call waits here until the Dolton app takes it, runs it (a tool of the
//! product's server, or a tool that the open view gives) and answers.

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
struct State {
    /// What the agents did in the connected products, the newest last.
    did: VecDeque<Value>,
    did_count: u64,
    /// The time (seconds) of each call of one day, for each application and agent: the
    /// limit of a day counts these, and `did` holds the last calls only.
    day: std::collections::HashMap<(String, String), Vec<u64>>,
    /// The acts that changed a thing in a connected product, or tried to: all of them, in
    /// the short form of `act_of`, the oldest first. The talk shows them.
    acts: Vec<Value>,
    /// Where the deeds are kept, so that they are there after the service starts again.
    file: Option<std::path::PathBuf>,
}

/// The deeds of the agents in apps that are not made in Dolton, one line each.
pub const DEEDS: &str = ".dolton-agent/deeds.jsonl";

/// The most characters of an input and of an answer that a deed keeps.
const VALUE_MOST: usize = 2000;

/// What a tool gave back, in words: the text parts of an MCP answer, else the answer.
fn words_of(answer: &Value) -> String {
    let parts: Vec<&str> = answer["content"]
        .as_array()
        .map(|l| l.iter().filter_map(|c| c["text"].as_str()).collect())
        .unwrap_or_default();
    if parts.is_empty() {
        answer.to_string()
    } else {
        parts.join("\n")
    }
}

/// How many deeds the window in memory holds (the file holds all).
const DID_MOST: usize = 300;

/// What the service knows of a call beside the call itself.
#[derive(Default)]
pub struct About {
    /// If the tool only reads, as the product says of it. None: not known.
    pub reads: Option<bool>,
    /// The act in plain words: the product's own title of the tool, else its name in words.
    pub act: String,
    /// The conversation that the agent works on; empty: none.
    pub thread: String,
}

/// The name of a tool in words: "save_issue" is "Save issue".
pub fn words_of_tool(name: &str) -> String {
    let words = name.replace(['_', '-', '.'], " ");
    let mut c = words.trim().chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The act of a tool in plain words: the title that the product gives it, else its name.
pub fn act_words(tool: &Value) -> String {
    let title = tool["title"]
        .as_str()
        .or(tool["annotations"]["title"].as_str())
        .map(str::trim)
        .filter(|t| !t.is_empty());
    match title {
        Some(t) => t.chars().take(80).collect(),
        None => words_of_tool(tool["name"].as_str().unwrap_or("")),
    }
}

/// Words of a product for a person's screen, with no key in them: a run of 24 or more
/// letters and digits that holds both is a key or an id, and it goes.
pub fn safe_words(text: &str) -> String {
    let is_part =
        |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '~' | '+' | '/' | '=');
    let mut out = String::new();
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        let secret = run.len() >= 24
            && run.chars().any(|c| c.is_ascii_digit())
            && run.chars().any(|c| c.is_ascii_alphabetic());
        out.push_str(if secret { "[removed]" } else { run.as_str() });
        run.clear();
    };
    for c in text.chars() {
        if is_part(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// The parts of the name of a query parameter that say that its value is a secret.
const SECRET_PARAMS: &[&str] = &[
    "token",
    "key",
    "secret",
    "sig",
    "password",
    "auth",
    "code",
    "session",
    "credential",
];

/// An address with no secret in it: a parameter whose name says that it is a key goes,
/// and so does a fragment that holds values.
fn safe_address(address: &str) -> Option<String> {
    let mut u = url::Url::parse(address).ok()?;
    if !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    let kept: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| {
            let k = k.to_lowercase();
            !SECRET_PARAMS.iter().any(|s| k.contains(s))
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if u.query().is_some() {
        if kept.is_empty() {
            u.set_query(None);
        } else {
            u.query_pairs_mut().clear().extend_pairs(kept);
        }
    }
    if u.fragment().is_some_and(|f| f.contains('=')) {
        u.set_fragment(None);
    }
    Some(u.to_string())
}

/// A deed that changed a thing, or tried to, in the short form that the talk shows: the
/// act and where the item is. It holds no input and no content of the answer.
fn act_of(deed: &Value) -> Option<Value> {
    (deed["reads"] == false).then(|| {
        json!({
            "seq": deed["seq"], "at": deed["at"], "tab": deed["tab"], "agent": deed["agent"],
            "at_ms": deed["at_ms"].as_u64().unwrap_or(deed["at"].as_u64().unwrap_or(0) * 1000),
            "thread": deed["thread"], "act": deed["act"], "ok": deed["ok"],
            "error": safe_words(deed["error"].as_str().unwrap_or("")),
            "url": deed["url"],
        })
    })
}

/// The acts of an agent with no conversation are one piece of work while no more than
/// this time (seconds) is between two of them.
const ONE_WORK_S: u64 = 30 * 60;

/// The acts as the lines of the talk: one line for the acts of one agent in one product
/// in one piece of work. A piece of work is a conversation; with no conversation it is
/// the acts that follow each other closely. The oldest line first; each line holds its
/// acts, the oldest first.
pub fn lines(acts: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for a in acts {
        let at = a["at"].as_u64().unwrap_or(0);
        let item =
            json!({"act": a["act"], "url": a["url"], "ok": a["ok"], "error": a["error"], "at": at});
        let same = out.iter_mut().rev().find(|l| {
            l["agent"] == a["agent"] && l["tab"] == a["tab"] && l["thread"] == a["thread"]
        });
        match same {
            Some(l)
                if a["thread"].as_str().is_some_and(|t| !t.is_empty())
                    || at.saturating_sub(l["at"].as_u64().unwrap_or(0)) <= ONE_WORK_S =>
            {
                l["at"] = json!(at);
                l["at_ms"] = a["at_ms"].clone();
                l["items"].as_array_mut().unwrap().push(item);
            }
            _ => out.push(json!({
                "agent": a["agent"], "tab": a["tab"], "thread": a["thread"], "at": at,
                "at_ms": a["at_ms"], "items": [item],
            })),
        }
    }
    out
}

/// The first web address in the answer of a tool: the thing that the agent worked on
/// (an issue, a page), for the person's screen to show. No key stays in it.
pub fn address_in(answer: &Value) -> Option<String> {
    let text = answer.to_string();
    let at = text.find("https://")?;
    let end = text[at..]
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\\' | '<' | '>' | ')' | '\''))
        .map_or(text.len(), |n| at + n);
    let url = &text[at..end];
    if url.len() <= "https://".len() || url.len() > 500 {
        return None;
    }
    safe_address(url)
}

fn day_key(tab: &str, agent: &str) -> (String, String) {
    (tab.to_string(), agent.to_ascii_lowercase())
}

#[derive(Clone, Default)]
pub struct Relay(Arc<(Mutex<State>, Condvar)>);

impl Relay {
    /// The relay of the workspace in `dir`, with the deeds that it kept before.
    pub fn kept(dir: &std::path::Path) -> Relay {
        let file = dir.join(DEEDS);
        let kept: Vec<Value> = std::fs::read_to_string(&file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        let relay = Relay::default();
        {
            let mut st = relay.0 .0.lock().unwrap();
            st.did_count = kept.last().and_then(|d| d["seq"].as_u64()).unwrap_or(0);
            st.acts = kept.iter().filter_map(act_of).collect();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            for d in &kept {
                let at = d["at"].as_u64().unwrap_or(0);
                if at + 86_400 >= now {
                    st.day
                        .entry(day_key(
                            d["tab"].as_str().unwrap_or(""),
                            d["agent"].as_str().unwrap_or(""),
                        ))
                        .or_default()
                        .push(at);
                }
            }
            st.did = kept[kept.len().saturating_sub(DID_MOST)..]
                .iter()
                .cloned()
                .collect();
            st.file = Some(file);
        }
        relay
    }

    /// Keeps one deed of an agent in a connected product, for good: who, which tool, why
    /// and for which task, the input with its values, what came back (its first words), if
    /// it ran, how long it took, and the address of the thing it worked on. The record is
    /// the team's own, on the team's machine, and it is never cut. A call that the product
    /// refused (an answer with `isError`) did not run: its words are the error.
    pub fn record(
        &self,
        tab: &str,
        agent: &str,
        op: &Value,
        answer: &Result<Value>,
        took: Duration,
        about: &About,
    ) {
        let Some(tool) = op["call"].as_str() else {
            return;
        };
        let mut st = self.0 .0.lock().unwrap();
        st.did_count += 1;
        let at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let at = at_ms / 1000;
        let cut = |text: String| -> String { text.chars().take(VALUE_MOST).collect() };
        let refused = answer
            .as_ref()
            .ok()
            .filter(|v| v["isError"] == true)
            .map(words_of);
        let error = match (answer, &refused) {
            (Err(e), _) => format!("{e:#}"),
            (_, Some(words)) => words.clone(),
            _ => String::new(),
        };
        let ran = answer.as_ref().ok().filter(|_| refused.is_none());
        let deed = json!({
            "seq": st.did_count, "at": at, "tab": tab, "agent": agent, "tool": tool,
            "why": op["why"].as_str().unwrap_or(""),
            "task": op["task"].as_str().unwrap_or(""),
            "ok": ran.is_some(),
            "ms": took.as_millis() as u64,
            "reads": about.reads, "act": about.act, "thread": about.thread,
            // the talk puts an act between the messages of the same second
            "at_ms": at_ms,
            "arguments": if op["arguments"].is_object() { cut(op["arguments"].to_string()) } else { String::new() },
            "result": ran.map(|v| cut(words_of(v))).unwrap_or_default(),
            "error": error.chars().take(300).collect::<String>(),
            "url": ran.and_then(address_in),
        });
        if let Some(file) = &st.file {
            use std::io::Write;
            let _ = std::fs::create_dir_all(file.parent().unwrap());
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(file)
            {
                let _ = writeln!(f, "{deed}");
            }
        }
        if let Some(act) = act_of(&deed) {
            st.acts.push(act);
        }
        let of_day = st.day.entry(day_key(tab, agent)).or_default();
        of_day.retain(|t| t + 86_400 >= at);
        of_day.push(at);
        st.did.push_back(deed);
        while st.did.len() > DID_MOST {
            st.did.pop_front();
        }
    }

    /// How many calls this agent made in this application since `since` (seconds), not
    /// more than a day ago. Each call counts: one that ran, one that was refused, and a
    /// look of a rule for this agent.
    pub fn calls_since(&self, tab: &str, agent: &str, since: u64) -> usize {
        let st = self.0 .0.lock().unwrap();
        st.day
            .get(&day_key(tab, agent))
            .map_or(0, |all| all.iter().filter(|t| **t >= since).count())
    }

    /// Counts a look of a rule for this agent (`crate::http::feed_read`) for the limit of a
    /// day. It is no deed in the record.
    pub fn count_read(&self, tab: &str, agent: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut st = self.0 .0.lock().unwrap();
        let of_day = st.day.entry(day_key(tab, agent)).or_default();
        of_day.retain(|t| t + 86_400 >= now);
        of_day.push(now);
    }

    /// The whole record of one agent, the newest first, `most` at most: read from the file,
    /// so that a deed of long ago is there too.
    pub fn record_of(&self, agent: &str, most: usize) -> Vec<Value> {
        let file = self.0 .0.lock().unwrap().file.clone();
        let Some(file) = file else {
            return Vec::new();
        };
        let mut all: Vec<Value> = std::fs::read_to_string(file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|d| {
                d["agent"]
                    .as_str()
                    .is_some_and(|a| a.eq_ignore_ascii_case(agent))
            })
            .collect();
        all.reverse();
        all.truncate(most);
        all
    }

    /// The deeds after `after`, the oldest first.
    #[cfg(test)]
    fn did(&self, after: u64) -> Vec<Value> {
        let st = self.0 .0.lock().unwrap();
        st.did
            .iter()
            .filter(|d| d["seq"].as_u64().unwrap_or(0) > after)
            .cloned()
            .collect()
    }

    /// Each deed that is kept, the oldest first, for the record of the team.
    pub fn deeds(&self) -> Vec<Value> {
        let file = self.0 .0.lock().unwrap().file.clone();
        file.map(|f| {
            std::fs::read_to_string(f)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .collect()
        })
        .unwrap_or_default()
    }

    /// The lines of the talk: what the agents changed in the connected products (`lines`).
    pub fn act_lines(&self) -> Vec<Value> {
        lines(&self.0 .0.lock().unwrap().acts)
    }

}

/// The Dolton app asked the person to allow an agent in an app, and the person did not
/// answer while the call waited. It is no refusal: the question must wait for the person.
#[derive(Debug)]
pub struct Unanswered(pub String);

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unanswered {}

/// The address of a product's MCP server: https, or http on this computer.
pub fn address(url: &str) -> Result<String> {
    let url = url.trim();
    let rest = url
        .strip_prefix("https://")
        .or_else(|| {
            url.strip_prefix("http://").filter(|r| {
                let host = r.split(['/', ':', '?']).next().unwrap_or("");
                host == "localhost" || host == "127.0.0.1"
            })
        })
        .ok_or_else(|| {
            anyhow!("{url:?} is no address of an MCP server: it starts with https://")
        })?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty()
        || host.contains('@')
        || host.contains(char::is_whitespace)
        || url.len() > 2000
    {
        bail!("{url:?} is no address of an MCP server: give the whole address, such as https://mcp.example.com/mcp");
    }
    Ok(url.to_string())
}

/// The address of a website that shows as an app: https only, a name and no sign-in in it.
pub fn web_address(url: &str) -> Result<String> {
    let url = url.trim();
    let no = || {
        anyhow!(
            "{url:?} is no address of a website: give it whole, such as https://app.example.com"
        )
    };
    let u = url::Url::parse(url).map_err(|_| no())?;
    let host = u.host_str().unwrap_or("");
    if u.scheme() != "https"
        || !host.contains('.')
        || !u.username().is_empty()
        || u.password().is_some()
        || url.len() > 2000
    {
        return Err(no());
    }
    Ok(u.to_string())
}

/// The address of the repository of an app that the team built: https, a name, no
/// sign-in in it. A `.git` at its end and a `/` at its end go.
pub fn repo_address(url: &str) -> Result<String> {
    let whole = web_address(url).map_err(|_| {
        anyhow!("{:?} is no address of a repository: give it whole, such as https://github.com/acme/store", url.trim())
    })?;
    Ok(whole
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_website_is_https_with_a_name_and_no_sign_in() {
        assert_eq!(
            web_address(" https://app.instantly.ai/app/campaigns ").unwrap(),
            "https://app.instantly.ai/app/campaigns"
        );
        assert_eq!(
            web_address("https://sales.example.com").unwrap(),
            "https://sales.example.com/"
        );
        for bad in [
            "http://example.com",
            "https://localhost",
            "https://user:pw@example.com",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "example.com",
        ] {
            assert!(web_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_address_is_https_or_this_computer() {
        assert!(address("https://excalidraw.com").is_ok());
        assert!(address("http://localhost:3000/board").is_ok());
        assert!(address("http://example.com").is_err());
        assert!(address("javascript:alert(1)").is_err());
        assert!(address("https://user@evil.example").is_err());
        assert!(address("file:///etc/passwd").is_err());
    }

}

#[cfg(test)]
mod did_tests {
    use super::*;

    #[test]
    fn the_calls_of_a_day_are_counted_past_the_last_300_and_after_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let relay = Relay::kept(tmp.path());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        for _ in 0..(DID_MOST + 40) {
            relay.record(
                "t1",
                "Sales",
                &json!({"call": "list", "why": "a look"}),
                &Ok(json!({})),
                Duration::ZERO,
                &About::default(),
            );
        }
        relay.record(
            "t1",
            "ops",
            &json!({"call": "list"}),
            &Ok(json!({})),
            Duration::ZERO,
            &About::default(),
        );
        relay.count_read("t1", "sales");
        assert_eq!(
            relay.did(0).len(),
            DID_MOST,
            "the last calls only are in memory"
        );
        assert_eq!(relay.calls_since("t1", "sales", now - 60), DID_MOST + 41);
        assert_eq!(relay.calls_since("t1", "ops", now - 60), 1);
        assert_eq!(relay.calls_since("t2", "sales", now - 60), 0);
        assert_eq!(relay.calls_since("t1", "sales", now + 60), 0);
        // the service starts again: the count of the day is read from the record
        let again = Relay::kept(tmp.path());
        assert_eq!(again.calls_since("t1", "sales", now - 60), DID_MOST + 40);
    }

    #[test]
    fn a_deed_keeps_who_what_why_and_the_address_of_the_thing() {
        let relay = Relay::default();
        let op = json!({"call": "save_issue", "arguments": {}, "why": "file the bug"});
        let answer = json!({"content": [{"type": "text", "text": "{\"id\":\"ZAC-1\",\"url\":\"https://linear.app/acme/issue/ZAC-1/x\",\"n\":1}"}]});
        relay.record(
            "t3",
            "claude-code",
            &op,
            &Ok(answer),
            Duration::ZERO,
            &About::default(),
        );
        relay.record(
            "t3",
            "warren",
            &json!({"call": "list_teams", "why": "look"}),
            &Err(anyhow!("no")),
            Duration::ZERO,
            &About::default(),
        );
        // the list of tools is no deed
        relay.record(
            "t3",
            "warren",
            &json!({"tools": true}),
            &Ok(json!({})),
            Duration::ZERO,
            &About::default(),
        );
        let all = relay.did(0);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0]["agent"], "claude-code");
        assert_eq!(all[0]["tool"], "save_issue");
        assert_eq!(all[0]["why"], "file the bug");
        assert_eq!(all[0]["url"], "https://linear.app/acme/issue/ZAC-1/x");
        assert_eq!(all[0]["ok"], true);
        assert_eq!(
            (all[1]["ok"].clone(), all[1]["url"].clone()),
            (json!(false), Value::Null)
        );
        // only the new deeds after a number
        assert_eq!(relay.did(1).len(), 1);
        assert!(relay.did(2).is_empty());
    }

    #[test]
    fn an_address_and_the_words_of_a_product_keep_no_key() {
        let answer = json!({"url": "https://issues.example.test/lakeside/issue/ZAC-7?view=full&api_key=k1&X-Amz-Signature=abc#access_token=t"});
        assert_eq!(
            address_in(&answer).as_deref(),
            Some("https://issues.example.test/lakeside/issue/ZAC-7?view=full")
        );
        // an address that needs its query keeps it
        assert_eq!(
            address_in(&json!("see https://docs.example.test/page?id=42 now")).as_deref(),
            Some("https://docs.example.test/page?id=42")
        );
        assert_eq!(
            address_in(&json!("https://user:pw@issues.example.test/x")),
            None
        );
        assert_eq!(
            safe_words("Bearer sk_made_up_4f9a8b7c6d5e4f3a2b1c0d9e is not valid for ZAC-12."),
            "Bearer [removed] is not valid for ZAC-12."
        );
        // plain words stay, a long word too
        let plain = "The issue ZAC-12 was not found in the organization Lakeside.";
        assert_eq!(safe_words(plain), plain);
    }

    #[test]
    fn the_acts_of_one_piece_of_work_are_one_line() {
        let act = |at: u64, agent: &str, tab: &str, thread: &str| json!({"at": at, "agent": agent, "tab": tab, "thread": thread, "act": "Make an issue", "ok": true, "error": "", "url": null});
        let all = lines(&[
            // one conversation is one piece of work, however long it takes
            act(100, "builder", "t2", "ws#1"),
            act(90_000, "builder", "t2", "ws#1"),
            // another product, another agent and another conversation are other lines
            act(90_010, "builder", "t3", "ws#1"),
            act(90_020, "reviewer", "t2", "ws#1"),
            act(90_030, "builder", "t2", "ws#2"),
            // with no conversation: the acts that follow each other closely
            act(100_000, "builder", "t2", ""),
            act(100_000 + ONE_WORK_S, "builder", "t2", ""),
            act(100_001 + 3 * ONE_WORK_S, "builder", "t2", ""),
        ]);
        let counts: Vec<usize> = all
            .iter()
            .map(|l| l["items"].as_array().unwrap().len())
            .collect();
        assert_eq!(counts, [2, 1, 1, 1, 2, 1], "{all:?}");
        assert_eq!(all[0]["at"], 90_000);
    }

    #[test]
    fn a_call_that_the_product_refused_did_not_run_and_a_read_is_no_act() {
        let relay = Relay::default();
        let refused =
            json!({"isError": true, "content": [{"type": "text", "text": "The cycle is locked."}]});
        let changes = About {
            reads: Some(false),
            act: "Close cycle".into(),
            thread: "ws#1".into(),
        };
        let op = json!({"call": "close_cycle", "why": "the cycle ended"});
        relay.record("t2", "builder", &op, &Ok(refused), Duration::ZERO, &changes);
        let reads = About {
            reads: Some(true),
            ..Default::default()
        };
        relay.record(
            "t2",
            "builder",
            &json!({"call": "get_issue", "why": "look"}),
            &Ok(json!({})),
            Duration::ZERO,
            &reads,
        );
        let deed = &relay.did(0)[0];
        assert_eq!(
            (
                deed["ok"].clone(),
                deed["error"].clone(),
                deed["result"].clone()
            ),
            (json!(false), json!("The cycle is locked."), json!(""))
        );
        let all = relay.act_lines();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0]["items"][0]["act"], "Close cycle");
    }

    #[test]
    fn the_record_keeps_only_the_last_deeds() {
        let relay = Relay::default();
        for _ in 0..(DID_MOST + 5) {
            relay.record(
                "t2",
                "a",
                &json!({"call": "x", "why": "y"}),
                &Ok(json!({})),
                Duration::ZERO,
                &About::default(),
            );
        }
        let all = relay.did(0);
        assert_eq!(all.len(), DID_MOST);
        assert_eq!(all[0]["seq"], 6);
    }
}
