//! A read of the page of a tool shows its age (18 Nov 2026).
//!
//! A person changes a thing in their tool, in their own browser, and no agent knows until
//! it reads the page again. So each read that Dolton gives an agent carries when it was
//! made and from which address, and Dolton keeps no copy of a page: each read loads the
//! page anew in the person's Dolton app (`crate::connector`).
//!
//! Dolton keeps one thing of a read, the last one of each agent in each application: its
//! time and its address, never its content (`READS`). A claim that the agent states from
//! the tool takes its source and its date from it (`crate::claims`, `from`).
//!
//! A page that asks for a sign-in is not read: the agent gets a refusal that says so. The
//! person's Dolton app says the status of the page and if it has a field for a password;
//! the rule is here.

use crate::http::Http;
use crate::workspace::Tab;
use anyhow::{anyhow, bail, Result};
use dolton_core::collab::now_rfc3339;
use serde_json::{json, Value};

/// The last read of each agent in each application: `{tab: {agent: {at, url}}}`. Only the
/// service writes it.
pub const READS: &str = ".dolton-agent/page-reads.json";

/// The last read of an agent in an application.
#[derive(Debug, PartialEq)]
pub struct Read {
    /// When it was made (RFC 3339).
    pub at: String,
    /// The address that was read.
    pub url: String,
}

fn kept(h: &Http) -> Value {
    std::fs::read_to_string(h.dir.join(READS))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

fn keep(h: &Http, change: impl FnOnce(&mut Value)) -> Result<()> {
    let _held = h.cards.lock().unwrap();
    let mut all = kept(h);
    change(&mut all);
    let file = h.dir.join(READS);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(&all)?)?;
    std::fs::rename(&tmp, &file)?;
    Ok(())
}

/// The last read of this agent in this application, when it made one.
pub fn last(h: &Http, tab: &str, agent: &str) -> Option<Read> {
    let all = kept(h);
    let read = &all[tab][agent.to_lowercase()];
    Some(Read {
        at: read["at"].as_str()?.to_string(),
        url: read["url"].as_str()?.to_string(),
    })
}

/// An application left the team: its reads go with it, because a later application may
/// get the same id.
pub fn forget(h: &Http, tab: &str) {
    let _ = keep(h, |all| {
        if let Some(o) = all.as_object_mut() {
            o.remove(tab);
        }
    });
}

/// The address with no query and no fragment, for a comparison.
fn place(url: &str) -> String {
    url.split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/')
        .to_lowercase()
}

/// Why the page cannot be read now, when it asks for a sign-in: the page answered 401 or
/// 403, or it sent the browser on to a page with a field for a password.
fn asks_sign_in(tab: &Tab, page: &Value) -> bool {
    let status = page["status"].as_u64().unwrap_or(0);
    let sent_on = place(page["url"].as_str().unwrap_or("")) != place(&tab.web);
    matches!(status, 401 | 403) || (page["password"] == true && sent_on)
}

/// What the person's Dolton app read of a page, as the answer of `read_page` for an
/// agent: first when it was read and from where, then the content between the marks that
/// say that it is data. A page that asks for a sign-in, or that did not load, is refused.
pub fn answer(h: &Http, tab: &Tab, agent: &str, raw: &Value) -> Result<Value> {
    if raw["isError"] == true {
        return Ok(raw.clone());
    }
    let page: Value = raw["content"][0]["text"]
        .as_str()
        .and_then(|t| serde_json::from_str(t).ok())
        .unwrap_or(Value::Null);
    let url = page["url"].as_str().unwrap_or("");
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!(
            "Nothing was read: the page of \"{}\" did not load in the person's Dolton app now. Dolton keeps no copy of a page, so there is no earlier content to give. Try again later.",
            tab.title
        );
    }
    if asks_sign_in(tab, &page) {
        let who = if crate::applications::with_sign_in(tab) {
            format!(
                "The sign-in of the person in Dolton ended, or the person did not sign in there yet. Ask the person to open \"{}\" under Applications, to press Open and to sign in.",
                tab.title
            )
        } else {
            format!(
                "An agent connected this page, so Dolton reads it with no sign-in of the person. The person can turn their sign-in on on the page of \"{}\" under Applications.",
                tab.title
            )
        };
        bail!(
            "Nothing was read: \"{}\" asks for a sign-in now ({url}). {who} Dolton keeps no copy of a page, so there is no earlier content to give.",
            tab.title
        );
    }
    let at = now_rfc3339();
    let mut answer = crate::connector::web_answer(raw);
    let content = answer["content"][0]["text"].as_str().unwrap_or("");
    answer["content"][0]["text"] = json!(format!(
        "Read at {at} from {url}. This is what the page showed at that time: the person can change it at any time, so read it again before you act on it later. For a claim from it, give claim the input from: \"{}\".\n{content}",
        tab.title
    ));
    keep(h, |all| {
        all[&tab.id][agent.to_lowercase()] = json!({"at": at, "url": url});
    })?;
    Ok(answer)
}

/// The read that a claim of an agent comes from (`from`: the id or the title of the
/// application): the application's title, and the agent's last read of its page.
pub fn of_claim(h: &Http, agent: &str, from: &str) -> Result<(String, Read)> {
    let ws = h.load()?;
    let tab = ws
        .tabs
        .iter()
        .find(|t| t.id == from || t.title.eq_ignore_ascii_case(from))
        .ok_or_else(|| {
            anyhow!("no application {from:?}: your start text lists the applications")
        })?;
    let read = last(h, &tab.id, agent).ok_or_else(|| {
        anyhow!(
            "You did not read the page of \"{}\" yet. Read it first (app with tool read_page), then state the claim with from.",
            tab.title
        )
    })?;
    Ok((tab.title.clone(), read))
}
