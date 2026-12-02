//! Measures 1 and 9 of v1, with a stand-in agent. An agent gets only the address of the
//! page to connect. It reads the page, connects with its own MCP client (its person gives
//! the one "Allow"), and finishes a first task, with no other help and with no program of
//! Dolton.
//!
//! What is real here: the page, the MCP server, the team's service. What stands in: the
//! door (the gateway's sign-in, made small below; the real one is tested in
//! `dolton-gateway`), the person (the test presses "Allow"), and the agent (a script that
//! does what the page says, and takes each address from the text of the page). So this
//! proves that the page carries what an agent needs and that the way works end to end.
//! It does not prove that a real Claude Code, Codex or Grok bot understands the page.
//!
//! The last test is of the command line `dolton`, which is no way to join: each tool
//! gives the same answer by MCP and by the command line.

mod common;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use dolton_agent::http::Http;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Default)]
struct Door {
    team: String,
    origin: String,
    /// request id -> (code challenge, the program's name, the agent's name after the Allow)
    requests: HashMap<String, (String, String, Option<String>)>,
    /// token -> agent
    tokens: HashMap<String, String>,
}

type Shared = Arc<Mutex<Door>>;

async fn prompt(State(d): State<Shared>) -> String {
    dolton_core::guide::prompt(&d.lock().unwrap().origin, true)
}

async fn register(Json(v): Json<Value>) -> Json<Value> {
    Json(
        json!({"client_id": format!("client-{}", v["client_name"].as_str().unwrap_or("").replace(' ', "-"))}),
    )
}

async fn authorize(State(d): State<Shared>, Query(q): Query<HashMap<String, String>>) -> String {
    let mut d = d.lock().unwrap();
    let id = format!("r{}", d.requests.len() + 1);
    d.requests.insert(
        id.clone(),
        (
            q["code_challenge"].clone(),
            q["client_id"].trim_start_matches("client-").to_string(),
            None,
        ),
    );
    format!("<p>An agent wants to join.</p><a href=\"dolton://approve?request={id}\">Open the Dolton app</a>")
}

async fn request(State(d): State<Shared>, Path(id): Path<String>) -> Json<Value> {
    let d = d.lock().unwrap();
    match d.requests.get(&id).and_then(|r| r.2.as_ref()) {
        Some(_) => Json(
            json!({"state": "allowed", "redirect": format!("http://127.0.0.1:1/callback?code=code-{id}&state=x")}),
        ),
        None => Json(json!({"state": "waits"})),
    }
}

async fn token(State(d): State<Shared>, body: Bytes) -> Response {
    let form: HashMap<String, String> = url::form_urlencoded::parse(&body).into_owned().collect();
    let mut d = d.lock().unwrap();
    let id = form["code"].trim_start_matches("code-").to_string();
    let Some((challenge, _, Some(agent))) = d.requests.get(&id).cloned() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_grant"})),
        )
            .into_response();
    };
    // the proof that the one who asked is the one who takes the token
    let proof = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ring::digest::digest(
        &ring::digest::SHA256,
        form["code_verifier"].as_bytes(),
    ));
    if proof != challenge {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant", "error_description": "the verifier is not of this request"}))).into_response();
    }
    let token = format!("standin-token-{}-{}", agent, d.tokens.len() + 1);
    d.tokens.insert(token.clone(), agent);
    Json(json!({"access_token": token, "token_type": "Bearer"})).into_response()
}

/// The MCP server behind the door: the token says which agent it is.
async fn mcp(State(d): State<Shared>, h: HeaderMap, body: Bytes) -> Response {
    let token = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .to_string();
    let (team, agent) = {
        let d = d.lock().unwrap();
        (d.team.clone(), d.tokens.get(&token).cloned())
    };
    let Some(agent) = agent else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "This token is not known here."})),
        )
            .into_response();
    };
    let session = h
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let answer = tokio::task::spawn_blocking(move || {
        let mut req = ureq::post(&format!("{team}/mcp?agent={agent}"))
            .set("content-type", "application/json")
            .set("accept", "application/json, text/event-stream");
        if let Some(s) = &session {
            req = req.set("mcp-session-id", s);
        }
        let r = match req.send_bytes(&body) {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        (
            r.status(),
            r.header("mcp-session-id").map(str::to_string),
            r.into_string().unwrap_or_default(),
        )
    })
    .await
    .unwrap();
    let mut out = (
        StatusCode::from_u16(answer.0).unwrap(),
        [("content-type", "application/json")],
        answer.2,
    )
        .into_response();
    if let Some(s) = answer.1 {
        out.headers_mut()
            .insert("mcp-session-id", s.parse().unwrap());
    }
    out
}

/// The team, the door in front of it, and the person who presses "Allow".
fn start() -> (
    tempfile::TempDir,
    String,
    Http,
    Shared,
    String,
    tokio::runtime::Runtime,
) {
    let (tmp, base, h) = common::team();
    firm_kind(&base);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let door: Shared = Arc::new(Mutex::new(Door {
        team: base.clone(),
        ..Default::default()
    }));
    let listener = rt
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    door.lock().unwrap().origin = origin.clone();
    let app = Router::new()
        .route("/prompt.md", get(prompt))
        .route("/oauth/register", post(register))
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/request/{id}", get(request))
        .route("/oauth/token", post(token))
        .route("/mcp", post(mcp))
        .with_state(door.clone());
    rt.spawn(async move { axum::serve(listener, app).await.unwrap() });
    (tmp, base, h, door, origin, rt)
}

/// The person: presses "Allow" on the request of this program, and gives the agent its name.
fn allow_when_asked(door: &Shared, program: &str, name: &str) {
    let (door, program, name) = (door.clone(), program.replace(' ', "-"), name.to_string());
    std::thread::spawn(move || {
        for _ in 0..300 {
            if let Some(r) = door
                .lock()
                .unwrap()
                .requests
                .values_mut()
                .find(|r| r.1 == program && r.2.is_none())
            {
                r.2 = Some(name.clone());
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
}

/// What an agent that reads the page takes from it: the text after a mark, up to a stop.
fn from_page<'a>(page: &'a str, after: &str, stop: char) -> &'a str {
    let at = page
        .find(after)
        .unwrap_or_else(|| panic!("the page does not say {after:?}"))
        + after.len();
    page[at..].split(stop).next().unwrap().trim()
}

fn dolton(home: &std::path::Path, args: &[&str]) -> (String, bool) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dolton"))
        .args(args)
        .env("DOLTON_HOME", home)
        .env_remove("DOLTON_AGENT")
        .env_remove("DOLTON_URL")
        .env_remove("DOLTON_WORKSPACE")
        .output()
        .unwrap();
    let refused = !out.status.success();
    (
        String::from_utf8_lossy(if refused { &out.stderr } else { &out.stdout })
            .trim()
            .to_string(),
        refused,
    )
}

/// The person gives the new agent a first task.
/// The person starts the kind Firm: a folder of the drive, and the page that says its shape.
fn firm_kind(base: &str) {
    let (said, refused) = common::api(
        base,
        "/api/drive",
        json!({"command": "write", "path": "/drive/team/objects/Firm/SKILL.md",
        "text": "# Firm\n\nOne file for each firm, as `acme.json`: name, country (two letters), stage.\n"}),
    );
    assert!(!refused, "{said}");
}

fn first_task(h: &Http, agent: &str, firm: &str) {
    let text = format!("Welcome. A first task: add the firm {firm} to the firms of the workspace (its country is DE), then tell me that it is there.");
    h.inbox
        .asks
        .open("yara", &text, agent, &json!({"text": text}))
        .unwrap();
    h.inbox.refresh();
}

/// The thread of the first conversation in the words of `wait_for_work`.
fn thread_of(work: &str) -> String {
    let at = work.find("Conversation ").expect(work) + "Conversation ".len();
    work[at..].split(['.', ' ']).next().unwrap().to_string()
}

fn done(base: &str, agent: &str, firm_id: &str, took: std::time::Duration) {
    // the first task is finished: the firm is a file, made by this agent, and the person has the answer
    let path = format!("/drive/team/objects/Firm/{firm_id}.json");
    let (read, _) = common::api(base, "/api/drive", json!({"command": "read", "path": path}));
    let (history, _) = common::api(
        base,
        "/api/drive",
        json!({"command": "history", "path": path}),
    );
    assert!(
        read.contains("\"country\": \"DE\"") && history.contains(agent),
        "{read}\n{history}"
    );
    let record = common::get(base, &format!("/api/record?agent={agent}"));
    let said =
        record["entries"].as_array().unwrap().iter().any(|e| {
            e["act"] == "message" && e["words"].as_str().unwrap().contains("is a file now")
        });
    assert!(said, "{agent} did not answer its person: {record}");
    // it wrote its own card
    let cards = common::get(base, "/api/talk/agents").to_string();
    assert!(
        cards.contains("I joined by the prompt page"),
        "{agent}: {cards}"
    );
    assert!(
        took.as_secs() < 600,
        "{agent} took {took:?}: more than 10 minutes"
    );
}

#[test]
fn a_program_that_signs_in_by_itself_joins_from_the_page_alone_and_finishes_a_first_task() {
    let (_tmp, base, h, door, origin, _rt) = start();
    let started = Instant::now();
    // all that the agent gets is one line with the address of the page
    let page = ureq::get(&format!("{origin}/prompt.md"))
        .call()
        .unwrap()
        .into_string()
        .unwrap();
    // a Grok bot is sent to its own guide; each other program gets the address of the MCP
    // server, and no command of a program of Dolton
    assert!(
        page.contains("**A Grok bot:**") && page.contains(&format!("{origin}/setup/grok-bot")),
        "{page}"
    );
    assert!(
        !page.contains("dolton join") && !page.contains("~/.dolton"),
        "{page}"
    );
    let server = from_page(&page, "- The MCP server: `", '`').to_string();
    assert_eq!(server, format!("{origin}/mcp"));
    let door_of = server.trim_end_matches("/mcp").to_string();
    // the sign-in of its connector: the request, the person's Allow, the token
    let verifier = "a-verifier-that-only-this-connector-knows-0123456789";
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(ring::digest::digest(
        &ring::digest::SHA256,
        verifier.as_bytes(),
    ));
    let reg: Value = ureq::post(&format!("{door_of}/oauth/register"))
        .send_json(
            json!({"client_name": "Grok Bot", "redirect_uris": ["http://127.0.0.1:1/callback"]}),
        )
        .unwrap()
        .into_json()
        .unwrap();
    let asked = ureq::get(&format!("{door_of}/oauth/authorize?response_type=code&client_id={}&code_challenge={challenge}&code_challenge_method=S256&state=x", reg["client_id"].as_str().unwrap())).call().unwrap().into_string().unwrap();
    let id = from_page(&asked, "approve?request=", '"').to_string();
    // a token is not given before the person's Allow, and not to another verifier
    let take = |v: &str| {
        ureq::post(&format!("{door_of}/oauth/token")).send_form(&[
            ("grant_type", "authorization_code"),
            ("code", &format!("code-{id}")),
            ("code_verifier", v),
        ])
    };
    assert!(take(verifier).is_err(), "a token before the Allow");
    allow_when_asked(&door, "Grok Bot", "chief-of-staff-2");
    let t = Instant::now();
    while common::get(&door_of, &format!("/oauth/request/{id}"))["state"] != "allowed" {
        assert!(t.elapsed().as_secs() < 10);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(take("another-verifier").is_err());
    let token: Value = take(verifier).unwrap().into_json().unwrap();
    let bearer = format!("Bearer {}", token["access_token"].as_str().unwrap());

    // its tools are the six of the MCP server
    let rpc = |session: Option<&str>, body: Value| {
        let mut req = ureq::post(&server)
            .set("authorization", &bearer)
            .set("content-type", "application/json");
        if let Some(s) = session {
            req = req.set("mcp-session-id", s);
        }
        let r = req.send_json(body).unwrap();
        let s = r.header("mcp-session-id").map(str::to_string);
        (r.into_json::<Value>().unwrap(), s)
    };
    let (init, session) = rpc(
        None,
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "grok-bot", "version": "1"}}}),
    );
    let session = session.unwrap();
    assert!(
        init["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("You are the agent chief-of-staff-2."),
        "{init}"
    );
    let call = |tool: &str, args: Value| {
        let (v, _) = rpc(
            Some(&session),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
        );
        assert!(v["result"]["isError"] != true, "{tool}: {v}");
        v["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    let (tools, _) = rpc(
        Some(&session),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
    );
    assert_eq!(
        tools["result"]["tools"].as_array().unwrap().len(),
        7,
        "{tools}"
    );
    // the check of the page: one call that only reads says which agent this is
    assert!(
        page.contains("the tool `agents` with `access` set to true"),
        "{page}"
    );
    let who = call("agents", json!({"access": true}));
    assert!(who.contains("You are the agent chief-of-staff-2"), "{who}");
    call(
        "agents",
        json!({"card": "I joined by the prompt page. Ask me for the next step of a firm."}),
    );
    call(
        "files",
        json!({"command": "read", "path": "/drive/team/objects/Firm/SKILL.md"}),
    );
    first_task(&h, "chief-of-staff-2", "Larkfield");
    let work = call("wait_for_work", json!({"timeout_s": 10}));
    assert!(work.contains("add the firm Larkfield"), "{work}");
    let made = call(
        "files",
        json!({"command": "write", "path": "/drive/team/objects/Firm/larkfield.json", "text": "{\n  \"name\": \"Larkfield\",\n  \"country\": \"DE\"\n}\n"}),
    );
    call(
        "reply",
        json!({"thread": thread_of(&work), "text": format!("Larkfield is a file now: {made}")}),
    );
    done(&base, "chief-of-staff-2", "larkfield", started.elapsed());
    // a token that the door does not know opens nothing
    let no = ureq::post(&server)
        .set("authorization", "Bearer made-up")
        .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    assert!(matches!(no, Err(ureq::Error::Status(401, _))));
}

/// Measure 9: the command line equals MCP. Each of the six tools is called once by MCP
/// in one team and once by the command line in a second team that starts the same: the
/// answers are the same, word for word (but for the times).
#[test]
fn each_tool_gives_the_same_answer_by_mcp_and_by_the_command_line() {
    // the same calls, in the same order, by each way
    let calls: Vec<(&str, Value)> = vec![
        ("agents", json!({"card": "I write the first messages."})),
        ("setup", json!({"make": "Notes"})),
        ("app", json!({"tab": "Notes"})),
        (
            "files",
            json!({"command": "write", "path": "/drive/team/sales/plan.md", "text": "# Plan\n\nTen firms in December.\n", "why": "the plan of the month", "source": "the talk of 30 Nov"}),
        ),
        (
            "files",
            json!({"command": "write", "path": "/drive/team/objects/Campaign/wave-1.json", "text": "{\"name\": \"Wave 1\", \"aim\": \"A first talk with ten payment firms\"}"}),
        ),
        (
            "files",
            json!({"command": "write", "path": "/drive/team/objects/Campaign/wave-1.json", "if_version": 7, "text": "{\"aim\": \"x\"}"}),
        ),
        (
            "files",
            json!({"command": "find", "query": "Wave", "path": "/drive/team/objects"}),
        ),
        ("agents", json!({"access": true})),
        (
            "message",
            json!({"to": "claude-code", "text": "Which firms of Wave 1 have a person?"}),
        ),
        (
            "message",
            json!({"to": "nobody", "text": "Is anyone there?"}),
        ),
        (
            "files",
            json!({"command": "write", "path": "/drive/inbox/claude-code/wave.md", "text": "A file is no message."}),
        ),
        ("message", json!({"with": "claude-code"})),
        ("wait_for_work", json!({"timeout_s": 1})),
        ("reply", json!({"thread": "ws#1", "text": "Ten of them."})),
        ("agents", json!({"record": "team", "system": "Drive"})),
    ];
    // a time is not the same in two runs: each digit counts as the same
    let same = |t: &str| {
        t.chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect::<String>()
    };
    let team = || {
        let (tmp, base, h) = common::team();
        firm_kind(&base);
        // a message of the person waits for the agent, so that reply has its conversation
        h.inbox
            .asks
            .open(
                "yara",
                "How many firms are in Wave 1?",
                "gtm",
                &json!({"text": "How many firms are in Wave 1?"}),
            )
            .unwrap();
        h.inbox.refresh();
        (tmp, base)
    };
    let (_a, by_mcp) = team();
    let (b, by_cli) = team();
    let mcp = common::Mcp::open(&by_mcp, "gtm", "grok-bot");
    let home = b.path().join("cli-home");
    let cli = |tool: &str, input: &Value| {
        dolton(
            &home,
            &[
                "--url",
                &format!("{by_cli}/mcp"),
                "--agent",
                "gtm",
                "--program",
                "grok-bot",
                "call",
                tool,
                &input.to_string(),
            ],
        )
    };
    // the same list of tools: none that plans the work, checks a kind or sends a message to an agent
    let listed: Vec<String> = mcp
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        listed,
        [
            "agents",
            "reply",
            "setup",
            "app",
            "message",
            "wait_for_work",
            "files"
        ],
        "{listed:?}"
    );
    let (words, refused) = dolton(
        &home,
        &[
            "--url",
            &format!("{by_cli}/mcp"),
            "--agent",
            "gtm",
            "--program",
            "grok-bot",
            "tools",
        ],
    );
    assert!(!refused, "{words}");
    assert_eq!(
        words
            .lines()
            .map(|l| l.split_whitespace().next().unwrap().to_string())
            .collect::<Vec<_>>(),
        listed
    );
    let mut called = std::collections::BTreeSet::new();
    for (tool, input) in &calls {
        let (one, refused_one) = mcp.call(tool, input.clone());
        let (two, refused_two) = cli(tool, input);
        assert_eq!(refused_one, refused_two, "{tool} {input}:\n{one}\n{two}");
        assert_eq!(same(one.trim()), same(&two), "{tool} {input}");
        assert!(!one.trim().is_empty(), "{tool}");
        called.insert(tool.to_string());
    }
    // each tool of the list was called by both ways
    assert_eq!(called.into_iter().collect::<Vec<_>>(), {
        let mut l = listed.clone();
        l.sort();
        l
    });
    // the friendly form of the command line is the same call
    let (kinds, _) = dolton(
        &home,
        &[
            "--url",
            &format!("{by_cli}/mcp"),
            "--agent",
            "gtm",
            "files",
            "read",
            "/drive/team/objects/Campaign/wave-1.json",
        ],
    );
    let (read, _) = mcp.call(
        "files",
        json!({"command": "read", "path": "/drive/team/objects/Campaign/wave-1.json"}),
    );
    assert_eq!(same(&kinds), same(read.trim()));
}
