//! The claims of a team: what the team holds as true about its work, each with its date
//! and its source. This is the operating model (15 Nov 2026):
//!
//! 1. A claim is one sentence about one thing (`about`) of a project or of the team, with
//!    when it was stated, who stated it, and where it comes from (`source`). There is no
//!    claim without a source.
//! 2. A claim has one of three kinds. `said`: an agent's or a person's own word (what it
//!    did, what it thinks). `shown`: it was read in evidence (a record of an application,
//!    a pull request, a file, the notes of a meeting). `confirmed`: a person of the team
//!    confirmed it.
//! 3. The record only grows. A new claim about a thing does not change or remove an older
//!    one: the newest is the current one, and the others are its history (a date that
//!    moved two times shows as three claims).
//! 4. A claim can be evidence about another claim (`on`): it holds, or it does not hold
//!    (`holds`). While the newest claim about a thing says that an earlier one does not
//!    hold, the thing is "to check": that is shown first. It ends when someone states a
//!    newer claim (the one who said it corrects it, new evidence comes, or a person
//!    confirms).
//! 5. Who states: the agents of the team record claims as they work (Dolton has no
//!    model). Code states a `shown` claim only where it can check with no model (the
//!    state of a pull request). A person confirms or corrects, and a person's word is the
//!    strongest kind. A source that is silent says nothing: no claim is made from silence.
//!
//! It is kept simple on purpose (15 Nov 2026): no age of a claim and no grade of an agent.
//! A startup has few claims, and its people know which are old.
//!
//! One file, `.dolton-agent/claims.jsonl`, one claim on each line; only the service
//! writes it.

use crate::http::Http;
use anyhow::{bail, Result};
use dolton_core::collab::{ms_of_rfc3339, now_rfc3339};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

pub const FILE: &str = ".dolton-agent/claims.jsonl";
pub const ABOUT_MOST: usize = 80;
pub const SAYS_MOST: usize = 400;
pub const SOURCE_MOST: usize = 200;
/// The claims of one thing that a read gives: the newest ones.
const HISTORY_MOST: usize = 12;

/// The author of a claim that code made by a check.
pub const DOLTON: &str = "dolton";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Claim {
    /// `c1`, `c2`: the order in which the claims were stated.
    pub id: String,
    /// The project that it is about; empty: the whole team.
    #[serde(default)]
    pub project: String,
    /// The thing, in a few words: "launch date", "price table on /prices".
    pub about: String,
    /// The sentence.
    pub says: String,
    /// `said`, `shown` or `confirmed`.
    pub kind: String,
    /// Who stated it: an agent, a person, or `dolton` for a check by code.
    pub by: String,
    /// `agent`, `person` or `dolton`.
    pub by_kind: String,
    /// Where it comes from, in words: "pull request 41", "notes of the meeting of 14 Nov".
    pub source: String,
    /// The address of the evidence on the web, when it has one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub link: String,
    /// The claim that this one is evidence about, and whether that claim holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<bool>,
    /// When it was stated (RFC 3339). For a claim from a read of a tool's page (`New::from`):
    /// when the page was read, because the claim was true at that time.
    pub at: String,
}

/// What someone states. The service adds the id, the author and the time.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct New {
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub says: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub link: String,
    /// An agent read it in evidence (`shown`); else it is its own word (`said`).
    #[serde(default)]
    pub shown: bool,
    #[serde(default)]
    pub on: Option<String>,
    #[serde(default)]
    pub holds: Option<bool>,
    /// An agent states it from the page of an application that it read through Dolton (the
    /// id or the title of the application): the claim keeps the address of the page as its
    /// source and the time of the agent's last read as its date (`crate::page_read`).
    #[serde(default)]
    pub from: String,
}

/// Who states a claim.
pub enum By<'a> {
    Agent(&'a str),
    Person(&'a str),
    /// A check by code, with no model.
    Dolton,
}

pub fn all(dir: &Path) -> Vec<Claim> {
    std::fs::read_to_string(dir.join(FILE))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// The key of a thing: its project and its name, with no difference of case or spaces.
fn key(project: &str, about: &str) -> (String, String) {
    let tidy = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    (tidy(project), tidy(about))
}

fn short(s: &str, most: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= most {
        s
    } else {
        format!("{}…", s.chars().take(most - 1).collect::<String>())
    }
}

/// Someone states a claim. The claim as it is kept.
pub fn state(h: &Http, by: By, new: &New) -> Result<Claim> {
    let ws = h.load()?;
    let _held = h.cards.lock().unwrap();
    let claims = all(&h.dir);
    // evidence about a claim is about the same thing as that claim
    let target = match new.on.as_deref().map(str::trim).filter(|o| !o.is_empty()) {
        Some(id) => Some(claims.iter().find(|c| c.id == id).ok_or_else(|| {
            anyhow::anyhow!("no claim {id:?}: claim with no words lists the claims with their ids")
        })?),
        None => None,
    };
    if target.is_some() && new.holds.is_none() {
        bail!("with on, give holds: true when your evidence agrees with that claim, false when it does not");
    }
    let (project, about) = match target {
        Some(t) => (t.project.clone(), t.about.clone()),
        None => {
            let project = match new.project.trim() {
                "" => String::new(),
                p => crate::talk::project_named(&ws, p)?,
            };
            (
                project,
                new.about.split_whitespace().collect::<Vec<_>>().join(" "),
            )
        }
    };
    let says = new.says.trim();
    // a claim from a read of a page: the read gives the source and the date
    let read = match (&by, new.from.trim()) {
        (_, "") => None,
        (By::Agent(a), from) => Some(crate::page_read::of_claim(h, a, from)?),
        _ => bail!("only an agent states a claim from its read of a page (from)"),
    };
    let source = match &read {
        Some((title, r)) => short(&format!("{title}: {}", r.url), SOURCE_MOST),
        None => new.source.trim().to_string(),
    };
    let source = source.as_str();
    if about.is_empty() || says.is_empty() {
        bail!("give about (the thing, in a few words) and says (one sentence about it)");
    }
    if source.is_empty() {
        bail!("give source: where this comes from (a pull request, a record of an application, a file, the notes of a meeting, or your own work in a conversation). There is no claim without a source.");
    }
    for (name, text, most) in [
        ("about", about.as_str(), ABOUT_MOST),
        ("says", says, SAYS_MOST),
        ("source", source, SOURCE_MOST),
    ] {
        let n = text.chars().count();
        if n > most {
            bail!("{name} has {n} characters, and {most} is the most: a claim is one sentence about one thing");
        }
    }
    let (kind, who, by_kind) = match by {
        By::Agent(a) => {
            ws.agent(a)?;
            (
                if new.shown || target.is_some() || read.is_some() {
                    "shown"
                } else {
                    "said"
                },
                a,
                "agent",
            )
        }
        By::Person(p) => ("confirmed", p, "person"),
        By::Dolton => ("shown", DOLTON, "dolton"),
    };
    let claim = Claim {
        id: format!("c{}", claims.len() + 1),
        project,
        about,
        says: says.to_string(),
        kind: kind.to_string(),
        by: who.to_string(),
        by_kind: by_kind.to_string(),
        source: source.to_string(),
        link: match &read {
            Some((_, r)) => r.url.clone(),
            None => new.link.trim().to_string(),
        },
        on: target.map(|t| t.id.clone()),
        holds: target.and(new.holds),
        at: match &read {
            Some((_, r)) => r.at.clone(),
            None => now_rfc3339(),
        },
    };
    // a check that finds what the last check found adds nothing
    let (p, a) = key(&claim.project, &claim.about);
    if let Some(last) = claims
        .iter()
        .rev()
        .find(|c| key(&c.project, &c.about) == (p.clone(), a.clone()))
    {
        if last.by == claim.by
            && last.says == claim.says
            && last.on == claim.on
            && last.holds == claim.holds
            // (a later read that shows the same is new evidence: its date is kept)
            && (read.is_none() || last.at == claim.at)
        {
            return Ok(last.clone());
        }
    }
    let file = h.dir.join(FILE);
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)?;
    writeln!(out, "{}", serde_json::to_string(&claim)?)?;
    drop(out);
    write_page(&h.dir);
    Ok(claim)
}

/// When a claim was stated, in milliseconds.
fn at(c: &Claim) -> Option<u64> {
    ms_of_rfc3339(&c.at)
}

/// The time now, in milliseconds.
pub fn now_ms() -> u64 {
    ms_of_rfc3339(&now_rfc3339()).unwrap_or(0)
}

const DAY_MS: u64 = 86_400_000;

/// One thing with its claims: the current one, its history, and what a person looks at
/// first (it is to check, or it is old).
pub fn things(claims: &[Claim], project: Option<&str>) -> Vec<Value> {
    let mut by_thing: BTreeMap<(String, String), Vec<&Claim>> = BTreeMap::new();
    for c in claims {
        by_thing
            .entry(key(&c.project, &c.about))
            .or_default()
            .push(c);
    }
    let wanted = project.map(|p| key(p, "").0);
    let mut out: Vec<(bool, String, Value)> = by_thing
        .into_iter()
        .filter(|((p, _), _)| wanted.as_ref().is_none_or(|w| w == p))
        .map(|(_, list)| {
            let current = *list.last().expect("a thing has a claim");
            // the newest claim says that an earlier one does not hold
            let against = (current.holds == Some(false))
                .then(|| {
                    current
                        .on
                        .as_ref()
                        .and_then(|id| list.iter().find(|c| &c.id == id))
                })
                .flatten();
            // what it said before, when the words changed: a date that moved, a state that changed
            let was = list
                .iter()
                .rev()
                .skip(1)
                .find(|c| c.says != current.says && c.on.is_none())
                .filter(|_| current.on.is_none());
            let history: Vec<&Claim> = list.iter().rev().take(HISTORY_MOST).copied().collect();
            (
                against.is_some(),
                current.at.clone(),
                json!({
                    "project": current.project, "about": current.about, "current": current,
                    "to_check": against.is_some(), "against": against,
                    "was": was, "count": list.len(), "history": history,
                }),
            )
        })
        .collect();
    // what is to check first, then the newest
    out.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    out.into_iter().map(|t| t.2).collect()
}

/// The day of a claim in words ("15 Nov"), in UTC.
fn day(c: &Claim) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let Some(ms) = at(c) else {
        return String::new();
    };
    // the civil date of a day number (Howard Hinnant's algorithm)
    let z = (ms / DAY_MS) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let _ = era;
    format!("{d} {}", MONTHS[(m - 1) as usize])
}

/// One thing in one line for an agent.
fn line(t: &Value) -> String {
    let c: Claim = serde_json::from_value(t["current"].clone()).expect("a claim");
    let place = if c.project.is_empty() {
        String::new()
    } else {
        format!("[{}] ", c.project)
    };
    let mut s = format!(
        "- {} {place}{}: {} ({} by {}, {}; source: {})",
        c.id,
        c.about,
        short(&c.says, 400),
        c.kind,
        c.by,
        day(&c),
        short(&c.source, 160)
    );
    if let Ok(a) = serde_json::from_value::<Claim>(t["against"].clone()) {
        s.push_str(&format!(
            ". TO CHECK: this says that {} of {} does not hold (“{}”)",
            a.id,
            a.by,
            short(&a.says, 80)
        ));
    } else if let Ok(w) = serde_json::from_value::<Claim>(t["was"].clone()) {
        s.push_str(&format!(". Before: “{}” ({})", short(&w.says, 60), day(&w)));
    }
    s
}

/// The page of the team's shared notes that holds the claims in words. Each agent reads
/// the notes with `memory`, so each agent can read the claims there: also an agent whose
/// program keeps an old list of tools and so has no tool `claim` (found on 15 Nov 2026 in
/// the first test with a Grok bot). Dolton writes the page again at each new claim.
pub const PAGE: &str = "CLAIMS.md";

/// Writes the page of the claims (`PAGE`) into the team's shared notes.
pub fn write_page(dir: &Path) {
    let list = things(&all(dir), None);
    if list.is_empty() {
        return;
    }
    let notes = dir.join("memory");
    let text = format!(
        "# Claims\n\nWhat the team holds as true now: one sentence about one thing, with who said it, when, and its source. Dolton writes this page from the claims of the team. Do not edit it.\n\n{}\n",
        list.iter().map(line).collect::<Vec<_>>().join("\n")
    );
    if std::fs::create_dir_all(&notes).is_ok() {
        let _ = std::fs::write(notes.join(PAGE), text);
    }
}

/// The claims in words for an agent: of one project, or of the whole team.
pub fn words(dir: &Path, project: Option<&str>, most: usize) -> String {
    let list = things(&all(dir), project);
    if list.is_empty() {
        return "The team holds no claim yet.".into();
    }
    let mut out: Vec<String> = list.iter().take(most).map(line).collect();
    if list.len() > most {
        out.push(format!(
            "({} more: claim with project gives the claims of one project.)",
            list.len() - most
        ));
    }
    out.join("\n")
}

/// The claims for the start of an agent's session, or nothing when the team has none.
pub fn start_words(dir: &Path) -> Option<String> {
    let list = things(&all(dir), None);
    (!list.is_empty()).then(|| {
        format!(
            "What the team holds as true now (claims, each with its source; what is to check is first{}):\n{}\nWhen your evidence does not agree with one of these, write what you found into the drive of the team (files), with its source, and tell the agent that stated it.",
            if list.len() > 6 {
                format!("; these are 6 of {}: /drive/notes/claims.md has all", list.len())
            } else {
                String::new()
            },
            list.iter().take(6).map(line).collect::<Vec<_>>().join("\n")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claim(id: &str, about: &str, says: &str, kind: &str, by: &str, days_ago: i64) -> Claim {
        Claim {
            id: id.into(),
            project: "shop".into(),
            about: about.into(),
            says: says.into(),
            kind: kind.into(),
            by: by.into(),
            by_kind: if by == DOLTON {
                "dolton"
            } else if kind == "confirmed" {
                "person"
            } else {
                "agent"
            }
            .into(),
            source: "a source".into(),
            link: String::new(),
            on: None,
            holds: None,
            at: dolton_core::collab::rfc3339_ms(now_ms() - days_ago as u64 * DAY_MS),
        }
    }

    #[test]
    fn the_newest_claim_of_a_thing_is_current_and_the_others_are_its_history() {
        let list = vec![
            claim("c1", "Launch date", "1 Dec", "said", "chief", 12),
            claim("c2", "launch  date", "15 Dec", "shown", "chief", 1),
            claim("c3", "price table", "done", "said", "builder", 0),
        ];
        let t = things(&list, Some("Shop"));
        assert_eq!(t.len(), 2);
        let launch = t.iter().find(|t| t["current"]["id"] == "c2").unwrap();
        assert_eq!(launch["count"], 2);
        assert_eq!(launch["was"]["says"], "1 Dec");
        assert_eq!(launch["to_check"], false);
        // another project has none of them
        assert!(things(&list, Some("other")).is_empty());
    }

    #[test]
    fn a_thing_is_to_check_while_the_last_word_says_that_a_claim_does_not_hold() {
        let mut list = vec![claim("c1", "price table", "done", "said", "builder", 2)];
        let mut check = claim(
            "c2",
            "price table",
            "pull request 41 is open, not merged",
            "shown",
            DOLTON,
            1,
        );
        check.on = Some("c1".into());
        check.holds = Some(false);
        list.push(check);
        let t = things(&list, None);
        assert_eq!(t[0]["to_check"], true);
        assert_eq!(t[0]["against"]["id"], "c1");
        // the evidence changes: the pull request is merged, and the claim holds
        let mut merged = claim(
            "c3",
            "price table",
            "pull request 41 is merged",
            "shown",
            DOLTON,
            0,
        );
        merged.on = Some("c1".into());
        merged.holds = Some(true);
        list.push(merged);
        let t = things(&list, None);
        assert_eq!(t[0]["to_check"], false);
    }

    #[test]
    fn the_day_of_a_claim_is_read_in_words() {
        let mut c = claim("c1", "x", "y", "said", "a", 0);
        c.at = "2026-11-15T10:00:00.000Z".into();
        assert_eq!(day(&c), "15 Nov");
        c.at = "2024-02-29T23:59:59.000Z".into();
        assert_eq!(day(&c), "29 Feb");
        c.at = "2027-01-01T00:00:00.000Z".into();
        assert_eq!(day(&c), "1 Jan");
    }
}
