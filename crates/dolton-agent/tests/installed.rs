//! An application that Dolton installed from a repository (13 Dec 2026): a person or an
//! agent asks for it, a person says yes, the runner starts it, the workspace keeps it, its
//! door for people sends each request on with the person in it, and its own tools go to
//! each agent of the team with the level that a person set.
//!
//! The application here is a stand-in on this computer: a small server that says which
//! headers it got, with an MCP server of two tools. The test plays the runner: it takes
//! the plan of the workspace and starts the stand-in at the port of the plan. The runner
//! that starts a real container needs Docker: `scripts/ready-check.py` tries it.

mod common;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::{api, team, Mcp};
use dolton_agent::http::Http;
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

/// The stand-in application at a port of this computer: the things that its tool made.
fn application(port: u16) -> Made {
    let made: Made = Arc::default();
    let state = made.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
                .await
                .unwrap();
            tx.send(()).unwrap();
            let app = Router::new()
                .route("/", get(|| async { "the home of Notes" }))
                .route("/echo", get(echo).post(echo).delete(echo))
                // a path of the API that asks for a token
                .route(
                    "/secret",
                    get(|headers: HeaderMap| async move {
                        match headers.get("authorization").and_then(|v| v.to_str().ok()) {
                            Some(a) if a.starts_with("Bearer tok-") => {
                                (StatusCode::OK, a.to_string())
                            }
                            _ => (StatusCode::FORBIDDEN, "a token is needed".to_string()),
                        }
                    }),
                )
                .route("/mcp", post(mcp))
                .with_state(state);
            axum::serve(listener, app).await.unwrap();
        });
    });
    rx.recv().unwrap();
    made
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

/// The recipe of the stand-in, as an agent writes it.
fn recipe(name: &str, more: Value) -> Value {
    let mut r = json!({"dolton_recipe": 1, "source": format!("github.com/acme/{name}"),
        "title": "Notes", "image": "ghcr.io/acme/notes:1", "port": 8000});
    for (k, v) in more.as_object().unwrap() {
        r[k] = v.clone();
    }
    r
}

/// The state of an install, as the page reads it.
fn state(base: &str, name: &str) -> Value {
    common::get(base, &format!("/api/installs/{name}"))
}

/// The test is the runner: it takes the one plan that waits, starts the stand-in at the
/// port of the plan when none runs there, says that the plan runs, and waits until the
/// workspace holds the application. The plan and the things of the stand-in come back.
fn run_the_plan(base: &str, h: &Http, name: &str, made: Option<Made>) -> (Value, Made) {
    let work = dolton_agent::installs::work(h);
    let plans = work["run"].as_array().unwrap();
    assert_eq!(plans.len(), 1, "{work} {}", state(base, name));
    let plan = plans[0].clone();
    assert_eq!(plan["name"], name);
    let main = plan["containers"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    // on a person's computer the application answers at a port of this computer only
    let port = main["publish"][0].as_u64().unwrap() as u16;
    let made = made.unwrap_or_else(|| application(port));
    // a plan that was given is not given a second time
    assert!(dolton_agent::installs::work(h)["run"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(state(base, name)["state"], "starting");
    dolton_agent::installs::result(h, &json!({"name": name, "ok": true}));
    for _ in 0..100 {
        if state(base, name)["state"] == "on" {
            return (plan, made);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("the install is not on: {}", state(base, name));
}

#[test]
fn an_installed_application_has_a_door_for_people_and_tools_for_each_agent() {
    let (_tmp, base, h) = team();
    let port = base.rsplit(':').next().unwrap();
    let host = format!("notes.localhost:{port}");

    // an agent of the team that is connected before the install
    let early = Mcp::open(&base, "claude-code", "claude-code");

    // ---- the ask of an agent: Dolton has no recipe, so the agent learns how to write one
    let (said, refused) = early.call("setup", json!({"install": "https://github.com/acme/notes"}));
    assert!(
        !refused
            && said.contains("no recipe for github.com/acme/notes")
            && said.contains("dolton_recipe"),
        "{said}"
    );
    // a recipe that Dolton cannot run is refused, with the cause
    let (said, _) = early.call(
        "setup",
        json!({"install": "https://github.com/acme/notes", "recipe": recipe("notes", json!({"port": 0}))}),
    );
    assert!(said.contains("port"), "{said}");
    let (said, _) = early.call(
        "setup",
        json!({"install": "https://github.com/acme/notes", "recipe": recipe("other", json!({}))}),
    );
    assert!(said.contains("not of github.com/acme/notes"), "{said}");
    // the agent gives the recipe: the install waits for the person, and nothing runs
    let (said, refused) = early.call(
        "setup",
        json!({"install": "https://github.com/acme/notes", "recipe": recipe("notes", json!({
            "tools": "/mcp", "people": "header", "person_header": "X-Notes-User",
            "settings": {"SECRET": "{secret:app}", "URL": "{address}"},
            "keys": [{"name": "DATA_KEY", "what": "The key of the data service.", "needed": true},
                     {"name": "MAIL_KEY", "what": "The key of the mail service."}],
        }))}),
    );
    assert!(
        !refused && said.contains("waits for the yes of your person") && said.contains("DATA_KEY"),
        "{said}"
    );
    let waits = state(&base, "notes");
    assert_eq!(
        (waits["state"].as_str(), waits["by"].as_str()),
        (Some("waits"), Some("claude-code"))
    );
    assert!(dolton_agent::installs::work(&h)["run"]
        .as_array()
        .unwrap()
        .is_empty());
    let (status, _) = door(&base, &host, "GET", "/", &[]);
    assert_eq!(status, 404, "no door before the application runs");

    // ---- the yes of the person, and the keys
    let (said, refused) = api(&base, "/api/installs/notes", json!({"yes": true}));
    assert!(
        refused && said.contains("DATA_KEY"),
        "a needed key is missing: {said}"
    );
    let (said, refused) = api(
        &base,
        "/api/installs/notes",
        json!({"keys": {"OTHER": "x"}}),
    );
    assert!(refused && said.contains("no key of"), "{said}");
    api(
        &base,
        "/api/installs/notes",
        json!({"keys": {"DATA_KEY": "the-secret-of-the-data"}, "yes": true}),
    );
    let wanted = state(&base, "notes");
    assert_eq!(wanted["state"], "wanted");
    // the page reads which keys are set, and never a value
    assert_eq!(
        (
            wanted["keys"][0]["set"].as_bool(),
            wanted["keys"][1]["set"].as_bool()
        ),
        (Some(true), Some(false))
    );
    let all = common::get(&base, "/api/installs").to_string();
    assert!(!all.contains("the-secret-of-the-data"), "{all}");

    // ---- the runner takes the plan
    let (plan, made) = run_the_plan(&base, &h, "notes", None);
    let main = plan["containers"].as_array().unwrap().last().unwrap();
    assert_eq!(main["cname"], "dolton-notes");
    assert_eq!(main["image"], "ghcr.io/acme/notes:1");
    assert_eq!(main["env"]["DATA_KEY"], "the-secret-of-the-data");
    assert!(main["env"]["MAIL_KEY"].is_null());
    assert_eq!(main["env"]["SECRET"].as_str().unwrap().len(), 48);
    assert_eq!(main["env"]["URL"], format!("http://{host}"));
    assert_eq!(
        plan["join"], "",
        "on a person's computer no container joins"
    );
    let on = state(&base, "notes");
    let id = on["id"].as_str().unwrap().to_string();
    // no agent reads a key: not in its tools, not in what it reads of the workspace
    let (list, _) = early.call(
        "app",
        json!({"tab": "Notes", "why": "the test reads the tools"}),
    );
    let (who, _) = early.call("agents", json!({"record": true}));
    assert!(
        !list.contains("the-secret-of-the-data") && !who.contains("the-secret-of-the-data"),
        "{list} {who}"
    );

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

    // ---- a new key: the application starts again with it, and with the same secret
    api(
        &base,
        "/api/installs/notes",
        json!({"keys": {"MAIL_KEY": "the-key-of-the-mail"}}),
    );
    assert_eq!(state(&base, "notes")["state"], "wanted");
    let (second, _) = run_the_plan(&base, &h, "notes", Some(made.clone()));
    let again = second["containers"].as_array().unwrap().last().unwrap();
    assert_eq!(again["env"]["MAIL_KEY"], "the-key-of-the-mail");
    assert_eq!(again["env"]["SECRET"], main["env"]["SECRET"]);
    assert_eq!(again["publish"], main["publish"]);
    assert_ne!(second["mark"], plan["mark"], "a new plan has a new mark");

    // ---- the same repository again: the application keeps its id and its levels
    let (said, refused) = api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/notes", "yes": true,
            "recipe": recipe("notes", json!({"tools": "/mcp", "people": "one"}))}),
    );
    assert!(!refused || said.contains("wanted"), "{said}");
    run_the_plan(&base, &h, "notes", Some(made.clone()));
    assert_eq!(state(&base, "notes")["id"].as_str(), Some(id.as_str()));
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

    // ---- out of the workspace: the door closes, and the runner stops the containers
    let (said, _) = api(&base, "/api/applications", json!({"remove": id}));
    assert!(said.contains("removed"), "{said}");
    let (status, _) = door(&base, &host, "GET", "/", &[]);
    assert_eq!(status, 404);
    let work = dolton_agent::installs::work(&h);
    assert_eq!(work["remove"][0]["name"], "notes");
    assert_eq!(work["remove"][0]["data"], false);
    dolton_agent::installs::result(&h, &json!({"name": "notes", "removed": true}));
    assert!(common::get(&base, "/api/installs")["installs"]
        .as_array()
        .unwrap()
        .is_empty());
    // its data stayed, so the secret that opens them stayed: the same install finds it
    api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/notes", "yes": true,
            "recipe": recipe("notes", json!({"settings": {"SECRET": "{secret:app}"}}))}),
    );
    let (third, _) = run_the_plan(&base, &h, "notes", Some(made));
    assert_eq!(
        third["containers"].as_array().unwrap().last().unwrap()["env"]["SECRET"],
        main["env"]["SECRET"]
    );
}

#[test]
fn an_installed_application_with_no_tools_has_a_door_and_gives_agents_nothing() {
    let (_tmp, base, h) = team();
    let port = base.rsplit(':').next().unwrap();
    let (said, refused) = api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/wiki", "title": "Wiki", "yes": true,
            "recipe": recipe("wiki", json!({}))}),
    );
    assert!(!refused || said.contains("wanted"), "{said}");
    let (plan, _) = run_the_plan(&base, &h, "wiki", None);
    let inside = format!("127.0.0.1:{}", plan["containers"][0]["publish"][0]);
    let (status, body) = door(&base, &format!("wiki.localhost:{port}"), "GET", "/", &[]);
    assert_eq!((status, body.as_str()), (200, "the home of Notes"));
    // the page of the workspace reads the repository, never the address of the container
    let list = common::get(&base, "/api/applications");
    let one = &list["applications"][0];
    assert_eq!(one["address"], "github.com/acme/wiki");
    assert_eq!(one["installed"]["name"], "wiki");
    assert_eq!(one["kind"], "installed");
    assert!(!list.to_string().contains(&inside), "{list}");
    // a start that fails: the person reads why, and tries again
    api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/broken", "yes": true, "recipe": recipe("broken", json!({}))}),
    );
    let work = dolton_agent::installs::work(&h);
    assert_eq!(work["run"][0]["name"], "broken");
    dolton_agent::installs::result(
        &h,
        &json!({"name": "broken", "ok": false, "why": "docker pull failed: no such image"}),
    );
    let failed = state(&base, "broken");
    assert_eq!(failed["state"], "failed");
    assert!(
        failed["why"].as_str().unwrap().contains("no such image"),
        "{failed}"
    );
    api(&base, "/api/installs/broken", json!({"yes": true}));
    assert_eq!(state(&base, "broken")["state"], "wanted");
    // an install that never ran leaves with no trace
    let r = ureq::delete(&format!("{base}/api/installs/broken?data=1")).call();
    assert!(r.is_ok());
    dolton_agent::installs::result(&h, &json!({"name": "broken", "removed": true}));
    assert!(state(&base, "broken")["error"].is_string());
    // an application with a database stops and starts again while the database gets
    // ready: in its first minute that is its start, and no failure
    api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/reader", "yes": true, "recipe": recipe("reader",
            json!({"with": [{"name": "db", "image": "postgres:18"}]}))}),
    );
    assert_eq!(dolton_agent::installs::work(&h)["run"][0]["name"], "reader");
    dolton_agent::installs::result(&h, &json!({"name": "reader", "ok": true}));
    let stop = json!({"ok": false, "watch": true, "why": "The application stopped at its start."});
    let mut said = stop.clone();
    said["name"] = json!("reader");
    dolton_agent::installs::result(&h, &said);
    assert_eq!(state(&base, "reader")["state"], "starting");
    // an application of one container that stops at its start failed
    api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/alone", "yes": true, "recipe": recipe("alone", json!({}))}),
    );
    assert_eq!(dolton_agent::installs::work(&h)["run"][0]["name"], "alone");
    dolton_agent::installs::result(&h, &json!({"name": "alone", "ok": true}));
    said["name"] = json!("alone");
    dolton_agent::installs::result(&h, &said);
    assert_eq!(state(&base, "alone")["state"], "failed");
}

#[test]
fn an_application_with_an_http_api_and_no_mcp_server_gives_three_tools_through_dolton() {
    let (_tmp, base, h) = team();
    let agent = Mcp::open(&base, "claude-code", "claude-code");
    // a recipe names an MCP server or an API, not both; and its try is a path
    for bad in [
        json!({"tools": "/mcp", "api": {"try": "/echo"}}),
        json!({"api": {"try": "http://example.com/"}}),
        json!({"api": {"try": "/echo", "headers": {"X-Forwarded-User": "root"}}}),
    ] {
        let (said, refused) = api(
            &base,
            "/api/installs",
            json!({"link": "https://github.com/acme/notes", "recipe": recipe("notes", bad)}),
        );
        assert!(refused, "{said}");
    }
    api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/notes", "yes": true, "recipe": recipe("notes", json!({
            "people": "header", "person_header": "X-Notes-User",
            "settings": {"ADMIN_PASSWORD": "{secret:admin}"},
            "api": {"about": "The API is at /echo: it says the headers that it got.", "try": "/echo",
                "headers": {"X-Requested-With": "Notes"}, "auth": "Basic admin:{secret:admin}"},
        }))}),
    );
    let (plan, _) = run_the_plan(&base, &h, "notes", None);
    let password = plan["containers"][0]["env"]["ADMIN_PASSWORD"]
        .as_str()
        .unwrap()
        .to_string();
    let on = state(&base, "notes");
    assert_eq!(
        (on["tools"].as_bool(), on["api"].as_bool()),
        (Some(true), Some(true)),
        "{on}"
    );
    let id = on["id"].as_str().unwrap().to_string();

    // the three tools, with what the recipe says of the API
    let (list, refused) = agent.call(
        "app",
        json!({"tab": "Notes", "why": "the test reads the tools"}),
    );
    assert!(
        !refused
            && list.contains("get")
            && list.contains("send")
            && list.contains("delete")
            && list.contains("it says the headers that it got"),
        "{list}"
    );
    // a read: the application gets the person of the agent, the headers of the recipe and
    // the key that the setting gave it; the agent sets no header that says who asks
    let (said, refused) = agent.call(
        "app",
        json!({"tab": "Notes", "tool": "get", "why": "the test reads",
            "arguments": {"path": "/echo?x=1", "headers": {"X-Forwarded-User": "root", "X-Notes-User": "root", "X-Page": "2"}}}),
    );
    assert!(!refused && said.starts_with("HTTP 200"), "{said}");
    let got: Value = serde_json::from_str(said.split("\n\n").nth(1).unwrap()).unwrap();
    assert_eq!(got["x-forwarded-user"], "yara");
    assert_eq!(got["x-notes-user"], "yara");
    assert_eq!(got["x-requested-with"], "Notes");
    assert_eq!(got["x-page"], "2");
    let port = base.rsplit(':').next().unwrap();
    assert_eq!(got["host"], format!("notes.localhost:{port}"));
    use base64::Engine;
    assert_eq!(
        got["authorization"],
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("admin:{password}"))
        )
    );
    assert!(!said.contains("root"), "{said}");
    // a path that leaves the application is refused, and an error of the API is said as one
    let (said, _) = agent.call(
        "app",
        json!({"tab": "Notes", "tool": "get", "why": "the test", "arguments": {"path": "//example.com/x"}}),
    );
    assert!(said.contains("no path of the application"), "{said}");
    let (said, _) = agent.call(
        "app",
        json!({"tab": "Notes", "tool": "get", "why": "the test", "arguments": {"path": "/secret"}}),
    );
    assert!(said.contains("HTTP 403"), "{said}");
    // a change, with a body
    let (said, refused) = agent.call(
        "app",
        json!({"tab": "Notes", "tool": "send", "why": "the test writes",
            "arguments": {"method": "POST", "path": "/echo", "body": {"title": "first"}}}),
    );
    assert!(
        !refused && said.starts_with("HTTP 200") && said.contains("application/json"),
        "{said}"
    );
    // a delete waits for the yes of a person
    let (said, _) = agent.call(
        "app",
        json!({"tab": "Notes", "tool": "delete", "why": "the test removes", "arguments": {"path": "/echo"}}),
    );
    assert!(
        !said.starts_with("HTTP"),
        "a delete does not run with no yes: {said}"
    );
    // at Read, the agent reads and changes nothing
    api(
        &base,
        "/api/applications",
        json!({"access": {"id": id, "agent": "claude-code", "level": "read"}}),
    );
    let (said, _) = agent.call(
        "app",
        json!({"tab": "Notes", "tool": "send", "why": "the test writes",
            "arguments": {"method": "POST", "path": "/echo", "body": {}}}),
    );
    assert!(said.contains("is Read"), "{said}");
    let (said, refused) = agent.call(
        "app",
        json!({"tab": "Notes", "tool": "get", "why": "the test reads", "arguments": {"path": "/echo"}}),
    );
    assert!(!refused && said.starts_with("HTTP 200"), "{said}");
    // the bridge answers the service of this machine only
    let r = ureq::post(&format!("{base}/_bridge/notes"))
        .set("x-dolton-person", "yara")
        .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    assert!(matches!(r, Err(ureq::Error::Status(404, _))));

    // an API that needs a token of the application's own page: the application runs, the
    // agents get the API when an owner sets the token, and the token is no setting of
    // the container
    let (said, refused) = api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/board", "recipe": recipe("board", json!({
            "api": {"try": "/echo", "auth": "Bearer {key:OTHER}"}}))}),
    );
    assert!(
        refused && said.contains("OTHER"),
        "a key of the API is a key of the recipe: {said}"
    );
    api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/board", "yes": true, "recipe": recipe("board", json!({
            "title": "Board",
            "keys": [{"name": "BOARD_TOKEN", "what": "Make it in Board, Settings, API.", "api": true}],
            "api": {"try": "/secret", "auth": "Bearer {key:BOARD_TOKEN}"}}))}),
    );
    let (plan, board) = run_the_plan(&base, &h, "board", None);
    let waits = state(&base, "board");
    assert_eq!(waits["tools"], false);
    assert!(
        waits["tools_why"]
            .as_str()
            .unwrap()
            .contains("when an owner sets the key BOARD_TOKEN. Make it in Board"),
        "{waits}"
    );
    api(
        &base,
        "/api/installs/board",
        json!({"keys": {"BOARD_TOKEN": "tok-123"}}),
    );
    let (again, _) = run_the_plan(&base, &h, "board", Some(board));
    assert!(again["containers"][0]["env"]["BOARD_TOKEN"].is_null());
    assert_eq!(
        again["mark"], plan["mark"],
        "the container does not start again for it"
    );
    assert_eq!(state(&base, "board")["tools"], true);
    let (said, _) = agent.call(
        "app",
        json!({"tab": "Board", "tool": "get", "why": "the test reads", "arguments": {"path": "/secret"}}),
    );
    assert!(
        said.starts_with("HTTP 200") && said.contains("Bearer tok-123"),
        "{said}"
    );
    // an API that answers the person with no token: the agents have it at once, and the
    // token that the recipe names is not asked for
    api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/marks", "yes": true, "recipe": recipe("marks", json!({
            "title": "Marks",
            "keys": [{"name": "MARKS_TOKEN", "what": "Make it in Marks, Settings.", "api": true}],
            "api": {"try": "/echo", "auth": "Token {key:MARKS_TOKEN}"}}))}),
    );
    run_the_plan(&base, &h, "marks", None);
    let marks = state(&base, "marks");
    assert_eq!(
        (marks["tools"].as_bool(), marks["tools_why"].as_str()),
        (Some(true), Some("")),
        "{marks}"
    );

    // an API that does not answer at its try: the application runs, and gives no tools
    api(
        &base,
        "/api/installs",
        json!({"link": "https://github.com/acme/wiki", "yes": true,
            "recipe": recipe("wiki", json!({"api": {"try": "/secret"}}))}),
    );
    run_the_plan(&base, &h, "wiki", None);
    let wiki = state(&base, "wiki");
    assert_eq!(wiki["tools"], false);
    assert!(
        wiki["tools_why"]
            .as_str()
            .unwrap()
            .contains("answered 403 at /secret"),
        "{wiki}"
    );
}
