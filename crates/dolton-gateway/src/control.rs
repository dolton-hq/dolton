//! The gateway's own routes under `/_frame/` (a team's machine has no path
//! there, so nothing collides): the owner's controls of the team's agents,
//! the team machine's report of work, and the runner's wait for a wake.
//!
//! | route | who |
//! |---|---|
//! | `GET /_frame/agents` | an owner of the team (session) |
//! | `POST /_frame/agents` `{name, role, vendor}` | a person of the team: an agent of their own and its first token, shown once |
//! | `POST /_frame/agents/{name}/token` | its keeper: a new token (the old ones are revoked), shown once |
//! | `DELETE /_frame/agents/{name}/token` | its keeper: the agent's pasted tokens revoked |
//! | `DELETE /_frame/agents/{name}` | its keeper: every token revoked, the wake gone, the agent out of the frame |
//! | `DELETE /_frame/agents/{name}/unused` | its keeper: the same, only for an agent that never called |
//! | `POST /_frame/agents/{name}/wake-token` | its keeper: a token of this computer's wake (another live token), with its id |
//! | `DELETE /_frame/agents/{name}/wake-token/{id}` | its keeper: that token revoked, the others stay |
//! | `PUT /_frame/agents/{name}/wake` `{kind: webhook, url, key}` or `{kind: local}` | its keeper |
//! | `DELETE /_frame/agents/{name}/wake` | its keeper |
//! | `GET /_frame/wakes[?agent=&last=]` | owner |
//! | `GET /_frame/team` | a person of the team: its id and name |
//! | `PUT /_frame/team` `{name}` | owner: the team's new name (the frame is its one source) |
//! | `GET /_frame/teams` | a person: each workspace (team) that the person is a member of |
//! | `POST /_frame/teams/{id}/session` | a person: a session in another workspace of theirs, shown once |
//! | `GET /_frame/needs` | a person: the questions of agents that wait for them, in each workspace of theirs |
//! | `POST /_frame/work` `{team, agents: [{name, count, waiting}]}` | the team's machine, with the team's work secret |
//! | `GET /_frame/wake` | an agent's token: a runner waits for a wake of that agent |
//! | `POST /_frame/wake/{id}` `{outcome, cost_usd, turns, ms, words}` | that agent's token: how the run ended |
//!
//! The keeper of an agent is the person that it belongs to, and each owner of the team: a
//! member who is not an owner changes their own agents only.
//!
//! An agent's token gets 403 on the owner's routes; a person's session gets
//! 403 on the runner's.

use crate::frame::{self, Identity, Lookup, WakeNews, WakeSetting};
use crate::serve::{credential, header_str, https, say, Gateway};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// The path prefix of the gateway's own routes.
pub const PREFIX: &str = "/_frame";

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .route("/", get(home))
        .route("/_frame/agents", get(list_agents).post(add_agent))
        .route("/_frame/agents/{name}", axum::routing::delete(remove_agent))
        .route(
            "/_frame/agents/{name}/unused",
            axum::routing::delete(remove_unused_agent),
        )
        .route("/_frame/agents/{name}/move", post(move_agent))
        .route("/_frame/agents/{name}/wake-token", post(new_wake_token))
        .route(
            "/_frame/agents/{name}/wake-token/{id}",
            axum::routing::delete(revoke_wake_token),
        )
        .route(
            "/_frame/agents/{name}/token",
            post(new_token).delete(revoke_token),
        )
        .route(
            "/_frame/agents/{name}/wake",
            axum::routing::put(set_wake).delete(clear_wake),
        )
        .route("/_frame/wakes", get(list_wakes))
        .route("/_frame/team", get(get_team).put(set_team))
        .route("/_frame/people", get(list_people))
        .route("/_frame/people/{id}", axum::routing::delete(remove_person))
        .route("/_frame/invites", post(new_invite))
        .route("/_frame/teams", get(list_teams))
        .route("/_frame/home", get(home_of))
        .route("/_frame/needs", get(needs_of))
        .route("/_frame/home/assign", post(assign))
        .route("/_frame/home/workspaces", post(new_workspace))
        .route("/_frame/home/workspaces/{id}/name", post(rename_workspace))
        .route("/_frame/teams/{id}/session", post(team_session))
        .route("/_frame/work", post(work))
        .route("/_frame/wake", get(hold_wake))
        .route("/_frame/wake/{id}", post(report_wake))
        .route("/_frame", any(no_route))
        .route("/_frame/{*rest}", any(no_route))
}

/// `GET /`: where a person's browser lands after the sign-in. The team has no pages in a
/// browser: its screens are in the Dolton app, and an agent sets the rest up.
async fn home(State(gw): State<Arc<Gateway>>, req: axum::extract::Request) -> Response {
    // only a person's browser session gets the page; every other request goes on as before
    let id = match who(&gw, req.headers()).await {
        Ok((id, true)) if id.kind == "person" => id,
        _ => return crate::serve::forward(State(gw), req).await,
    };
    // a person who is signed in sees the workspace: its page (the web is the first form)
    let _ = id;
    (
        StatusCode::SEE_OTHER,
        [(header::LOCATION, crate::serve::HOME)],
    )
        .into_response()
}

async fn no_route() -> Response {
    say(
        StatusCode::NOT_FOUND,
        "no_route",
        "The gateway has no such control.",
        false,
    )
}

fn frame_down(e: anyhow::Error) -> Response {
    tracing::warn!("frame: {e:#}");
    say(
        StatusCode::SERVICE_UNAVAILABLE,
        "frame_down",
        "The gateway cannot read its database now. Try again in a moment.",
        false,
    )
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// The identity of a request, or the answer that refuses it.
async fn who(gw: &Gateway, h: &HeaderMap) -> Result<(Identity, bool), Response> {
    let Some((token, by_cookie)) = credential(h) else {
        return Err(say(
            StatusCode::UNAUTHORIZED,
            "no_token",
            "Sign in to the team first.",
            false,
        ));
    };
    match gw.identify(&token).await {
        Ok(Lookup::Found(id)) => Ok((id, by_cookie)),
        Ok(Lookup::Expired) => Err(say(
            StatusCode::UNAUTHORIZED,
            "session_ended",
            "Your sign-in to the team ended. Ask the owner for a new link.",
            false,
        )),
        Ok(Lookup::Revoked(_)) => Err(say(
            StatusCode::UNAUTHORIZED,
            "revoked_token",
            "This token was revoked. Ask the team's owner for a new one.",
            false,
        )),
        Ok(Lookup::Unknown) => Err(say(
            StatusCode::UNAUTHORIZED,
            "unknown_token",
            "This token is not known here.",
            false,
        )),
        Err(e) => Err(frame_down(e)),
    }
}

/// An owner of the team, by their session; a write by cookie only from the
/// gateway's own origin.
pub(crate) async fn owner(
    gw: &Gateway,
    method: &Method,
    h: &HeaderMap,
) -> Result<Identity, Response> {
    let (id, by_cookie) = who(gw, h).await?;
    if id.kind != "person" {
        return Err(say(
            StatusCode::FORBIDDEN,
            "agent_token",
            "An agent's token does not open the owner's controls.",
            false,
        ));
    }
    if by_cookie && *method != Method::GET {
        if let Some(origin) = header_str(h, "origin") {
            let host = header_str(h, "host").unwrap_or("");
            if origin.split_once("://").map(|(_, h)| h) != Some(host) {
                return Err(say(
                    StatusCode::FORBIDDEN,
                    "other_origin",
                    "This write comes from another site.",
                    false,
                ));
            }
        }
    }
    match frame::is_owner(&gw.db, &id.team, &id.name).await {
        Ok(true) => Ok(id),
        Ok(false) => Err(say(
            StatusCode::FORBIDDEN,
            "not_owner",
            "Only an owner of the team can do this.",
            false,
        )),
        Err(e) => Err(frame_down(e)),
    }
}

/// A person who may change this agent of their team: an owner of the team, or the person
/// that the agent belongs to. A member gets 403 for the agent of another person.
async fn keeper(
    gw: &Gateway,
    method: &Method,
    h: &HeaderMap,
    name: &str,
) -> Result<Identity, Response> {
    let id = person(gw, method, h).await?;
    match frame::is_owner(&gw.db, &id.team, &id.name).await {
        Ok(true) => return Ok(id),
        Ok(false) => {}
        Err(e) => return Err(frame_down(e)),
    }
    match frame::agent_person(&gw.db, &id.team, name).await {
        Ok(Some(p)) if p == id.name => Ok(id),
        Ok(Some(_)) => Err(not_your_agent()),
        Ok(None) => Err(say(
            StatusCode::NOT_FOUND,
            "no_agent",
            "The team has no agent of this name.",
            false,
        )),
        Err(e) => Err(frame_down(e)),
    }
}

fn not_your_agent() -> Response {
    say(
        StatusCode::FORBIDDEN,
        "not_your_agent",
        "This agent is of another person of the workspace.",
        false,
    )
}

/// An agent, by its token.
async fn agent(gw: &Gateway, h: &HeaderMap) -> Result<Identity, Response> {
    let (id, _) = who(gw, h).await?;
    if id.kind != "agent" {
        return Err(say(
            StatusCode::FORBIDDEN,
            "person_session",
            "This address is for an agent's token.",
            false,
        ));
    }
    Ok(id)
}

/// The MCP address of the gateway, as people and agents reach it.
fn mcp_url(gw: &Gateway, h: &HeaderMap) -> String {
    let door = gw.public_url().map(str::to_string).unwrap_or_else(|| {
        let host = header_str(h, "host").unwrap_or("localhost");
        let scheme = if https(None, h) { "https" } else { "http" };
        format!("{scheme}://{host}")
    });
    format!("{door}/mcp")
}

fn seconds_since(at: &Value) -> Option<i64> {
    let t = at.as_str()?;
    let then = dolton_core::collab::ms_of_rfc3339(t)? as i64 / 1000;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    Some(now - then)
}

/// The host of a webhook URL, for the owner's list (the rest may hold a secret).
fn host_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
}

async fn list_agents(State(gw): State<Arc<Gateway>>, method: Method, h: HeaderMap) -> Response {
    let id = match owner(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let rows = match frame::agents_list(&gw.db, Some(&id.team)).await {
        Ok(r) => r,
        Err(e) => return frame_down(e),
    };
    let mut agents: Vec<Value> = Vec::new();
    for r in rows {
        let name = r["name"].as_str().unwrap_or("").to_string();
        let not_picked_up = match gw.wake.not_picked_up(&gw.db, &id.team, &name).await {
            Ok(n) => n,
            Err(e) => return frame_down(e),
        };
        agents.push({
            let live = r["live_tokens"].as_u64().unwrap_or(0) > 0;
            let pasted = r["pasted_tokens"].as_u64().unwrap_or(0) > 0;
            let recent = seconds_since(&r["last_used"]).is_some_and(|s| s < 180);
            let wake = match r["wake_kind"].as_str() {
                Some(kind) => json!({"kind": kind, "to": host_of(r["wake_url"].as_str().unwrap_or(""))}),
                None => Value::Null,
            };
            let lw = &r["last_wake"];
            let outcome = lw["outcome"].as_str().unwrap_or("");
            let running = lw["kind"] == "local" && outcome == "sent" && lw["ended"].is_null();
            let state = if !wake.is_null() && running {
                "working"
            } else if live && (gw.wake.connected(&id.team, &name) || recent) {
                "connected"
            } else if !wake.is_null() && outcome == "failed" {
                "wake_failed"
            } else if !wake.is_null() && outcome == "asked" {
                "waiting_for_you"
            } else if !wake.is_null() && outcome == "busy" {
                "busy"
            } else if live && !wake.is_null() {
                "asleep"
            } else {
                "not_connected"
            };
            json!({
                "name": name, "role": r["role"], "vendor": r["vendor"], "token": pasted,
                "last_used": r["last_used"], "wake": wake, "last_wake": r["last_wake"], "state": state,
                // its last call of work, also when it came on the connection of another agent (`crate::shared`)
                "last_call": r["last_call"]["at"],
                "not_picked_up": not_picked_up,
            })
        });
    }
    Json(json!({"mcp": mcp_url(&gw, &h), "agents": agents})).into_response()
}

#[derive(Deserialize)]
struct NewAgent {
    #[serde(default)]
    name: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    vendor: String,
}

async fn add_agent(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    body: Result<Json<NewAgent>, axum::extract::rejection::JsonRejection>,
) -> Response {
    // each person of the team connects agents of their own
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let Ok(Json(a)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send the agent's name, role and kind as JSON.",
            false,
        );
    };
    let name = a.name.trim().to_lowercase();
    if a.role.trim().is_empty() {
        return say(
            StatusCode::BAD_REQUEST,
            "no_role",
            "Say in one sentence what the agent does.",
            false,
        );
    }
    let vendor = if a.vendor.is_empty() {
        "other"
    } else {
        a.vendor.as_str()
    };
    let name = match frame::agent_name_for(&gw.db, &id.team, &name, &id.name).await {
        Ok(n) => n,
        Err(e) => {
            return say(
                StatusCode::BAD_REQUEST,
                "bad_agent",
                &format!("{e:#}"),
                false,
            )
        }
    };
    // A flow that this person left before the agent's first call (the app closed in the
    // middle): the name is free again, and the old key is of no use to anyone.
    if let Ok(list) = frame::agents_list(&gw.db, Some(&id.team)).await {
        let left = list.iter().any(|x| {
            x["name"] == name.as_str() && x["person"] == id.name.as_str() && !has_joined(x)
        });
        if left && frame::agent_remove(&gw.db, &id.team, &name).await.is_ok() {
            gw.wake.forget(&id.team, &name);
        }
    }
    match frame::agent_add(&gw.db, &id.team, &name, &a.role, &id.name, vendor).await {
        Ok(token) => {
            tracing::info!(team = %id.team, agent = %name, "a person added an agent");
            no_store(
                (
                    StatusCode::CREATED,
                    Json(json!({"name": name, "token": token, "mcp": mcp_url(&gw, &h)})),
                )
                    .into_response(),
            )
        }
        Err(e) => say(StatusCode::BAD_REQUEST, "refused", &plain(&e), false),
    }
}

/// The words of an admin error for the owner's app: the first sentence,
/// with no admin command in it.
fn plain(e: &anyhow::Error) -> String {
    let text = format!("{e:#}");
    let first = text.split(": give it").next().unwrap_or(&text);
    let first = first.split(": add it with").next().unwrap_or(first);
    let mut s = first.trim().to_string();
    if let Some(c) = s.get(0..1) {
        s = c.to_uppercase() + &s[1..];
    }
    if !s.ends_with('.') {
        s.push('.');
    }
    s
}

async fn known(gw: &Gateway, team: &str, name: &str) -> Result<(), Response> {
    match frame::agent_exists(&gw.db, team, name).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(say(
            StatusCode::NOT_FOUND,
            "no_agent",
            "The team has no agent of this name.",
            false,
        )),
        Err(e) => Err(frame_down(e)),
    }
}

async fn new_token(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let id = match keeper(&gw, &method, &h, &name).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    if let Err(r) = known(&gw, &id.team, &name).await {
        return r;
    }
    match frame::token_rotate(&gw.db, &id.team, &name).await {
        Ok(token) => {
            tracing::info!(team = %id.team, agent = %name, "a new token was made");
            no_store(
                Json(json!({"name": name, "token": token, "mcp": mcp_url(&gw, &h)}))
                    .into_response(),
            )
        }
        Err(e) => say(StatusCode::BAD_REQUEST, "refused", &plain(&e), false),
    }
}

async fn revoke_token(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let id = match keeper(&gw, &method, &h, &name).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    if let Err(r) = known(&gw, &id.team, &name).await {
        return r;
    }
    match frame::token_revoke_pasted(&gw.db, &id.team, &name).await {
        Ok(n) => Json(json!({"name": name, "revoked": n})).into_response(),
        Err(e) => frame_down(e),
    }
}

#[derive(Deserialize)]
struct NewWake {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    key: String,
}

/// The key of a webhook as a person pastes it. A program shows it as a header
/// (`Authorization: Bearer <key>`), and a person copies the whole line: the
/// key is the part after those words. The door sends it as a Bearer itself.
pub fn webhook_key(pasted: &str) -> String {
    let mut k = pasted.trim();
    for lead in ["authorization:", "authorization", "bearer"] {
        if k.len() >= lead.len() && k[..lead.len()].eq_ignore_ascii_case(lead) {
            let rest = &k[lead.len()..];
            if lead.ends_with(':') || rest.starts_with([' ', '\t', ':']) {
                k = rest.trim_start_matches([' ', '\t', ':']);
            }
        }
    }
    k.trim().to_string()
}

async fn set_wake(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(name): Path<String>,
    body: Result<Json<NewWake>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let id = match keeper(&gw, &method, &h, &name).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let Ok(Json(w)) = body else {
        return say(StatusCode::BAD_REQUEST, "bad_body", "Send the wake as JSON: {\"kind\": \"webhook\", \"url\": …, \"key\": …} or {\"kind\": \"local\"}.", false);
    };
    let setting = match w.kind.as_str() {
        "webhook" => {
            if let Err(e) = crate::wake::resolve_url(&w.url, gw.wake.rules.allow_loopback).await {
                return say(StatusCode::BAD_REQUEST, "bad_url", &format!("{e:#}"), false);
            }
            if webhook_key(&w.key).is_empty() {
                return say(
                    StatusCode::BAD_REQUEST,
                    "no_key",
                    "Paste the webhook key too.",
                    false,
                );
            }
            WakeSetting {
                kind: "webhook".into(),
                url: w.url.trim().to_string(),
                sealed_key: gw.wake.seal(&webhook_key(&w.key)),
            }
        }
        "local" => WakeSetting {
            kind: "local".into(),
            url: String::new(),
            sealed_key: String::new(),
        },
        _ => {
            return say(
                StatusCode::BAD_REQUEST,
                "bad_kind",
                "The kind of a wake is webhook or local.",
                false,
            )
        }
    };
    match frame::set_wake(&gw.db, &id.team, &name, Some(&setting)).await {
        Ok(true) => {
            tracing::info!(team = %id.team, agent = %name, kind = %setting.kind, "a wake was set");
            Json(json!({"name": name, "wake": {"kind": setting.kind, "to": host_of(&setting.url)}}))
                .into_response()
        }
        Ok(false) => say(
            StatusCode::NOT_FOUND,
            "no_agent",
            "The team has no agent of this name.",
            false,
        ),
        Err(e) => frame_down(e),
    }
}

async fn clear_wake(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let id = match keeper(&gw, &method, &h, &name).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match frame::set_wake(&gw.db, &id.team, &name, None).await {
        Ok(true) => Json(json!({"name": name, "wake": null})).into_response(),
        Ok(false) => say(
            StatusCode::NOT_FOUND,
            "no_agent",
            "The team has no agent of this name.",
            false,
        ),
        Err(e) => frame_down(e),
    }
}

async fn list_wakes(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let id = match owner(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let last = q.get("last").and_then(|n| n.parse().ok()).unwrap_or(20);
    match frame::wakes_list(
        &gw.db,
        Some(&id.team),
        q.get("agent").map(String::as_str),
        last,
    )
    .await
    {
        Ok(rows) => Json(json!({"wakes": rows})).into_response(),
        Err(e) => frame_down(e),
    }
}

#[derive(Deserialize)]
struct WorkAgent {
    name: String,
    #[serde(default)]
    count: u64,
    #[serde(default)]
    waiting: bool,
    #[serde(default)]
    items: Vec<crate::wake::WorkItem>,
}

#[derive(Deserialize)]
struct Work {
    team: String,
    #[serde(default)]
    agents: Vec<WorkAgent>,
    /// When the team's next feed or date is due, in milliseconds; 0: nothing is due
    /// (`crate::runner`).
    #[serde(default)]
    due: Option<i64>,
}

/// The team's machine: work waits for these agents. Its work secret as Bearer.
async fn work(
    State(gw): State<Arc<Gateway>>,
    h: HeaderMap,
    body: Result<Json<Work>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let secret = header_str(&h, "authorization")
        .and_then(|a| a.trim().split_once(' '))
        .filter(|(s, _)| s.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim().to_string());
    let Ok(Json(w)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {\"team\": …, \"agents\": [{\"name\": …, \"count\": …, \"waiting\": …}]}.",
            false,
        );
    };
    let ok = match &secret {
        Some(s) => match frame::work_secret_ok(&gw.db, &w.team, s).await {
            Ok(ok) => ok,
            Err(e) => return frame_down(e),
        },
        None => false,
    };
    if !ok {
        return say(
            StatusCode::UNAUTHORIZED,
            "no_work_secret",
            "A report of work needs the team's work secret (DOLTON_WORK_SECRET of the team's machine, from `dolton-gateway team secret`).",
            false,
        );
    }
    if let Some(due) = w.due {
        if let Err(e) = crate::runner::due_set(&gw.db, &w.team, due).await {
            return frame_down(e);
        }
    }
    let mut out = Vec::new();
    for a in w.agents.iter().take(200) {
        match gw
            .wake
            .work(&gw.db, &w.team, &a.name, a.count, a.waiting, &a.items)
            .await
        {
            Ok(woke) => out.push(woke.json(&a.name)),
            Err(e) => return frame_down(e),
        }
    }
    Json(json!({"agents": out})).into_response()
}

/// A runner holds this for its agent: a wake, or 204 after the hold.
async fn hold_wake(State(gw): State<Arc<Gateway>>, h: HeaderMap) -> Response {
    let id = match agent(&gw, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match gw.wake.hold(&gw.db, &id.team, &id.name).await {
        Ok(Some(w)) => {
            tracing::info!(team = %id.team, agent = %id.name, "a runner took a wake");
            no_store(
                Json(
                    json!({"wake": w["id"], "count": w["count"], "text": crate::wake::SENTENCE,
                    "items": w["items"], "all": w["all"]}),
                )
                .into_response(),
            )
        }
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => frame_down(e),
    }
}

#[derive(Deserialize)]
struct Report {
    outcome: String,
    #[serde(default)]
    cost_usd: Option<f64>,
    #[serde(default)]
    turns: Option<u64>,
    #[serde(default)]
    ms: Option<u64>,
    #[serde(default)]
    words: Option<String>,
}

/// The runner: how the run of a wake ended.
async fn report_wake(
    State(gw): State<Arc<Gateway>>,
    h: HeaderMap,
    Path(wake): Path<String>,
    body: Result<Json<Report>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let id = match agent(&gw, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let Ok(Json(r)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {\"outcome\": \"done\" | \"failed\" | \"stopped\", …}.",
            false,
        );
    };
    if !["done", "failed", "stopped", "asked", "busy"].contains(&r.outcome.as_str()) {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_outcome",
            "The outcome of a run is done, failed, stopped, asked or busy.",
            false,
        );
    }
    let news = WakeNews {
        outcome: r.outcome,
        cost_usd: r.cost_usd.filter(|c| c.is_finite() && *c >= 0.0),
        turns: r.turns,
        ms: r.ms,
        words: r.words,
        ended: true,
        ..Default::default()
    };
    match frame::wake_report(&gw.db, &id.team, &id.name, &wake, &news).await {
        Ok(true) => Json(json!({"wake": wake})).into_response(),
        Ok(false) => say(
            StatusCode::NOT_FOUND,
            "no_wake",
            "This agent has no such wake.",
            false,
        ),
        Err(e) => frame_down(e),
    }
}

#[derive(Deserialize)]
struct MoveTo {
    /// The id of the team that the agent goes to.
    to: String,
}

/// `POST /_frame/agents/{name}/move` `{to}`: the owner puts an agent of this team into
/// another team that they own. The agent keeps its tokens and its wake.
async fn move_agent(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(name): Path<String>,
    body: Result<Json<MoveTo>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let id = match owner(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let Ok(Json(m)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {to} as JSON: the id of the other team.",
            false,
        );
    };
    // an agent that is in this team already: only the team's machine learns it again
    if m.to == id.team {
        return match frame::agent_exists(&gw.db, &id.team, &name).await {
            Ok(true) => match crate::serve::introduce(&gw, &id.team, &name).await {
                Ok(()) => Json(json!({"name": name, "team": m.to})).into_response(),
                Err(e) => say(
                    StatusCode::BAD_GATEWAY,
                    "upstream_down",
                    &format!("{e:#}"),
                    false,
                ),
            },
            Ok(false) => say(
                StatusCode::NOT_FOUND,
                "no_agent",
                "The team has no agent of this name.",
                false,
            ),
            Err(e) => frame_down(e),
        };
    }
    match frame::is_owner(&gw.db, &m.to, &id.name).await {
        Ok(true) => {}
        Ok(false) => {
            return say(
                StatusCode::FORBIDDEN,
                "not_owner",
                "You are not an owner of the other team.",
                false,
            )
        }
        Err(e) => return frame_down(e),
    }
    match frame::agent_move(&gw.db, &id.team, &name, &m.to).await {
        Ok(()) => {
            gw.wake.forget(&id.team, &name);
            tracing::info!(from = %id.team, to = %m.to, agent = %name, "an owner moved an agent");
            // the other team's machine learns the agent now, not at the agent's next call
            if let Err(e) = crate::serve::introduce(&gw, &m.to, &name).await {
                tracing::warn!(team = %m.to, agent = %name, "the team's machine did not take the moved agent yet: {e:#}");
            }
            Json(json!({"name": name, "team": m.to})).into_response()
        }
        Err(e) => say(StatusCode::BAD_REQUEST, "no_move", &format!("{e:#}"), false),
    }
}

async fn remove_agent(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let id = match keeper(&gw, &method, &h, &name).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match frame::agent_remove(&gw.db, &id.team, &name).await {
        Ok(true) => {
            gw.wake.forget(&id.team, &name);
            tracing::info!(team = %id.team, agent = %name, "an agent was removed");
            Json(json!({"name": name, "removed": true})).into_response()
        }
        Ok(false) => say(
            StatusCode::NOT_FOUND,
            "no_agent",
            "The team has no agent of this name.",
            false,
        ),
        Err(e) => frame_down(e),
    }
}

/// `DELETE /_frame/agents/{name}/unused`: the person left the flow that made this agent.
/// It goes only when it never joined: an agent that made a call in the meantime stays,
/// and the answer says so (409 `joined`). The check is here, at the one place that knows.
async fn remove_unused_agent(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let agents = match frame::agents_list(&gw.db, Some(&id.team)).await {
        Ok(a) => a,
        Err(e) => return frame_down(e),
    };
    let Some(agent) = agents.iter().find(|a| a["name"] == name.as_str()) else {
        // nothing of it is here: what the person wanted is true
        return Json(json!({"name": name, "removed": false})).into_response();
    };
    if agent["person"] != id.name.as_str() {
        match frame::is_owner(&gw.db, &id.team, &id.name).await {
            Ok(true) => {}
            Ok(false) => return not_your_agent(),
            Err(e) => return frame_down(e),
        }
    }
    if has_joined(agent) {
        return say(
            StatusCode::CONFLICT,
            "joined",
            "This agent made a call: it is an agent of the team now.",
            false,
        );
    }
    match frame::agent_remove(&gw.db, &id.team, &name).await {
        Ok(_) => {
            gw.wake.forget(&id.team, &name);
            Json(json!({"name": name, "removed": true})).into_response()
        }
        Err(e) => frame_down(e),
    }
}

/// An agent has joined when it made a call or has a wake. Before that it is a key that waits.
/// A call with a key that was revoked later counts: a new token does not undo the first call.
fn has_joined(agent: &Value) -> bool {
    agent["called"] == true
        || !agent["last_used"].is_null()
        || agent["last_call"].is_object()
        || agent["wake_kind"].is_string()
}

/// A token for the wake of one computer: never shown to the owner, kept by that app.
async fn new_wake_token(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let id = match keeper(&gw, &method, &h, &name).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    if let Err(r) = known(&gw, &id.team, &name).await {
        return r;
    }
    match frame::local_token_new(&gw.db, &id.team, &name).await {
        Ok((token, row)) => {
            no_store(Json(json!({"name": name, "wake_token": token, "id": row})).into_response())
        }
        Err(e) => say(StatusCode::BAD_REQUEST, "refused", &plain(&e), false),
    }
}

async fn revoke_wake_token(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path((name, row)): Path<(String, String)>,
) -> Response {
    let id = match keeper(&gw, &method, &h, &name).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match frame::local_token_revoke(&gw.db, &id.team, &name, &row).await {
        Ok(revoked) => Json(json!({"name": name, "revoked": revoked})).into_response(),
        Err(e) => frame_down(e),
    }
}

async fn get_team(State(gw): State<Arc<Gateway>>, h: HeaderMap) -> Response {
    let (id, _) = match who(&gw, &h).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    if id.kind != "person" {
        return say(
            StatusCode::FORBIDDEN,
            "agent_token",
            "An agent's token does not open the owner's controls.",
            false,
        );
    }
    let owner = frame::is_owner(&gw.db, &id.team, &id.name)
        .await
        .unwrap_or(false);
    match frame::team_name(&gw.db, &id.team).await {
        Ok(name) => {
            // what the runner behind the feeds did last: a team whose machine did not
            // answer is shown to its people
            let runner = crate::runner::state(&gw.db, &id.team)
                .await
                .unwrap_or(Value::Null);
            Json(json!({"id": id.team, "name": name, "owner": owner, "runner": runner}))
                .into_response()
        }
        Err(e) => frame_down(e),
    }
}

/// The people of the workspace, each with their agents: for every person of it.
async fn list_people(State(gw): State<Arc<Gateway>>, method: Method, h: HeaderMap) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match frame::people(&gw.db, &id.team).await {
        Ok(list) => no_store(Json(json!({"people": list, "me": id.name})).into_response()),
        Err(e) => frame_down(e),
    }
}

/// A person of the workspace makes an invite to it: a link for one new person.
/// Only an owner brings a new person in: a member does not widen who reads the workspace.
async fn new_invite(State(gw): State<Arc<Gateway>>, method: Method, h: HeaderMap) -> Response {
    let id = match owner(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match frame::invite_new(&gw.db, &id.team, &id.name).await {
        Ok(code) => {
            let door = mcp_url(&gw, &h);
            let door = door.trim_end_matches("/mcp");
            tracing::info!(team = %id.team, by = %id.name, "an invite to the workspace was made");
            no_store(
                (
                    StatusCode::CREATED,
                    Json(json!({"link": format!("{door}/join?invite={code}"), "days": frame::INVITE_DAYS})),
                )
                    .into_response(),
            )
        }
        Err(e) => frame_down(e),
    }
}

/// An owner of the workspace takes another person out of it.
async fn remove_person(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(other): Path<String>,
) -> Response {
    let id = match owner(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    if other == id.name {
        return say(
            StatusCode::BAD_REQUEST,
            "yourself",
            "You cannot take yourself out of the workspace.",
            false,
        );
    }
    match frame::person_out(&gw.db, &id.team, &other).await {
        Ok(()) => {
            tracing::info!(team = %id.team, by = %id.name, person = %other, "a person was taken out of the workspace");
            Json(json!({"removed": other})).into_response()
        }
        Err(e) => say(
            StatusCode::BAD_REQUEST,
            "no_person",
            &format!("{e:#}"),
            false,
        ),
    }
}

/// A person, by their session; a write by cookie only from the gateway's own origin.
async fn person(gw: &Gateway, method: &Method, h: &HeaderMap) -> Result<Identity, Response> {
    let (id, by_cookie) = who(gw, h).await?;
    if id.kind != "person" {
        return Err(say(
            StatusCode::FORBIDDEN,
            "agent_token",
            "An agent's token does not open the workspaces of a person.",
            false,
        ));
    }
    if by_cookie && *method != Method::GET {
        if let Some(origin) = header_str(h, "origin") {
            let host = header_str(h, "host").unwrap_or("");
            if origin.split_once("://").map(|(_, h)| h) != Some(host) {
                return Err(say(
                    StatusCode::FORBIDDEN,
                    "other_origin",
                    "This write comes from another site.",
                    false,
                ));
            }
        }
    }
    Ok(id)
}

/// `GET /_frame/teams`: the workspaces of the person, and which one this session is in.
/// `GET /_frame/home`: what the first page of the app shows, above the workspaces: the
/// person, each workspace that they own with its agents, and the agents that are in no
/// workspace now. An agent belongs to the person; a workspace is where it works.
async fn home_of(State(gw): State<Arc<Gateway>>, method: Method, h: HeaderMap) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let teams = match frame::teams_of(&gw.db, &id.name).await {
        Ok(t) => t,
        Err(e) => return frame_down(e),
    };
    let mut workspaces = Vec::new();
    let mut resting = Vec::new();
    for (team, name) in &teams {
        let owner = match frame::is_owner(&gw.db, team, &id.name).await {
            Ok(o) => o,
            Err(e) => return frame_down(e),
        };
        // the agents of this person only: the agents of the other people of a workspace
        // are theirs
        let agents: Vec<Value> = match frame::agents_list(&gw.db, Some(team)).await {
            Ok(a) => a
                .into_iter()
                .filter(|a| a["person"] == id.name.as_str())
                .collect(),
            Err(e) => return frame_down(e),
        };
        let row = |a: &Value| json!({"name": a["name"], "vendor": a["vendor"], "on": a["connected"], "team": team, "joined": has_joined(a)});
        workspaces.push(json!({
            "id": team, "name": name, "current": *team == id.team, "owner": owner,
            "agents": agents.iter().filter(|a| a["out"] != true).map(row).collect::<Vec<_>>(),
        }));
        resting.extend(agents.iter().filter(|a| a["out"] == true).map(row));
    }
    let spare = frame::spares_left(&gw.db).await.unwrap_or(0) > 0;
    Json(json!({
        "person": {"id": id.name, "name": id.display},
        "workspaces": workspaces,
        "resting": resting,
        "canAdd": spare,
    }))
    .into_response()
}

/// `GET /_frame/needs`: the questions of agents that wait for this person, in each
/// workspace that they are a person of: who asks, in which workspace and conversation, and
/// the first line.
/// The gateway asks each team's machine as this person, so a machine gives what it gives
/// to that person in its own pages and no more. A machine that does not answer in time is
/// named in `silent`, and the other workspaces still show.
async fn needs_of(State(gw): State<Arc<Gateway>>, method: Method, h: HeaderMap) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    // the answer holds words of the team: a page of another site does not ask for it
    if let Some(origin) = header_str(&h, "origin") {
        let host = header_str(&h, "host").unwrap_or("");
        if origin.split_once("://").map(|(_, h)| h) != Some(host) {
            return say(
                StatusCode::FORBIDDEN,
                "other_origin",
                "This read comes from another site.",
                false,
            );
        }
    }
    let teams = match frame::teams_of(&gw.db, &id.name).await {
        Ok(t) => t,
        Err(e) => return frame_down(e),
    };
    let asked = futures_util::future::join_all(teams.iter().map(|(team, _)| {
        let (gw, id) = (&gw, &id);
        async move {
            let role = match frame::is_owner(&gw.db, team, &id.name).await? {
                true => "owner",
                false => "member",
            };
            crate::serve::waiting_for(gw, team, &id.name, role, &id.display).await
        }
    }))
    .await;
    let mut needs = Vec::new();
    let mut silent = Vec::new();
    for ((team, name), answer) in teams.iter().zip(asked) {
        let list = match answer {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!(team = %team, "the team's machine gave no questions: {e:#}");
                silent.push(json!(team));
                continue;
            }
        };
        for c in list {
            let Some(last) = c["messages"].as_array().and_then(|m| m.last()) else {
                continue;
            };
            let line: String = last["text"]
                .as_str()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(280)
                .collect();
            needs.push(json!({
                "id": format!("{team}/{}", c["id"].as_str().unwrap_or("")),
                "workspace": team, "where": name, "conversation": c["id"],
                "author": last["author"], "agent": last["author_name"],
                "text": line,
            }));
        }
    }
    no_store(Json(json!({"needs": needs, "silent": silent})).into_response())
}

#[derive(Deserialize)]
struct Assign {
    /// The agent, and the workspace that the frame keeps it in now.
    agent: String,
    team: String,
    /// The workspace that it goes to; empty: it goes to none.
    #[serde(default)]
    to: String,
}

/// `POST /_frame/home/assign` `{agent, team, to}`: the person puts an agent of theirs into
/// a workspace, or takes it out of every workspace. The agent keeps its sign-in and its
/// wake; the machines of the teams learn the change at once.
async fn assign(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    body: Result<Json<Assign>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let Ok(Json(a)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {agent, team, to} as JSON.",
            false,
        );
    };
    // a person puts an agent of their own in and out of the workspaces that they are a person of
    for team in [a.team.as_str(), a.to.as_str()] {
        if team.is_empty() {
            continue;
        }
        match frame::is_member(&gw.db, team, &id.name).await {
            Ok(true) => {}
            Ok(false) => {
                return say(
                    StatusCode::FORBIDDEN,
                    "not_member",
                    "You are no member of this workspace.",
                    false,
                )
            }
            Err(e) => return frame_down(e),
        }
    }
    match frame::agent_person(&gw.db, &a.team, &a.agent).await {
        Ok(Some(p)) if p == id.name => {}
        Ok(_) => return not_your_agent(),
        Err(e) => return frame_down(e),
    }
    let done = if a.to.is_empty() {
        frame::agent_out(&gw.db, &a.team, &a.agent, true).await
    } else if a.to == a.team {
        frame::agent_out(&gw.db, &a.team, &a.agent, false).await
    } else {
        match frame::agent_move(&gw.db, &a.team, &a.agent, &a.to).await {
            Ok(()) => frame::agent_out(&gw.db, &a.to, &a.agent, false).await,
            Err(e) => Err(e),
        }
    };
    if let Err(e) = done {
        return say(
            StatusCode::BAD_REQUEST,
            "no_change",
            &format!("{e:#}"),
            false,
        );
    }
    gw.wake.forget(&a.team, &a.agent);
    // the machines of the teams: the old one forgets the agent, the new one learns it
    if a.to != a.team {
        if let Err(e) = crate::serve::forget(&gw, &a.team, &a.agent, &id.name, &id.display).await {
            tracing::warn!(team = %a.team, agent = %a.agent, "the team's machine did not forget the agent yet: {e:#}");
        }
    }
    if !a.to.is_empty() {
        if let Err(e) = crate::serve::introduce(&gw, &a.to, &a.agent).await {
            tracing::warn!(team = %a.to, agent = %a.agent, "the team's machine did not take the agent yet: {e:#}");
        }
    }
    tracing::info!(from = %a.team, to = %a.to, agent = %a.agent, "a person put an agent in a workspace");
    Json(json!({"agent": a.agent, "team": a.to})).into_response()
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

/// `POST /_frame/home/workspaces` `{name}`: a new workspace of the person, from the teams
/// that are ready. 409: none is ready now.
async fn new_workspace(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    body: Result<Json<Named>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let Ok(Json(n)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {name} as JSON.",
            false,
        );
    };
    match frame::claim_spare_for(&gw.db, &id.name, &n.name).await {
        Ok(Some(team)) => {
            tracing::info!(team = %team, "a person made a new workspace");
            let name = frame::team_name(&gw.db, &team).await.unwrap_or(n.name);
            Json(json!({"id": team, "name": name})).into_response()
        }
        Ok(None) => say(
            StatusCode::CONFLICT,
            "no_spare",
            "No new workspace is ready now. Dolton's makers add more: try again later.",
            false,
        ),
        Err(e) => say(
            StatusCode::BAD_REQUEST,
            "bad_name",
            &format!("{e:#}"),
            false,
        ),
    }
}

/// `POST /_frame/home/workspaces/{id}/name` `{name}`: the owner gives a workspace a new name.
async fn rename_workspace(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(team): Path<String>,
    body: Result<Json<Named>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let Ok(Json(n)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {name} as JSON.",
            false,
        );
    };
    match frame::is_owner(&gw.db, &team, &id.name).await {
        Ok(true) => {}
        Ok(false) => {
            return say(
                StatusCode::FORBIDDEN,
                "not_owner",
                "You are not an owner of this workspace.",
                false,
            )
        }
        Err(e) => return frame_down(e),
    }
    match frame::set_team_name(&gw.db, &team, &n.name).await {
        Ok(name) => Json(json!({"id": team, "name": name})).into_response(),
        Err(e) => say(
            StatusCode::BAD_REQUEST,
            "bad_name",
            &format!("{e:#}"),
            false,
        ),
    }
}

async fn list_teams(State(gw): State<Arc<Gateway>>, method: Method, h: HeaderMap) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match frame::teams_of(&gw.db, &id.name).await {
        Ok(teams) => Json(json!({
            "teams": teams.iter().map(|(team, name)| json!({
                "id": team, "name": name, "current": *team == id.team,
            })).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(e) => frame_down(e),
    }
}

/// `POST /_frame/teams/{id}/session`: the person changes the workspace. The answer holds
/// the session of the person in that workspace, one time.
async fn team_session(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(team): Path<String>,
) -> Response {
    let id = match person(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    match frame::session_in(&gw.db, &id.name, &team).await {
        Ok(Some(token)) => {
            tracing::info!(person = %id.name, team = %team, "a person changed the workspace");
            let name = frame::team_name(&gw.db, &team).await.unwrap_or_default();
            let mut res = Json(json!({"token": token, "id": team, "name": name})).into_response();
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            // a browser keeps its session as a cookie: the page of the workspace changes
            // the workspace with this one call
            let secure = if https(gw.public_url(), &h) {
                "; Secure"
            } else {
                ""
            };
            if let Ok(v) = HeaderValue::from_str(&format!(
                "{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
                crate::serve::COOKIE,
                frame::SESSION_DAYS * 86_400
            )) {
                res.headers_mut().append(header::SET_COOKIE, v);
            }
            res
        }
        Ok(None) => say(
            StatusCode::FORBIDDEN,
            "not_member",
            "You are no member of this workspace.",
            false,
        ),
        Err(e) => frame_down(e),
    }
}

#[derive(Deserialize)]
struct TeamName {
    #[serde(default)]
    name: String,
}

async fn set_team(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    body: Result<Json<TeamName>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let id = match owner(&gw, &method, &h).await {
        Ok(id) => id,
        Err(r) => return r,
    };
    let Ok(Json(t)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {\"name\": …}.",
            false,
        );
    };
    match frame::set_team_name(&gw.db, &id.team, &t.name).await {
        Ok(name) => {
            gw.forget_identities();
            tracing::info!(team = %id.team, "an owner renamed the team");
            Json(json!({"id": id.team, "name": name})).into_response()
        }
        Err(e) => say(StatusCode::BAD_REQUEST, "bad_name", &plain(&e), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_of_a_webhook_is_the_part_after_the_header_words() {
        for pasted in [
            "abc123",
            " Bearer abc123 ",
            "bearer abc123",
            "Authorization: Bearer abc123",
            "authorization:Bearer   abc123",
        ] {
            assert_eq!(webhook_key(pasted), "abc123", "{pasted:?}");
        }
        // a key that only starts with the letters of a header word is kept whole
        assert_eq!(webhook_key("bearerOfNews42"), "bearerOfNews42");
        assert_eq!(webhook_key("  "), "");
    }
}
