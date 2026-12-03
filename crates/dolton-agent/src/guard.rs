//! Which requests the service's own port answers. The port is for this computer only,
//! and a request to it carries no proof of who sends it. So two checks keep other
//! websites out of an interface that trusts whoever reaches it:
//!
//! - The `Host` of a request names this computer (127.0.0.1, localhost, ::1). A DNS
//!   name that an attacker points at 127.0.0.1 reads nothing (DNS rebinding).
//! - The `Origin` of a request, when a browser sends one, is on this computer. A web
//!   page that the person visits cannot write to the team (CSRF).
//!
//! A request with no `Origin` passes the second check: the person's Dolton app and the
//! programs of the agents send none. The public port of a hosted team has the check of
//! the door's pass in place of this one (`crate::pass`).
//!
//! A third check tells the person from an agent, when the person's app gave the service
//! a key (`PERSON_FILE`). The addresses that a session of an agent calls (`for_agents`)
//! answer as before. Each other address is the person's: it answers only with the key of
//! the app in `PERSON_HEADER`. The service keeps the SHA-256 of the key, not the key. A
//! program of the same user of the computer can read the files of the app, so this is
//! not a wall against such a program: it stops an agent that only calls the port.

use axum::extract::Request;
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

/// The header in which the person's app gives its key.
pub const PERSON_HEADER: &str = "x-dolton-person";
/// Where a workspace keeps the SHA-256 (hex) of the key of the person's app.
pub const PERSON_FILE: &str = ".dolton-agent/person.sha256";
/// The SHA-256 of the key, from the app that starts the service (`dolton-agent open`).
pub const PERSON_VAR: &str = "DOLTON_PERSON_KEY_SHA256";

/// A SHA-256 in hex, in small letters; none for other text.
fn as_hash(text: &str) -> Option<String> {
    let t = text.trim().to_ascii_lowercase();
    (t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit())).then_some(t)
}

/// The hash of the person's key that the workspace `dir` keeps; none: no app gave one.
pub fn person_hash(dir: &Path) -> Option<String> {
    as_hash(&std::fs::read_to_string(dir.join(PERSON_FILE)).ok()?)
}

/// The hash that the program which started this one gives (`PERSON_VAR`).
pub fn wanted_person_hash() -> Option<String> {
    as_hash(&std::env::var(PERSON_VAR).ok()?)
}

/// Keep `hash` for the workspace `dir`: the next service of it asks for the key.
pub fn keep_person_hash(dir: &Path, hash: &str) -> std::io::Result<()> {
    let path = dir.join(PERSON_FILE);
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, hash)
}

/// True when `key` is the key that `hash` was made from.
fn is_person(key: &str, hash: &str) -> bool {
    let made: String = ring::digest::digest(&ring::digest::SHA256, key.trim().as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    // every letter is compared: the time says nothing about the first wrong one
    made.len() == hash.len()
        && made
            .bytes()
            .zip(hash.bytes())
            .fold(0u8, |d, (a, b)| d | (a ^ b))
            == 0
}

/// True for an address that a session of an agent calls behind its tools, and for the
/// MCP address itself. Each other address is the person's.
pub fn for_agents(method: &axum::http::Method, path: &str) -> bool {
    use axum::http::Method as M;
    let path = path.trim_end_matches('/');
    if path == "/mcp" || path.starts_with("/mcp/") {
        return true;
    }
    let (get, post, delete) = (method == M::GET, method == M::POST, method == M::DELETE);
    match path {
        // the page itself holds no data of the team; its requests carry the person's key
        "/admin" | "/home" => get,
        "/api/workspace" | "/api/inbox" | "/api/talk/agents" | "/api/record" => get,
        // the public page for a new agent, and its version
        "/prompt" | "/prompt.md" | "/prompt/version" | "/guide" | "/guide.md" => get,
        "/api/claims" => get || post,
        // a message to another agent, and the conversation with one
        "/api/talk/messages" => get || post,
        "/api/sessions"
        | "/api/inbox/wait"
        | "/api/inbox/news"
        | "/api/inbox/release"
        | "/api/connector/call"
        | "/api/agents"
        | "/api/talk/card"
        | "/api/talk/say"
        | "/api/drive"
        | "/api/setup" => post,
        _ => {
            delete
                && path
                    .strip_prefix("/api/sessions/")
                    .is_some_and(|id| !id.is_empty() && !id.contains('/'))
        }
    }
}

/// `host`, `host:port` or `[v6]:port`, as the headers carry them, to the host.
fn host_only(s: &str) -> &str {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("");
    }
    match s.rsplit_once(':') {
        Some((h, port))
            if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) && !h.contains(':') =>
        {
            h
        }
        _ => s,
    }
}

/// True for a `Host` value that names this computer, whatever its port.
pub fn own_host(host: &str) -> bool {
    matches!(host_only(host), "127.0.0.1" | "localhost" | "::1")
}

/// True for an `Origin` value on this computer, whatever its port: a scheme and a host,
/// and nothing more.
pub fn own_origin(origin: &str) -> bool {
    let origin = origin.trim().trim_end_matches('/');
    let Some(rest) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    !rest.contains('/') && own_host(rest)
}

fn refused(message: String) -> Response {
    (StatusCode::FORBIDDEN, Json(json!({"error": message}))).into_response()
}

/// The most of the body of a refused request that is read.
const REFUSED_BODY_MOST: usize = 1 << 20;

/// The answer to a request that is refused before its handler. The body of the request
/// is read first: a connection that is closed with a part of a body unread is reset, and
/// the caller then gets no answer in place of the reason.
pub async fn after_body(req: Request, answer: Response) -> Response {
    let _ = axum::body::to_bytes(req.into_body(), REFUSED_BODY_MOST).await;
    answer
}

/// A header of the request as text.
fn text(req: &Request, name: header::HeaderName) -> Option<String> {
    req.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

/// The mark of a request that did not show the key of the person's app, in a workspace
/// that has one. Such a request is never the person's: on an address that agents call
/// too, it acts as the agent that it names, and as no person when it names none.
#[derive(Clone, Copy, Debug)]
pub struct Unproven;

async fn check(person: Option<Arc<str>>, mut req: Request, next: Next) -> Response {
    let host = text(&req, header::HOST).unwrap_or_default();
    if !own_host(&host) {
        let no = refused(format!(
            "this team does not answer to the host name {host:?}"
        ));
        return after_body(req, no).await;
    }
    // The picture in the tab of a browser is the same for everybody and says nothing of
    // the team. The page of an application has no origin of its own (it is closed in), and
    // a browser asks for the picture in its name: it gets it.
    if req.method() == axum::http::Method::GET && req.uri().path() == "/favicon.ico" {
        return next.run(req).await;
    }
    if let Some(origin) = text(&req, header::ORIGIN) {
        if !own_origin(&origin) {
            let no = refused(format!("a page on {origin} may not use this team"));
            return after_body(req, no).await;
        }
    }
    // A browser sends no `Origin` with a plain GET (an image, a script, a link), and says
    // where the request comes from in `Sec-Fetch-Site`. A page of another website gets no
    // answer, also from a route that only reads.
    if text(&req, header::HeaderName::from_static("sec-fetch-site")).as_deref()
        == Some("cross-site")
    {
        let no = refused("a page of another website may not use this team".into());
        return after_body(req, no).await;
    }
    if let Some(hash) = person {
        let key = text(&req, header::HeaderName::from_static(PERSON_HEADER));
        let proven = key.is_some_and(|k| is_person(&k, &hash));
        if !proven {
            req.extensions_mut().insert(Unproven);
        }
        if !for_agents(req.method(), req.uri().path()) && !proven {
            let no = (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": "this address of the workspace is for the person's Dolton app only"})),
            )
                .into_response();
            return after_body(req, no).await;
        }
    }
    next.run(req).await
}

async fn check_host(req: Request, next: Next) -> Response {
    let host = text(&req, header::HOST).unwrap_or_default();
    if !own_host(&host) {
        let no = refused(format!(
            "this team does not answer to the host name {host:?}"
        ));
        return after_body(req, no).await;
    }
    next.run(req).await
}

/// The router with the check of the host name only: for the pages of the applications
/// that live in the workspace. Such a page is closed in and has no origin (its requests
/// say `Origin: null`); a token in its address lets it in (`crate::inapp`).
pub fn host_only_check(router: Router) -> Router {
    router.layer(axum::middleware::from_fn(check_host))
}

/// The router with the check in front of every route. With `person` (the hash of the key
/// of the person's app), the addresses that are not for agents ask for that key.
pub fn local_for(router: Router, person: Option<String>) -> Router {
    let person: Option<Arc<str>> = person.map(Arc::from);
    router.layer(axum::middleware::from_fn(
        move |req: Request, next: Next| check(person.clone(), req, next),
    ))
}

/// The router with the checks of the host name and of the origin in front of every route.
pub fn local(router: Router) -> Router {
    local_for(router, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_a_name_of_this_computer_whatever_its_port() {
        assert_eq!(host_only("127.0.0.1:7788"), "127.0.0.1");
        assert_eq!(host_only("[::1]:7788"), "::1");
        assert_eq!(host_only("::1"), "::1");
        for h in [
            "127.0.0.1:7790",
            "localhost:7790",
            "[::1]:7790",
            "localhost",
        ] {
            assert!(own_host(h), "{h}");
        }
        for h in [
            "",
            "evil.example",
            "127.0.0.1.evil.example:7790",
            "192.168.1.5:7790",
            "0.0.0.0",
        ] {
            assert!(!own_host(h), "{h}");
        }
    }

    #[test]
    fn the_addresses_of_a_session_are_for_agents_and_no_other() {
        use axum::http::Method as M;
        for (m, p) in [
            (M::POST, "/mcp"),
            (M::GET, "/mcp"),
            (M::DELETE, "/mcp"),
            (M::GET, "/api/workspace"),
            (M::POST, "/api/sessions"),
            (M::DELETE, "/api/sessions/s-1"),
            (M::GET, "/api/inbox"),
            (M::POST, "/api/inbox/wait"),
            (M::POST, "/api/talk/say"),
            (M::POST, "/api/claims"),
            (M::POST, "/api/agents"),
        ] {
            assert!(for_agents(&m, p), "{m} {p}");
        }
        for (m, p) in [
            (M::POST, "/api/applications"),
            (M::GET, "/api/applications"),
            (M::POST, "/api/workspace/name"),
            (M::POST, "/api/workspace"),
            (M::DELETE, "/api/agents/codex"),
            (M::POST, "/api/agents/codex/messages"),
            (M::POST, "/api/messages"),
            (M::POST, "/api/applications/t1/allow"),
            (M::GET, "/api/talk/conversations"),
            (M::DELETE, "/api/sessions/a/b"),
            (M::DELETE, "/api/sessions/"),
            (M::POST, "/api/connectors/t1/signin"),
            (M::POST, "/mcpx"),
            (M::POST, "/api/sessions/../applications"),
        ] {
            assert!(!for_agents(&m, p), "{m} {p}");
        }
    }

    #[test]
    fn only_the_key_of_the_hash_is_the_person() {
        let hash = "2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae";
        assert!(is_person("foo", hash) && is_person(" foo\n", hash));
        assert!(!is_person("fo", hash) && !is_person("", hash) && !is_person(hash, hash));
        assert_eq!(as_hash(&hash.to_uppercase()).as_deref(), Some(hash));
        assert_eq!(as_hash("abc"), None);
    }

    #[test]
    fn an_origin_on_this_computer_passes_and_nothing_else() {
        for o in [
            "http://127.0.0.1:8000",
            "http://localhost:3000",
            "http://[::1]:8000",
            "https://localhost",
            "http://127.0.0.1:8000/",
        ] {
            assert!(own_origin(o), "{o}");
        }
        for o in [
            "https://evil.example",
            "null",
            "http://127.0.0.1.evil.example",
            "http://127.0.0.1:8000/page",
            "localhost:8000",
        ] {
            assert!(!own_origin(o), "{o}");
        }
    }
}
