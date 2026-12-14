//! The bridge (14 Dec 2026): the HTTP API of an installed application, as tools for the
//! agents of the team.
//!
//! Many open-source applications have an HTTP API and no MCP server. For such an
//! application Dolton is the MCP server: three tools that send one request each to the
//! container of the application. `get` only reads, `send` changes a thing, and `delete`
//! removes one. So the level of an agent (Read, Read and write), the rules of the
//! application, the yes of a person before a delete, and the record hold for the API of
//! any application, with nothing built for that application.
//!
//! A request of an agent reaches the application as a request of the agent's own person:
//! Dolton sets the headers of the person as the door for people does (`crate::door`), and
//! the agent cannot set them. The recipe says what the API needs beyond that (`api` in
//! `crate::recipe`): fixed headers, and a key that a setting gave the application at its
//! start. An API that goes by such a key knows one user, whoever asks: Dolton says so to
//! the people and to the agents.
//!
//! The bridge is a route of the service on this machine only, and only the service calls
//! it (`crate::signin` sends the calls of the agents there, as to a connected product):
//! each call carries a secret that the service made at its start.

use crate::http::Http;
use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::Duration;

/// The header in which the service proves itself to the bridge.
pub const SECRET_HEADER: &str = "x-dolton-bridge";
/// The header in which the service names the person of the agent that calls.
pub const PERSON_HEADER: &str = "x-dolton-person";
/// The first part of the path of the bridge of an application.
pub const PATH: &str = "/_bridge/";
/// The most characters of an answer of the application that an agent gets.
const ANSWER_MOST: usize = 20_000;
/// The most bytes of an answer of the application that the bridge reads.
const READ_MOST: usize = 2 * 1024 * 1024;

/// The secret of this process: made at the first use, kept in memory only.
pub fn secret() -> &'static str {
    static SECRET: OnceLock<String> = OnceLock::new();
    SECRET.get_or_init(|| {
        let mut b = [0u8; 24];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b)
            .expect("random bytes");
        b.iter().map(|x| format!("{x:02x}")).collect()
    })
}

/// The address of the bridge of the application `name`, from the address of the service
/// on this machine.
pub fn address(service: &str, name: &str) -> String {
    format!("{}{PATH}{name}", service.trim_end_matches('/'))
}

/// True when `address` is the bridge of the application `name` on this machine.
pub fn is_address(address: &str, name: &str) -> bool {
    url::Url::parse(address).is_ok_and(|u| {
        u.scheme() == "http"
            && u.host_str() == Some("127.0.0.1")
            && u.port().is_some()
            && u.path() == format!("{PATH}{name}")
            && u.query().is_none()
    })
}

/// The three tools of the bridge. `about` is what the recipe says of the API.
fn tools(title: &str, about: &str, one_user: bool) -> Value {
    let headers = json!({"type": "object", "description": "More headers of the request, when the API needs them (a content type, a token of the page). Dolton sets the headers that say who you are.", "additionalProperties": {"type": "string"}});
    let path = json!({"type": "string", "description": "The path of the request, with its query: it starts with /."});
    let who = if one_user {
        "with the one key that this API takes: it knows one user, whoever asks"
    } else {
        "as a request of your own person"
    };
    let note = format!(
        "The request goes to {title} {who}. The answer is the status, the content type and the body. What the API is: {}",
        if about.is_empty() { "the recipe does not say; read the pages of the API first." } else { about }
    );
    json!([
        {"name": "get", "description": format!("Read from the HTTP API of {title}: one GET request. It changes nothing. {note}"),
         "inputSchema": {"type": "object", "properties": {"path": path, "headers": headers}, "required": ["path"]},
         "annotations": {"readOnlyHint": true}},
        {"name": "send", "description": format!("Change a thing through the HTTP API of {title}: one POST, PUT or PATCH request. {note}"),
         "inputSchema": {"type": "object", "properties": {
             "method": {"type": "string", "enum": ["POST", "PUT", "PATCH"]}, "path": path,
             "body": {"description": "The body: an object or a list goes as JSON; a text goes as it is, with the content type that you give in headers."},
             "headers": headers}, "required": ["method", "path"]}},
        {"name": "delete", "description": format!("Remove a thing through the HTTP API of {title}: one DELETE request. A person says yes before it runs. {note}"),
         "inputSchema": {"type": "object", "properties": {"path": path, "headers": headers}, "required": ["path"]},
         "annotations": {"destructiveHint": true}},
    ])
}

/// A header that an agent may not set: the ones that say who asks and where, and the
/// ones of the connection.
fn kept_from_agents(name: &str, person_header: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("x-forwarded-")
        || n.starts_with("x-dolton-")
        || n.starts_with("x-real-")
        || n.starts_with("remote-")
        || (!person_header.is_empty() && n == person_header.to_ascii_lowercase())
        || matches!(
            n.as_str(),
            "host"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "upgrade"
                | "forwarded"
        )
}

/// One request to the API of the application, as `person`: the status, the content type
/// and the body.
pub fn request(
    api: &crate::installs::Api,
    person: &str,
    method: &str,
    path: &str,
    body: &Value,
    more: &Value,
) -> anyhow::Result<(u16, String, String)> {
    if !path.starts_with('/') || path.starts_with("//") || path.contains(['\r', '\n', ' ']) {
        anyhow::bail!(
            "{path:?} is no path of the application: it starts with one /, and it has no space"
        );
    }
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(60))
        .redirects(0)
        .build();
    let mut req = agent
        .request(method, &format!("{}{path}", api.address))
        .set("Host", &api.host)
        .set("Accept", "application/json, text/plain, */*");
    for (k, v) in more.as_object().into_iter().flatten() {
        if let Some(v) = v
            .as_str()
            .filter(|_| !kept_from_agents(k, &api.person_header))
        {
            if !v.contains(['\r', '\n']) {
                req = req.set(k, v);
            }
        }
    }
    // what the recipe gives each request, then who asks: the agent sets neither
    for (k, v) in &api.headers {
        req = req.set(k, v);
    }
    req = req
        .set("X-Forwarded-User", person)
        .set("X-Forwarded-Host", &api.host)
        .set("X-Forwarded-Proto", &api.proto);
    if person.contains('@') {
        req = req.set("X-Forwarded-Email", person);
    }
    if !api.person_header.is_empty() {
        req = req.set(&api.person_header, person);
    }
    let sent = match body {
        Value::Null => req.call(),
        Value::String(text) => {
            if req.header("content-type").is_none() {
                req = req.set("Content-Type", "text/plain; charset=utf-8");
            }
            req.send_string(text)
        }
        other => req.send_json(other.clone()),
    };
    let resp = match sent {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => anyhow::bail!("the application did not answer: {e}"),
    };
    let status = resp.status();
    let kind = resp.content_type().to_string();
    let mut bytes = Vec::new();
    use std::io::Read;
    resp.into_reader()
        .take(READ_MOST as u64)
        .read_to_end(&mut bytes)?;
    Ok((status, kind, String::from_utf8_lossy(&bytes).to_string()))
}

/// One call of a tool of the bridge: the result in the form of the MCP protocol.
fn call(api: &crate::installs::Api, person: &str, tool: &str, args: &Value) -> Value {
    let path = args["path"].as_str().unwrap_or("");
    let method = match tool {
        "get" => "GET",
        "delete" => "DELETE",
        "send" => match args["method"]
            .as_str()
            .unwrap_or("")
            .to_ascii_uppercase()
            .as_str()
        {
            "POST" => "POST",
            "PUT" => "PUT",
            "PATCH" => "PATCH",
            _ => return said(
                "send needs method: POST, PUT or PATCH. To read, call get; to remove, call delete.",
                true,
            ),
        },
        _ => {
            return said(
                &format!("the application has no tool {tool:?}: get, send or delete"),
                true,
            )
        }
    };
    let body = if tool == "send" {
        &args["body"]
    } else {
        &Value::Null
    };
    match request(api, person, method, path, body, &args["headers"]) {
        Ok((status, kind, body)) => {
            let cut: String = body.chars().take(ANSWER_MOST).collect();
            let more = if cut.len() < body.len() {
                format!("\n\n(The answer is longer: these are its first {ANSWER_MOST} characters. Ask for less with the query of the API.)")
            } else {
                String::new()
            };
            said(
                &format!("HTTP {status}\n{kind}\n\n{cut}{more}"),
                status >= 400,
            )
        }
        Err(e) => said(&format!("{e:#}"), true),
    }
}

fn said(text: &str, error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": error})
}

async fn mcp(
    State(h): State<Http>,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
    Json(msg): Json<Value>,
) -> Response {
    let text = |k: &str| {
        headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    // only the service of this machine calls the bridge
    if blake3::hash(text(SECRET_HEADER).as_bytes()) != blake3::hash(secret().as_bytes()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let person = text(PERSON_HEADER);
    let id = msg["id"].clone();
    let method = msg["method"].as_str().unwrap_or("").to_string();
    let done = tokio::task::spawn_blocking(move || {
        let api = crate::installs::api_of(&h, &name)?;
        Ok::<Value, anyhow::Error>(match method.as_str() {
            "initialize" => json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": format!("{} through Dolton", api.title), "version": env!("CARGO_PKG_VERSION")}}),
            "tools/list" => json!({"tools": tools(&api.title, &api.about, api.headers.contains_key("Authorization"))}),
            "tools/call" => {
                if person.is_empty() {
                    said("Dolton does not know the person of this call.", true)
                } else {
                    call(&api, &person, msg["params"]["name"].as_str().unwrap_or(""), &msg["params"]["arguments"])
                }
            }
            _ => Value::Null,
        })
    })
    .await;
    match done {
        Ok(Ok(Value::Null)) => StatusCode::ACCEPTED.into_response(),
        Ok(Ok(result)) => Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response(),
        Ok(Err(e)) => Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": format!("{e:#}")}})).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The route of the bridge, for the port of the service that only this machine reaches.
pub fn routes(h: Http) -> Router {
    Router::new()
        .route("/_bridge/{name}", post(mcp))
        .with_state(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_sets_no_header_that_says_who_asks() {
        for h in [
            "X-Forwarded-User",
            "x-forwarded-email",
            "Host",
            "X-Notes-User",
            "Remote-User",
            "X-Dolton-Person",
            "X-Real-IP",
        ] {
            assert!(kept_from_agents(h, "X-Notes-User"), "{h}");
        }
        // a token that the agent's own person gave it, and a cookie of the page, are the agent's
        for h in [
            "Content-Type",
            "X-CSRFToken",
            "X-Requested-With",
            "Accept",
            "Authorization",
            "Cookie",
        ] {
            assert!(!kept_from_agents(h, "X-Notes-User"), "{h}");
        }
    }

    #[test]
    fn the_three_tools_say_what_they_do() {
        let t = tools("Notes", "The API is under /api.", false);
        assert!(t[0]["description"]
            .as_str()
            .unwrap()
            .contains("your own person"));
        let one = tools("Notes", "", true);
        assert!(one[1]["description"]
            .as_str()
            .unwrap()
            .contains("knows one user"));
        assert_eq!(t[0]["annotations"]["readOnlyHint"], true);
        assert!(t[1]["annotations"].is_null());
        assert_eq!(t[2]["annotations"]["destructiveHint"], true);
        assert!(t[0]["description"]
            .as_str()
            .unwrap()
            .contains("The API is under /api."));
    }
}
