//! The frame: teams, people, agents, tokens and calls in SurrealDB. The
//! admin commands and the gateway's lookups both go through here.

use crate::db::Db;
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ring::rand::SecureRandom;
use serde_json::{json, Value};

/// The start of every token, so that a token in a log or a paste is easy to spot.
pub const TOKEN_PREFIX: &str = "dolton_";
/// How long a person's session lasts.
pub const SESSION_DAYS: u64 = 30;
/// The length of the words of a refusal in the call log.
pub const WORDS_MAX: usize = 500;

/// A new random secret: 32 bytes as base64url.
fn random() -> String {
    let mut b = [0u8; 32];
    ring::rand::SystemRandom::new()
        .fill(&mut b)
        .expect("random bytes from the system");
    B64.encode(b)
}

/// A new token (`dolton_` + 43 characters).
pub fn new_token() -> String {
    format!("{TOKEN_PREFIX}{}", random())
}

/// The SHA-256 of a token or a code, as hex: the only form the frame keeps.
pub fn hash(secret: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, secret.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A team id: the `ws` of the passes and the team machine's DOLTON_TEAM
/// (as in `scripts/team-machine.sh`).
pub fn check_team_id(id: &str) -> Result<()> {
    let b = id.as_bytes();
    let ok = (1..=40).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
    if !ok {
        bail!("the team id {id:?} must be 1 to 40 of a-z, 0-9 and '-', and start with a letter or a digit");
    }
    Ok(())
}

fn check_person(id: &str) -> Result<()> {
    dolton_core::pass::check_id("person id", id).map_err(anyhow::Error::msg)
}

fn check_agent(name: &str) -> Result<()> {
    dolton_core::pass::check_id("agent name", name).map_err(anyhow::Error::msg)?;
    if name == "any-agent" {
        bail!("the agent name \"any-agent\" is kept for a message to any connected agent");
    }
    Ok(())
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// The frame answers to the gateway's user and has its tables.
pub async fn ready(db: &Db) -> Result<()> {
    let info = db.last("INFO FOR DB", json!({})).await?;
    for table in [
        "team",
        "person",
        "member",
        "agent",
        "token",
        "enter_code",
        "invite",
        "call",
        "wake",
    ] {
        if info["tables"][table].is_null() {
            bail!(
                "the frame has no table {table}: run `dolton-gateway schema apply` (as root) first"
            );
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- lookups

/// Who a token is for, as the frame says.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    /// The id of the token row (not the token).
    pub token_id: String,
    /// `agent` or `person`.
    pub kind: String,
    pub team: String,
    pub upstream: String,
    /// The agent's name, or the person's id.
    pub name: String,
    /// The agent's role sentence; for a person, their role in the team (`owner`, `member`).
    pub role: String,
    /// The name people read: the person's name; the agent's name.
    pub display: String,
    /// The team's name, as the frame keeps it (the one source of it).
    pub team_name: String,
    /// The program of the agent, as its owner said it (`VENDORS`); empty for a person.
    pub vendor: String,
    /// The person that an agent works for: the id, and the name people read. Empty for
    /// a person's own session.
    pub owner: String,
    pub owner_name: String,
    /// An agent that its person took out of every workspace: connected, in no team.
    pub out: bool,
}

/// The answer of the frame for a token.
#[derive(Clone, Debug, PartialEq)]
pub enum Lookup {
    Found(Identity),
    Unknown,
    Revoked(String),
    Expired,
}

pub async fn lookup(db: &Db, token: &str) -> Result<Lookup> {
    if !token.starts_with(TOKEN_PREFIX) || token.len() != TOKEN_PREFIX.len() + 43 {
        return Ok(Lookup::Unknown);
    }
    let rows = db
        .last(
            "SELECT record::id(id) AS id, kind, revoked, \
             (expires != NONE AND expires < time::now()) AS expired, \
             record::id(team) AS team, team.upstream AS upstream, team.name AS team_name, \
             agent.name AS agent, agent.role AS role, agent.vendor AS vendor, agent.out AS out, \
             record::id(person) AS person, person.name AS person_name, \
             (SELECT VALUE role FROM member WHERE team = $parent.team AND person = $parent.person)[0] AS member_role, \
             <string> (agent.person ?? '') AS owner, agent.person.name AS owner_name \
             FROM token WHERE hash = $hash LIMIT 1",
            json!({"hash": hash(token)}),
        )
        .await?;
    let Some(t) = rows.as_array().and_then(|r| r.first()) else {
        return Ok(Lookup::Unknown);
    };
    if !t["revoked"].is_null() {
        return Ok(Lookup::Revoked(text(&t["revoked"])));
    }
    if t["expired"] == true {
        return Ok(Lookup::Expired);
    }
    let kind = text(&t["kind"]);
    let kind_is_agent = kind == "agent";
    let upstream = text(&t["upstream"]);
    if upstream.is_empty() {
        // the team of the token is gone
        return Ok(Lookup::Unknown);
    }
    let (name, role, display) = if kind == "agent" {
        let name = text(&t["agent"]);
        if name.is_empty() {
            return Ok(Lookup::Unknown);
        }
        (name.clone(), text(&t["role"]), name)
    } else {
        let id = text(&t["person"]);
        let display = match text(&t["person_name"]) {
            n if n.is_empty() => id.clone(),
            n => n,
        };
        (id, text(&t["member_role"]), display)
    };
    Ok(Lookup::Found(Identity {
        token_id: text(&t["id"]),
        kind,
        team: text(&t["team"]),
        upstream,
        name,
        role,
        display,
        team_name: text(&t["team_name"]),
        vendor: text(&t["vendor"]),
        owner: if kind_is_agent {
            // the record id in words (`person:yara`): the id is what follows the table
            text(&t["owner"])
                .trim_start_matches("person:")
                .trim_matches(['`', '⟨', '⟩'])
                .to_string()
        } else {
            String::new()
        },
        owner_name: if kind_is_agent {
            text(&t["owner_name"])
        } else {
            String::new()
        },
        out: t["out"] == true,
    }))
}

/// The address of one team's machine; None: no such team.
pub async fn team_upstream(db: &Db, team: &str) -> Result<Option<String>> {
    if dolton_core::pass::check_id("team", team).is_err() {
        return Ok(None);
    }
    let r = db
        .last(
            "SELECT VALUE upstream FROM type::record('team', $team)",
            json!({"team": team}),
        )
        .await?;
    Ok(r.as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .filter(|u| !u.is_empty())
        .map(str::to_string))
}

/// The team machine that serves the engine's shared files to a request
/// with no identity (`dolton_core::pass::is_shared_file`): the team of
/// `team` (DOLTON_GATEWAY_ASSET_TEAM), else the only team of the frame.
/// Every team of a build serves the same files.
pub async fn asset_upstream(db: &Db, team: Option<&str>) -> Result<Option<String>> {
    let rows = match team {
        Some(t) => {
            db.last(
                "SELECT VALUE upstream FROM type::record('team', $team)",
                json!({"team": t}),
            )
            .await?
        }
        None => {
            db.last("SELECT VALUE upstream FROM team LIMIT 2", json!({}))
                .await?
        }
    };
    Ok(match rows.as_array().map(Vec::as_slice) {
        Some([one]) => one.as_str().map(str::to_string),
        _ => None,
    })
}

/// Mark a token as used now.
pub async fn touch(db: &Db, token_id: &str) -> Result<()> {
    db.last(
        "UPDATE type::record('token', $id) SET last_used = time::now() RETURN NONE",
        json!({"id": token_id}),
    )
    .await?;
    Ok(())
}

/// A person's new session, from a one-time code.
#[derive(Clone, Debug)]
pub struct Entered {
    /// The session token (kind person): a cookie in a browser, a Bearer in an app.
    pub token: String,
    pub person: String,
    pub team: String,
}

/// Swap a one-time code for a new session token of its person. The code
/// works once, before it expires.
pub async fn enter(db: &Db, code: &str) -> Result<Option<Entered>> {
    let rows = db
        .last(
            "UPDATE enter_code SET used = time::now() \
             WHERE hash = $hash AND used = NONE AND expires > time::now() \
             RETURN record::id(person) AS person, record::id(team) AS team",
            json!({"hash": hash(code)}),
        )
        .await?;
    let Some(r) = rows.as_array().and_then(|r| r.first()) else {
        return Ok(None);
    };
    let (person, team) = (text(&r["person"]), text(&r["team"]));
    let token = new_token();
    db.last(
        "CREATE token SET hash = $hash, kind = 'person', \
         team = type::record('team', $team), person = type::record('person', $person), \
         expires = time::now() + type::duration($days) RETURN NONE",
        json!({"hash": hash(&token), "team": team, "person": person, "days": format!("{SESSION_DAYS}d")}),
    )
    .await?;
    Ok(Some(Entered {
        token,
        person,
        team,
    }))
}

/// The workspaces of a person: the id and the name of each team that the person is a
/// member of, the oldest first.
pub async fn teams_of(db: &Db, person: &str) -> Result<Vec<(String, String)>> {
    let rows = db
        .last(
            "SELECT record::id(team) AS team, team.name AS name, created FROM member \
             WHERE person = type::record('person', $person) ORDER BY created",
            json!({"person": person}),
        )
        .await?;
    Ok(rows
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| (text(&r["team"]), text(&r["name"])))
        .collect())
}

/// A new session of a person in another team of theirs (the person changes the
/// workspace in their app). None: the person is no member of that team.
pub async fn session_in(db: &Db, person: &str, team: &str) -> Result<Option<String>> {
    let rows = db
        .last(
            "SELECT record::id(team) AS team FROM member \
             WHERE person = type::record('person', $person) AND team = type::record('team', $team) LIMIT 1",
            json!({"person": person, "team": team}),
        )
        .await?;
    if rows.as_array().is_none_or(|r| r.is_empty()) {
        return Ok(None);
    }
    let token = new_token();
    db.last(
        "CREATE token SET hash = $hash, kind = 'person', \
         team = type::record('team', $team), person = type::record('person', $person), \
         expires = time::now() + type::duration($days) RETURN NONE",
        json!({"hash": hash(&token), "team": team, "person": person, "days": format!("{SESSION_DAYS}d")}),
    )
    .await?;
    Ok(Some(token))
}

/// One call of work through the gateway.
#[derive(Clone, Debug)]
pub struct Call {
    pub team: String,
    pub who_kind: String,
    pub who: String,
    pub what: String,
    /// `ok`, `refused` or `error`.
    pub outcome: String,
    pub words: Option<String>,
    pub status: u16,
    pub ms: u64,
}

pub async fn record(db: &Db, c: &Call) -> Result<()> {
    let words: Option<String> = c
        .words
        .as_deref()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(|w| w.chars().take(WORDS_MAX).collect());
    let set_words = if words.is_some() {
        ", words = $words"
    } else {
        ""
    };
    db.last(
        &format!(
            "CREATE call SET team = type::record('team', $team), who_kind = $who_kind, who = $who, \
             what = $what, outcome = $outcome, status = <int> $status, ms = <int> $ms{set_words} RETURN NONE"
        ),
        json!({"team": c.team, "who_kind": c.who_kind, "who": c.who, "what": c.what,
               "outcome": c.outcome, "status": c.status, "ms": c.ms, "words": words}),
    )
    .await?;
    Ok(())
}

// ---------------------------------------------------------------- admin

async fn team_exists(db: &Db, team: &str) -> Result<()> {
    check_team_id(team)?;
    let r = db
        .last(
            "SELECT VALUE name FROM type::record('team', $team)",
            json!({"team": team}),
        )
        .await?;
    if r.as_array().is_none_or(|a| a.is_empty()) {
        bail!("there is no team {team:?}: add it with `dolton-gateway team add {team} --name <name> --upstream <address>`");
    }
    Ok(())
}

pub async fn team_add(db: &Db, id: &str, name: &str, upstream: &str) -> Result<()> {
    check_team_id(id)?;
    if name.trim().is_empty() {
        bail!("--name: the team's name as people read it");
    }
    let up = upstream.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(up).with_context(|| {
        format!("--upstream {up:?} is not an address such as http://127.0.0.1:8088")
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("--upstream {up:?} must be an http:// or https:// address of the team's machine");
    }
    if url.path() != "/" || url.query().is_some() {
        bail!("--upstream {up:?} is the team machine's address only, with no path");
    }
    let r = db
        .query(
            "CREATE type::record('team', $id) SET name = $name, upstream = $up RETURN NONE",
            json!({"id": id, "name": name.trim(), "up": up}),
        )
        .await;
    if let Err(e) = r {
        if format!("{e:#}").contains("already exists") {
            bail!("the team {id:?} exists already");
        }
        return Err(e);
    }
    Ok(())
}

/// A person (made if new) and their membership of a team.
pub async fn person_add(db: &Db, id: &str, name: &str, team: &str, role: &str) -> Result<()> {
    check_person(id)?;
    team_exists(db, team).await?;
    if !["owner", "member"].contains(&role) {
        bail!("--role: owner or member");
    }
    let r = db
        .last(
            "SELECT VALUE name FROM type::record('person', $id)",
            json!({"id": id}),
        )
        .await?;
    match r.as_array().and_then(|a| a.first()) {
        Some(old) if !name.trim().is_empty() && old.as_str() != Some(name.trim()) => {
            bail!("the person {id:?} exists already, as {old}: leave out --name, or give the same name")
        }
        Some(_) => {}
        None => {
            if name.trim().is_empty() {
                bail!("--name: the person's name as people read it");
            }
            db.last(
                "CREATE type::record('person', $id) SET name = $name RETURN NONE",
                json!({"id": id, "name": name.trim()}),
            )
            .await?;
        }
    }
    let r = db
        .query(
            "CREATE member SET person = type::record('person', $id), team = type::record('team', $team), role = $role RETURN NONE",
            json!({"id": id, "team": team, "role": role}),
        )
        .await;
    if let Err(e) = r {
        if format!("{e:#}").contains("already contains") {
            bail!("{id:?} is in the team {team:?} already");
        }
        return Err(e);
    }
    Ok(())
}

async fn agent_token(db: &Db, team: &str, agent: &str) -> Result<String> {
    Ok(agent_token_for(db, team, agent, None).await?.0)
}

/// A new token of an agent, with its purpose (`None`: the pasted one;
/// `local`: one computer's wake). The token and the id of its row.
async fn agent_token_for(
    db: &Db,
    team: &str,
    agent: &str,
    purpose: Option<&str>,
) -> Result<(String, String)> {
    let token = new_token();
    let set_purpose = if purpose.is_some() {
        ", purpose = $purpose"
    } else {
        ""
    };
    let r = db
        .last(
            &format!("LET $a = (SELECT id, person FROM agent WHERE team = type::record('team', $team) AND name = $name)[0]; \
             IF $a = NONE {{ RETURN NONE }} ELSE {{ \
               RETURN (CREATE token SET hash = $hash, kind = 'agent', team = type::record('team', $team), \
                 agent = $a.id, person = $a.person{set_purpose} RETURN VALUE record::id(id))[0] }}"),
            json!({"team": team, "name": agent, "hash": hash(&token), "purpose": purpose}),
        )
        .await?;
    if let Some(id) = r.as_str() {
        return Ok((token, id.to_string()));
    }
    {
        bail!("the team {team:?} has no agent {agent:?}: add it with `dolton-gateway agent add {agent} --team {team} --role <sentence> --person <id>`");
    }
}

/// The programs an agent can be: what the owner's app shows and how it wakes.
pub const VENDORS: [&str; 5] = ["claude-code", "grok-bot", "codex", "cursor", "other"];

/// An agent of a team, working for a person of it, of a vendor (`VENDORS`).
/// Returns its first token.
pub async fn agent_add(
    db: &Db,
    team: &str,
    name: &str,
    role: &str,
    person: &str,
    vendor: &str,
) -> Result<String> {
    check_agent(name)?;
    check_person(person)?;
    if !VENDORS.contains(&vendor) {
        bail!(
            "the kind of an agent is claude-code, grok-bot, codex, cursor or other, not {vendor:?}"
        );
    }
    team_exists(db, team).await?;
    let m = db
        .last(
            "SELECT VALUE role FROM member WHERE team = type::record('team', $team) AND person = type::record('person', $person)",
            json!({"team": team, "person": person}),
        )
        .await?;
    if m.as_array().is_none_or(|a| a.is_empty()) {
        bail!("{person:?} is not in the team {team:?}: add them with `dolton-gateway person add {person} --name <name> --team {team}`");
    }
    let r = db
        .query(
            "CREATE agent SET name = $name, role = $role, vendor = $vendor, person = type::record('person', $person), team = type::record('team', $team) RETURN NONE",
            json!({"team": team, "name": name, "role": role.trim(), "person": person, "vendor": vendor}),
        )
        .await;
    if let Err(e) = r {
        if format!("{e:#}").contains("already contains") {
            bail!("the team {team:?} has an agent {name:?} already: give it a new token with `dolton-gateway token new --team {team} --agent {name}`");
        }
        return Err(e);
    }
    agent_token(db, team, name).await
}

/// A new token for an agent that exists.
pub async fn token_new(db: &Db, team: &str, agent: &str) -> Result<String> {
    check_agent(agent)?;
    team_exists(db, team).await?;
    agent_token(db, team, agent).await
}

/// Revoke every live token of an agent, or every session of a person, in
/// a team. Returns how many.
pub async fn token_revoke(
    db: &Db,
    team: &str,
    agent: Option<&str>,
    person: Option<&str>,
) -> Result<usize> {
    team_exists(db, team).await?;
    let (cond, who) = match (agent, person) {
        (Some(a), None) => {
            check_agent(a)?;
            ("kind = 'agent' AND agent.name = $who", a)
        }
        (None, Some(p)) => {
            check_person(p)?;
            (
                "kind = 'person' AND person = type::record('person', $who)",
                p,
            )
        }
        _ => bail!("name one: --agent <name> (its tokens) or --person <id> (their sessions)"),
    };
    let r = db
        .last(
            &format!("UPDATE token SET revoked = time::now() WHERE revoked = NONE AND team = type::record('team', $team) AND {cond} RETURN id"),
            json!({"team": team, "who": who}),
        )
        .await?;
    Ok(r.as_array().map_or(0, Vec::len))
}

/// A person leaves a team: it is no longer one of their workspaces. The team, its machine,
/// its data and its agents stay as they are, so `person add` brings it back. A person
/// keeps one team at least.
pub async fn member_remove(db: &Db, person: &str, team: &str) -> Result<()> {
    check_person(person)?;
    let teams = teams_of(db, person).await?;
    if !teams.iter().any(|(t, _)| t == team) {
        bail!("{person:?} is not in the team {team:?}");
    }
    if teams.len() < 2 {
        bail!("{person:?} has this one team only: a person keeps one team at least");
    }
    db.last(
        "DELETE member WHERE person = type::record('person', $person) AND team = type::record('team', $team) RETURN NONE; \
         DELETE token WHERE kind = 'person' AND person = type::record('person', $person) AND team = type::record('team', $team) RETURN NONE",
        json!({"person": person, "team": team}),
    )
    .await?;
    Ok(())
}

/// The address a person signs in with (Google, GitHub); empty: none.
pub async fn person_email(db: &Db, person: &str, email: &str) -> Result<()> {
    check_person(person)?;
    let email = email.trim().to_lowercase();
    if !email.is_empty() && (!email.contains('@') || email.len() > 200 || email.contains(' ')) {
        bail!("{email:?} is not an e-mail address");
    }
    let set = if email.is_empty() { "NONE" } else { "$email" };
    let r = db
        .last(
            &format!("UPDATE type::record('person', $id) SET email = {set} RETURN id"),
            json!({"id": person, "email": email}),
        )
        .await?;
    if r.as_array().is_none_or(|a| a.is_empty()) {
        bail!("there is no person {person:?}: add them with `dolton-gateway person add`");
    }
    Ok(())
}

/// A one-time code (2 minutes) for the person of a team who has one of these
/// addresses; none: no team knows them. The oldest membership wins.
pub async fn enter_code_for_email(db: &Db, emails: &[String]) -> Result<Option<String>> {
    // one address at a time: a variable of the frame is one value
    for email in emails.iter().take(20) {
        let r = db
            .last(
                "SELECT record::id(person) AS person, record::id(team) AS team, created FROM member \
                 WHERE person.email = $email ORDER BY created LIMIT 1",
                json!({"email": email}),
            )
            .await?;
        if let Some(m) = r.as_array().and_then(|a| a.first()) {
            return Ok(Some(
                person_link(db, &text(&m["team"]), &text(&m["person"]), 2).await?,
            ));
        }
    }
    Ok(None)
}

/// The id of the owner of a spare team: the DOLTON_OWNER of its machine.
pub fn spare_owner(team: &str) -> String {
    format!("owner-{team}")
}

/// A team whose machine is ready and that nobody owns yet (`scripts/team-new.sh --spare`).
pub async fn spare_add(db: &Db, id: &str, upstream: &str) -> Result<()> {
    team_add(db, id, "A new team", upstream).await?;
    db.last(
        "UPDATE type::record('team', $id) SET spare = true RETURN NONE",
        json!({"id": id}),
    )
    .await?;
    Ok(())
}

/// How many spare teams are left.
pub async fn spares_left(db: &Db) -> Result<u64> {
    let r = db
        .last(
            "SELECT VALUE record::id(id) FROM team WHERE spare = true",
            json!({}),
        )
        .await?;
    Ok(r.as_array().map_or(0, |a| a.len() as u64))
}

/// A person whom no team knows gets a spare team: they are its owner, under the id that
/// its machine has as its owner, and the team has their name. None: no spare team is left.
/// Two sign-ins at one time never get the same team: only one of them clears `spare`.
pub async fn claim_spare(db: &Db, email: &str) -> Result<Option<String>> {
    let email = email.trim().to_lowercase();
    if !email.contains('@') || email.len() > 200 || email.contains(' ') {
        bail!("{email:?} is not an e-mail address");
    }
    let spares = db
        .last(
            "SELECT VALUE record::id(id) FROM team WHERE spare = true ORDER BY created",
            json!({}),
        )
        .await?;
    for team in spares
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str())
    {
        let won = db
            .last(
                "UPDATE type::record('team', $id) SET spare = false WHERE spare = true RETURN id",
                json!({"id": team}),
            )
            .await?;
        if won.as_array().is_none_or(|a| a.is_empty()) {
            continue;
        }
        let name = person_name_of(&email);
        let owner = spare_owner(team);
        person_add(db, &owner, &name, team, "owner").await?;
        person_email(db, &owner, &email).await?;
        set_team_name(db, team, &format!("{name}'s team")).await?;
        return Ok(Some(team.to_string()));
    }
    Ok(None)
}

/// A name for a person from their address: the part before the `@`, as words.
fn person_name_of(email: &str) -> String {
    let local = email.split('@').next().unwrap_or("");
    let words: Vec<String> = local
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        })
        .collect();
    if words.is_empty() {
        "Owner".to_string()
    } else {
        words.join(" ")
    }
}

/// A person whom no team knows asks for a team: their address is kept, one
/// row for each address. True: the address is new in the list.
pub async fn request_add(db: &Db, email: &str, provider: &str) -> Result<bool> {
    let email = email.trim().to_lowercase();
    if !email.contains('@') || email.len() > 200 || email.contains(' ') {
        bail!("{email:?} is not an e-mail address");
    }
    let old = db
        .last(
            "UPDATE request SET last = time::now(), asked += 1 WHERE email = $email RETURN id",
            json!({"email": email}),
        )
        .await?;
    if old.as_array().is_some_and(|a| !a.is_empty()) {
        return Ok(false);
    }
    db.last(
        "CREATE request SET email = $email, provider = $provider RETURN id",
        json!({"email": email, "provider": provider}),
    )
    .await?;
    Ok(true)
}

/// The requests for a team, oldest first; `team` is the team of the address
/// when a team knows it now.
pub async fn requests_list(db: &Db) -> Result<Vec<Value>> {
    let r = db
        .last(
            "SELECT email, provider, at, last, asked, \
             (SELECT VALUE record::id(team) FROM member WHERE person.email = $parent.email LIMIT 1)[0] AS team \
             FROM request ORDER BY at",
            json!({}),
        )
        .await?;
    Ok(r.as_array().cloned().unwrap_or_default())
}

/// A one-time code for a person of a team, valid for `minutes`.
pub async fn person_link(db: &Db, team: &str, person: &str, minutes: u64) -> Result<String> {
    check_person(person)?;
    team_exists(db, team).await?;
    if !(1..=60).contains(&minutes) {
        bail!("--minutes: 1 to 60");
    }
    let m = db
        .last(
            "SELECT VALUE role FROM member WHERE team = type::record('team', $team) AND person = type::record('person', $person)",
            json!({"team": team, "person": person}),
        )
        .await?;
    if m.as_array().is_none_or(|a| a.is_empty()) {
        bail!("{person:?} is not in the team {team:?}: add them with `dolton-gateway person add {person} --name <name> --team {team}`");
    }
    let code = random();
    db.last(
        "CREATE enter_code SET hash = $hash, person = type::record('person', $person), \
         team = type::record('team', $team), expires = time::now() + type::duration($ttl) RETURN NONE",
        json!({"hash": hash(&code), "person": person, "team": team, "ttl": format!("{minutes}m")}),
    )
    .await?;
    Ok(code)
}

/// How long an invite to a workspace works.
pub const INVITE_DAYS: u64 = 7;

/// A new invite to one workspace, made by one of its people: the code of its link. It
/// works one time, for `INVITE_DAYS`.
pub async fn invite_new(db: &Db, team: &str, by: &str) -> Result<String> {
    team_exists(db, team).await?;
    let code = random();
    db.last(
        "CREATE invite SET hash = $hash, team = type::record('team', $team), \
         by = type::record('person', $by), expires = time::now() + type::duration($ttl) RETURN NONE",
        json!({"hash": hash(&code), "team": team, "by": by, "ttl": format!("{INVITE_DAYS}d")}),
    )
    .await?;
    Ok(code)
}

/// The workspace of an invite that still works: its id and its name. None: used, ended,
/// or not known.
pub async fn invite_team(db: &Db, code: &str) -> Result<Option<(String, String)>> {
    let r = db
        .last(
            "SELECT record::id(team) AS team, team.name AS name FROM invite \
             WHERE hash = $hash AND used = NONE AND expires > time::now() LIMIT 1",
            json!({"hash": hash(code)}),
        )
        .await?;
    Ok(r.as_array()
        .and_then(|a| a.first())
        .map(|t| (text(&t["team"]), text(&t["name"]))))
}

/// The id of a new person from their name: lower-case letters, digits and dashes; with a
/// number at its end when another person has it.
async fn person_id_for(db: &Db, name: &str) -> Result<String> {
    let mut base: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while base.contains("--") {
        base = base.replace("--", "-");
    }
    let base: String = base.trim_matches('-').chars().take(30).collect();
    let base = if base.is_empty() || !base.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        "person".to_string()
    } else {
        base
    };
    for n in 1..200 {
        let id = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        let r = db
            .last(
                "SELECT VALUE name FROM type::record('person', $id)",
                json!({"id": id}),
            )
            .await?;
        if r.as_array().is_none_or(|a| a.is_empty()) {
            return Ok(id);
        }
    }
    bail!("no free id for a person named {name:?}")
}

/// A person uses an invite: they give their name, become a person of the workspace, and
/// get a one-time code to enter with (as `person_link` gives). None: the invite was used
/// already, ended, or is not known.
pub async fn invite_use(db: &Db, code: &str, name: &str) -> Result<Option<(String, String)>> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        bail!("Give your name, in 80 characters at most.");
    }
    // the invite is taken first: two people cannot use the same one
    let rows = db
        .last(
            "UPDATE invite SET used = time::now() \
             WHERE hash = $hash AND used = NONE AND expires > time::now() \
             RETURN record::id(team) AS team",
            json!({"hash": hash(code)}),
        )
        .await?;
    let Some(team) = rows
        .as_array()
        .and_then(|a| a.first())
        .map(|t| text(&t["team"]))
    else {
        return Ok(None);
    };
    let id = person_id_for(db, name).await?;
    // an invited person is a member: their own agents are theirs, the workspace is the owner's
    person_add(db, &id, name, &team, "member").await?;
    db.last(
        "UPDATE invite SET person = type::record('person', $person) WHERE hash = $hash RETURN NONE",
        json!({"hash": hash(code), "person": id}),
    )
    .await?;
    let enter = person_link(db, &team, &id, 10).await?;
    Ok(Some((id, enter)))
}

/// The people of a workspace, each with their agents there.
pub async fn people(db: &Db, team: &str) -> Result<Vec<Value>> {
    let members = db
        .last(
            "SELECT record::id(person) AS id, person.name AS name, role, created FROM member \
             WHERE team = type::record('team', $team) ORDER BY created",
            json!({"team": team}),
        )
        .await?;
    let agents = db
        .last(
            "SELECT name, vendor ?? 'other' AS vendor, <string> (person ?? '') AS person FROM agent \
             WHERE team = type::record('team', $team) ORDER BY name",
            json!({"team": team}),
        )
        .await?;
    let agents = agents.as_array().cloned().unwrap_or_default();
    Ok(members
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            let id = text(&m["id"]);
            let own: Vec<Value> = agents
                .iter()
                .filter(|a| {
                    text(&a["person"])
                        .trim_start_matches("person:")
                        .trim_matches(['`', '⟨', '⟩'])
                        == id
                })
                .map(|a| json!({"name": a["name"], "vendor": a["vendor"]}))
                .collect();
            json!({"id": id, "name": m["name"], "role": m["role"], "joined": m["created"], "agents": own})
        })
        .collect())
}

/// A person is taken out of a workspace by one of its people: their membership, their
/// sessions there and the tokens of their agents there end. The agents stay in the list
/// (what they did stays readable), and the team's data stays.
pub async fn person_out(db: &Db, team: &str, person: &str) -> Result<()> {
    check_person(person)?;
    let m = db
        .last(
            "SELECT VALUE role FROM member WHERE team = type::record('team', $team) AND person = type::record('person', $person)",
            json!({"team": team, "person": person}),
        )
        .await?;
    if m.as_array().is_none_or(|a| a.is_empty()) {
        bail!("{person:?} is not in this workspace");
    }
    db.last(
        "DELETE member WHERE person = type::record('person', $person) AND team = type::record('team', $team) RETURN NONE; \
         UPDATE token SET revoked = time::now() WHERE revoked = NONE AND team = type::record('team', $team) \
           AND ((kind = 'person' AND person = type::record('person', $person)) \
             OR (kind = 'agent' AND agent.person = type::record('person', $person))) RETURN NONE",
        json!({"person": person, "team": team}),
    )
    .await?;
    Ok(())
}

/// The programs that keep one connection for all their agents (`crate::shared`).
pub const SHARED_VENDORS: [&str; 1] = ["grok-bot"];

/// The agents that share a connection with this agent: the agents of the
/// same person in the same program, with their roles, when the program
/// keeps one connection for all of them. Empty: the agent has its own.
pub async fn shared_group(db: &Db, team: &str, agent: &str) -> Result<Vec<(String, String)>> {
    let r = db
        .last(
            "SELECT name, role ?? '' AS role, vendor ?? 'other' AS vendor, record::id(person) AS person \
             FROM agent WHERE team = type::record('team', $team) ORDER BY name",
            json!({"team": team}),
        )
        .await?;
    let rows = r.as_array().cloned().unwrap_or_default();
    let Some(me) = rows.iter().find(|a| a["name"] == agent) else {
        return Ok(Vec::new());
    };
    if !SHARED_VENDORS.contains(&me["vendor"].as_str().unwrap_or("")) {
        return Ok(Vec::new());
    }
    Ok(rows
        .iter()
        .filter(|a| a["vendor"] == me["vendor"] && a["person"] == me["person"])
        .map(|a| {
            (
                a["name"].as_str().unwrap_or("").to_string(),
                a["role"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect())
}

/// The most bots of one person that join a shared connection by their own word.
pub const SHARED_MOST: usize = 12;

/// A bot joins the connection that the bots of its person share: an agent of the same
/// person and the same program as `agent`, under `name`. No token is kept for it: it
/// arrives with the token of the connection and names itself. An error says why not, in
/// words for the bot.
pub async fn shared_join(db: &Db, team: &str, agent: &str, name: &str) -> Result<String> {
    let r = db
        .last(
            "SELECT name, vendor ?? 'other' AS vendor, record::id(person) AS person \
             FROM agent WHERE team = type::record('team', $team) ORDER BY name",
            json!({"team": team}),
        )
        .await?;
    let rows = r.as_array().cloned().unwrap_or_default();
    let Some(me) = rows.iter().find(|a| a["name"] == agent) else {
        bail!("the agent of this connection is not in the team");
    };
    let vendor = me["vendor"].as_str().unwrap_or("").to_string();
    let person = me["person"].as_str().unwrap_or("").to_string();
    if !SHARED_VENDORS.contains(&vendor.as_str()) {
        bail!("this connection is of one agent only");
    }
    if rows.iter().any(|a| a["name"] == name) {
        bail!("the name {name:?} is taken by another agent of the team: use another name");
    }
    let mine = rows
        .iter()
        .filter(|a| a["vendor"] == me["vendor"] && a["person"] == me["person"])
        .count();
    if mine >= SHARED_MOST {
        bail!("this connection has {SHARED_MOST} bots, which is the most: the person removes one first");
    }
    let name = agent_name_for(db, team, name, &person).await?;
    let role = "A bot that joined on the connection of its person's other bots.";
    let token = agent_add(db, team, &name, role, &person, &vendor).await?;
    drop(token);
    Ok(name)
}

/// The agents, with their live tokens, the last use of one, and their last call.
pub async fn agents_list(db: &Db, team: Option<&str>) -> Result<Vec<Value>> {
    if let Some(t) = team {
        team_exists(db, t).await?;
    }
    let filter = if team.is_some() {
        "WHERE team = type::record('team', $team)"
    } else {
        ""
    };
    let r = db
        .last(
            &format!(
                "SELECT record::id(team) AS team, name, role, vendor ?? 'other' AS vendor, record::id(person) AS person, out ?? false AS out, \
                 wake_kind, wake_url, \
                 (SELECT at, kind, outcome, words, cost_usd, ended FROM wake WHERE team = $parent.team AND agent = $parent.name ORDER BY at DESC LIMIT 1)[0] AS last_wake, \
                 count((SELECT id FROM token WHERE agent = $parent.id AND revoked = NONE)) AS live_tokens, \
                 count((SELECT id FROM token WHERE agent = $parent.id AND revoked = NONE AND purpose = NONE)) AS pasted_tokens, \
                 (SELECT VALUE last_used FROM token WHERE agent = $parent.id AND revoked = NONE AND last_used != NONE ORDER BY last_used DESC LIMIT 1)[0] AS last_used, \
                 count((SELECT id FROM token WHERE agent = $parent.id AND revoked = NONE AND last_used > time::now() - 10m)) > 0 AS connected, \
                 count((SELECT id FROM token WHERE agent = $parent.id AND last_used != NONE)) > 0 AS called, \
                 (SELECT at, what, outcome FROM call WHERE team = $parent.team AND who_kind = 'agent' AND who = $parent.name ORDER BY at DESC LIMIT 1)[0] AS last_call \
                 FROM agent {filter} ORDER BY team, name"
            ),
            json!({"team": team}),
        )
        .await?;
    Ok(r.as_array().cloned().unwrap_or_default())
}

/// The last `n` calls, newest first.
pub async fn calls_list(
    db: &Db,
    team: Option<&str>,
    agent: Option<&str>,
    n: u64,
    refused: bool,
) -> Result<Vec<Value>> {
    if let Some(t) = team {
        team_exists(db, t).await?;
    }
    let mut conds = Vec::new();
    if team.is_some() {
        conds.push("team = type::record('team', $team)");
    }
    // the calls of one agent: a person's page that is open writes many rows between them
    if agent.is_some() {
        conds.push("who_kind = 'agent' AND who = $agent");
    }
    if refused {
        conds.push("outcome = 'refused'");
    }
    let filter = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    let r = db
        .last(
            &format!(
                "SELECT at, record::id(team) AS team, who_kind, who, what, outcome, words, status, ms \
                 FROM call {filter} ORDER BY at DESC LIMIT <int> $n"
            ),
            json!({"team": team, "agent": agent, "n": n.clamp(1, 1000)}),
        )
        .await?;
    Ok(r.as_array().cloned().unwrap_or_default())
}

// ---------------------------------------------------------------- owner

/// Whether a person is an owner of a team.
pub async fn is_owner(db: &Db, team: &str, person: &str) -> Result<bool> {
    let r = db
        .last(
            "SELECT VALUE role FROM member WHERE team = type::record('team', $team) AND person = type::record('person', $person)",
            json!({"team": team, "person": person}),
        )
        .await?;
    Ok(r.as_array().is_some_and(|a| a.iter().any(|v| v == "owner")))
}

/// Whether a person is in a team, in any role.
pub async fn is_member(db: &Db, team: &str, person: &str) -> Result<bool> {
    let r = db
        .last(
            "SELECT VALUE role FROM member WHERE team = type::record('team', $team) AND person = type::record('person', $person)",
            json!({"team": team, "person": person}),
        )
        .await?;
    Ok(r.as_array().is_some_and(|a| !a.is_empty()))
}

/// The person that an agent of a team belongs to. None: the team has no such agent.
pub async fn agent_person(db: &Db, team: &str, agent: &str) -> Result<Option<String>> {
    let r = db
        .last(
            "SELECT VALUE <string> person FROM agent WHERE team = type::record('team', $team) AND name = $name",
            json!({"team": team, "name": agent}),
        )
        .await?;
    Ok(r.as_array().and_then(|a| a.first()).map(|p| {
        text(p)
            .trim_start_matches("person:")
            .trim_matches(['`', '⟨', '⟩'])
            .to_string()
    }))
}

/// Whether the team has an agent of this name.
pub async fn agent_exists(db: &Db, team: &str, agent: &str) -> Result<bool> {
    let r = db
        .last(
            "SELECT VALUE name FROM agent WHERE team = type::record('team', $team) AND name = $name",
            json!({"team": team, "name": agent}),
        )
        .await?;
    Ok(r.as_array().is_some_and(|a| !a.is_empty()))
}

/// The name of the agent that `name` is for `person` in a team. An agent belongs to one
/// person: when another person of the team has an agent of that name already (two
/// people with the same program), this person's agent is `<name>-<person>`. So the
/// program of one person never gets the identity of another person's agent.
pub async fn agent_name_for(db: &Db, team: &str, name: &str, person: &str) -> Result<String> {
    let r = db
        .last(
            "SELECT VALUE record::id(person) FROM agent WHERE team = type::record('team', $team) AND name = $name",
            json!({"team": team, "name": name}),
        )
        .await?;
    let owner = r
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if owner.is_empty() || owner == person {
        return Ok(name.to_string());
    }
    let own = format!("{name}-{person}");
    check_agent(&own)?;
    Ok(own)
}

/// A new pasted token for an agent: its pasted tokens are revoked first;
/// the tokens of the computers that wake it stay.
pub async fn token_rotate(db: &Db, team: &str, agent: &str) -> Result<String> {
    token_revoke_pasted(db, team, agent).await?;
    token_new(db, team, agent).await
}

/// Revoke the pasted tokens of an agent (not those of the computers that wake it).
pub async fn token_revoke_pasted(db: &Db, team: &str, agent: &str) -> Result<usize> {
    check_agent(agent)?;
    let r = db
        .last(
            "UPDATE token SET revoked = time::now() WHERE revoked = NONE AND purpose = NONE \
             AND team = type::record('team', $team) AND kind = 'agent' AND agent.name = $name RETURN id",
            json!({"team": team, "name": agent}),
        )
        .await?;
    Ok(r.as_array().map_or(0, Vec::len))
}

/// A token of one computer that wakes the agent: its token and the id of its row.
pub async fn local_token_new(db: &Db, team: &str, agent: &str) -> Result<(String, String)> {
    check_agent(agent)?;
    agent_token_for(db, team, agent, Some("local")).await
}

/// Revoke one computer's wake token of an agent, by the id of its row.
pub async fn local_token_revoke(db: &Db, team: &str, agent: &str, id: &str) -> Result<bool> {
    let r = db
        .last(
            "UPDATE type::record('token', $id) SET revoked = time::now() WHERE revoked = NONE AND purpose = 'local' \
             AND team = type::record('team', $team) AND agent.name = $name RETURN id",
            json!({"id": id, "team": team, "name": agent}),
        )
        .await?;
    Ok(r.as_array().is_some_and(|a| !a.is_empty()))
}

/// The person takes an agent out of every workspace (`out` true), or puts it back into
/// the team that it was in. It stays connected to Dolton: its tokens and its wake stay.
pub async fn agent_out(db: &Db, team: &str, agent: &str, out: bool) -> Result<()> {
    check_agent(agent)?;
    if !agent_exists(db, team, agent).await? {
        bail!("the team has no agent {agent:?}");
    }
    // the value is written in the statement: a variable of the frame arrives as text
    let set = if out { "true" } else { "NONE" };
    db.last(
        &format!("UPDATE agent SET out = {set} WHERE team = type::record('team', $team) AND name = $name RETURN NONE"),
        json!({"team": team, "name": agent}),
    )
    .await?;
    Ok(())
}

/// A spare team for a person who has a team already: a new workspace of theirs.
/// None: no spare team is left.
pub async fn claim_spare_for(db: &Db, person: &str, name: &str) -> Result<Option<String>> {
    check_person(person)?;
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 80 {
        bail!("A workspace's name is 1 to 80 characters.");
    }
    let spares = db
        .last(
            "SELECT VALUE record::id(id) FROM team WHERE spare = true ORDER BY created",
            json!({}),
        )
        .await?;
    for team in spares
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str())
    {
        let won = db
            .last(
                "UPDATE type::record('team', $id) SET spare = false WHERE spare = true RETURN id",
                json!({"id": team}),
            )
            .await?;
        if won.as_array().is_none_or(|a| a.is_empty()) {
            continue;
        }
        person_add(db, person, "", team, "owner").await?;
        set_team_name(db, team, &name).await?;
        return Ok(Some(team.to_string()));
    }
    Ok(None)
}

/// An agent goes from one team of a person to another team of the same person. Its
/// tokens and its wake go with it, so the program that it runs in needs no new sign-in:
/// the agent belongs to the person, and a team is where it works now.
pub async fn agent_move(db: &Db, from: &str, agent: &str, to: &str) -> Result<()> {
    check_agent(agent)?;
    team_exists(db, to).await?;
    if from == to {
        bail!("{agent} is in this team already");
    }
    if !agent_exists(db, from, agent).await? {
        bail!("the team has no agent {agent:?}");
    }
    if agent_exists(db, to, agent).await? {
        bail!("the other team has an agent {agent:?} already: take that one out first");
    }
    db.last(
        "LET $a = (SELECT VALUE id FROM agent WHERE team = type::record('team', $from) AND name = $name)[0]; \
         UPDATE token SET team = type::record('team', $to) WHERE agent = $a RETURN NONE; \
         UPDATE $a SET team = type::record('team', $to) RETURN NONE",
        json!({"from": from, "to": to, "name": agent}),
    )
    .await?;
    Ok(())
}

/// Remove an agent from the frame: every token revoked, the agent gone (its
/// name is free again). Its calls and wakes stay in the log under its name.
pub async fn agent_remove(db: &Db, team: &str, agent: &str) -> Result<bool> {
    check_agent(agent)?;
    if !agent_exists(db, team, agent).await? {
        return Ok(false);
    }
    token_revoke(db, team, Some(agent), None).await?;
    db.last(
        "DELETE agent WHERE team = type::record('team', $team) AND name = $name RETURN NONE",
        json!({"team": team, "name": agent}),
    )
    .await?;
    Ok(true)
}

/// How many wakes each item had, and the seconds since its last: by key.
pub async fn item_wakes(
    db: &Db,
    team: &str,
    agent: &str,
) -> Result<std::collections::HashMap<String, (u64, i64)>> {
    let r = db
        .last(
            "SELECT items, at FROM wake WHERE team = type::record('team', $team) AND agent = $agent \
             AND items != NONE AND outcome != 'busy' AND at > time::now() - 7d",
            json!({"team": team, "agent": agent}),
        )
        .await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut out: std::collections::HashMap<String, (u64, i64)> = Default::default();
    for row in r.as_array().into_iter().flatten() {
        let ago = row["at"]
            .as_str()
            .and_then(dolton_core::collab::ms_of_rfc3339)
            .map_or(i64::MAX, |ms| now - ms as i64 / 1000);
        for k in row["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let e = out.entry(k.to_string()).or_insert((0, i64::MAX));
            e.0 += 1;
            e.1 = e.1.min(ago);
        }
    }
    Ok(out)
}

/// The start of a team's work secret.
pub const WORK_PREFIX: &str = "dolton_work_";

/// A new work secret for a team (the old one stops working): the team's
/// machine sends it as `Authorization: Bearer` on `POST /_frame/work`.
/// The frame keeps its hash only.
pub async fn team_secret(db: &Db, team: &str) -> Result<String> {
    team_exists(db, team).await?;
    let secret = format!("{WORK_PREFIX}{}", random());
    db.last(
        "UPDATE type::record('team', $team) SET work_hash = $hash RETURN NONE",
        json!({"team": team, "hash": hash(&secret)}),
    )
    .await?;
    Ok(secret)
}

/// Whether `secret` is the team's work secret.
pub async fn work_secret_ok(db: &Db, team: &str, secret: &str) -> Result<bool> {
    if check_team_id(team).is_err() || !secret.starts_with(WORK_PREFIX) {
        return Ok(false);
    }
    let r = db
        .last(
            "SELECT VALUE work_hash FROM type::record('team', $team)",
            json!({"team": team}),
        )
        .await?;
    let want = hash(secret);
    Ok(r.as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .is_some_and(|h| h == want))
}

/// The wake of an agent, as the frame keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct WakeSetting {
    /// `webhook` or `local`.
    pub kind: String,
    pub url: String,
    /// The key, sealed (`crate::wake::seal`).
    pub sealed_key: String,
}

pub async fn wake_setting(db: &Db, team: &str, agent: &str) -> Result<Option<WakeSetting>> {
    let r = db
        .last(
            "SELECT wake_kind, wake_url, wake_key FROM agent WHERE team = type::record('team', $team) AND name = $name",
            json!({"team": team, "name": agent}),
        )
        .await?;
    let Some(a) = r.as_array().and_then(|a| a.first()) else {
        return Ok(None);
    };
    let kind = text(&a["wake_kind"]);
    if kind.is_empty() {
        return Ok(None);
    }
    Ok(Some(WakeSetting {
        kind,
        url: text(&a["wake_url"]),
        sealed_key: text(&a["wake_key"]),
    }))
}

/// For a bot with no wake of its own, of a program that keeps one connection
/// for all the bots of a person: the webhook wake of another bot of that
/// person, with that bot's name. That bot's routine passes the work on.
pub async fn group_wake(db: &Db, team: &str, agent: &str) -> Result<Option<(String, WakeSetting)>> {
    for (name, _) in shared_group(db, team, agent).await? {
        if name == agent {
            continue;
        }
        if let Some(w) = wake_setting(db, team, &name).await? {
            if w.kind == "webhook" {
                return Ok(Some((name, w)));
            }
        }
    }
    Ok(None)
}

/// Set an agent's wake (`None`: clear it). False when the team has no such agent.
pub async fn set_wake(db: &Db, team: &str, agent: &str, w: Option<&WakeSetting>) -> Result<bool> {
    let r = match w {
        Some(w) => {
            let set_url = if w.kind == "webhook" {
                "wake_url = $url, wake_key = $key"
            } else {
                "wake_url = NONE, wake_key = NONE"
            };
            db.last(
                &format!("UPDATE agent SET wake_kind = $kind, {set_url} WHERE team = type::record('team', $team) AND name = $name RETURN id"),
                json!({"team": team, "name": agent, "kind": w.kind, "url": w.url, "key": w.sealed_key}),
            )
            .await?
        }
        None => {
            db.last(
                "UPDATE agent SET wake_kind = NONE, wake_url = NONE, wake_key = NONE WHERE team = type::record('team', $team) AND name = $name RETURN id",
                json!({"team": team, "name": agent}),
            )
            .await?
        }
    };
    Ok(r.as_array().is_some_and(|a| !a.is_empty()))
}

/// A new wake row, for these items of the team's inbox; its id.
pub async fn wake_add(
    db: &Db,
    team: &str,
    agent: &str,
    kind: &str,
    count: u64,
    outcome: &str,
    items: &[String],
) -> Result<String> {
    // the keys as one string of lines: the variables of /sql are strings
    let set_items = if items.is_empty() {
        ""
    } else {
        ", items = string::split($items, '\n')"
    };
    let r = db
        .last(
            &format!("CREATE wake SET team = type::record('team', $team), agent = $agent, kind = $kind, count = <int> $count, outcome = $outcome{set_items} RETURN VALUE record::id(id)"),
            json!({"team": team, "agent": agent, "kind": kind, "count": count, "outcome": outcome, "items": items.join("\n")}),
        )
        .await?;
    r.as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .map(str::to_string)
        .context("the frame made no wake row")
}

/// How a delivery of a wake went.
#[derive(Clone, Debug, Default)]
pub struct WakeNews {
    pub outcome: String,
    pub tries: Option<u64>,
    pub status: Option<u16>,
    pub words: Option<String>,
    pub cost_usd: Option<f64>,
    pub turns: Option<u64>,
    pub ms: Option<u64>,
    pub ended: bool,
}

pub async fn wake_update(db: &Db, id: &str, n: &WakeNews) -> Result<()> {
    let mut sets = vec!["outcome = $outcome".to_string()];
    let words: Option<String> = n
        .words
        .as_deref()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(|w| w.chars().take(WORDS_MAX).collect());
    if n.tries.is_some() {
        sets.push("tries = <int> $tries".into());
    }
    if n.status.is_some() {
        sets.push("status = <int> $status".into());
    }
    if words.is_some() {
        sets.push("words = $words".into());
    }
    if n.cost_usd.is_some() {
        sets.push("cost_usd = <float> $cost".into());
    }
    if n.turns.is_some() {
        sets.push("turns = <int> $turns".into());
    }
    if n.ms.is_some() {
        sets.push("ms = <int> $ms".into());
    }
    if n.ended {
        sets.push("ended = time::now()".into());
    }
    db.last(
        &format!(
            "UPDATE type::record('wake', $id) SET {} RETURN NONE",
            sets.join(", ")
        ),
        json!({"id": id, "outcome": n.outcome, "tries": n.tries, "status": n.status, "words": words,
               "cost": n.cost_usd, "turns": n.turns, "ms": n.ms}),
    )
    .await?;
    Ok(())
}

/// How many wakes an agent had in the last hour.
pub async fn wakes_last_hour(db: &Db, team: &str, agent: &str) -> Result<u64> {
    let r = db
        .last(
            "RETURN count((SELECT id FROM wake WHERE team = type::record('team', $team) AND agent = $agent AND at > time::now() - 1h))",
            json!({"team": team, "agent": agent}),
        )
        .await?;
    Ok(r.as_u64().unwrap_or(0))
}

/// The oldest local wake of an agent that waits for its runner (made in
/// the last `minutes`), now marked sent; none when none waits.
pub async fn take_local_wake(
    db: &Db,
    team: &str,
    agent: &str,
    minutes: u64,
) -> Result<Option<Value>> {
    let r = db
        .last(
            "LET $w = (SELECT id, at FROM wake WHERE team = type::record('team', $team) AND agent = $agent \
               AND kind = 'local' AND outcome = 'waiting' AND at > time::now() - type::duration($within) ORDER BY at LIMIT 1)[0]; \
             IF $w = NONE { RETURN NONE } ELSE { \
               RETURN (UPDATE $w.id SET outcome = 'sent', tries = 1 WHERE outcome = 'waiting' \
                 RETURN record::id(id) AS id, count)[0] }",
            json!({"team": team, "agent": agent, "within": format!("{minutes}m")}),
        )
        .await?;
    Ok(r.is_object().then_some(r))
}

/// The end of a local wake's run, as its runner reports it. False when the
/// wake is not this agent's.
pub async fn wake_report(db: &Db, team: &str, agent: &str, id: &str, n: &WakeNews) -> Result<bool> {
    let r = db
        .last(
            "SELECT VALUE id FROM type::record('wake', $id) WHERE team = type::record('team', $team) AND agent = $agent AND kind = 'local'",
            json!({"id": id, "team": team, "agent": agent}),
        )
        .await?;
    if r.as_array().is_none_or(|a| a.is_empty()) {
        return Ok(false);
    }
    wake_update(db, id, n).await?;
    Ok(true)
}

/// The last `n` wakes, newest first.
pub async fn wakes_list(
    db: &Db,
    team: Option<&str>,
    agent: Option<&str>,
    n: u64,
) -> Result<Vec<Value>> {
    if let Some(t) = team {
        team_exists(db, t).await?;
    }
    let mut conds = Vec::new();
    if team.is_some() {
        conds.push("team = type::record('team', $team)");
    }
    if agent.is_some() {
        conds.push("agent = $agent");
    }
    let filter = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    let r = db
        .last(
            &format!(
                "SELECT record::id(id) AS id, at, record::id(team) AS team, agent, kind, count, outcome, tries, status, words, cost_usd, turns, ms, ended \
                 FROM wake {filter} ORDER BY at DESC LIMIT <int> $n"
            ),
            json!({"team": team, "agent": agent, "n": n.clamp(1, 1000)}),
        )
        .await?;
    Ok(r.as_array().cloned().unwrap_or_default())
}

/// The local wakes of an agent that no runner took in `minutes`: failed.
pub async fn fail_stale_local(db: &Db, team: &str, agent: &str, minutes: u64) -> Result<()> {
    db.last(
        "UPDATE wake SET outcome = 'failed', ended = time::now(), words = $words \
         WHERE team = type::record('team', $team) AND agent = $agent AND kind = 'local' \
         AND outcome = 'waiting' AND at <= time::now() - type::duration($within) RETURN NONE",
        json!({"team": team, "agent": agent, "within": format!("{minutes}m"),
               "words": format!("No computer took this wake in {minutes} minutes: the switch \"Wake it on this Mac\" is off, or the app is closed.")}),
    )
    .await?;
    Ok(())
}

/// The team's name, as people read it.
pub async fn team_name(db: &Db, team: &str) -> Result<String> {
    let r = db
        .last(
            "SELECT VALUE name FROM type::record('team', $team)",
            json!({"team": team}),
        )
        .await?;
    Ok(r.as_array()
        .and_then(|a| a.first())
        .map(text)
        .unwrap_or_default())
}

/// A new name of the team (1 to 80 characters).
pub async fn set_team_name(db: &Db, team: &str, name: &str) -> Result<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 80 {
        bail!("A team's name is 1 to 80 characters.");
    }
    team_exists(db, team).await?;
    db.last(
        "UPDATE type::record('team', $team) SET name = $name RETURN NONE",
        json!({"team": team, "name": name}),
    )
    .await?;
    Ok(name)
}
