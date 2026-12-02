//! The MCP server over Streamable HTTP, at `/mcp` of the service: an agent of the team
//! connects here (Claude Code: `claude mcp add --transport http dolton <address>/mcp`).
//! A POST carries one JSON-RPC message, or a batch, and its answer is JSON. `initialize`
//! opens a session: its id comes back in `Mcp-Session-Id` and goes with each request
//! after it; DELETE ends it. The server is `crate::mcp::HttpServer`, in the team of the
//! service.
//!
//! At a hosted team the agent's name and role come from the door's pass (`crate::pass`),
//! not from a token kept in the team. With no pass (a request from this computer, on the
//! loopback port), the session takes the name of `X-Dalton-Agent` (and the role of
//! `X-Dalton-Role`), or the name in the address itself: `/mcp?agent=codex`; else it names
//! itself after its program. So a program joins a team on this computer with one address
//! and nothing else.

use crate::http::Http;
use crate::mcp::HttpServer;
use crate::pass::Who;
use axum::body::Bytes;
use axum::extract::{Extension, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The header of the session id.
pub const SESSION_HEADER: &str = "mcp-session-id";
/// A session that made no request for this long ends.
const QUIET_END: Duration = Duration::from_secs(2 * 3600);

struct Live {
    server: HttpServer,
    /// The agent of the pass that opened it: a request of another agent
    /// does not reach it.
    agent: Option<String>,
    last: Mutex<Instant>,
}

/// The sessions over HTTP of one service.
#[derive(Clone, Default)]
pub struct Sessions {
    live: Arc<Mutex<HashMap<String, Arc<Live>>>>,
    ticking: Arc<std::sync::atomic::AtomicBool>,
}

impl Sessions {
    /// The agents with a session over HTTP that made a request in the last `within`.
    pub fn agents_on(&self, within: Duration) -> std::collections::HashSet<String> {
        self.live
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.last.lock().unwrap().elapsed() <= within)
            .filter_map(|s| s.agent.clone())
            .collect()
    }

    fn get(&self, id: &str) -> Option<Arc<Live>> {
        self.live.lock().unwrap().get(id).cloned()
    }

    /// Every second: the presence of each session and the end of its quiet
    /// turns; a session that has been quiet for `QUIET_END` ends.
    fn tick_on(&self) {
        if self.ticking.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let live = self.live.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            let all: Vec<(String, Arc<Live>)> = live
                .lock()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            for (id, s) in all {
                if s.last.lock().unwrap().elapsed() > QUIET_END {
                    live.lock().unwrap().remove(&id);
                    s.server.end();
                    continue;
                }
                s.server.tick();
            }
        });
    }
}

fn session_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get(SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn rpc_error(status: StatusCode, message: &str) -> Response {
    (
        status,
        Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": message}})),
    )
        .into_response()
}

/// The name in the address of a request: `agent=codex` in its query.
pub fn agent_in_query(query: Option<&str>) -> Option<String> {
    query?
        .split('&')
        .find_map(|part| part.strip_prefix("agent="))
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_string)
}

/// The agent of a request: the pass's, else (this computer, no pass) the name of
/// `X-Dalton-Agent` with the role of `X-Dalton-Role`, else the name in the address, else
/// none.
fn agent_of(
    who: Option<&Who>,
    headers: &HeaderMap,
    query: Option<&str>,
) -> Result<(Option<String>, String), Response> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_string)
    };
    match who {
        Some(w) if w.kind == "agent" => Ok((Some(w.name.clone()), w.role.clone())),
        Some(_) => Err(rpc_error(
            StatusCode::FORBIDDEN,
            "the MCP door is for agents: this pass is of a person",
        )),
        None => Ok((
            header("x-dalton-agent").or_else(|| agent_in_query(query)),
            header("x-dalton-role").unwrap_or_default(),
        )),
    }
}

pub async fn post(
    State(h): State<Http>,
    who: Option<Extension<Who>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let who = who.map(|w| w.0);
    let (agent, role) = match agent_of(who.as_ref(), &headers, uri.query()) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return rpc_error(StatusCode::BAD_REQUEST, "the body is no JSON-RPC message");
    };
    let messages: Vec<Value> = match &msg {
        Value::Array(list) => list.clone(),
        one => vec![one.clone()],
    };
    let opens = messages.iter().any(|m| m["method"] == "initialize");
    let (id, live) = match session_of(&headers) {
        Some(id) if !opens => match h.mcp.get(&id) {
            Some(live) if live.agent == agent => (id, live),
            _ => return rpc_error(StatusCode::NOT_FOUND, "no such session: initialize again"),
        },
        _ if opens => {
            let dir = h.dir.clone();
            let (a, r) = (agent.clone(), role.clone());
            let made =
                tokio::task::spawn_blocking(move || HttpServer::new(&dir, a.as_deref(), &r)).await;
            let server = match made {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => return rpc_error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
                Err(e) => return rpc_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            };
            // a run that a wake started says so: the lean door
            if headers.get("x-dolton-wake").is_some() {
                server.set_woken();
            }
            let id = dolton_core::collab::new_id("mcp");
            let live = Arc::new(Live {
                server,
                agent: agent.clone(),
                last: Mutex::new(Instant::now()),
            });
            h.mcp.live.lock().unwrap().insert(id.clone(), live.clone());
            h.mcp.tick_on();
            (id, live)
        }
        _ => {
            return rpc_error(
                StatusCode::BAD_REQUEST,
                "a request after initialize carries the Mcp-Session-Id of its session",
            )
        }
    };
    *live.last.lock().unwrap() = Instant::now();
    // the program of the agent, as its owner said it at the door: a client's own name is
    // not it (the client of a Grok bot names another program)
    if let Some(program) = headers
        .get("x-dolton-vendor")
        .and_then(|v| v.to_str().ok())
        .and_then(crate::mcp::program_of_vendor)
    {
        live.server.say_program(program);
        if opens {
            if let Some(name) = agent.clone() {
                let h = h.clone();
                let _ = tokio::task::spawn_blocking(move || h.program_is(&name, program)).await;
            }
        }
    }
    // whose agent it is, as the gateway said it. The session reads it for its first
    // words; the team's file gets it after the session's start put the agent there
    let its_person = if opens {
        let person = headers
            .get("x-dolton-person")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|p| crate::workspace::check_person_id(p).is_ok())
            .map(str::to_string);
        let display = headers
            .get("x-dolton-person-name")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, v).ok()
            })
            .and_then(|b| String::from_utf8(b).ok())
            .map(|d| d.trim().to_string())
            .unwrap_or_default();
        agent.clone().zip(person).map(|(name, person)| {
            crate::mcp::say_person(
                &name,
                if display.is_empty() {
                    &person
                } else {
                    &display
                },
            );
            (name, person, display)
        })
    } else {
        None
    };
    let batch = matches!(msg, Value::Array(_));
    let worker = live.clone();
    let answers = tokio::task::spawn_blocking(move || {
        messages
            .iter()
            .filter_map(|m| worker.server.reply(&m.to_string()))
            .collect::<Vec<Value>>()
    })
    .await;
    if let Some((name, person, display)) = its_person {
        let h = h.clone();
        let _ = tokio::task::spawn_blocking(move || h.person_is(&name, &person, &display)).await;
    }
    let answers = match answers {
        Ok(a) => a,
        Err(e) => return rpc_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    *live.last.lock().unwrap() = Instant::now();
    let session = [(header::HeaderName::from_static(SESSION_HEADER), id)];
    if answers.is_empty() {
        return (StatusCode::ACCEPTED, session).into_response();
    }
    let body = if batch {
        Value::Array(answers)
    } else {
        answers.into_iter().next().unwrap_or(Value::Null)
    };
    (StatusCode::OK, session, Json(body)).into_response()
}

/// DELETE: the client ends its session.
pub async fn delete(
    State(h): State<Http>,
    who: Option<Extension<Who>>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let who = who.map(|w| w.0);
    let (agent, _) = match agent_of(who.as_ref(), &headers, uri.query()) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(id) = session_of(&headers) else {
        return rpc_error(StatusCode::BAD_REQUEST, "no Mcp-Session-Id");
    };
    let found = h.mcp.get(&id).filter(|l| l.agent == agent);
    let Some(live) = found else {
        return rpc_error(StatusCode::NOT_FOUND, "no such session");
    };
    h.mcp.live.lock().unwrap().remove(&id);
    let _ = tokio::task::spawn_blocking(move || live.server.end()).await;
    StatusCode::OK.into_response()
}

/// GET: the server sends nothing that no request asked for.
pub async fn get() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST, DELETE")],
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::agent_in_query;

    #[test]
    fn the_address_alone_names_the_agent() {
        assert_eq!(
            agent_in_query(Some("agent=codex")).as_deref(),
            Some("codex")
        );
        assert_eq!(
            agent_in_query(Some("x=1&agent=claude-code")).as_deref(),
            Some("claude-code")
        );
        assert_eq!(agent_in_query(Some("agent=")), None);
        assert_eq!(agent_in_query(Some("theagent=x")), None);
        assert_eq!(agent_in_query(None), None);
    }
}
