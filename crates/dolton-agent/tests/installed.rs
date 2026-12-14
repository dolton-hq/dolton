//! An application that Dolton installed from a repository (13 Dec 2026): the workspace
//! keeps it, its door for people sends each request on with the person in it, and its
//! own tools go to each agent of the team with the level that a person set.
//!
//! The application here is a stand-in on this computer: a small server that says which
//! headers it got, with an MCP server of two tools. The command line that starts a real
//! container (`dolton install <link>`) is not in this test: it needs Docker.

mod common;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::{api, team, Mcp};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type Made = Arc<Mutex<Vec<String>>>;

async fn echo(headers: HeaderMap) -> Json<Value> {
    let all: serde_json::Map<String, Value> = headers
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v.to_str().unwrap_or(""))))
        .collect();
    Json(Value::Object(all))
}

async fn mcp(State(made): State<Made>, Json(msg): Json<Value>) -> Response {
    let id = msg["id"].clone();
    let result = match msg["method"].as_str().unwrap_or("") {
        "initialize" => json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
            "serverInfo": {"name": "Notes", "version": "1"}}),
        "tools/list" => json!({"tools": [
            {"name": "list_things", "description": "List the things.",
             "inputSchema": {"type": "object", "properties": {}},
             "annotations": {"readOnlyHint": true}},
            {"name": "make_thing", "description": "Make a thing.",
             "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}}}},
        ]}),
        "tools/call" => {
            let tool = msg["params"]["name"].as_str().unwrap_or("");
            let text = if tool == "make_thing" {
                let name = msg["params"]["arguments"]["name"]
                    .as_str()
                    .unwrap_or("?")
                    .to_string();
                made.lock().unwrap().push(name.clone());
                format!("made {name}")
            } else {
                format!("things: {}", made.lock().unwrap().join(", "))
            };
            json!({"content": [{"type": "text", "text": text}]})
        }
        _ => return StatusCode::ACCEPTED.into_response(),
    };
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
}

/// The stand-in application: its address, and the things that its tool made.
fn application() -> (String, Made) {
    let made: Made = Arc::default();
    let state = made.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(format!("http://{}", listener.local_addr().unwrap()))
                .unwrap();
            let app = Router::new()
                .route("/", get(|| async { "the home of Notes" }))
                .route("/echo", get(echo).post(echo))
                .route("/mcp", post(mcp))
                .with_state(state);
            axum::serve(listener, app).await.unwrap();
        });
    });
    (rx.recv().unwrap(), made)
}

/// One request to the door of an application: the host of the application in `Host`.
fn door(
    base: &str,
    host: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let mut req = ureq::request(method, &format!("{base}{path}")).set("Host", host);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let r = match if method == "GET" {
        req.call()
    } else {
        req.send_string("")
    } {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    (r.status(), r.into_string().unwrap_or_default())
}

fn install(base: &str, body: Value) -> (String, bool) {
    api(base, "/api/applications", json!({"installed": body}))
}

#[test]
fn an_installed_application_has_a_door_for_people_and_tools_for_each_agent() {
    let (_tmp, base, _h) = team();
    let (app, made) = application();
    let port = base.rsplit(':').next().unwrap();
    let host = format!("notes.localhost:{port}");

    // an agent of the team that is connected before the install
    let early = Mcp::open(&base, "claude-code", "claude-code");

    // an address that is no container of this computer is refused: the door would send
    // the requests of the people there
    for (address, name) in [
        ("http://example.com:80", "notes"),
        ("https://127.0.0.1:9", "notes"),
        (&format!("{app}/inner")[..], "notes"),
        ("http://127.0.0.1", "notes"),
        (&app[..], "Bad_Name"),
    ] {
        let (said, refused) = install(
            &base,
            json!({"name": name, "source": "github.com/acme/notes", "address": address}),
        );
        assert!(refused, "{address} {name}: {said}");
    }

    let (said, _) = install(
        &base,
        json!({"name": "notes", "source": "github.com/acme/notes", "title": "Notes",
            "address": app, "tools": "/mcp", "people": "header", "person_header": "X-Notes-User"}),
    );
    let v: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(
        (v["name"].as_str(), v["tools"].as_bool()),
        (Some("notes"), Some(true))
    );
    let id = v["id"].as_str().unwrap().to_string();

    // ---- the door for people
    let (status, body) = door(&base, &host, "GET", "/", &[]);
    assert_eq!((status, body.as_str()), (200, "the home of Notes"));
    // the application learns the person from Dolton, and from nobody else: a browser
    // that sets the headers itself stays the person that it is
    let (status, body) = door(
        &base,
        &host,
        "GET",
        "/echo?x=1",
        &[
            ("X-Forwarded-User", "intruder"),
            ("X-Notes-User", "intruder"),
            ("X-Forwarded-Email", "intruder@example.com"),
            ("Cookie", "theme=dark; dolton_session=secret"),
        ],
    );
    assert_eq!(status, 200);
    let got: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(got["x-forwarded-user"], "yara");
    assert_eq!(got["x-notes-user"], "yara");
    assert!(
        got["x-forwarded-email"].is_null(),
        "yara is no mail address"
    );
    assert_eq!(got["x-forwarded-host"], host.as_str());
    assert_eq!(got["host"], host.as_str());
    // the session of Dolton does not reach the application
    assert_eq!(got["cookie"], "theme=dark");
    assert!(
        !body.contains("intruder") && !body.contains("secret"),
        "{body}"
    );

    // a page of another website does not write to the application, and reads nothing
    let (status, _) = door(
        &base,
        &host,
        "POST",
        "/echo",
        &[("Origin", "https://evil.example")],
    );
    assert_eq!(status, 403);
    let (status, _) = door(
        &base,
        &host,
        "GET",
        "/echo",
        &[("Sec-Fetch-Site", "cross-site")],
    );
    assert_eq!(status, 403);
    // the page of the application itself writes
    let own = format!("http://{host}");
    let (status, _) = door(
        &base,
        &host,
        "POST",
        "/echo",
        &[("Origin", &own), ("Sec-Fetch-Site", "same-origin")],
    );
    assert_eq!(status, 200);
    // a host that is no application of the workspace, and a name that points here
    let (status, _) = door(&base, &format!("other.localhost:{port}"), "GET", "/", &[]);
    assert_eq!(status, 404);
    let (status, _) = door(
        &base,
        &format!("notes.evil.example:{port}"),
        "GET",
        "/",
        &[],
    );
    assert_eq!(status, 403);

    // ---- the tools for agents: the agent that was connected before the install has
    // them with no new connection
    let (list, refused) = early.call(
        "app",
        json!({"tab": "Notes", "why": "the test reads the tools"}),
    );
    assert!(
        !refused && list.contains("list_things") && list.contains("make_thing"),
        "{list}"
    );
    let (said, refused) = early.call(
        "app",
        json!({"tab": "Notes", "tool": "make_thing", "arguments": {"name": "first"}, "why": "the test makes a thing"}),
    );
    assert!(!refused && said.contains("made first"), "{said}");
    assert_eq!(*made.lock().unwrap(), vec!["first".to_string()]);

    // a person sets the agent to Read: from the next call, no tool that changes a thing
    let (said, _) = api(
        &base,
        "/api/applications",
        json!({"access": {"id": id, "agent": "claude-code", "level": "read"}}),
    );
    assert!(said.contains("\"read\":[\"claude-code\"]"), "{said}");
    let (said, _) = early.call(
        "app",
        json!({"tab": "Notes", "tool": "make_thing", "arguments": {"name": "second"}, "why": "the test makes a thing"}),
    );
    assert!(said.contains("your level in \"Notes\" is Read"), "{said}");
    let (said, refused) = early.call(
        "app",
        json!({"tab": "Notes", "tool": "list_things", "why": "the test reads the things"}),
    );
    assert!(!refused && said.contains("things: first"), "{said}");
    assert_eq!(
        made.lock().unwrap().len(),
        1,
        "the refused call did not run"
    );

    // an agent that joins later starts at Read
    let late = Mcp::open(&base, "newcomer", "codex");
    let (said, _) = late.call(
        "app",
        json!({"tab": "Notes", "tool": "make_thing", "arguments": {"name": "third"}, "why": "the test makes a thing"}),
    );
    assert!(said.contains("is Read"), "{said}");
    let (said, refused) = late.call(
        "app",
        json!({"tab": "Notes", "tool": "list_things", "why": "the test reads the things"}),
    );
    assert!(!refused && said.contains("things: first"), "{said}");

    // a person turns the agent off: nothing of the application runs for it
    api(
        &base,
        "/api/applications",
        json!({"access": {"id": id, "agent": "newcomer", "level": "off"}}),
    );
    let (said, _) = late.call(
        "app",
        json!({"tab": "Notes", "tool": "list_things", "why": "the test reads the things"}),
    );
    assert!(said.contains("turned") && said.contains("off"), "{said}");

    // ---- the same repository again: the application keeps its id and its levels
    let (said, _) = install(
        &base,
        json!({"name": "notes", "source": "github.com/acme/notes", "title": "Notes",
            "address": app, "tools": "/mcp", "people": "one"}),
    );
    let again: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(again["id"].as_str(), Some(id.as_str()));
    let (said, _) = early.call(
        "app",
        json!({"tab": "Notes", "tool": "make_thing", "arguments": {"name": "second"}, "why": "the test makes a thing"}),
    );
    assert!(said.contains("is Read"), "the level stays: {said}");
    // it knows people as one user now: no header of its own
    let (_, body) = door(&base, &host, "GET", "/echo", &[]);
    let got: Value = serde_json::from_str(&body).unwrap();
    assert!(
        got["x-notes-user"].is_null() && got["x-forwarded-user"] == "yara",
        "{body}"
    );

    // ---- out of the workspace: the door closes
    let (said, _) = api(&base, "/api/applications", json!({"remove": id}));
    assert!(said.contains("removed"), "{said}");
    let (status, _) = door(&base, &host, "GET", "/", &[]);
    assert_eq!(status, 404);
}

#[test]
fn an_installed_application_with_no_tools_has_a_door_and_gives_agents_nothing() {
    let (_tmp, base, _h) = team();
    let (app, _) = application();
    let port = base.rsplit(':').next().unwrap();
    let (said, _) = install(
        &base,
        json!({"name": "wiki", "source": "github.com/acme/wiki", "title": "Wiki", "address": app}),
    );
    let v: Value = serde_json::from_str(&said).unwrap();
    assert_eq!(
        (v["kind"].as_str(), v["tools"].as_bool()),
        (Some("installed"), Some(false))
    );
    let (status, body) = door(&base, &format!("wiki.localhost:{port}"), "GET", "/", &[]);
    assert_eq!((status, body.as_str()), (200, "the home of Notes"));
    // the page of the workspace reads the repository, never the address of the container
    let list = common::get(&base, "/api/applications");
    let one = &list["applications"][0];
    assert_eq!(one["address"], "github.com/acme/wiki");
    assert_eq!(one["installed"]["name"], "wiki");
    assert!(!list.to_string().contains(&app), "{list}");
    // two applications cannot have one name
    let (said, refused) = install(
        &base,
        json!({"name": "wiki", "source": "github.com/acme/other", "address": app}),
    );
    assert!(refused && said.contains("another application"), "{said}");
}
