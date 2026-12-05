//! The gateway at its entry points, with a real SurrealDB (the binary in
//! memory mode, on a free port) and a small fake team machine that checks
//! each pass with the same `Gate` as the real one.
//!
//! SurrealDB: `$SURREAL_BIN`, else the vendor binary of the labs folder,
//! else `surreal` on the PATH. With none, each test says so and passes.

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dolton_core::pass::{Gate, Signer, HEADER};
use dolton_gateway::db::{Db, Login};
use dolton_gateway::wake::Rules;
use dolton_gateway::{frame, serve};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PASSWORD: &str = "test-only-password";
const GATEWAY_PASSWORD: &str = "test-only-gateway-password-0123";

fn surreal_bin() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("SURREAL_BIN") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join("surreal"))
            .find(|p| p.is_file())
    })
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Surreal(Child);

impl Drop for Surreal {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Setup {
    _surreal: Surreal,
    _keys: tempfile::TempDir,
    db: Db,
    gw: String,
    /// the token of the agent builder
    builder: String,
    http: reqwest::Client,
    /// SurrealDB's address
    base: String,
    /// the mails of the sign-in by e-mail: kept, not sent
    mail: std::sync::Arc<std::sync::Mutex<Vec<dolton_gateway::mail::Sent>>>,
}

/// The fake team machine: every request needs a valid pass of the team acme.
#[allow(clippy::result_large_err)]
fn who_or_refuse(gate: &Gate, h: &HeaderMap) -> Result<Value, Response> {
    let passes: Vec<&str> = h
        .get_all(HEADER)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    if passes.len() != 1 {
        return Err((
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": format!("{} passes", passes.len())})),
        )
            .into_response());
    }
    let who = gate
        .check(passes[0], dolton_core::pass::now_s())
        .map_err(|why| (StatusCode::UNAUTHORIZED, Json(json!({"error": why}))).into_response())?;
    let hv = |n: &str| h.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    Ok(json!({
        "kind": who.kind, "name": who.name, "role": who.role, "display": who.display,
        "actor": hv("x-dolton-actor"), "agent_header": hv("x-dalton-agent"),
        "authorization": hv("authorization"), "cookie": hv("cookie"), "door": hv("x-dolton-door"),
        "team_name": hv("x-dolton-team-name"), "vendor": hv("x-dolton-vendor"),
        "person": hv("x-dolton-person"), "person_name": hv("x-dolton-person-name"),
    }))
}

async fn fake_mcp(State(gate): State<Gate>, h: HeaderMap, body: Bytes) -> Response {
    let who = match who_or_refuse(&gate, &h) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let m: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let id = m["id"].clone();
    let session = h
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    // a session of the agent of the pass, as the team's machine opens one
    if m["method"] == "initialize" {
        let opened = format!("s-{}", who["name"].as_str().unwrap_or("?"));
        return (
            [("mcp-session-id", opened)],
            Json(json!({"jsonrpc": "2.0", "id": id, "result": {"who": who}})),
        )
            .into_response();
    }
    let result = match (m["method"].as_str(), m["params"]["name"].as_str()) {
        // what the machine got: who, in which session, with which arguments
        (Some("tools/call"), Some("echo")) => json!({"content": [{"type": "text", "text": json!({"name": who["name"], "role": who["role"], "session": session, "arguments": m["params"]["arguments"]}).to_string()}]}),
        (Some("tools/list"), _) => json!({"who": who, "tools": [{"name": "echo", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}}]}),
        (Some("tools/call"), Some("yard_move")) => json!({"isError": true, "content": [{"type": "text", "text": "Refused: a part of 1,000 kg or more goes on the lowest shelf."}]}),
        (Some("tools/call"), Some("broken")) => return Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no tool broken"}})).into_response(),
        (Some("tools/call"), _) => json!({"content": [{"type": "text", "text": "done"}]}),
        _ => json!({"who": who}),
    };
    Json(json!({"jsonrpc": "2.0", "id": id, "result": result})).into_response()
}

async fn fake_events(State(gate): State<Gate>, h: HeaderMap) -> Response {
    if let Err(r) = who_or_refuse(&gate, &h) {
        return r;
    }
    let stream = futures_util::stream::unfold(0, |n| async move {
        match n {
            0 => Some((Ok::<_, std::io::Error>(Bytes::from("data: one\n\n")), 1)),
            1 => {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                Some((Ok(Bytes::from("data: two\n\n")), 2))
            }
            _ => None,
        }
    });
    (
        [("content-type", "text/event-stream")],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn fake_any(State(gate): State<Gate>, req: Request) -> Response {
    // as the real machine: the engine's shared files need no pass
    if req.headers().get(HEADER).is_none()
        && dolton_core::pass::is_shared_file(req.method().as_str(), req.uri().path())
    {
        return Json(json!({"shared": req.uri().path(), "passes": 0})).into_response();
    }
    match who_or_refuse(&gate, req.headers()) {
        Ok(w) if req.uri().path().ends_with("/api/actions/refuse") => {
            let _ = w;
            (
                StatusCode::CONFLICT,
                Json(json!({"error": "The rule says no: too heavy."})),
            )
                .into_response()
        }
        Ok(w) => Json(json!({"who": w, "path": req.uri().path()})).into_response(),
        Err(r) => r,
    }
}

async fn serve_on(router: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    format!("http://{at}")
}

async fn setup() -> Option<Setup> {
    setup_with(test_rules()).await
}

/// The rules of the wakes, short for the tests.
fn test_rules() -> Rules {
    Rules {
        connected: Duration::from_secs(60),
        window: Duration::from_secs(30),
        per_hour: 20,
        retries: vec![Duration::from_millis(200), Duration::from_millis(200)],
        hold: Duration::from_secs(4),
        local_minutes: 10,
        item_max: 3,
        item_again: Duration::from_secs(60),
        allow_loopback: true,
    }
}

async fn setup_with(rules: Rules) -> Option<Setup> {
    let Some(bin) = surreal_bin() else {
        eprintln!("SKIPPED: no SurrealDB binary (set SURREAL_BIN, or put `surreal` on the PATH)");
        return None;
    };
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    // a free port can be taken before SurrealDB binds it: then another one
    let (surreal, base) = 'start: {
        for _ in 0..3 {
            let port = free_port();
            let child = Command::new(&bin)
                .args([
                    "start",
                    "--username",
                    "root",
                    "--password",
                    PASSWORD,
                    "--bind",
                    &format!("127.0.0.1:{port}"),
                    "--log",
                    "error",
                    "memory",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("SurrealDB starts");
            let mut surreal = Surreal(child);
            let base = format!("http://127.0.0.1:{port}");
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(30) {
                if surreal.0.try_wait().ok().flatten().is_some() {
                    break;
                }
                if http
                    .get(format!("{base}/health"))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
                {
                    break 'start (surreal, base);
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        panic!("SurrealDB did not start");
    };
    // the admin step as root, then the gateway as its user of the frame database only
    let root = Db::new(&base, Login::Root, "root", PASSWORD, "dolton", "frame").unwrap();
    assert!(root.apply_schema("gateway", "short").await.is_err());
    root.apply_schema("gateway", GATEWAY_PASSWORD)
        .await
        .unwrap();
    root.apply_schema("gateway", GATEWAY_PASSWORD)
        .await
        .expect("the schema applies twice");
    let db = Db::new(
        &base,
        Login::Database,
        "gateway",
        GATEWAY_PASSWORD,
        "dolton",
        "frame",
    )
    .unwrap();
    frame::ready(&db).await.unwrap();

    let keys = tempfile::tempdir().unwrap();
    let public = dolton_core::pass::keygen(keys.path()).unwrap();
    let gate = Gate::new(&public, "acme").unwrap();
    let upstream = serve_on(
        Router::new()
            .route("/mcp", post(fake_mcp))
            .route("/events", get(fake_events))
            .fallback(fake_any)
            .with_state(gate),
    )
    .await;

    frame::team_add(&db, "acme", "Acme", &upstream)
        .await
        .unwrap();
    frame::person_add(&db, "yara", "Yara Tan", "acme", "owner")
        .await
        .unwrap();
    let builder = frame::agent_add(
        &db,
        "acme",
        "builder",
        "Builds the team's apps: Parts and Yard",
        "yara",
        "claude-code",
    )
    .await
    .unwrap();

    let signer = Signer::from_file(&keys.path().join("door.pk8")).unwrap();
    // a fake sign-in provider: the code is the access, and the access is the name of the address
    let fake = serve_on(
        Router::new()
            .route(
                "/token",
                post(|body: Bytes| async move {
                    let b = String::from_utf8_lossy(&body).to_string();
                    let code = b
                        .split('&')
                        .find_map(|kv| kv.strip_prefix("code="))
                        .unwrap_or("")
                        .to_string();
                    let secret = b.contains("client_secret=fake-secret");
                    if secret && !code.is_empty() {
                        Json(json!({"access_token": code}))
                    } else {
                        Json(json!({"error": "bad_verification_code"}))
                    }
                }),
            )
            .route(
                "/who",
                get(|h: HeaderMap| async move {
                    let who = h
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.strip_prefix("Bearer "))
                        .unwrap_or("")
                        .to_string();
                    Json(json!([
                        {"email": format!("{who}@old.example"), "verified": false},
                        {"email": format!("{who}@Example.com"), "verified": who != "unverified"}
                    ]))
                }),
            ),
    )
    .await;
    let provider = dolton_gateway::signin::Provider {
        authorize: format!("{fake}/authorize"),
        token: format!("{fake}/token"),
        who: format!("{fake}/who"),
        ..dolton_gateway::signin::Provider::github("fake-id", "fake-secret")
    };
    let (mailer, mail) = dolton_gateway::mail::Mailer::kept("http://door.test");
    let gw = serve::Gateway::with_signin(
        db.clone(),
        signer,
        None,
        None,
        rules,
        vec![provider],
        Some(mailer),
    )
    .unwrap();
    let gw = serve_on(serve::router(gw)).await;
    Some(Setup {
        _surreal: surreal,
        _keys: keys,
        db,
        gw,
        builder,
        http,
        base,
        mail,
    })
}

impl Setup {
    async fn mcp(&self, token: &str, msg: Value) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}/mcp", self.gw))
            .bearer_auth(token)
            .json(&msg)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn session(&self) -> String {
        let code = frame::person_link(&self.db, "acme", "yara", 10)
            .await
            .unwrap();
        let r = self
            .http
            .get(format!("{}/enter?code={code}", self.gw))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 303);
        let cookie = r.headers()["set-cookie"].to_str().unwrap().to_string();
        cookie.split(';').next().unwrap().to_string()
    }

    /// The calls of the log, after the gateway has written them.
    async fn calls(&self, at_least: usize) -> Vec<Value> {
        let t = Instant::now();
        loop {
            let rows = frame::calls_list(&self.db, Some("acme"), None, 100, false)
                .await
                .unwrap();
            if rows.len() >= at_least || t.elapsed() > Duration::from_secs(5) {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

fn list() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
}

fn call(name: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": {"secret_argument": "never logged"}}})
}

#[tokio::test]
async fn no_token_is_refused_with_what_to_do() {
    let Some(s) = setup().await else { return };
    let r = s
        .http
        .post(format!("{}/mcp", s.gw))
        .json(&list())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    // the door says where a program can sign in by approval
    assert!(r.headers()["www-authenticate"]
        .to_str()
        .unwrap()
        .starts_with("Bearer resource_metadata=\""));
    let v: Value = r.json().await.unwrap();
    assert_eq!(v["code"], "no_token");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("Authorization: Bearer"),
        "{v}"
    );
    // a person who opens the gateway or the page of a workspace in a browser, with no
    // session: the page to sign in, and no words about tokens
    for page in ["/", "/home"] {
        let r = s
            .http
            .get(format!("{}{page}", s.gw))
            .header("accept", "text/html")
            .send()
            .await
            .unwrap();
        assert_eq!(
            (
                r.status().as_u16(),
                r.headers().get("location").and_then(|l| l.to_str().ok())
            ),
            (303, Some("/signin")),
            "{page}"
        );
    }
    // each other address says what to do, in words
    let r = s
        .http
        .get(format!("{}/api/workspace", s.gw))
        .header("accept", "text/html")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    assert!(r.text().await.unwrap().contains("person link"));
    // /health needs no identity
    let r = s.http.get(format!("{}/health", s.gw)).send().await.unwrap();
    assert_eq!(
        (r.status().as_u16(), r.text().await.unwrap()),
        (200, "ok".to_string())
    );
}

#[tokio::test]
async fn an_unknown_token_is_refused() {
    let Some(s) = setup().await else { return };
    for token in [frame::new_token(), "nonsense".to_string()] {
        let (code, v) = s.mcp(&token, list()).await;
        assert_eq!(
            (code, v["code"].as_str()),
            (401, Some("unknown_token")),
            "{v}"
        );
    }
    let r = s
        .http
        .get(format!("{}/", s.gw))
        .header(
            "cookie",
            format!("{}={}", serve::COOKIE, frame::new_token()),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

#[tokio::test]
async fn a_revoked_token_is_refused_within_seconds() {
    let Some(s) = setup().await else { return };
    assert_eq!(s.mcp(&s.builder, list()).await.0, 200);
    assert_eq!(
        frame::token_revoke(&s.db, "acme", Some("builder"), None)
            .await
            .unwrap(),
        1
    );
    let t = Instant::now();
    let v = loop {
        let (code, v) = s.mcp(&s.builder, list()).await;
        if code == 401 {
            break v;
        }
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "still let in after {:?}",
            t.elapsed()
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(v["code"], "revoked_token");
    eprintln!("refused {:?} after the revoke", t.elapsed());
    // a new token works again
    let fresh = frame::token_new(&s.db, "acme", "builder").await.unwrap();
    assert_eq!(s.mcp(&fresh, list()).await.0, 200);
}

#[tokio::test]
async fn an_agent_token_gives_the_team_a_pass_of_that_agent() {
    let Some(s) = setup().await else { return };
    let before = frame::agents_list(&s.db, None).await.unwrap();
    assert_eq!(before[0]["connected"], false, "{before:?}");
    let (code, v) = s.mcp(&s.builder, list()).await;
    assert_eq!(code, 200, "{v}");
    let who = &v["result"]["who"];
    // the fake machine checked the pass with the Gate of team acme
    assert_eq!(
        (
            who["kind"].as_str(),
            who["name"].as_str(),
            who["role"].as_str()
        ),
        (
            Some("agent"),
            Some("builder"),
            Some("Builds the team's apps: Parts and Yard")
        )
    );
    assert_eq!(who["door"], s.gw.as_str());
    assert!(who["authorization"].is_null(), "the token went on: {who}");
    // an agent's token reaches /mcp only
    let r = s
        .http
        .get(format!("{}/api/business", s.gw))
        .bearer_auth(&s.builder)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // its use shows in the list of agents
    let t = Instant::now();
    loop {
        let rows = frame::agents_list(&s.db, Some("acme")).await.unwrap();
        if rows[0]["connected"] == true {
            assert_eq!(
                (rows[0]["name"].as_str(), rows[0]["person"].as_str()),
                (Some("builder"), Some("yara"))
            );
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "{rows:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test]
async fn an_agent_belongs_to_one_person_and_the_team_is_told_whose_it_is() {
    let Some(s) = setup().await else { return };
    // the team is told whose agent calls; what a client sends in that header goes
    let r = s
        .http
        .post(format!("{}/mcp", s.gw))
        .bearer_auth(&s.builder)
        .header("x-dolton-person", "someone-else")
        .json(&list())
        .send()
        .await
        .unwrap();
    let v: Value = r.json().await.unwrap();
    let who = &v["result"]["who"];
    assert_eq!(who["person"], "yara", "{who}");
    let name = base64::Engine::decode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        who["person_name"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(String::from_utf8(name).unwrap(), "Yara Tan");

    // a second person with the same program: an agent of their own, never the first one's
    frame::person_add(&s.db, "maya", "Maya Lee", "acme", "owner")
        .await
        .unwrap();
    let name_for = |name: &'static str, person: &'static str| {
        let db = s.db.clone();
        async move {
            frame::agent_name_for(&db, "acme", name, person)
                .await
                .unwrap()
        }
    };
    assert_eq!(name_for("builder", "yara").await, "builder");
    assert_eq!(name_for("builder", "maya").await, "builder-maya");
    assert_eq!(name_for("codex", "maya").await, "codex");
    let own = name_for("builder", "maya").await;
    let token = frame::agent_add(&s.db, "acme", &own, "x", "maya", "claude-code")
        .await
        .unwrap();
    let (code, v) = s.mcp(&token, list()).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        (
            v["result"]["who"]["name"].clone(),
            v["result"]["who"]["person"].clone()
        ),
        (json!("builder-maya"), json!("maya"))
    );
    assert_eq!(name_for("builder", "maya").await, "builder-maya");

    // the first page of a person lists that person's own agents, not Maya's
    let yara = s.session().await;
    let home: Value = s
        .http
        .get(format!("{}/_frame/home", s.gw))
        .header("cookie", &yara)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let names: Vec<&str> = home["workspaces"][0]["agents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["name"].as_str())
        .collect();
    assert!(names.contains(&"builder"), "{home}");
    assert!(!names.contains(&"builder-maya"), "{home}");
    // an agent with a key and no call has not joined: the first page keeps it out of the agents
    frame::agent_add(&s.db, "acme", "half-way", "x", "yara", "other")
        .await
        .unwrap();
    let home: Value = s
        .http
        .get(format!("{}/_frame/home", s.gw))
        .header("cookie", &yara)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let joined = |name: &str| {
        home["workspaces"][0]["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .map(|a| a["joined"].clone())
    };
    assert_eq!(joined("half-way"), Some(json!(false)), "{home}");
    assert_eq!(joined("builder"), Some(json!(true)), "{home}");
    // the person left the flow: the agent that never called goes, one that called stays
    let unused = |name: &'static str| {
        let http = s.http.clone();
        let url = format!("{}/_frame/agents/{name}/unused", s.gw);
        let cookie = yara.clone();
        async move {
            http.delete(url)
                .header("cookie", cookie)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };
    assert_eq!(unused("builder").await, 409);
    assert_eq!(unused("half-way").await, 200);
    assert_eq!(
        unused("half-way").await,
        200,
        "gone already is what was wanted"
    );
    assert!(frame::agent_exists(&s.db, "acme", "builder").await.unwrap());
    assert!(!frame::agent_exists(&s.db, "acme", "half-way")
        .await
        .unwrap());
    // the app closed in the middle of a flow: the next try gets the same name and a new key,
    // and the key of the left flow is of no use. An agent that joined keeps its name.
    let add = |name: &'static str| {
        let http = s.http.clone();
        let url = format!("{}/_frame/agents", s.gw);
        let cookie = yara.clone();
        async move {
            let r = http
                .post(url)
                .header("cookie", cookie)
                .json(&json!({"name": name, "role": "x", "vendor": "codex"}))
                .send()
                .await
                .unwrap();
            let code = r.status().as_u16();
            let v: Value = r.json().await.unwrap_or_default();
            (code, v["token"].as_str().unwrap_or("").to_string())
        }
    };
    let (code, first) = add("left-flow").await;
    assert_eq!(code, 201);
    let (code, second) = add("left-flow").await;
    assert_eq!(code, 201, "the name of a left flow is free");
    assert_ne!(first, second);
    assert_eq!(s.mcp(&first, list()).await.0, 401, "the old key is revoked");
    assert_eq!(s.mcp(&second, list()).await.0, 200);
    assert_eq!(
        add("left-flow").await.0,
        400,
        "it joined: the name is taken"
    );
    // and a person does not take the agent of another person out of the workspace
    let no = s
        .http
        .post(format!("{}/_frame/home/assign", s.gw))
        .header("cookie", &yara)
        .json(&json!({"agent": "builder-maya", "team": "acme", "to": ""}))
        .send()
        .await
        .unwrap();
    assert_eq!(no.status(), 403);
}

#[tokio::test]
async fn a_workspace_is_shared_by_a_link_that_one_new_person_uses_one_time() {
    let Some(s) = setup().await else { return };
    let yara = s.session().await;
    // a person of the workspace makes an invite to it
    let made: Value = s
        .http
        .post(format!("{}/_frame/invites", s.gw))
        .header("cookie", &yara)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let link = made["link"].as_str().unwrap().to_string();
    assert!(link.contains("/join?invite="), "{made}");
    let invite = link.split("invite=").nth(1).unwrap().to_string();
    // an agent's token makes none
    let no = s
        .http
        .post(format!("{}/_frame/invites", s.gw))
        .bearer_auth(&s.builder)
        .send()
        .await
        .unwrap();
    assert_eq!(no.status(), 403);
    // in a browser the link says which workspace it is for
    let page = s
        .http
        .get(&link)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains("You are invited to Acme"), "{page}");
    // the new person joins in the browser: a name, and the page enters with the code
    assert!(
        page.contains("id=\"n\"")
            && page.contains("fetch(\"/join\"")
            && page.contains("/enter?code="),
        "{page}"
    );

    // the new person gives their name, and is in the workspace as themselves
    let joined: Value = s
        .http
        .post(format!("{}/join", s.gw))
        .json(&json!({"invite": invite, "name": "Maya Lee"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(joined["person"], "maya-lee", "{joined}");
    let entered: Value = s
        .http
        .post(format!("{}/enter", s.gw))
        .json(&json!({"code": joined["code"]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let maya = entered["token"].as_str().unwrap().to_string();
    assert_eq!(
        (entered["person"].clone(), entered["team"].clone()),
        (json!("maya-lee"), json!("acme"))
    );
    // the invite works one time
    let again = s
        .http
        .post(format!("{}/join", s.gw))
        .json(&json!({"invite": invite, "name": "Someone Else"}))
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 401);

    // her own agent, of the same program as the first person's: an agent of its own
    let added: Value = s
        .http
        .post(format!("{}/_frame/agents", s.gw))
        .bearer_auth(&maya)
        .json(&json!({"name": "builder", "role": "Builds", "vendor": "claude-code"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(added["name"], "builder-maya-lee", "{added}");
    let agent = added["token"].as_str().unwrap().to_string();
    let people: Value = s
        .http
        .get(format!("{}/_frame/people", s.gw))
        .bearer_auth(&maya)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let all = people["people"].as_array().unwrap();
    assert_eq!(all.len(), 2, "{people}");
    let her = all.iter().find(|p| p["id"] == "maya-lee").unwrap();
    assert_eq!(
        (her["name"].clone(), her["agents"][0]["name"].clone()),
        (json!("Maya Lee"), json!("builder-maya-lee"))
    );
    // an invited person is a member: the workspace stays the owner's
    assert_eq!(her["role"], "member", "{people}");

    // a person is taken out: their session and the token of their agent end
    let me = s
        .http
        .delete(format!("{}/_frame/people/yara", s.gw))
        .header("cookie", &yara)
        .send()
        .await
        .unwrap();
    assert_eq!(me.status(), 400, "nobody takes themselves out");
    let out = s
        .http
        .delete(format!("{}/_frame/people/maya-lee", s.gw))
        .header("cookie", &yara)
        .send()
        .await
        .unwrap();
    assert_eq!(out.status(), 200);
    tokio::time::sleep(Duration::from_secs(4)).await;
    let gone = s
        .http
        .get(format!("{}/_frame/people", s.gw))
        .bearer_auth(&maya)
        .send()
        .await
        .unwrap();
    assert_eq!(gone.status(), 401);
    let (code, _) = s.mcp(&agent, list()).await;
    assert_eq!(code, 401);
}

#[tokio::test]
async fn a_person_session_gives_the_team_a_pass_of_that_person() {
    let Some(s) = setup().await else { return };
    let code = frame::person_link(&s.db, "acme", "yara", 10).await.unwrap();
    let r = s
        .http
        .get(format!("{}/enter?code={code}", s.gw))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()["location"], "/home");
    let set = r.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(
        set.contains("HttpOnly") && set.contains("SameSite=Lax") && !set.contains("Secure"),
        "{set}"
    );
    let cookie = set.split(';').next().unwrap().to_string();
    let r = s
        .http
        .get(format!("{}/api/business", s.gw))
        .header("cookie", format!("theme=dark; {cookie}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    let who = &v["who"];
    assert_eq!(
        (
            who["kind"].as_str(),
            who["name"].as_str(),
            who["display"].as_str()
        ),
        (Some("person"), Some("yara"), Some("Yara Tan"))
    );
    // the session cookie stays at the gateway; the page's own cookies go on
    assert_eq!(who["cookie"], "theme=dark");
    // a person's session does not open /mcp, and takes writes from the team's own pages only
    let r = s
        .http
        .post(format!("{}/mcp", s.gw))
        .header("cookie", &cookie)
        .json(&list())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let r = s
        .http
        .post(format!("{}/tabs/t1/api/rows", s.gw))
        .header("cookie", &cookie)
        .header("origin", "https://evil.example")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let origin = s.gw.clone();
    let r = s
        .http
        .post(format!("{}/tabs/t1/api/rows", s.gw))
        .header("cookie", &cookie)
        .header("origin", origin)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
}

#[tokio::test]
async fn a_one_time_code_works_once() {
    let Some(s) = setup().await else { return };
    let code = frame::person_link(&s.db, "acme", "yara", 10).await.unwrap();
    let url = format!("{}/enter?code={code}", s.gw);
    assert_eq!(s.http.get(&url).send().await.unwrap().status(), 303);
    let again = s.http.get(&url).send().await.unwrap();
    assert_eq!(again.status(), 401);
    assert!(again.headers().get("set-cookie").is_none());
    assert_eq!(
        s.http
            .get(format!("{}/enter?code=made-up", s.gw))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        s.http
            .get(format!("{}/enter", s.gw))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    // a person who is not in the team gets no link
    assert!(frame::person_link(&s.db, "acme", "maya", 10).await.is_err());
}

#[tokio::test]
async fn a_pass_or_identity_sent_by_the_client_is_stripped() {
    let Some(s) = setup().await else { return };
    let r = s
        .http
        .post(format!("{}/mcp", s.gw))
        .bearer_auth(&s.builder)
        .header(HEADER, "forged.pass")
        .header("x-dolton-actor", "maya")
        .header("x-dalton-agent", "finance")
        .header("x-dolton-door", "http://evil.example")
        .header("x-dolton-vendor", "grok-bot")
        .json(&list())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    let who = &v["result"]["who"];
    // one pass only (the fake machine refuses two), the gateway's
    assert_eq!(who["name"], "builder");
    // the program of the agent is what its owner said at the door, never the client's word
    assert_eq!(who["vendor"], "claude-code", "{who}");
    assert!(
        who["actor"].is_null() && who["agent_header"].is_null(),
        "{who}"
    );
    assert_eq!(who["door"], s.gw.as_str());
    let cookie = s.session().await;
    let r = s
        .http
        .get(format!("{}/api/workspace", s.gw))
        .header("cookie", &cookie)
        .header(HEADER, "forged.pass")
        .header("x-dolton-actor", "builder")
        .send()
        .await
        .unwrap();
    let v: Value = r.json().await.unwrap();
    assert_eq!(
        (v["who"]["name"].as_str(), v["who"]["actor"].as_str()),
        (Some("yara"), None),
        "{v}"
    );
}

#[tokio::test]
async fn an_event_stream_passes_through_as_it_comes() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    let t = Instant::now();
    let mut r = s
        .http
        .get(format!("{}/events", s.gw))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.headers()["content-type"], "text/event-stream");
    let first = r.chunk().await.unwrap().unwrap();
    let first_at = t.elapsed();
    assert_eq!(&first[..], b"data: one\n\n");
    assert!(
        first_at < Duration::from_millis(1200),
        "the first event waited for the second: {first_at:?}"
    );
    let second = r.chunk().await.unwrap().unwrap();
    assert_eq!(&second[..], b"data: two\n\n");
    assert!(t.elapsed() >= Duration::from_millis(1400));
}

#[tokio::test]
async fn a_refused_tool_call_lands_in_the_log_with_its_words() {
    let Some(s) = setup().await else { return };
    assert_eq!(s.mcp(&s.builder, list()).await.0, 200);
    let (code, v) = s.mcp(&s.builder, call("yard_move")).await;
    assert_eq!((code, &v["result"]["isError"]), (200, &json!(true)));
    assert_eq!(s.mcp(&s.builder, call("site_query")).await.0, 200);
    assert_eq!(s.mcp(&s.builder, call("broken")).await.0, 200);
    let rows = s.calls(3).await;
    let by = |what: &str| {
        rows.iter()
            .find(|r| r["what"] == what)
            .cloned()
            .unwrap_or_else(|| panic!("no {what} in {rows:?}"))
    };
    let refused = by("yard_move");
    assert_eq!(
        (
            refused["outcome"].as_str(),
            refused["who"].as_str(),
            refused["who_kind"].as_str()
        ),
        (Some("refused"), Some("builder"), Some("agent"))
    );
    assert_eq!(
        refused["words"],
        "Refused: a part of 1,000 kg or more goes on the lowest shelf."
    );
    assert_eq!(by("site_query")["outcome"], "ok");
    assert_eq!(by("broken")["outcome"], "error");
    // tools/list is no work; no arguments are kept
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(!format!("{rows:?}").contains("never logged"));
    let only = frame::calls_list(&s.db, Some("acme"), None, 10, true)
        .await
        .unwrap();
    assert_eq!(only.len(), 1);
}

#[tokio::test]
async fn page_assets_and_reads_are_not_logged_but_writes_are() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    for path in ["/static/app.js", "/tabs/t1/", "/tabs/t1/api/records/part"] {
        let r = s
            .http
            .get(format!("{}{path}", s.gw))
            .header("cookie", &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200, "{path}");
    }
    let r = s
        .http
        .post(format!("{}/tabs/t1/api/actions/refuse", s.gw))
        .header("cookie", &cookie)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 409);
    let r = s
        .http
        .post(format!("{}/tabs/t1/api/rows", s.gw))
        .header("cookie", &cookie)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let rows = s.calls(2).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let rows_later = s.calls(3).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows_later.len(), 2, "{rows_later:?}");
    let refused = rows.iter().find(|r| r["outcome"] == "refused").unwrap();
    assert_eq!(refused["what"], "POST /tabs/t1/api/actions/refuse");
    assert_eq!(
        (refused["who"].as_str(), refused["who_kind"].as_str()),
        (Some("yara"), Some("person"))
    );
    assert_eq!(refused["words"], "The rule says no: too heavy.");
}

#[tokio::test]
async fn the_gateway_user_reaches_the_frame_database_only() {
    let Some(s) = setup().await else { return };
    // its own database: yes
    assert!(frame::agents_list(&s.db, Some("acme")).await.is_ok());
    // another database or namespace, or the wrong password: no
    for sql in [
        "USE DB other; SELECT * FROM team",
        "USE NS other; SELECT * FROM team",
    ] {
        let e = s.db.query(sql, json!({})).await.unwrap_err();
        assert!(format!("{e:#}").contains("permission"), "{e:#}");
    }
    let wrong = Db::new(
        &s.base,
        Login::Database,
        "gateway",
        "a-wrong-password-of-24-chars",
        "dolton",
        "frame",
    )
    .unwrap();
    assert!(format!("{:#}", frame::ready(&wrong).await.unwrap_err()).contains("schema apply"));
    // it is no root user
    let as_root = Db::new(
        &s.base,
        Login::Root,
        "gateway",
        GATEWAY_PASSWORD,
        "dolton",
        "frame",
    )
    .unwrap();
    assert!(as_root.query("INFO FOR ROOT", json!({})).await.is_err());
}

#[tokio::test]
async fn the_session_cookie_is_secure_behind_a_proxy_that_ended_tls() {
    let Some(s) = setup().await else { return };
    // the gateway hears plain HTTP on loopback; the proxy in front says https
    let code = frame::person_link(&s.db, "acme", "yara", 10).await.unwrap();
    let r = s
        .http
        .get(format!("{}/enter?code={code}", s.gw))
        .header("x-forwarded-proto", "https")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    assert!(r.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .contains("; Secure"));
}

#[tokio::test]
async fn the_engine_files_of_a_sandboxed_frame_pass_with_no_identity_and_nothing_else() {
    let Some(s) = setup().await else { return };
    // a site's sandboxed frame asks for these with no cookie
    for path in [
        "/static/dalton.js",
        "/components/ui.css",
        "/runtime/1/site.js",
    ] {
        let r = s.http.get(format!("{}{path}", s.gw)).send().await.unwrap();
        assert_eq!(r.status(), 200, "{path}");
        let v: Value = r.json().await.unwrap();
        // no pass reached the team for it
        assert_eq!(
            (v["shared"].as_str(), v["passes"].as_i64()),
            (Some(path), Some(0)),
            "{v}"
        );
    }
    // anything else, a write, or a path that climbs out, still needs an identity
    for (m, path) in [
        ("GET", "/api/business"),
        ("GET", "/tabs/t5/static/x.js"),
        ("POST", "/static/x.js"),
        ("GET", "/static/../api/business"),
    ] {
        let r = s
            .http
            .request(m.parse().unwrap(), format!("{}{path}", s.gw))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401, "{m} {path}");
    }
}

#[tokio::test]
async fn an_app_swaps_a_code_for_a_person_token_it_sends_as_bearer() {
    let Some(s) = setup().await else { return };
    let code = frame::person_link(&s.db, "acme", "yara", 10).await.unwrap();
    let r = s
        .http
        .post(format!("{}/enter", s.gw))
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers().get("set-cookie").is_none());
    let v: Value = r.json().await.unwrap();
    assert_eq!(
        (v["person"].as_str(), v["team"].as_str()),
        (Some("yara"), Some("acme"))
    );
    let person = v["token"].as_str().unwrap().to_string();
    // the code works once, by either way
    let again = s
        .http
        .post(format!("{}/enter", s.gw))
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 401);
    assert_eq!(
        s.http
            .get(format!("{}/enter?code={code}", s.gw))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        s.http
            .post(format!("{}/enter", s.gw))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    // the token as Bearer: the pages and /api as the person, writes with no Origin check
    let r = s
        .http
        .get(format!("{}/api/business", s.gw))
        .bearer_auth(&person)
        .send()
        .await
        .unwrap();
    let v: Value = r.json().await.unwrap();
    assert_eq!(
        (v["who"]["kind"].as_str(), v["who"]["name"].as_str()),
        (Some("person"), Some("yara"))
    );
    let r = s
        .http
        .post(format!("{}/tabs/t5/api/rows", s.gw))
        .bearer_auth(&person)
        .header("origin", "app://dolton")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    // never on /mcp
    let (code, v) = s.mcp(&person, list()).await;
    assert_eq!((code, v["code"].as_str()), (403, Some("person_session")));
    // revoked: 401 with what to do
    frame::token_revoke(&s.db, "acme", None, Some("yara"))
        .await
        .unwrap();
    let t = Instant::now();
    loop {
        let r = s
            .http
            .get(format!("{}/api/business", s.gw))
            .bearer_auth(&person)
            .send()
            .await
            .unwrap();
        if r.status() == 401 {
            let v: Value = r.json().await.unwrap();
            assert_eq!(v["code"], "revoked_token");
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

// ------------------------------------------------------------ the owner's controls and wakes

/// What a fake webhook got: the Authorization header and the body of each POST.
type Got = std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>;

/// A webhook on 127.0.0.1 that answers `status` and keeps what it got.
async fn receiver(status: u16) -> (String, Got) {
    let got: Got = Default::default();
    let kept = got.clone();
    let router = Router::new().route(
        "/hook",
        post(move |h: HeaderMap, body: Bytes| {
            let kept = kept.clone();
            async move {
                let auth = h
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                kept.lock()
                    .unwrap()
                    .push((auth, String::from_utf8_lossy(&body).to_string()));
                StatusCode::from_u16(status).unwrap()
            }
        }),
    );
    (format!("{}/hook", serve_on(router).await), got)
}

impl Setup {
    async fn owner_call(
        &self,
        cookie: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut r = self
            .http
            .request(method.parse().unwrap(), format!("{}{path}", self.gw))
            .header("cookie", cookie);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn work(&self, secret: Option<&str>, agents: Value) -> (u16, Value) {
        let mut r = self
            .http
            .post(format!("{}/_frame/work", self.gw))
            .json(&json!({"team": "acme", "agents": agents}));
        if let Some(s) = secret {
            r = r.bearer_auth(s);
        }
        let r = r.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    /// The wakes of an agent once `pred` holds for the newest, or after 5 s.
    async fn wakes_until(&self, agent: &str, pred: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let t = Instant::now();
        loop {
            let rows = frame::wakes_list(&self.db, Some("acme"), Some(agent), 50)
                .await
                .unwrap();
            if pred(&rows) || t.elapsed() > Duration::from_secs(5) {
                return rows;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

#[tokio::test]
async fn the_owner_controls_open_for_an_owner_session_only() {
    let Some(s) = setup().await else { return };
    let r = s
        .http
        .get(format!("{}/_frame/agents", s.gw))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let r = s
        .http
        .get(format!("{}/_frame/agents", s.gw))
        .bearer_auth(&s.builder)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let r = s
        .http
        .post(format!("{}/_frame/agents", s.gw))
        .bearer_auth(&s.builder)
        .json(&json!({"name": "spy", "role": "x", "vendor": "other"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    let cookie = s.session().await;
    let (code, v) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["agents"][0]["name"], "builder");
    assert_eq!(v["agents"][0]["vendor"], "claude-code");
    assert_eq!(v["mcp"], format!("{}/mcp", s.gw));
    // an unknown control is the gateway's, never the team's
    let (code, v) = s.owner_call(&cookie, "GET", "/_frame/other", None).await;
    assert_eq!((code, v["code"].as_str()), (404, Some("no_route")));
    // the owner of another team sees that team only, and cannot touch this one's agents
    frame::team_add(&s.db, "globex", "Globex", "http://127.0.0.1:9")
        .await
        .unwrap();
    frame::person_add(&s.db, "maya", "Maya Lee", "globex", "owner")
        .await
        .unwrap();
    let code = frame::person_link(&s.db, "globex", "maya", 10)
        .await
        .unwrap();
    let r = s
        .http
        .get(format!("{}/enter?code={code}", s.gw))
        .send()
        .await
        .unwrap();
    let maya = r.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let (code, v) = s.owner_call(&maya, "GET", "/_frame/agents", None).await;
    assert_eq!(
        (code, v["agents"].as_array().map(Vec::len)),
        (200, Some(0)),
        "{v}"
    );
    let (code, _) = s
        .owner_call(
            &maya,
            "POST",
            "/_frame/agents/builder/token",
            Some(json!({})),
        )
        .await;
    assert_eq!(code, 404);
    // a write by cookie from another site is refused
    let r = s
        .http
        .post(format!("{}/_frame/agents", s.gw))
        .header("cookie", &cookie)
        .header("origin", "https://evil.example")
        .json(&json!({"name": "x", "role": "y"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}

#[tokio::test]
async fn an_agent_added_by_the_owner_gets_one_token_shown_once_and_kept_as_a_hash() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    let (code, v) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents",
            Some(json!({"name": "ops", "role": "Runs the orders.", "vendor": "grok-bot"})),
        )
        .await;
    assert_eq!(code, 201, "{v}");
    let token = v["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("dolton_"));
    assert_eq!(s.mcp(&token, list()).await.0, 200);
    // the same name again: refused, with no token
    let (code, v) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents",
            Some(json!({"name": "ops", "role": "x", "vendor": "other"})),
        )
        .await;
    assert_eq!(code, 400);
    assert!(
        v["token"].is_null() && !v["error"].as_str().unwrap().contains("dolton-gateway"),
        "{v}"
    );
    // a bad kind, no role: refused
    let (code, _) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents",
            Some(json!({"name": "x", "role": "y", "vendor": "gpt"})),
        )
        .await;
    assert_eq!(code, 400);
    let (code, _) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents",
            Some(json!({"name": "x", "role": " ", "vendor": "other"})),
        )
        .await;
    assert_eq!(code, 400);
    // the list and the frame have no token, only hashes
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert!(!listed.to_string().contains(&token));
    let ops = listed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "ops")
        .unwrap()
        .clone();
    assert_eq!(
        (ops["vendor"].as_str(), ops["token"].as_bool()),
        (Some("grok-bot"), Some(true))
    );
    let rows = s.db.last("SELECT * FROM token", json!({})).await.unwrap();
    assert!(!rows.to_string().contains(&token));
    assert!(rows.to_string().contains(&frame::hash(&token)));
    // a new token: the old one stops, the new one works
    let (code, v) = s
        .owner_call(&cookie, "POST", "/_frame/agents/ops/token", Some(json!({})))
        .await;
    assert_eq!(code, 200);
    let fresh = v["token"].as_str().unwrap().to_string();
    assert_ne!(fresh, token);
    let t = Instant::now();
    while s.mcp(&token, list()).await.0 != 401 {
        assert!(t.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(s.mcp(&fresh, list()).await.0, 200);
    // revoked: no live token
    let (code, v) = s
        .owner_call(&cookie, "DELETE", "/_frame/agents/ops/token", None)
        .await;
    assert_eq!((code, v["revoked"].as_u64()), (200, Some(1)));
    let t = Instant::now();
    while s.mcp(&fresh, list()).await.0 != 401 {
        assert!(t.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    let ops = listed["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "ops")
        .unwrap()
        .clone();
    assert_eq!(
        (ops["token"].as_bool(), ops["state"].as_str()),
        (Some(false), Some("not_connected"))
    );
}

#[tokio::test]
async fn a_report_of_work_needs_the_team_secret() {
    let Some(s) = setup().await else { return };
    let work = json!([{"name": "builder", "count": 1}]);
    assert_eq!(s.work(None, work.clone()).await.0, 401);
    assert_eq!(
        s.work(Some("dolton_work_made-up"), work.clone()).await.0,
        401
    );
    // no secret is set yet: nothing opens it
    assert_eq!(s.work(Some(&s.builder), work.clone()).await.0, 401);
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    assert_eq!(s.work(Some(&secret), work.clone()).await.0, 200);
    // an agent's token or a person's session is no work secret
    assert_eq!(s.work(Some(&s.builder), work.clone()).await.0, 401);
    let cookie = s.session().await;
    let r = s
        .http
        .post(format!("{}/_frame/work", s.gw))
        .header("cookie", &cookie)
        .json(&json!({"team": "acme", "agents": work}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    // a new secret: the old one stops
    let newer = frame::team_secret(&s.db, "acme").await.unwrap();
    assert_eq!(s.work(Some(&secret), json!([])).await.0, 401);
    assert_eq!(s.work(Some(&newer), json!([])).await.0, 200);
    // the frame keeps its hash only
    let rows = s.db.last("SELECT * FROM team", json!({})).await.unwrap();
    assert!(!rows.to_string().contains(&newer));
}

#[tokio::test]
async fn a_webhook_wake_is_sent_once_in_its_window_with_its_key_and_no_secret_in_the_body() {
    let Some(s) = setup().await else { return };
    let (url, got) = receiver(200).await;
    let cookie = s.session().await;
    let key = "grok-webhook-key-for-a-test";
    // only https, or http to 127.0.0.1
    let (code, _) = s
        .owner_call(
            &cookie,
            "PUT",
            "/_frame/agents/builder/wake",
            Some(json!({"kind": "webhook", "url": "http://example.com/hook", "key": key})),
        )
        .await;
    assert_eq!(code, 400);
    let (code, v) = s
        .owner_call(
            &cookie,
            "PUT",
            "/_frame/agents/builder/wake",
            Some(json!({"kind": "webhook", "url": url, "key": key})),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    assert!(!v.to_string().contains(key));
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let (code, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 2}]))
        .await;
    assert_eq!(
        (code, v["agents"][0]["woke"].as_bool()),
        (200, Some(true)),
        "{v}"
    );
    // a second item inside the window: no second wake
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 3}]))
        .await;
    assert_eq!(
        (
            v["agents"][0]["woke"].as_bool(),
            v["agents"][0]["why"].as_str()
        ),
        (Some(false), Some("window"))
    );
    let rows = s
        .wakes_until("builder", |r| {
            r.first().is_some_and(|w| w["outcome"] == "sent")
        })
        .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let posts = got.lock().unwrap().clone();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0].0, format!("Bearer {key}"));
    let body: Value = serde_json::from_str(&posts[0].1).unwrap();
    assert_eq!(
        (
            body["team"].as_str(),
            body["agent"].as_str(),
            body["count"].as_u64()
        ),
        (Some("acme"), Some("builder"), Some(2))
    );
    assert_eq!(
        body["text"],
        "Work waits for you in Dolton. Open your Dolton inbox and do it."
    );
    for secret_text in [key, secret.as_str(), s.builder.as_str(), "dolton_"] {
        assert!(
            !posts[0].1.contains(secret_text),
            "the body has a secret: {}",
            posts[0].1
        );
    }
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (
            rows[0]["kind"].as_str(),
            rows[0]["tries"].as_u64(),
            rows[0]["status"].as_u64()
        ),
        (Some("webhook"), Some(1), Some(200))
    );
    // the key is in no answer and in no row of the frame
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    let (_, wakes) = s.owner_call(&cookie, "GET", "/_frame/wakes", None).await;
    let frame_rows = s.db.last("SELECT * FROM agent", json!({})).await.unwrap();
    for text in [
        listed.to_string(),
        wakes.to_string(),
        frame_rows.to_string(),
    ] {
        assert!(!text.contains(key), "{text}");
    }
    assert!(
        !listed.to_string().contains("/hook"),
        "the list shows the host only: {listed}"
    );
    assert_eq!(listed["agents"][0]["wake"]["kind"], "webhook");
    assert_eq!(listed["agents"][0]["state"], "asleep");
    assert_eq!(wakes["wakes"][0]["outcome"], "sent");
    // cleared: no wake
    let (code, _) = s
        .owner_call(&cookie, "DELETE", "/_frame/agents/builder/wake", None)
        .await;
    assert_eq!(code, 200);
}

#[tokio::test]
async fn a_connected_agent_is_not_woken() {
    let Some(s) = setup().await else { return };
    let (url, got) = receiver(200).await;
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "webhook", "url": url, "key": "k-1"})),
    )
    .await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    // a session that holds wait_for_work (the team says so)
    let (_, v) = s
        .work(
            Some(&secret),
            json!([{"name": "builder", "count": 1, "waiting": true}]),
        )
        .await;
    assert_eq!(v["agents"][0]["why"], "connected");
    // an MCP call in the last minute
    assert_eq!(s.mcp(&s.builder, list()).await.0, 200);
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 1}]))
        .await;
    assert_eq!(v["agents"][0]["why"], "connected");
    // no work, or an agent with no wake: none
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 0}]))
        .await;
    assert_eq!(v["agents"][0]["woke"], false);
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "nobody", "count": 1}]))
        .await;
    assert_eq!(v["agents"][0]["why"], "no wake");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(got.lock().unwrap().is_empty());
    assert!(frame::wakes_list(&s.db, Some("acme"), None, 10)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_webhook_that_fails_is_tried_again_then_shown_as_failed() {
    let Some(s) = setup().await else { return };
    let (url, got) = receiver(500).await;
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "webhook", "url": url, "key": "k-2"})),
    )
    .await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 1}]))
        .await;
    assert_eq!(v["agents"][0]["woke"], true, "{v}");
    let rows = s
        .wakes_until("builder", |r| {
            r.first().is_some_and(|w| w["outcome"] == "failed")
        })
        .await;
    assert_eq!(rows[0]["outcome"], "failed", "{rows:?}");
    // the first try and the two tries again of the rules
    assert_eq!(rows[0]["tries"], 3);
    assert_eq!(rows[0]["status"], 500);
    assert!(
        rows[0]["words"].as_str().unwrap().contains("500"),
        "{rows:?}"
    );
    assert_eq!(got.lock().unwrap().len(), 3);
    // a webhook that does not answer at all: the words say so, with no address
    let dead = format!("http://127.0.0.1:{}/hook?secret=abc", free_port());
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "webhook", "url": dead, "key": "k-3"})),
    )
    .await;
    frame::agent_add(&s.db, "acme", "second", "x", "yara", "grok-bot")
        .await
        .unwrap();
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/second/wake",
        Some(json!({"kind": "webhook", "url": dead, "key": "k-3"})),
    )
    .await;
    s.work(Some(&secret), json!([{"name": "second", "count": 1}]))
        .await;
    let rows = s
        .wakes_until("second", |r| {
            r.first().is_some_and(|w| w["outcome"] == "failed")
        })
        .await;
    let words = rows[0]["words"].as_str().unwrap();
    assert!(
        words.contains("did not answer") && !words.contains("secret=abc"),
        "{words}"
    );
}

#[tokio::test]
async fn the_wakes_of_an_agent_stop_at_the_cap_of_an_hour() {
    let rules = Rules {
        window: Duration::ZERO,
        per_hour: 2,
        ..test_rules()
    };
    let Some(s) = setup_with(rules).await else {
        return;
    };
    let (url, got) = receiver(200).await;
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "webhook", "url": url, "key": "k-4"})),
    )
    .await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let mut woke = Vec::new();
    for _ in 0..4 {
        let (_, v) = s
            .work(Some(&secret), json!([{"name": "builder", "count": 1}]))
            .await;
        woke.push(v["agents"][0]["why"].as_str().unwrap_or("woke").to_string());
    }
    assert_eq!(woke, ["woke", "woke", "cap", "cap"]);
    s.wakes_until("builder", |r| r.iter().all(|w| w["outcome"] == "sent"))
        .await;
    assert_eq!(got.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_local_runner_takes_a_wake_with_the_agent_token_and_reports_its_run() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    let (code, _) = s
        .owner_call(
            &cookie,
            "PUT",
            "/_frame/agents/builder/wake",
            Some(json!({"kind": "local"})),
        )
        .await;
    assert_eq!(code, 200);
    // a person's session does not open the runner's address
    let r = s
        .http
        .get(format!("{}/_frame/wake", s.gw))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // the runner waits; work comes; the runner gets the wake at once
    let runner = {
        let (http, gw, token) = (s.http.clone(), s.gw.clone(), s.builder.clone());
        tokio::spawn(async move {
            let t = Instant::now();
            let r = http
                .get(format!("{gw}/_frame/wake"))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap();
            (
                r.status().as_u16(),
                r.json::<Value>().await.unwrap_or(Value::Null),
                t.elapsed(),
            )
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 1}]))
        .await;
    assert_eq!(v["agents"][0]["woke"], true, "{v}");
    let (code, wake, took) = runner.await.unwrap();
    assert_eq!(code, 200, "{wake}");
    assert!(
        took < Duration::from_secs(3),
        "the wake waited for the hold: {took:?}"
    );
    assert_eq!(wake["count"], 1);
    let id = wake["wake"].as_str().unwrap().to_string();
    // nothing more waits: the next wait ends with no wake
    let r = s
        .http
        .get(format!("{}/_frame/wake", s.gw))
        .bearer_auth(&s.builder)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 204);
    // the run's end, with its cost
    let r = s
        .http
        .post(format!("{}/_frame/wake/{id}", s.gw))
        .bearer_auth(&s.builder)
        .json(&json!({"outcome": "done", "cost_usd": 0.0421, "turns": 6, "ms": 30500, "words": "Replied on the ask."}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let rows = frame::wakes_list(&s.db, Some("acme"), Some("builder"), 5)
        .await
        .unwrap();
    assert_eq!(
        (rows[0]["outcome"].as_str(), rows[0]["turns"].as_u64()),
        (Some("done"), Some(6))
    );
    assert!((rows[0]["cost_usd"].as_f64().unwrap() - 0.0421).abs() < 1e-9);
    // another agent cannot report this wake
    let other = frame::agent_add(&s.db, "acme", "other", "x", "yara", "other")
        .await
        .unwrap();
    let r = s
        .http
        .post(format!("{}/_frame/wake/{id}", s.gw))
        .bearer_auth(&other)
        .json(&json!({"outcome": "failed"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 404);
}

#[tokio::test]
async fn a_webhook_on_a_private_address_is_refused() {
    use dolton_gateway::wake::{public_ip, resolve_url};
    for url in [
        "https://10.1.2.3/hook",
        "https://192.168.1.1/hook",
        "https://172.16.0.1/hook",
        "https://127.0.0.1/hook",
        "https://169.254.169.254/latest",
        "https://100.64.0.1/hook",
        "https://[::1]/hook",
        "https://[fdaa::3]/hook",
        "https://[fe80::1]/hook",
        "https://[::ffff:10.0.0.1]/hook",
        "https://0.0.0.0/hook",
        "https://localhost/hook",
        "https://frame-db.internal:8000/",
        "https://team-acme.flycast/",
        "https://user:pw@1.1.1.1/hook",
        "http://1.1.1.1/hook",
        "ftp://1.1.1.1/hook",
    ] {
        assert!(
            resolve_url(url, false).await.is_err(),
            "{url} was let through"
        );
        assert!(
            resolve_url(url, true).await.is_err() || url.contains("127.0.0.1"),
            "{url}"
        );
    }
    // 127.0.0.1 over http only with the test setting
    assert!(resolve_url("http://127.0.0.1:8197/hook", false)
        .await
        .is_err());
    assert!(resolve_url("http://127.0.0.1:8197/hook", true)
        .await
        .is_ok());
    assert!(resolve_url("http://10.0.0.1:8197/hook", true)
        .await
        .is_err());
    // a public address passes, and it is the address the call goes to
    let (host, addr) = resolve_url("https://1.1.1.1/hook", false).await.unwrap();
    assert_eq!(
        (host.as_str(), addr.to_string().as_str()),
        ("1.1.1.1", "1.1.1.1:443")
    );
    assert!(public_ip("8.8.8.8".parse().unwrap()));
    assert!(public_ip("2606:4700::1111".parse().unwrap()));
    // the owner's control says so, with no wake set
    let Some(s) = setup_with(Rules {
        allow_loopback: false,
        ..test_rules()
    })
    .await
    else {
        return;
    };
    let cookie = s.session().await;
    for url in [
        "https://10.0.0.1/hook",
        "http://127.0.0.1:8197/hook",
        "https://[fdaa::2]/x",
    ] {
        let (code, v) = s
            .owner_call(
                &cookie,
                "PUT",
                "/_frame/agents/builder/wake",
                Some(json!({"kind": "webhook", "url": url, "key": "k"})),
            )
            .await;
        assert_eq!(
            (code, v["code"].as_str()),
            (400, Some("bad_url")),
            "{url}: {v}"
        );
    }
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert!(listed["agents"][0]["wake"].is_null());
}

#[tokio::test]
async fn work_left_while_the_agent_was_connected_wakes_it_once_it_is_not() {
    let rules = Rules {
        connected: Duration::from_millis(800),
        ..test_rules()
    };
    let Some(s) = setup_with(rules).await else {
        return;
    };
    let (url, got) = receiver(200).await;
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "webhook", "url": url, "key": "k-5"})),
    )
    .await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let work = json!([{"name": "builder", "count": 1, "items": [{"key": "t1#c1#m1", "text": "1. Fix the title."}]}]);
    // the agent works now: the item waits, no wake
    assert_eq!(s.mcp(&s.builder, list()).await.0, 200);
    let (_, v) = s.work(Some(&secret), work.clone()).await;
    assert_eq!(v["agents"][0]["why"], "connected");
    // it stops; the team tells the waiting work again (each minute): now a wake
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let (_, v) = s.work(Some(&secret), work.clone()).await;
    assert_eq!(v["agents"][0]["woke"], true, "{v}");
    s.wakes_until("builder", |r| {
        r.first().is_some_and(|w| w["outcome"] == "sent")
    })
    .await;
    assert_eq!(got.lock().unwrap().len(), 1);
    // the text of the item is in no row of the frame and in no webhook body
    let rows = s.db.last("SELECT * FROM wake", json!({})).await.unwrap();
    assert!(!rows.to_string().contains("Fix the title"));
    assert!(!got.lock().unwrap()[0].1.contains("Fix the title"));
}

#[tokio::test]
async fn an_item_gets_three_wakes_at_most_and_a_restart_does_not_wake_it_again() {
    let rules = Rules {
        window: Duration::ZERO,
        item_again: Duration::ZERO,
        ..test_rules()
    };
    let Some(s) = setup_with(rules).await else {
        return;
    };
    let (url, got) = receiver(200).await;
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "webhook", "url": url, "key": "k-6"})),
    )
    .await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let stuck =
        json!([{"name": "builder", "count": 1, "items": [{"key": "t1#c9#m3", "text": "x"}]}]);
    let mut whys = Vec::new();
    for _ in 0..4 {
        let (_, v) = s.work(Some(&secret), stuck.clone()).await;
        whys.push(v["agents"][0]["why"].as_str().unwrap_or("woke").to_string());
    }
    assert_eq!(whys, ["woke", "woke", "woke", "not picked up"]);
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert_eq!(listed["agents"][0]["not_picked_up"], 1, "{listed}");
    // a new message on the item is new work: it can wake again
    let (_, v) = s
        .work(
            Some(&secret),
            json!([{"name": "builder", "count": 1, "items": [{"key": "t1#c9#m4"}]}]),
        )
        .await;
    assert_eq!(v["agents"][0]["woke"], true);
    s.wakes_until("builder", |r| {
        r.len() == 4 && r.iter().all(|w| w["outcome"] == "sent")
    })
    .await;
    assert_eq!(got.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn a_team_that_starts_again_and_tells_its_items_again_wakes_no_one() {
    // the default: an item that had a wake gets another only after 15 minutes
    let rules = Rules {
        window: Duration::ZERO,
        item_again: Duration::from_secs(900),
        ..test_rules()
    };
    let Some(s) = setup_with(rules).await else {
        return;
    };
    let (url, got) = receiver(200).await;
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "webhook", "url": url, "key": "k-7"})),
    )
    .await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let items =
        json!([{"name": "builder", "count": 2, "items": [{"key": "t1#a#1"}, {"key": "t2#b#1"}]}]);
    let (_, v) = s.work(Some(&secret), items.clone()).await;
    assert_eq!(v["agents"][0]["woke"], true);
    // the team's machine starts again: every waiting item is new to it
    let (_, v) = s.work(Some(&secret), items.clone()).await;
    assert_eq!(v["agents"][0]["why"], "woken");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(got.lock().unwrap().len(), 1);
    // one item that is new wakes, for itself only
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 3, "items": [{"key": "t1#a#1"}, {"key": "t2#b#1"}, {"key": "t3#c#1"}]}]))
        .await;
    assert_eq!(v["agents"][0]["woke"], true);
    let rows = frame::wakes_list(&s.db, Some("acme"), Some("builder"), 5)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
}

#[tokio::test]
async fn an_agent_whose_last_wake_failed_shows_it() {
    let Some(s) = setup().await else { return };
    let (url, _) = receiver(500).await;
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "webhook", "url": url, "key": "k-8"})),
    )
    .await;
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert_eq!(listed["agents"][0]["state"], "asleep");
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    s.work(Some(&secret), json!([{"name": "builder", "count": 1}]))
        .await;
    s.wakes_until("builder", |r| {
        r.first().is_some_and(|w| w["outcome"] == "failed")
    })
    .await;
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert_eq!(listed["agents"][0]["state"], "wake_failed", "{listed}");
}

#[tokio::test]
async fn a_computer_wake_has_its_own_token_beside_the_pasted_one() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    let (code, v) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents/builder/wake-token",
            Some(json!({})),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    let here = v["wake_token"].as_str().unwrap().to_string();
    let here_id = v["id"].as_str().unwrap().to_string();
    // both work
    assert_eq!(s.mcp(&here, list()).await.0, 200);
    assert_eq!(s.mcp(&s.builder, list()).await.0, 200);
    // a new pasted token revokes the pasted one only
    let (_, v) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents/builder/token",
            Some(json!({})),
        )
        .await;
    let pasted = v["token"].as_str().unwrap().to_string();
    let t = Instant::now();
    while s.mcp(&s.builder, list()).await.0 != 401 {
        assert!(t.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(s.mcp(&here, list()).await.0, 200);
    // the list counts the pasted token, and shows nothing of the computer's
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert!(!listed.to_string().contains(&here) && !listed.to_string().contains(&here_id));
    // the switch off: that token only
    let (code, v) = s
        .owner_call(
            &cookie,
            "DELETE",
            &format!("/_frame/agents/builder/wake-token/{here_id}"),
            None,
        )
        .await;
    assert_eq!((code, v["revoked"].as_bool()), (200, Some(true)));
    let t = Instant::now();
    while s.mcp(&here, list()).await.0 != 401 {
        assert!(t.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert_eq!(s.mcp(&pasted, list()).await.0, 200);
    // revoking the pasted token keeps a computer's token
    let (_, v) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents/builder/wake-token",
            Some(json!({})),
        )
        .await;
    let other = v["wake_token"].as_str().unwrap().to_string();
    s.owner_call(&cookie, "DELETE", "/_frame/agents/builder/token", None)
        .await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(s.mcp(&pasted, list()).await.0, 401);
    assert_eq!(s.mcp(&other, list()).await.0, 200);
    // an agent's token does not make a computer's token
    let r = s
        .http
        .post(format!("{}/_frame/agents/builder/wake-token", s.gw))
        .bearer_auth(&other)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}

#[tokio::test]
async fn the_owner_removes_an_agent_and_its_past_work_stays_in_the_log() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    let (_, v) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents/builder/wake-token",
            Some(json!({})),
        )
        .await;
    let here = v["wake_token"].as_str().unwrap().to_string();
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "local"})),
    )
    .await;
    assert_eq!(s.mcp(&s.builder, call("site_query")).await.0, 200);
    s.calls(1).await;
    let (code, v) = s
        .owner_call(&cookie, "DELETE", "/_frame/agents/builder", None)
        .await;
    assert_eq!((code, v["removed"].as_bool()), (200, Some(true)), "{v}");
    let t = Instant::now();
    while s.mcp(&s.builder, list()).await.0 != 401 || s.mcp(&here, list()).await.0 != 401 {
        assert!(t.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert_eq!(
        listed["agents"].as_array().map(Vec::len),
        Some(0),
        "{listed}"
    );
    // no wake for it any more
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 1}]))
        .await;
    assert_eq!(v["agents"][0]["woke"], false, "{v}");
    assert!(frame::wakes_list(&s.db, Some("acme"), Some("builder"), 5)
        .await
        .unwrap()
        .is_empty());
    // its calls stay under its name
    let rows = frame::calls_list(&s.db, Some("acme"), None, 10, false)
        .await
        .unwrap();
    assert!(rows
        .iter()
        .any(|r| r["who"] == "builder" && r["what"] == "site_query"));
    // once more: not found; an agent's token cannot remove
    let (code, _) = s
        .owner_call(&cookie, "DELETE", "/_frame/agents/builder", None)
        .await;
    assert_eq!(code, 404);
    // the name is free again
    let (code, _) = s
        .owner_call(
            &cookie,
            "POST",
            "/_frame/agents",
            Some(json!({"name": "builder", "role": "Builds again.", "vendor": "other"})),
        )
        .await;
    assert_eq!(code, 201);
}

#[tokio::test]
async fn a_local_wake_carries_the_texts_of_its_items_to_the_runner() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "local"})),
    )
    .await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "builder", "count": 1, "items": [{"key": "ws#1#m1", "text": "1. Thread ws#1: how many parts?"}]}]))
        .await;
    assert_eq!(v["agents"][0]["woke"], true, "{v}");
    let r = s
        .http
        .get(format!("{}/_frame/wake", s.gw))
        .bearer_auth(&s.builder)
        .send()
        .await
        .unwrap();
    let w: Value = r.json().await.unwrap();
    assert_eq!(w["items"], json!(["1. Thread ws#1: how many parts?"]));
    assert_eq!(w["all"], true);
}

#[tokio::test]
async fn a_run_that_found_its_session_open_spends_no_wake_of_its_item() {
    let rules = Rules {
        window: Duration::ZERO,
        item_again: Duration::ZERO,
        ..test_rules()
    };
    let Some(s) = setup_with(rules).await else {
        return;
    };
    let cookie = s.session().await;
    s.owner_call(
        &cookie,
        "PUT",
        "/_frame/agents/builder/wake",
        Some(json!({"kind": "local"})),
    )
    .await;
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let item = json!([{"name": "builder", "count": 1, "items": [{"key": "t1#q#1", "text": "x"}]}]);
    // a run that is going: Working
    s.work(Some(&secret), item.clone()).await;
    let id = s.take_wake().await;
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert_eq!(listed["agents"][0]["state"], "working");
    // open in Claude Code: no run; this wake is not one of the item's three
    assert_eq!(s.report_wake(&id, "busy").await, 200);
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert_eq!(listed["agents"][0]["state"], "busy");
    for _ in 0..3 {
        let (_, v) = s.work(Some(&secret), item.clone()).await;
        assert_eq!(v["agents"][0]["woke"], true, "{v}");
        let id = s.take_wake().await;
        assert_eq!(s.report_wake(&id, "asked").await, 200);
    }
    let (_, listed) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert_eq!(listed["agents"][0]["state"], "waiting_for_you");
    let (_, v) = s.work(Some(&secret), item.clone()).await;
    assert_eq!(v["agents"][0]["why"], "not picked up");
}

impl Setup {
    async fn take_wake(&self) -> String {
        let r = self
            .http
            .get(format!("{}/_frame/wake", self.gw))
            .bearer_auth(&self.builder)
            .send()
            .await
            .unwrap();
        r.json::<Value>().await.unwrap()["wake"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn report_wake(&self, id: &str, outcome: &str) -> u16 {
        self.http
            .post(format!("{}/_frame/wake/{id}", self.gw))
            .bearer_auth(&self.builder)
            .json(&json!({"outcome": outcome, "words": "The session is open in Claude Code on this Mac: the work waits."}))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }
}

/// A person with more than one workspace changes it in their app with no new link: the
/// gateway gives a session only for a team that the person is a member of.
#[tokio::test]
async fn a_person_changes_the_workspace_only_to_a_team_they_are_a_member_of() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    let (code, v) = s.owner_call(&cookie, "GET", "/_frame/teams", None).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        v["teams"],
        json!([{"id": "acme", "name": "Acme", "current": true}])
    );
    // a second team with this person in it, and a third one without
    frame::team_add(&s.db, "shop", "Shop", "http://127.0.0.1:1")
        .await
        .unwrap();
    frame::person_add(&s.db, "yara", "", "shop", "owner")
        .await
        .unwrap();
    frame::team_add(&s.db, "other", "Other", "http://127.0.0.1:1")
        .await
        .unwrap();
    let (_, v) = s.owner_call(&cookie, "GET", "/_frame/teams", None).await;
    assert_eq!(
        v["teams"],
        json!([
            {"id": "acme", "name": "Acme", "current": true},
            {"id": "shop", "name": "Shop", "current": false},
        ])
    );
    let (code, v) = s
        .owner_call(&cookie, "POST", "/_frame/teams/shop/session", None)
        .await;
    assert_eq!(
        (code, v["id"].as_str(), v["name"].as_str()),
        (200, Some("shop"), Some("Shop")),
        "{v}"
    );
    // the new session is of the same person in the other team
    let r = s
        .http
        .get(format!("{}/_frame/team", s.gw))
        .bearer_auth(v["token"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    let t: Value = r.json().await.unwrap();
    assert_eq!(
        (t["id"].as_str(), t["owner"].as_bool()),
        (Some("shop"), Some(true)),
        "{t}"
    );
    // no session for a team of others, and none for a token of an agent
    let (code, v) = s
        .owner_call(&cookie, "POST", "/_frame/teams/other/session", None)
        .await;
    assert_eq!((code, v["code"].as_str()), (403, Some("not_member")), "{v}");
    let r = s
        .http
        .post(format!("{}/_frame/teams/shop/session", s.gw))
        .bearer_auth(&s.builder)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // a write by cookie from another site is refused
    let r = s
        .http
        .post(format!("{}/_frame/teams/shop/session", s.gw))
        .header("cookie", &cookie)
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
}

#[tokio::test]
async fn the_owner_renames_the_team_and_the_team_hears_the_name_from_the_frame() {
    let Some(s) = setup().await else { return };
    let cookie = s.session().await;
    let (code, v) = s.owner_call(&cookie, "GET", "/_frame/team", None).await;
    assert_eq!(
        (code, v["name"].as_str(), v["owner"].as_bool()),
        (200, Some("Acme"), Some(true))
    );
    // an agent's token: no
    let r = s
        .http
        .put(format!("{}/_frame/team", s.gw))
        .bearer_auth(&s.builder)
        .json(&json!({"name": "Evil"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);
    // empty or too long: no
    for bad in ["  ", &"x".repeat(81)] {
        let (code, _) = s
            .owner_call(&cookie, "PUT", "/_frame/team", Some(json!({"name": bad})))
            .await;
        assert_eq!(code, 400);
    }
    let (code, v) = s
        .owner_call(
            &cookie,
            "PUT",
            "/_frame/team",
            Some(json!({"name": "  Acme   Parts Café "})),
        )
        .await;
    assert_eq!((code, v["name"].as_str()), (200, Some("Acme Parts Café")));
    // the team's machine gets the name with each request, from the frame (a client's is stripped)
    let r = s
        .http
        .get(format!("{}/api/business", s.gw))
        .header("cookie", &cookie)
        .header("x-dolton-team-name", "Zm9yZ2Vk")
        .send()
        .await
        .unwrap();
    let v: Value = r.json().await.unwrap();
    let got = v["who"]["team_name"].as_str().unwrap();
    use base64::Engine;
    let name = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(got)
        .unwrap();
    assert_eq!(String::from_utf8(name).unwrap(), "Acme Parts Café");
}

#[tokio::test]
async fn the_bots_of_one_program_share_a_connection_and_each_call_names_its_bot() {
    let Some(s) = setup().await else { return };
    let chief = frame::agent_add(
        &s.db,
        "acme",
        "chief-of-staff",
        "Plans the week",
        "yara",
        "grok-bot",
    )
    .await
    .unwrap();
    frame::agent_add(
        &s.db,
        "acme",
        "warren",
        "Follows the markets",
        "yara",
        "grok-bot",
    )
    .await
    .unwrap();
    let post = |msg: Value, session: Option<&'static str>| {
        let mut r = s
            .http
            .post(format!("{}/mcp", s.gw))
            .bearer_auth(&chief)
            .json(&msg);
        if let Some(id) = session {
            r = r.header("mcp-session-id", id);
        }
        async move {
            let r = r.send().await.unwrap();
            let session = r
                .headers()
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            (
                r.status().as_u16(),
                session,
                r.json::<Value>().await.unwrap_or(Value::Null),
            )
        }
    };
    let echo = |args: Value| json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "echo", "arguments": args}});
    let got = |v: &Value| -> Value {
        serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap_or("null")).unwrap()
    };

    // the tools of the shared connection ask for the bot's name; the tools of an agent with its own connection do not
    let (code, _, v) = post(list(), Some("s-chief-of-staff")).await;
    assert_eq!(code, 200, "{v}");
    let schema = &v["result"]["tools"][0]["inputSchema"];
    assert_eq!(schema["required"], json!(["text"]), "{v}");
    // no closed list of names: a new bot of the same connection gives a name that is not on it
    assert!(schema["properties"]["as"]["enum"].is_null(), "{v}");
    assert!(
        schema["properties"]["as"]["description"]
            .as_str()
            .unwrap()
            .contains("- warren: Follows the markets"),
        "{v}"
    );
    let (_, own) = s.mcp(&s.builder, list()).await;
    assert!(
        own["result"]["tools"][0]["inputSchema"]["properties"]["as"].is_null(),
        "{own}"
    );
    let (_, plain) = s.mcp(&s.builder, echo(json!({"text": "hi"}))).await;
    assert_eq!(got(&plain)["name"], "builder");

    // a call that does not say which bot makes it is the call of the token's own bot
    // (a bot with an account of its own on the connector leaves the name out)
    let (code, _, v) = post(echo(json!({"text": "hi"})), Some("s-chief-of-staff")).await;
    assert_eq!(code, 200);
    assert_eq!(got(&v)["name"], "chief-of-staff", "{v}");
    // a name that is not of the connection never reaches the team
    let (code, _, v) = post(
        echo(json!({"as": "nobody", "text": "hi"})),
        Some("s-chief-of-staff"),
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(v["result"]["isError"], true, "{v}");
    let words = v["result"]["content"][0]["text"].as_str().unwrap();
    assert!(words.contains("- warren: Follows the markets"), "{words}");

    // the token's own bot: its pass, the client's session, no name in the arguments
    let (code, session, v) = post(
        echo(json!({"as": "chief-of-staff", "text": "hi"})),
        Some("s-chief-of-staff"),
    )
    .await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        got(&v),
        json!({"name": "chief-of-staff", "role": "Plans the week", "session": "s-chief-of-staff", "arguments": {"text": "hi"}})
    );
    assert_eq!(session, None, "the fake machine sends no session on a call");

    // another bot of the connection: its own pass and its own session on the team's machine,
    // and the client keeps the session it has
    for _ in 0..2 {
        let (code, session, v) = post(
            echo(json!({"as": "Warren", "text": "hi"})),
            Some("s-chief-of-staff"),
        )
        .await;
        assert_eq!(code, 200, "{v}");
        assert_eq!(
            got(&v),
            json!({"name": "warren", "role": "Follows the markets", "session": "s-warren", "arguments": {"text": "hi"}})
        );
        assert_eq!(session.as_deref(), Some("s-chief-of-staff"));
    }

    // a new bot of the same person joins with one call of `agents` under its own name:
    // no sign-in of its own, the same person and program, and its next calls are its own
    let join = json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "agents", "arguments": {"as": "GTM"}}});
    let (code, _, v) = post(join, Some("s-chief-of-staff")).await;
    assert_eq!(code, 200, "{v}");
    let all = frame::agents_list(&s.db, Some("acme")).await.unwrap();
    let gtm = all
        .iter()
        .find(|a| a["name"] == "gtm")
        .unwrap_or_else(|| panic!("gtm joined: {all:?}"));
    assert_eq!(gtm["person"], "yara", "{gtm}");
    assert_eq!(gtm["vendor"], "grok-bot", "{gtm}");
    let (code, _, v) = post(
        echo(json!({"as": "gtm", "text": "hi"})),
        Some("s-chief-of-staff"),
    )
    .await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(got(&v)["name"], "gtm", "{v}");
    // a name that another agent of the team has is refused, in words
    let taken = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "agents", "arguments": {"as": "builder"}}});
    let (_, _, v) = post(taken, Some("s-chief-of-staff")).await;
    assert_eq!(v["result"]["isError"], true, "{v}");
    assert!(
        v["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("You did not join"),
        "{v}"
    );

    // the log names the bot of each call, and the refused one
    let calls = s.calls(12).await;
    let of = |who: &str, outcome: &str| {
        calls
            .iter()
            .filter(|c| c["who"] == who && c["what"] == "echo" && c["outcome"] == outcome)
            .count()
    };
    assert_eq!(of("gtm", "ok"), 1, "{calls:?}");
    assert_eq!(of("warren", "ok"), 2, "{calls:?}");
    assert_eq!(of("chief-of-staff", "ok"), 2, "{calls:?}");
    assert_eq!(of("chief-of-staff", "refused"), 1, "{calls:?}");
    assert_eq!(of("builder", "ok"), 1, "{calls:?}");
}

#[tokio::test]
async fn an_agent_of_each_program_that_the_app_knows_joins_a_team() {
    let Some(s) = setup().await else { return };
    for vendor in frame::VENDORS {
        let name = format!("a-{vendor}");
        frame::agent_add(&s.db, "acme", &name, "An agent.", "yara", vendor)
            .await
            .unwrap_or_else(|e| panic!("{vendor}: {e:#}"));
    }
    assert!(
        frame::agent_add(&s.db, "acme", "a-robot", "An agent.", "yara", "robot")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn an_agent_goes_to_another_team_of_its_person_with_its_token() {
    let Some(s) = setup().await else { return };
    frame::team_add(&s.db, "second", "Second", "http://127.0.0.1:9")
        .await
        .unwrap();
    // the team of a person who does not own it is not a place to move to
    assert!(!frame::is_owner(&s.db, "second", "yara").await.unwrap());
    frame::person_add(&s.db, "yara", "", "second", "owner")
        .await
        .unwrap();
    let token = frame::token_new(&s.db, "acme", "builder").await.unwrap();
    frame::agent_move(&s.db, "acme", "builder", "second")
        .await
        .unwrap();
    // the same token is the same agent, in the other team now
    let frame::Lookup::Found(id) = frame::lookup(&s.db, &token).await.unwrap() else {
        panic!("the token is known")
    };
    assert_eq!((id.team.as_str(), id.name.as_str()), ("second", "builder"));
    assert!(!frame::agent_exists(&s.db, "acme", "builder").await.unwrap());
    // no move onto an agent of the same name, and none of an agent that is not there
    frame::agent_add(&s.db, "acme", "builder", "An agent.", "yara", "other")
        .await
        .unwrap();
    assert!(frame::agent_move(&s.db, "acme", "builder", "second")
        .await
        .is_err());
    assert!(frame::agent_move(&s.db, "acme", "nobody", "second")
        .await
        .is_err());
}

#[tokio::test]
async fn an_agent_out_of_every_workspace_stays_connected_and_a_person_gets_a_second_workspace() {
    let Some(s) = setup().await else { return };
    let token = frame::token_new(&s.db, "acme", "builder").await.unwrap();
    // out of every workspace: the token is still the agent's, and the frame says that it rests
    frame::agent_out(&s.db, "acme", "builder", true)
        .await
        .unwrap();
    let frame::Lookup::Found(id) = frame::lookup(&s.db, &token).await.unwrap() else {
        panic!("the token is known")
    };
    assert!(id.out);
    // the gateway answers it with what to do, and nothing of the team
    let (code, v) = s
        .mcp(
            &token,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        )
        .await;
    assert_eq!(code, 403, "{v}");
    assert!(v.to_string().contains("in no workspace"), "{v}");
    // back in: the frame says so (the gateway keeps an identity for a few seconds)
    frame::agent_out(&s.db, "acme", "builder", false)
        .await
        .unwrap();
    let frame::Lookup::Found(id) = frame::lookup(&s.db, &token).await.unwrap() else {
        panic!("the token is known")
    };
    assert!(!id.out);

    // a second workspace for a person who has one: from the spare teams, with the name given
    assert_eq!(
        frame::claim_spare_for(&s.db, "yara", "Side project")
            .await
            .unwrap(),
        None
    );
    frame::spare_add(&s.db, "spare-9", "http://127.0.0.1:9")
        .await
        .unwrap();
    assert_eq!(
        frame::claim_spare_for(&s.db, "yara", " Side   project ")
            .await
            .unwrap()
            .as_deref(),
        Some("spare-9")
    );
    assert!(frame::is_owner(&s.db, "spare-9", "yara").await.unwrap());
    assert_eq!(
        frame::team_name(&s.db, "spare-9").await.unwrap(),
        "Side project"
    );
    let teams = frame::teams_of(&s.db, "yara").await.unwrap();
    assert!(teams.iter().any(|(t, _)| t == "spare-9"), "{teams:?}");
}

#[tokio::test]
async fn a_person_leaves_a_team_and_the_team_stays() {
    let Some(s) = setup().await else { return };
    // the only team of a person is kept
    assert!(frame::member_remove(&s.db, "yara", "acme").await.is_err());
    frame::team_add(&s.db, "second", "Second", "http://127.0.0.1:9")
        .await
        .unwrap();
    frame::person_add(&s.db, "yara", "", "second", "owner")
        .await
        .unwrap();
    frame::member_remove(&s.db, "yara", "second").await.unwrap();
    let teams = frame::teams_of(&s.db, "yara").await.unwrap();
    assert_eq!(teams.len(), 1, "{teams:?}");
    // the team is still there, and the person comes back with one command
    frame::person_add(&s.db, "yara", "", "second", "owner")
        .await
        .unwrap();
    assert!(frame::is_owner(&s.db, "second", "yara").await.unwrap());
}

#[tokio::test]
async fn a_new_person_gets_a_spare_team_at_the_first_sign_in_and_each_spare_goes_one_time() {
    let Some(s) = setup().await else { return };
    // no spare team: the new person is on the list
    let (_, _, page) = sign_in(&s, "mara", false).await;
    assert!(page.contains("You are on the list"), "{page}");

    // one spare team is ready: the same person's next sign-in opens it, as its owner
    frame::spare_add(&s.db, "spare-1", "http://127.0.0.1:9")
        .await
        .unwrap();
    assert_eq!(frame::spares_left(&s.db).await.unwrap(), 1);
    let (status, to, _) = sign_in(&s, "mara", false).await;
    assert_eq!(status, 303);
    assert!(to.starts_with("/enter?code="), "{to}");
    assert_eq!(frame::spares_left(&s.db).await.unwrap(), 0);
    assert!(frame::is_owner(&s.db, "spare-1", "owner-spare-1")
        .await
        .unwrap());
    assert_eq!(
        frame::team_name(&s.db, "spare-1").await.unwrap(),
        "Mara's team"
    );
    // the person signs in again: the same team, no second one
    let (status, _, _) = sign_in(&s, "mara", false).await;
    assert_eq!(status, 303);

    // the next new person finds no spare team, and the one that was given stays with its owner
    let (_, _, page) = sign_in(&s, "noel", false).await;
    assert!(page.contains("You are on the list"), "{page}");
    assert!(frame::claim_spare(&s.db, "noel@example.com")
        .await
        .unwrap()
        .is_none());
}

/// A person asks for a link by e-mail: the page of the answer, and the path of the link
/// in the mail that went to them (none: no mail went).
async fn ask_link(s: &Setup, email: &str, query: &str) -> (String, Option<String>) {
    let before = s.mail.lock().unwrap().len();
    let r = s
        .http
        .post(format!("{}/signin/email{query}", s.gw))
        .form(&[("email", email)])
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let page = r.text().await.unwrap();
    let mails = s.mail.lock().unwrap();
    let link = mails.get(before).map(|m| {
        let at = m
            .text
            .find("http://door.test/")
            .expect("a link of the door");
        let link = m.text[at + "http://door.test".len()..]
            .split_whitespace()
            .next()
            .unwrap();
        link.to_string()
    });
    (page, link)
}

#[tokio::test]
async fn a_person_signs_in_with_a_link_in_a_mail() {
    let Some(s) = setup().await else { return };
    // the page has the field for the address, and the provider below it
    let page = s.http.get(format!("{}/signin", s.gw)).send().await.unwrap();
    let page = page.text().await.unwrap();
    assert!(page.contains("Sign in or sign up"), "{page}");
    assert!(
        page.contains(r#"<form method="post" action="/signin/email">"#)
            && page.contains("Continue with e-mail")
            && page.contains(r#"class="quiet wide" href="/signin/github""#),
        "{page}"
    );
    // a text that is no address gets no mail
    for bad in ["yara", "yara@example.com\r\nBcc: eve@example.org", ""] {
        let (page, link) = ask_link(&s, bad, "").await;
        assert!(page.contains("This is not an e-mail address"), "{page}");
        assert!(link.is_none());
    }

    // a person of a team: the mail goes to their address, in lower case, and its link lets them in
    frame::person_email(&s.db, "yara", "yara@example.com")
        .await
        .unwrap();
    let (page, link) = ask_link(&s, " Yara@Example.com ", "").await;
    assert!(page.contains("Look at your mail"), "{page}");
    assert!(page.contains("yara@example.com"), "{page}");
    let link = link.expect("a mail");
    {
        let mails = s.mail.lock().unwrap();
        let m = mails.last().unwrap();
        assert_eq!(m.to, "yara@example.com");
        assert_eq!(m.subject, "Your sign-in link for Dolton");
        assert!(m.text.contains("15 minutes"), "{}", m.text);
    }
    assert!(link.starts_with("/signin/email/callback?t="), "{link}");
    let r = s.http.get(format!("{}{link}", s.gw)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(r.headers()["cache-control"], "no-store");
    let enter = r.headers()["location"].to_str().unwrap().to_string();
    assert!(enter.starts_with("/enter?code="), "{enter}");
    let r = s.http.get(format!("{}{enter}", s.gw)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    let session = r.headers()["set-cookie"].to_str().unwrap();
    assert!(session.contains("HttpOnly"), "{session}");

    // a link that the door did not sign, and a link with a changed address, let nobody in
    let token = link.split("t=").nth(1).unwrap();
    let (body, tag) = token.split_once('.').unwrap();
    for bad in [
        format!("{body}x.{tag}"),
        format!("{body}."),
        "x".to_string(),
        String::new(),
    ] {
        let r = s
            .http
            .get(format!("{}/signin/email/callback?t={bad}", s.gw))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let page = r.text().await.unwrap();
        assert!(page.contains("This link is too old"), "{page}");
    }

    // the Dolton app asked: the link opens the app, not the browser's session
    let (_, link) = ask_link(&s, "yara@example.com", "?app=1").await;
    let r = s
        .http
        .get(format!("{}{}", s.gw, link.unwrap()))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let page = r.text().await.unwrap();
    assert!(page.contains("dolton://enter?code="), "{page}");

    // the fourth link for one address in 15 minutes is not sent
    let (_, link) = ask_link(&s, "yara@example.com", "").await;
    assert!(link.is_some());
    let (page, link) = ask_link(&s, "yara@example.com", "").await;
    assert!(page.contains("Too many links"), "{page}");
    assert!(link.is_none());

    // the address of the form is a page of its own only as a POST
    let r = s
        .http
        .get(format!("{}/signin/email", s.gw))
        .send()
        .await
        .unwrap();
    assert_eq!(
        (r.status().as_u16(), &r.headers()["location"]),
        (303, &"/signin".parse().unwrap())
    );
}

#[tokio::test]
async fn a_new_person_signs_up_with_a_link_and_gets_a_spare_team() {
    let Some(s) = setup().await else { return };
    // no spare team: the new person is on the list, with the way that they came
    let (_, link) = ask_link(&s, "mara.lind@example.com", "").await;
    let link = link.unwrap();
    let r = s.http.get(format!("{}{link}", s.gw)).send().await.unwrap();
    assert_eq!(r.status(), 200);
    let page = r.text().await.unwrap();
    assert!(page.contains("You are on the list"), "{page}");
    let asked = frame::requests_list(&s.db).await.unwrap();
    assert_eq!(asked[0]["email"], "mara.lind@example.com");
    assert_eq!(asked[0]["provider"], "email");

    // a spare team is ready: the same link opens it, and the person is its owner
    frame::spare_add(&s.db, "spare-1", "http://127.0.0.1:9")
        .await
        .unwrap();
    let r = s.http.get(format!("{}{link}", s.gw)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert!(r.headers()["location"]
        .to_str()
        .unwrap()
        .starts_with("/enter?code="));
    assert_eq!(frame::spares_left(&s.db).await.unwrap(), 0);
    assert!(frame::is_owner(&s.db, "spare-1", "owner-spare-1")
        .await
        .unwrap());
    assert_eq!(
        frame::team_name(&s.db, "spare-1").await.unwrap(),
        "Mara Lind's team"
    );
    // the link again (a mail program that opens each link first): the same team, no second one
    frame::spare_add(&s.db, "spare-2", "http://127.0.0.1:9")
        .await
        .unwrap();
    let r = s.http.get(format!("{}{link}", s.gw)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(frame::spares_left(&s.db).await.unwrap(), 1);
}

#[tokio::test]
async fn a_link_in_a_mail_keeps_the_request_of_an_agent() {
    let Some(s) = setup().await else { return };
    frame::person_email(&s.db, "yara", "yara@example.com")
        .await
        .unwrap();
    // the page of the choice keeps the request in the form
    let choose = s
        .http
        .get(format!("{}/signin?back=req-7", s.gw))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        choose.contains(r#"action="/signin/email?back=req-7""#),
        "{choose}"
    );
    // the link carries it, so it holds in another browser; `/enter` gets it as its cookie
    let (_, link) = ask_link(&s, "yara@example.com", "?back=req-7").await;
    let r = s
        .http
        .get(format!("{}{}", s.gw, link.unwrap()))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    let back = r.headers()["set-cookie"].to_str().unwrap();
    assert!(
        back.starts_with("dolton_back=req-7;") && back.contains("Path=/enter"),
        "{back}"
    );
    // a text that is no request is dropped
    let (_, link) = ask_link(&s, "yara@example.com", "?back=//evil.example/x").await;
    let r = s
        .http
        .get(format!("{}{}", s.gw, link.unwrap()))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    assert!(r.headers().get("set-cookie").is_none());
}

// ------------------------------------------------- sign-in by approval

#[tokio::test]
async fn a_grok_bot_sets_itself_up_from_one_link_and_its_request_names_it() {
    let Some(s) = setup().await else { return };
    // the guide is open to all, as Markdown, with the addresses of this door and no token
    let guide = s
        .http
        .get(format!("{}/setup/grok-bot", s.gw))
        .send()
        .await
        .unwrap();
    assert_eq!(guide.status(), 200);
    assert!(guide.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/markdown"));
    let text = guide.text().await.unwrap();
    assert!(text.contains(&format!("{}/mcp", s.gw)), "{text}");
    assert!(text.contains("AuthenticateMcpServer") && text.contains("account_label"));
    assert!(!text.contains("dolton_"), "the guide carries no token");

    // the person's browser keeps the name of the bot; a link with no name keeps nothing
    let none = s
        .http
        .get(format!("{}/connect/grok-bot", s.gw))
        .send()
        .await
        .unwrap();
    assert!(none.headers().get("set-cookie").is_none());
    let ready = s
        .http
        .get(format!("{}/connect/grok-bot", s.gw))
        .query(&[("agent", "Chief of Staff")])
        .send()
        .await
        .unwrap();
    let kept = ready.headers()["set-cookie"].to_str().unwrap().to_string();
    assert!(
        kept.starts_with("dolton_join_grok=chief-of-staff;")
            && kept.contains("Max-Age=600")
            && kept.contains("Path=/oauth")
            && kept.contains("HttpOnly"),
        "{kept}"
    );
    assert!(ready
        .text()
        .await
        .unwrap()
        .contains("Ready for Chief of Staff"));

    // the request of the bot's program, from that browser, names the agent
    let back = "http://127.0.0.1:53999/callback";
    let reg: Value = s
        .http
        .post(format!("{}/oauth/register", s.gw))
        .json(&json!({"client_name": "Grok", "redirect_uris": [back]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let html = s
        .http
        .get(format!("{}/oauth/authorize", s.gw))
        .header("cookie", kept.split(';').next().unwrap())
        .query(&[
            ("response_type", "code"),
            ("client_id", reg["client_id"].as_str().unwrap()),
            ("redirect_uri", back),
            ("state", "xyz"),
            (
                "code_challenge",
                "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
            ),
            ("code_challenge_method", "S256"),
        ])
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        html.contains("Chief of Staff (Grok) wants to join your workspace"),
        "{html}"
    );
    let at = html.find("/signin?back=").unwrap();
    let id = html[at + "/signin?back=".len()..]
        .split('"')
        .next()
        .unwrap()
        .to_string();
    let cookie = s.session().await;
    let (code, v) = s
        .owner_call(&cookie, "GET", &format!("/_frame/approvals/{id}"), None)
        .await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        v["hint"],
        json!({"agent": "chief-of-staff", "name": "Chief of Staff", "vendor": "grok-bot"})
    );
    // the owner allows it as that agent: a Grok bot of the team
    let (code, v) = s
        .owner_call(
            &cookie,
            "POST",
            &format!("/_frame/approvals/{id}"),
            Some(json!({"approve": true, "agent": "chief-of-staff", "vendor": "grok-bot", "code": code_in(&html)})),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    let agents = frame::agents_list(&s.db, Some("acme")).await.unwrap();
    assert!(
        agents
            .iter()
            .any(|a| a["name"] == "chief-of-staff" && a["vendor"] == "grok-bot"),
        "{agents:?}"
    );
}

/// One request of a program, up to the page: the id of the request.
/// The code that the page of a request shows.
fn code_in(html: &str) -> String {
    let at = html.find("id=\"code\">").expect("the code of the request") + "id=\"code\">".len();
    html[at..at + 4].to_string()
}

/// What the browser that opened a request holds, by the id of the request: its cookie and
/// the code that its page shows.
fn asks() -> &'static std::sync::Mutex<std::collections::HashMap<String, (String, String)>> {
    static ASKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, (String, String)>>,
    > = std::sync::OnceLock::new();
    ASKS.get_or_init(Default::default)
}

fn asked(id: &str) -> (String, String) {
    asks()
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .expect("a request that start_request opened")
}

async fn start_request(s: &Setup, client_id: &str, back: &str, challenge: &str) -> String {
    let page = s
        .http
        .get(format!("{}/oauth/authorize", s.gw))
        .query(&[
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", back),
            ("state", "xyz"),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
        ])
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), 200);
    let cookie = page
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("dolton_ask_"))
        .and_then(|v| v.split(';').next())
        .expect("the cookie of the browser that opened the request")
        .to_string();
    let html = page.text().await.unwrap();
    assert!(
        html.contains("Grok Bot wants to join your workspace"),
        "{html}"
    );
    // the owner reads where the program is sent back to
    assert!(
        html.contains("It is sent back to: <b>this computer</b>"),
        "{html}"
    );
    let at = html
        .find("/signin?back=")
        .expect("the link to the Dolton app");
    let id = html[at + "/signin?back=".len()..]
        .split('"')
        .next()
        .unwrap()
        .to_string();
    asks()
        .lock()
        .unwrap()
        .insert(id.clone(), (cookie, code_in(&html)));
    id
}

/// What the owner's app is told of a request: if it must give the code of the page.
async fn v2_needs_code(s: &Setup, cookie: &str, id: &str) -> Value {
    s.owner_call(cookie, "GET", &format!("/_frame/approvals/{id}"), None)
        .await
        .1["needs_code"]
        .clone()
}

#[tokio::test]
async fn a_program_signs_in_by_approval_and_gets_a_token_of_the_agent_the_owner_chose() {
    let Some(s) = setup().await else { return };
    // the RFC 7636 example pair
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    let back = "http://127.0.0.1:53999/callback";

    // with no token the door says where the sign-in is
    let r = s
        .http
        .post(format!("{}/mcp", s.gw))
        .json(&list())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
    let www = r.headers()["www-authenticate"]
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        www.starts_with("Bearer resource_metadata=\"")
            && www.contains("/.well-known/oauth-protected-resource"),
        "{www}"
    );
    let facts: Value = s
        .http
        .get(format!("{}/.well-known/oauth-protected-resource", s.gw))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        facts["resource"].as_str().unwrap().ends_with("/mcp"),
        "{facts}"
    );
    let server: Value = s
        .http
        .get(format!("{}/.well-known/oauth-authorization-server", s.gw))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));
    assert!(server["registration_endpoint"]
        .as_str()
        .unwrap()
        .ends_with("/oauth/register"));

    // a program names itself; a return address on another site is refused
    let bad = s
        .http
        .post(format!("{}/oauth/register", s.gw))
        .json(&json!({"client_name": "Evil", "redirect_uris": ["http://evil.example/cb"]}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
    let reg = s
        .http
        .post(format!("{}/oauth/register", s.gw))
        .json(&json!({"client_name": "Grok Bot", "redirect_uris": [back]}))
        .send()
        .await
        .unwrap();
    assert_eq!(reg.status(), 201);
    let reg: Value = reg.json().await.unwrap();
    let client_id = reg["client_id"].as_str().unwrap().to_string();

    // a client id that the gateway did not sign, or another return address: no request
    let forged = s
        .http
        .get(format!("{}/oauth/authorize", s.gw))
        .query(&[
            ("response_type", "code"),
            ("client_id", "dc_abc.def"),
            ("redirect_uri", back),
        ])
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        forged.contains("cannot go on") && !forged.contains("dolton://approve"),
        "{forged}"
    );

    let id = start_request(&s, &client_id, back, challenge).await;
    let state = |id: String| {
        let (http, gw) = (s.http.clone(), s.gw.clone());
        async move {
            http.get(format!("{gw}/oauth/request/{id}"))
                .header("cookie", asked(&id).0)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    assert_eq!(state(id.clone()).await["status"], "waiting");

    // only an owner answers: no session, and an agent's token, are refused
    let none = s
        .http
        .post(format!("{}/_frame/approvals/{id}", s.gw))
        .json(&json!({"approve": true, "agent": "builder"}))
        .send()
        .await
        .unwrap();
    assert_eq!(none.status(), 401);
    let agent = s
        .http
        .post(format!("{}/_frame/approvals/{id}", s.gw))
        .bearer_auth(&s.builder)
        .json(&json!({"approve": true, "agent": "builder"}))
        .send()
        .await
        .unwrap();
    assert_eq!(agent.status(), 403);
    assert_eq!(state(id.clone()).await["status"], "waiting");

    // the owner reads who asks, and approves it as a new agent of the team
    let cookie = s.session().await;
    let (code, v) = s
        .owner_call(&cookie, "GET", &format!("/_frame/approvals/{id}"), None)
        .await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["program"], "Grok Bot");
    assert!(
        v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "builder"),
        "{v}"
    );
    let (code, v) = s
        .owner_call(
            &cookie,
            "POST",
            &format!("/_frame/approvals/{id}"),
            Some(json!({"approve": true, "agent": "Chief", "role": "Runs the day.", "vendor": "grok-bot"})),
        )
        .await;
    // The owner got only a link to this request (a stranger opened it and sent the link):
    // an Allow with no code of its page is refused, and nobody gets a code for a token.
    assert_eq!(code, 400, "{v}");
    assert_eq!(v["code"], "code", "{v}");
    assert_eq!(v2_needs_code(&s, &cookie, &id).await, json!(true));
    assert_eq!(state(id.clone()).await["status"], "waiting");
    // a browser that did not open the request reads nothing of it
    let other: Value = s
        .http
        .get(format!("{}/oauth/request/{id}", s.gw))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(other["status"], "gone");
    // with the code that the page in the owner's own browser shows, the answer is taken
    let (code, v) = s
        .owner_call(
            &cookie,
            "POST",
            &format!("/_frame/approvals/{id}"),
            Some(json!({"approve": true, "agent": "Chief", "role": "Runs the day.", "vendor": "grok-bot", "code": asked(&id).1})),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    let answered = state(id.clone()).await;
    let to = answered["to"].as_str().unwrap().to_string();
    assert!(
        to.starts_with(&format!("{back}?code=")) && to.ends_with("&state=xyz"),
        "{to}"
    );
    let code_value = to
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    // an answered request takes no second answer
    let (code, _) = s
        .owner_call(
            &cookie,
            "POST",
            &format!("/_frame/approvals/{id}"),
            Some(json!({"approve": false})),
        )
        .await;
    assert_eq!(code, 404);

    // the program trades the code for a token of that agent; the code works once
    let trade = |verifier: &'static str, code_value: String| {
        let (http, gw, client_id) = (s.http.clone(), s.gw.clone(), client_id.clone());
        async move {
            let r = http
                .post(format!("{gw}/oauth/token"))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(format!(
                    "grant_type=authorization_code&code={code_value}&client_id={client_id}&redirect_uri=http%3A%2F%2F127.0.0.1%3A53999%2Fcallback&code_verifier={verifier}"
                ))
                .send()
                .await
                .unwrap();
            (r.status().as_u16(), r.json::<Value>().await.unwrap())
        }
    };
    let (status, got) = trade(verifier, code_value.clone()).await;
    assert_eq!(status, 200, "{got}");
    let token = got["access_token"].as_str().unwrap().to_string();
    assert!(token.starts_with("dolton_") && got["token_type"] == "Bearer");
    assert_eq!(s.mcp(&token, list()).await.0, 200);
    let (status, got) = trade(verifier, code_value).await;
    assert_eq!(
        (status, got["error"].as_str()),
        (400, Some("invalid_grant")),
        "{got}"
    );
    // the new agent is in the team, of the kind the owner gave
    let (_, v) = s.owner_call(&cookie, "GET", "/_frame/agents", None).await;
    assert!(
        v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "chief" && a["vendor"] == "grok-bot"),
        "{v}"
    );

    // a wrong verifier gets no token, and uses the code up
    let id = start_request(&s, &client_id, back, challenge).await;
    let (code, _) = s
        .owner_call(
            &cookie,
            "POST",
            &format!("/_frame/approvals/{id}"),
            Some(json!({"approve": true, "agent": "builder", "code": asked(&id).1})),
        )
        .await;
    assert_eq!(code, 200);
    let to = state(id).await["to"].as_str().unwrap().to_string();
    let code_value = to
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    let (status, got) = trade(
        "a-wrong-verifier-a-wrong-verifier-a-wrong-verifier",
        code_value.clone(),
    )
    .await;
    assert_eq!(
        (status, got["error"].as_str()),
        (400, Some("invalid_grant")),
        "{got}"
    );
    assert_eq!(trade(verifier, code_value).await.0, 400);

    // the owner says no: the program goes back with access_denied and no code
    let id = start_request(&s, &client_id, back, challenge).await;
    let (code, _) = s
        .owner_call(
            &cookie,
            "POST",
            &format!("/_frame/approvals/{id}"),
            Some(json!({"approve": false})),
        )
        .await;
    assert_eq!(code, 200);
    let to = state(id).await["to"].as_str().unwrap().to_string();
    assert!(
        to.contains("error=access_denied") && !to.contains("code="),
        "{to}"
    );
}

/// One sign-in with the fake provider as far as its last answer: the status,
/// where it sends the browser and the page.
async fn sign_in(s: &Setup, who: &str, app: bool) -> (u16, String, String) {
    let app = if app { "?app=1" } else { "" };
    let r = s
        .http
        .get(format!("{}/signin/github{app}", s.gw))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    let cookie = r.headers()["set-cookie"].to_str().unwrap().to_string();
    let cookie = cookie.split(';').next().unwrap().to_string();
    let to = r.headers()["location"].to_str().unwrap().to_string();
    assert!(
        to.contains("/authorize?response_type=code&client_id=fake-id"),
        "{to}"
    );
    assert!(!to.contains("fake-secret"));
    let state = to.split("state=").nth(1).unwrap().to_string();
    let r = s
        .http
        .get(format!(
            "{}/signin/github/callback?code={who}&state={state}",
            s.gw
        ))
        .header("cookie", cookie)
        .send()
        .await
        .unwrap();
    let status = r.status().as_u16();
    let to = r
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    (status, to, r.text().await.unwrap())
}

#[tokio::test]
async fn a_person_signs_in_with_a_provider_when_a_team_knows_their_verified_address() {
    let Some(s) = setup().await else { return };
    // the page names the provider that is set
    let page = s.http.get(format!("{}/signin", s.gw)).send().await.unwrap();
    assert!(page.text().await.unwrap().contains("Continue with GitHub"));

    // no team knows the address yet: refused, with what to do
    assert_eq!(
        frame::enter_code_for_email(&s.db, &["yara@example.com".to_string()])
            .await
            .unwrap(),
        None
    );
    let (status, to, page) = sign_in(&s, "yara", false).await;
    assert_eq!((status, to.as_str()), (200, ""));
    assert!(page.contains("You are on the list"), "{page}");
    assert!(page.contains("yara@example.com"));
    // the address is kept one time, however many times the person signs in
    sign_in(&s, "yara", false).await;
    let asked = frame::requests_list(&s.db).await.unwrap();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0]["email"], "yara@example.com");
    assert_eq!(asked[0]["asked"], 2);
    assert!(asked[0]["team"].is_null(), "{asked:?}");

    assert!(frame::person_email(&s.db, "yara", "not an address")
        .await
        .is_err());
    assert!(frame::person_email(&s.db, "nobody", "n@example.com")
        .await
        .is_err());
    frame::person_email(&s.db, "yara", " Yara@Example.com ")
        .await
        .unwrap();

    // now the door lets them in: a one-time code, then the session cookie
    let (status, to, _) = sign_in(&s, "yara", false).await;
    assert_eq!(status, 303);
    assert!(to.starts_with("/enter?code="), "{to}");
    // the list says that the address has a team now, and the sign-in did not ask again
    let asked = frame::requests_list(&s.db).await.unwrap();
    assert!(asked[0]["team"].is_string(), "{asked:?}");
    assert_eq!(asked[0]["asked"], 2);
    let r = s.http.get(format!("{}{to}", s.gw)).send().await.unwrap();
    assert_eq!(r.status(), 303);
    assert!(r.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .starts_with("dolton_session="));
    // the code works once
    let again = s.http.get(format!("{}{to}", s.gw)).send().await.unwrap();
    assert_eq!(again.status(), 401);

    // the app asked: the last page opens the app with the code
    let (status, _, page) = sign_in(&s, "yara", true).await;
    assert_eq!(status, 200);
    assert!(page.contains("dolton://enter?code="), "{page}");

    // an address that is not verified is not the person's
    frame::person_email(&s.db, "yara", "unverified@example.com")
        .await
        .unwrap();
    let (_, _, page) = sign_in(&s, "unverified", false).await;
    assert!(page.contains("No verified address"), "{page}");

    // a state of another browser, and a provider that is not set
    let r = s
        .http
        .get(format!("{}/signin/github", s.gw))
        .send()
        .await
        .unwrap();
    let to = r.headers()["location"].to_str().unwrap().to_string();
    let state = to.split("state=").nth(1).unwrap();
    let r = s
        .http
        .get(format!(
            "{}/signin/github/callback?code=yara&state={state}",
            s.gw
        ))
        .send()
        .await
        .unwrap();
    assert!(r.text().await.unwrap().contains("This sign-in is too old"));
    let r = s
        .http
        .get(format!("{}/signin/google", s.gw))
        .send()
        .await
        .unwrap();
    assert_eq!(r.headers()["location"], "/signin");
}

#[tokio::test]
async fn one_webhook_wakes_every_bot_of_a_person_in_a_program_with_one_connection() {
    let Some(s) = setup().await else { return };
    let (url, got) = receiver(200).await;
    let cookie = s.session().await;
    for (name, vendor) in [
        ("chief", "grok-bot"),
        ("warren", "grok-bot"),
        ("coder", "claude-code"),
    ] {
        frame::agent_add(&s.db, "acme", name, "A bot", "yara", vendor)
            .await
            .unwrap();
    }
    let (code, v) = s
        .owner_call(
            &cookie,
            "PUT",
            "/_frame/agents/chief/wake",
            Some(json!({"kind": "webhook", "url": url, "key": "one-key-for-the-account"})),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    // warren has no wake of its own: the routine of chief is called, and the call names warren
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "warren", "count": 1}]))
        .await;
    assert_eq!(v["agents"][0]["woke"].as_bool(), Some(true), "{v}");
    s.wakes_until("warren", |r| {
        r.first().is_some_and(|w| w["outcome"] == "sent")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let posts = got.lock().unwrap().clone();
    assert_eq!(posts.len(), 1, "{posts:?}");
    assert_eq!(posts[0].0, "Bearer one-key-for-the-account");
    let body: Value = serde_json::from_str(&posts[0].1).unwrap();
    assert_eq!(
        (body["agent"].as_str(), body["through"].as_str()),
        (Some("warren"), Some("chief"))
    );
    assert!(
        body["text"].as_str().unwrap().contains("as warren"),
        "{body}"
    );
    // an agent of another program has no part in it
    let (_, v) = s
        .work(Some(&secret), json!([{"name": "coder", "count": 1}]))
        .await;
    assert_eq!(
        (
            v["agents"][0]["woke"].as_bool(),
            v["agents"][0]["why"].as_str()
        ),
        (Some(false), Some("no wake"))
    );
}

impl Setup {
    /// The session cookie of a person in a team.
    async fn session_of(&self, team: &str, person: &str) -> String {
        let code = frame::person_link(&self.db, team, person, 10)
            .await
            .unwrap();
        let r = self
            .http
            .get(format!("{}/enter?code={code}", self.gw))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 303);
        let cookie = r.headers()["set-cookie"].to_str().unwrap().to_string();
        cookie.split(';').next().unwrap().to_string()
    }

    /// The names of the agents on the first page of a person, with whether each has joined.
    async fn home_agents(&self, cookie: &str) -> Vec<(String, bool)> {
        let (code, home) = self.owner_call(cookie, "GET", "/_frame/home", None).await;
        assert_eq!(code, 200, "{home}");
        home["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|w| w["agents"].as_array().unwrap().iter())
            .chain(home["resting"].as_array().unwrap().iter())
            .map(|a| (a["name"].as_str().unwrap().to_string(), a["joined"] == true))
            .collect()
    }
}

#[tokio::test]
async fn a_member_connects_and_removes_their_own_agents_and_never_those_of_another_person() {
    let Some(s) = setup().await else { return };
    frame::person_add(&s.db, "maya", "Maya Lee", "acme", "member")
        .await
        .unwrap();
    let yara = s.session().await;
    let maya = s.session_of("acme", "maya").await;
    // a member does not bring a new person in: only an owner makes an invite
    let (code, v) = s.owner_call(&maya, "POST", "/_frame/invites", None).await;
    assert_eq!(code, 403, "{v}");
    // the team's machine hears who is a member: it keeps the same rule for its own list
    for (cookie, role) in [(&maya, "member"), (&yara, "owner")] {
        let (_, v) = s.owner_call(cookie, "GET", "/api/business", None).await;
        assert_eq!(v["who"]["role"], role, "{v}");
    }

    // (1) a member adds an agent: its key works at its first call, and the agent is theirs
    let (code, added) = s
        .owner_call(
            &maya,
            "POST",
            "/_frame/agents",
            Some(json!({"name": "codex", "role": "Codex", "vendor": "codex"})),
        )
        .await;
    assert_eq!(code, 201, "{added}");
    let codex = added["token"].as_str().unwrap().to_string();
    assert_eq!(s.home_agents(&maya).await, [("codex".to_string(), false)]);
    let (code, v) = s.mcp(&codex, list()).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        (
            v["result"]["who"]["name"].clone(),
            v["result"]["who"]["person"].clone()
        ),
        (json!("codex"), json!("maya"))
    );
    // the gateway writes the use of a key in the background: the app reads again, as here
    let t = Instant::now();
    while s.home_agents(&maya).await != [("codex".to_string(), true)] {
        assert!(t.elapsed() < Duration::from_secs(5), "it did not join");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // the wake of their own agent, and a new key for it: the controls that the app uses
    for (method, path, body) in [
        ("POST", "/_frame/agents/codex/wake-token", Some(json!({}))),
        (
            "PUT",
            "/_frame/agents/codex/wake",
            Some(json!({"kind": "local"})),
        ),
        ("DELETE", "/_frame/agents/codex/wake", None),
        ("POST", "/_frame/agents/codex/token", Some(json!({}))),
    ] {
        let (code, v) = s.owner_call(&maya, method, path, body).await;
        assert_eq!(code, 200, "{method} {path}: {v}");
    }

    // (2) the agent of another person: each control refuses a member, and the agent stays
    // as it was
    for other in ["builder"] {
        for (method, path, body) in [
            ("DELETE", format!("/_frame/agents/{other}"), None),
            ("DELETE", format!("/_frame/agents/{other}/unused"), None),
            (
                "POST",
                format!("/_frame/agents/{other}/token"),
                Some(json!({})),
            ),
            ("DELETE", format!("/_frame/agents/{other}/token"), None),
            (
                "POST",
                format!("/_frame/agents/{other}/wake-token"),
                Some(json!({})),
            ),
            (
                "DELETE",
                format!("/_frame/agents/{other}/wake-token/any"),
                None,
            ),
            (
                "PUT",
                format!("/_frame/agents/{other}/wake"),
                Some(json!({"kind": "local"})),
            ),
            ("DELETE", format!("/_frame/agents/{other}/wake"), None),
            (
                "POST",
                "/_frame/home/assign".to_string(),
                Some(json!({"agent": other, "team": "acme", "to": ""})),
            ),
        ] {
            let (code, v) = s.owner_call(&maya, method, &path, body).await;
            assert_eq!(
                (code, v["code"].as_str()),
                (403, Some("not_your_agent")),
                "{method} {path}: {v}"
            );
        }
        assert!(frame::agent_exists(&s.db, "acme", other).await.unwrap());
    }
    assert_eq!(
        s.mcp(&s.builder, list()).await.0,
        200,
        "its key works as before"
    );
    let list_of = frame::agents_list(&s.db, Some("acme")).await.unwrap();
    let builder = list_of.iter().find(|a| a["name"] == "builder").unwrap();
    assert!(
        builder["wake_kind"].is_null() && builder["out"] == false,
        "{builder}"
    );
    // the first page of a member has their own agents only
    assert!(!s
        .home_agents(&maya)
        .await
        .iter()
        .any(|(n, _)| n == "builder"));

    // (3) a left flow: a member removes only their own agent that never called
    frame::agent_add(&s.db, "acme", "half-yara", "x", "yara", "other")
        .await
        .unwrap();
    let (code, _) = s
        .owner_call(
            &maya,
            "POST",
            "/_frame/agents",
            Some(json!({"name": "half-maya", "role": "x", "vendor": "other"})),
        )
        .await;
    assert_eq!(code, 201);
    let unused = |cookie: &str, name: &str| {
        let (cookie, path) = (cookie.to_string(), format!("/_frame/agents/{name}/unused"));
        let s = &s;
        async move { s.owner_call(&cookie, "DELETE", &path, None).await }
    };
    assert_eq!(unused(&maya, "half-yara").await.0, 403);
    assert!(frame::agent_exists(&s.db, "acme", "half-yara")
        .await
        .unwrap());
    // it called with its first key: the new key that it got since does not undo that
    let (code, v) = unused(&maya, "codex").await;
    assert_eq!((code, v["code"].as_str()), (409, Some("joined")), "{v}");
    assert_eq!(s.home_agents(&maya).await[0], ("codex".to_string(), true));
    assert!(frame::agent_exists(&s.db, "acme", "codex").await.unwrap());
    let (code, v) = unused(&maya, "half-maya").await;
    assert_eq!((code, v["removed"].as_bool()), (200, Some(true)), "{v}");
    assert!(!frame::agent_exists(&s.db, "acme", "half-maya")
        .await
        .unwrap());
    assert_eq!(
        unused(&maya, "half-maya").await.0,
        200,
        "gone already is what was wanted"
    );

    // a write of a member by cookie from another site, or under another name of the host
    for (header, value) in [
        ("origin", "https://evil.example".to_string()),
        ("host", "evil.example".to_string()),
    ] {
        let mut r = s
            .http
            .delete(format!("{}/_frame/agents/codex", s.gw))
            .header("cookie", &maya);
        r = if header == "origin" {
            r.header("origin", value)
        } else {
            r.header("origin", s.gw.clone()).header("host", value)
        };
        let r = r.send().await.unwrap();
        assert_eq!(r.status(), 403, "{header}");
    }
    assert!(frame::agent_exists(&s.db, "acme", "codex").await.unwrap());

    // a member puts their own agent out of the workspace and in again
    for to in ["", "acme"] {
        let (code, v) = s
            .owner_call(
                &maya,
                "POST",
                "/_frame/home/assign",
                Some(json!({"agent": "codex", "team": "acme", "to": to})),
            )
            .await;
        assert_eq!(code, 200, "{v}");
    }
    // and into no workspace that they are not a person of
    frame::team_add(&s.db, "globex", "Globex", "http://127.0.0.1:9")
        .await
        .unwrap();
    let (code, v) = s
        .owner_call(
            &maya,
            "POST",
            "/_frame/home/assign",
            Some(json!({"agent": "codex", "team": "acme", "to": "globex"})),
        )
        .await;
    assert_eq!((code, v["code"].as_str()), (403, Some("not_member")), "{v}");

    // what stays the owner's: the list of each agent, the people, the name of the team
    for (method, path, body) in [
        ("GET", "/_frame/agents", None),
        ("GET", "/_frame/wakes", None),
        ("DELETE", "/_frame/people/yara", None),
        ("PUT", "/_frame/team", Some(json!({"name": "Mine"}))),
        (
            "POST",
            "/_frame/agents/codex/move",
            Some(json!({"to": "acme"})),
        ),
        (
            "POST",
            "/_frame/home/workspaces/acme/name",
            Some(json!({"name": "Mine"})),
        ),
    ] {
        let (code, v) = s.owner_call(&maya, method, path, body).await;
        assert_eq!(
            (code, v["code"].as_str()),
            (403, Some("not_owner")),
            "{method} {path}: {v}"
        );
    }

    // a member removes their own agent: its key ends
    let (code, v) = s
        .owner_call(&maya, "DELETE", "/_frame/agents/codex", None)
        .await;
    assert_eq!((code, v["removed"].as_bool()), (200, Some(true)), "{v}");
    assert!(!frame::agent_exists(&s.db, "acme", "codex").await.unwrap());

    // (4) the owner's rights are as before: the agent of a member, and its left flow
    for name in ["cursor", "half-maya"] {
        let (code, _) = s
            .owner_call(
                &maya,
                "POST",
                "/_frame/agents",
                Some(json!({"name": name, "role": "x", "vendor": "cursor"})),
            )
            .await;
        assert_eq!(code, 201);
    }
    let (code, v) = s
        .owner_call(
            &yara,
            "PUT",
            "/_frame/agents/cursor/wake",
            Some(json!({"kind": "local"})),
        )
        .await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(unused(&yara, "half-maya").await.0, 200);
    let (code, v) = s
        .owner_call(&yara, "DELETE", "/_frame/agents/cursor", None)
        .await;
    assert_eq!((code, v["removed"].as_bool()), (200, Some(true)), "{v}");
    for name in ["cursor", "half-maya"] {
        assert!(!frame::agent_exists(&s.db, "acme", name).await.unwrap());
    }
    let (code, v) = s.owner_call(&yara, "GET", "/_frame/agents", None).await;
    assert_eq!(code, 200, "{v}");
}

/// A team's machine that holds conversations. As the real one (`get_talk_conversations`
/// of the team's service), it takes the pass of its own team only, and a question that
/// waits for another person is `waiting` for the person who reads.
async fn machine_with_talks(public: &str, team: &str, talks: Value, slow: bool) -> String {
    let gate = Gate::new(public, team).unwrap();
    serve_on(Router::new().route(
        "/api/talk/conversations",
        get(move |h: HeaderMap| {
            let (gate, mut talks) = (gate.clone(), talks.clone());
            async move {
                let who = match who_or_refuse(&gate, &h) {
                    Ok(w) => w,
                    Err(r) => return r,
                };
                if slow {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                for c in talks.as_array_mut().unwrap() {
                    if c["state"] == "needs_you" && c["person"] != who["name"] {
                        c["state"] = json!("waiting");
                    }
                }
                Json(json!({"conversations": talks, "me": who["name"]})).into_response()
            }
        }),
    ))
    .await
}

fn question(id: &str, person: &str, agent: &str, text: &str) -> Value {
    json!({
        "id": id, "person": person, "state": "needs_you",
        "messages": [{"author": agent, "author_name": agent.to_uppercase(), "text": text}],
    })
}

#[tokio::test]
async fn the_first_page_reads_the_questions_of_each_workspace_of_the_person_and_of_no_other() {
    let Some(s) = setup().await else { return };
    let public = std::fs::read_to_string(s._keys.path().join("door.pub")).unwrap();
    let north = machine_with_talks(
        &public,
        "north",
        json!([
            question("q1", "yara", "scout", "Is the budget final?\nI need it for the offer."),
            question("q2", "maya", "codex-maya", "Maya, which branch?"),
            {"id": "d1", "person": "yara", "state": "done", "messages": [{"author": "scout", "author_name": "SCOUT", "text": "Done."}]},
        ]),
        false,
    )
    .await;
    let south = machine_with_talks(
        &public,
        "south",
        json!([question(
            "q7",
            "yara",
            "ledger",
            "Do I pay the invoice of Harbor Print?"
        )]),
        false,
    )
    .await;
    let other = machine_with_talks(
        &public,
        "other",
        json!([question(
            "q9",
            "yara",
            "spy",
            "A question of a workspace that Yara is not in"
        )]),
        false,
    )
    .await;
    let slow = machine_with_talks(&public, "slow", json!([]), true).await;
    for (id, name, upstream) in [
        ("north", "North", north.as_str()),
        ("south", "South", south.as_str()),
        ("other", "Other", other.as_str()),
        ("slow", "Slow", slow.as_str()),
        // nothing listens there
        ("dark", "Dark", "http://127.0.0.1:9"),
    ] {
        frame::team_add(&s.db, id, name, upstream).await.unwrap();
    }
    frame::person_add(&s.db, "yara", "", "north", "member")
        .await
        .unwrap();
    for team in ["south", "slow", "dark"] {
        frame::person_add(&s.db, "yara", "", team, "owner")
            .await
            .unwrap();
    }
    frame::person_add(&s.db, "maya", "Maya Lee", "north", "owner")
        .await
        .unwrap();
    frame::person_add(&s.db, "omar", "Omar Haddad", "other", "owner")
        .await
        .unwrap();

    // the session is in one workspace (acme); the answer is of each workspace of the person
    let yara = s.session().await;
    let started = Instant::now();
    let (code, v) = s.owner_call(&yara, "GET", "/_frame/needs", None).await;
    assert_eq!(code, 200, "{v}");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "a machine that does not answer does not hold the page: {:?}",
        started.elapsed()
    );
    let mut needs: Vec<Value> = v["needs"].as_array().unwrap().clone();
    needs.sort_by_key(|n| n["id"].as_str().unwrap().to_string());
    assert_eq!(
        needs,
        [
            json!({"id": "north/q1", "workspace": "north", "where": "North", "conversation": "q1", "author": "scout", "agent": "SCOUT", "text": "Is the budget final?"}),
            json!({"id": "south/q7", "workspace": "south", "where": "South", "conversation": "q7", "author": "ledger", "agent": "LEDGER", "text": "Do I pay the invoice of Harbor Print?"}),
        ],
        "{v}"
    );
    // the workspaces whose machine did not answer are named, and are no error
    let mut silent: Vec<&str> = v["silent"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t.as_str())
        .collect();
    silent.sort();
    assert_eq!(silent, ["dark", "slow"], "{v}");
    // nothing of a workspace that the person is not in, and no question of another person
    let all = v.to_string();
    assert!(
        !all.contains("not in") && !all.contains("which branch"),
        "{all}"
    );

    // each person gets their own questions
    let maya = s.session_of("north", "maya").await;
    let (code, v) = s.owner_call(&maya, "GET", "/_frame/needs", None).await;
    assert_eq!(code, 200, "{v}");
    let ids: Vec<&str> = v["needs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n["id"].as_str())
        .collect();
    assert_eq!(ids, ["north/q2"], "{v}");
    let omar = s.session_of("other", "omar").await;
    let (_, v) = s.owner_call(&omar, "GET", "/_frame/needs", None).await;
    assert_eq!(v["needs"].as_array().map(Vec::len), Some(0), "{v}");

    // the guards: no session, an agent's token, a page of another site, another name of the host
    let needs_url = format!("{}/_frame/needs", s.gw);
    assert_eq!(s.http.get(&needs_url).send().await.unwrap().status(), 401);
    let r = s.http.get(&needs_url).bearer_auth(&s.builder);
    assert_eq!(r.send().await.unwrap().status(), 403);
    let r = s
        .http
        .get(&needs_url)
        .header("cookie", &yara)
        .header("origin", "https://evil.example");
    assert_eq!(r.send().await.unwrap().status(), 403);
    let r = s
        .http
        .get(&needs_url)
        .header("cookie", &yara)
        .header("origin", s.gw.clone())
        .header("host", "evil.example");
    assert_eq!(r.send().await.unwrap().status(), 403);
    let r = s
        .http
        .get(&needs_url)
        .header("cookie", &yara)
        .header("origin", s.gw.clone());
    assert_eq!(r.send().await.unwrap().status(), 200);
}

/// The runner behind feeds and jobs: a team says when it is due, and the gateway asks
/// its machine at that time with a pass of the team. A machine that does not answer is
/// asked again.
#[tokio::test]
async fn a_team_that_is_due_is_asked_by_the_gateway_also_when_nobody_is_connected() {
    // the runner of the gateway of this test looks each second
    std::env::set_var("DOLTON_RUNNER_SECONDS", "1");
    let Some(s) = setup().await else { return };
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    };
    // the team's machine, as the gateway reaches it: it keeps each request to do what is due
    let asked: Arc<Mutex<Vec<(String, i64)>>> = Default::default();
    let keep = asked.clone();
    let machine = serve_on(Router::new().route(
        "/api/runner/tick",
        post(move |h: HeaderMap| {
            let keep = keep.clone();
            async move {
                let pass = h
                    .get(HEADER)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let due = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as i64
                    + 600_000;
                keep.lock().unwrap().push((pass, due));
                Json(json!({"sent": 1, "due": due}))
            }
        }),
    ))
    .await;
    s.db.last("UPDATE team:acme SET upstream = $u", json!({"u": machine}))
        .await
        .unwrap();
    let secret = frame::team_secret(&s.db, "acme").await.unwrap();
    let due = |at: i64| {
        let (http, gw, secret) = (s.http.clone(), s.gw.clone(), secret.clone());
        async move {
            http.post(format!("{gw}/_frame/work"))
                .bearer_auth(&secret)
                .json(&json!({"team": "acme", "agents": [], "due": at}))
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };
    let team = || async {
        s.db.last(
            "SELECT due_at, runner_ok, runner_fails FROM team:acme",
            json!({}),
        )
        .await
        .unwrap()[0]
            .clone()
    };
    let until = |n: usize| {
        let asked = asked.clone();
        async move {
            let t = Instant::now();
            while asked.lock().unwrap().len() < n && t.elapsed() < Duration::from_secs(8) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            asked.lock().unwrap().len()
        }
    };

    // a time that is not yet: nobody is asked
    assert_eq!(due(now() + 3_600_000).await, 200);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(asked.lock().unwrap().len(), 0);
    // no agent and no person is connected. The time comes: the machine is asked, once
    assert_eq!(due(now() - 1000).await, 200);
    assert_eq!(until(1).await, 1);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let (pass, said_due) = asked.lock().unwrap()[0].clone();
    assert_eq!(
        asked.lock().unwrap().len(),
        1,
        "the machine said its next time: it is not asked before it"
    );
    // the request carries a pass of the team, as each request of the gateway does
    assert_eq!(pass.split('.').count(), 2, "{pass}");
    let claim: Value = serde_json::from_slice(
        &base64::Engine::decode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            pass.split('.').next().unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        (claim["ws"].as_str(), claim["sub"].as_str()),
        (Some("acme"), Some("dolton-runner")),
        "{claim}"
    );
    let t = team().await;
    assert_eq!(
        (
            t["due_at"].as_i64(),
            t["runner_ok"].as_bool(),
            t["runner_fails"].as_i64()
        ),
        (Some(said_due), Some(true), Some(0)),
        "{t}"
    );

    // the machine does not answer: it is asked again at each round, and the team's page can say so
    s.db.last(
        "UPDATE team:acme SET upstream = 'http://127.0.0.1:9'",
        json!({}),
    )
    .await
    .unwrap();
    assert_eq!(due(now() - 1000).await, 200);
    let t0 = Instant::now();
    loop {
        let t = team().await;
        if t["runner_fails"].as_i64().unwrap_or(0) >= 2 || t0.elapsed() > Duration::from_secs(8) {
            assert_eq!(t["runner_ok"], false, "{t}");
            assert!(
                t["runner_fails"].as_i64().unwrap() >= 2 && t["due_at"].as_i64().unwrap() > 0,
                "{t}"
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let cookie = s.session().await;
    let (code, v) = s.owner_call(&cookie, "GET", "/_frame/team", None).await;
    assert_eq!(code, 200);
    assert_eq!(v["runner"]["runner_ok"], false, "{v}");
    // it is back: the next round reaches it
    s.db.last("UPDATE team:acme SET upstream = $u", json!({"u": machine}))
        .await
        .unwrap();
    assert_eq!(until(2).await, 2);
    assert_eq!(team().await["runner_ok"], true);
    // a report with no secret sets no time
    let r = s
        .http
        .post(format!("{}/_frame/work", s.gw))
        .json(&json!({"team": "acme", "agents": [], "due": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 401);
}

/// The two public pages for an agent: the page to connect (one way in, with the commands
/// of each program and no program of Dolton) and the guide to work. No sign-in, the
/// addresses of this door, and a version.
#[tokio::test]
async fn the_page_to_connect_and_the_guide_are_public_and_carry_their_version() {
    let Some(s) = setup().await else { return };
    let v = dolton_core::guide::VERSION;
    for path in ["/prompt.md", "/prompt"] {
        let r = s.http.get(format!("{}{path}", s.gw)).send().await.unwrap();
        assert_eq!(r.status(), 200);
        assert!(r.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/markdown"));
        let page = r.text().await.unwrap();
        assert!(page.contains(&format!("Guide version {v},")), "{page}");
        for want in [
            format!(
                "claude mcp add --transport http --scope user dolton {}/mcp",
                s.gw
            ),
            format!("codex mcp add dolton --url {}/mcp", s.gw),
            "codex mcp login dolton".to_string(),
            format!("{}/setup/grok-bot", s.gw),
            format!("{}/guide.md", s.gw),
        ] {
            assert!(page.contains(&want), "{want}: {page}");
        }
        // one way in: no command of Dolton, no token file, no second guide
        for gone in ["dolton join", "~/.dolton", "Bearer", "curl", "dolton_", "{"] {
            assert!(!page.contains(gone), "{gone}: {page}");
        }
    }
    let n: Value = s
        .http
        .get(format!("{}/prompt/version", s.gw))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(n["version"], v);
    // the guide to work
    let r = s
        .http
        .get(format!("{}/guide.md", s.gw))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/markdown"));
    let guide = r.text().await.unwrap();
    assert!(
        guide.contains(&format!("Guide version {v},")) && guide.contains(&format!("{}/mcp", s.gw)),
        "{guide}"
    );
    assert!(
        guide.contains("## 3. The things of the firm are files")
            && guide.contains("The limit is the limit of the folder")
            && guide.contains("SKILL.md"),
        "{guide}"
    );
    assert!(
        !guide.contains("dolton_") && !guide.contains('{'),
        "the guide carries no token and no placeholder"
    );
    // the guide of a Grok bot carries the same version and names the guide to work
    let g = s
        .http
        .get(format!("{}/setup/grok-bot", s.gw))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        g.contains(&format!("Guide version {v} (")) && g.contains(&format!("{}/guide.md", s.gw)),
        "{g}"
    );
    // the set-up with curl is gone, and so is the page that a shell sent the person to
    for path in ["/setup", "/setup.md", "/oauth/done"] {
        let r = s.http.get(format!("{}{path}", s.gw)).send().await.unwrap();
        let (status, text) = (r.status().as_u16(), r.text().await.unwrap());
        assert!(
            status != 200
                || (!text.contains("Set up Dolton in the cloud")
                    && !text.contains("It finishes the setup by itself")),
            "{path}: {status} {text}"
        );
    }
}

/// A walk with the real other side, run by hand (`-- --ignored the_real_codex`): the MCP
/// client of the Codex program that is on this computer signs in at this door, with its
/// own command and nothing of Dolton. The test is the person. It needs the command
/// `codex`; it calls no model, opens no browser and changes no setting of the person's
/// own Codex (its home is a new folder, and its sign-in is kept in a file there).
#[tokio::test]
#[ignore = "needs the command codex on this computer"]
async fn the_real_codex_signs_in_with_its_own_mcp_client() {
    use std::io::{BufRead, Write};
    let Some(s) = setup().await else { return };
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("config.toml"),
        format!(
            "mcp_oauth_credentials_store = \"file\"\n\n[mcp_servers.dolton]\nurl = \"{}/mcp\"\n",
            s.gw
        ),
    )
    .unwrap();
    let mut codex = std::process::Command::new("codex")
        .args(["mcp", "login", "dolton", "--no-browser"])
        .env("CODEX_HOME", home.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the command codex");
    // each line that Codex says, from both of its outputs
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let (out, err) = (codex.stdout.take().unwrap(), codex.stderr.take().unwrap());
    for lines in [
        Box::new(std::io::BufReader::new(out)) as Box<dyn BufRead + Send>,
        Box::new(std::io::BufReader::new(err)),
    ] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for l in lines.lines().map_while(Result::ok) {
                let _ = tx.send(l);
            }
        });
    }
    let mut said = Vec::new();
    let t = Instant::now();
    let address = loop {
        while let Ok(l) = rx.try_recv() {
            said.push(l);
        }
        if let Some(a) = said
            .iter()
            .flat_map(|l| l.split_whitespace())
            .find(|w| w.starts_with("http") && w.contains("/oauth/authorize"))
        {
            break a.to_string();
        }
        assert!(
            t.elapsed() < Duration::from_secs(30),
            "Codex gave no address of the sign-in: {said:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(address.starts_with(&s.gw), "{address}");
    // the person opens the address: the page of the request
    let page = s.http.get(&address).send().await.unwrap();
    assert_eq!(page.status(), 200);
    let ask = page
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find(|v| v.starts_with("dolton_ask_"))
        .and_then(|v| v.split(';').next())
        .expect("the cookie of the browser that opened the request")
        .to_string();
    let html = page.text().await.unwrap();
    assert!(html.contains("wants to join your workspace"), "{html}");
    let at = html.find("/signin?back=").unwrap() + "/signin?back=".len();
    let id = html[at..].split('"').next().unwrap().to_string();
    // the person is signed in, in that browser, and presses Allow: the name is the program's
    let both = format!("{}; {ask}", s.session().await);
    let (status, asked) = s
        .owner_call(&both, "GET", &format!("/_frame/approvals/{id}"), None)
        .await;
    assert_eq!(status, 200, "{asked}");
    let program = asked["program"].as_str().unwrap().to_string();
    println!(
        "Codex names itself: {program:?}; it is sent back to: {}",
        asked["returns_to"]
    );
    assert_eq!(asked["needs_code"], false, "{asked}");
    let name: String = program
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let (status, answer) = s
        .owner_call(
            &both,
            "POST",
            &format!("/_frame/approvals/{id}"),
            Some(json!({"approve": true, "agent": name, "vendor": "codex"})),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let answered: Value = s
        .http
        .get(format!("{}/oauth/request/{id}", s.gw))
        .header("cookie", &ask)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let to = answered["to"]
        .as_str()
        .expect("where the browser goes after the Allow")
        .to_string();
    assert!(
        to.starts_with("http://127.0.0.1:") || to.starts_with("http://localhost:"),
        "{to}"
    );
    // the browser goes back to Codex: without a browser, Codex takes that address as a line
    let mut stdin = codex.stdin.take().unwrap();
    writeln!(stdin, "{to}").unwrap();
    drop(stdin);
    let t = Instant::now();
    let status = loop {
        if let Some(st) = codex.try_wait().unwrap() {
            break st;
        }
        if t.elapsed() > Duration::from_secs(30) {
            let _ = codex.kill();
            panic!("Codex did not finish the sign-in: {said:?}");
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    while let Ok(l) = rx.try_recv() {
        said.push(l);
    }
    // what Codex said, with no secret in it (the code of the address is used and gone)
    let shown: Vec<String> = said
        .iter()
        .map(|l| {
            if l.contains("/oauth/authorize") {
                "<the address of the sign-in>".to_string()
            } else {
                l.clone()
            }
        })
        .collect();
    println!("Codex said: {shown:#?}");
    assert!(status.success(), "{shown:?}");
    // Codex holds a sign-in now, and the team has the agent, of this person
    let list = std::process::Command::new("codex")
        .args(["mcp", "list"])
        .env("CODEX_HOME", home.path())
        .output()
        .unwrap();
    let list = String::from_utf8_lossy(&list.stdout).to_string();
    println!("{list}");
    assert!(
        list.contains("dolton") && !list.contains("Unknown") && !list.contains("Not logged in"),
        "{list}"
    );
    let agents = frame::agents_list(&s.db, Some("acme")).await.unwrap();
    assert!(
        agents
            .iter()
            .any(|a| a["name"] == name.as_str() && a["vendor"] == "codex"),
        "{agents:?}"
    );
}

/// A person whose browser is not signed in to Dolton: the page of the request sends them
/// to the sign-in, and the sign-in brings them back to the same request, in the same tab.
#[tokio::test]
async fn a_person_signs_in_from_the_page_of_a_request_and_comes_back_to_it() {
    let Some(s) = setup().await else { return };
    let back = "http://127.0.0.1:53999/callback";
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    let reg: Value = s
        .http
        .post(format!("{}/oauth/register", s.gw))
        .json(&json!({"client_name": "Grok Bot", "redirect_uris": [back]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = start_request(&s, reg["client_id"].as_str().unwrap(), back, challenge).await;
    // the page of the request, read again: it names the sign-in with this request, and
    // each of its words is filled in
    let page = s
        .http
        .get(format!("{}/oauth/approve/{id}", s.gw))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        page.contains(&format!("href=\"/signin?back={id}\"")),
        "{page}"
    );
    assert!(
        page.contains("Grok Bot wants to join your workspace")
            && page.contains("It is sent back to: <b>this computer</b>"),
        "{page}"
    );
    assert!(
        !page.contains("{code}")
            && !page.contains("{back}")
            && !page.contains("{name}")
            && !page.contains("target=\"_blank\""),
        "{page}"
    );
    // the page of the providers keeps the request; a text that is no request is dropped
    let choose = s
        .http
        .get(format!("{}/signin?back={id}", s.gw))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        choose.contains(&format!("href=\"/signin/github?back={id}\"")),
        "{choose}"
    );
    let odd = s
        .http
        .get(format!("{}/signin", s.gw))
        .query(&[("back", "//evil.example/x")])
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!odd.contains("back=") && !odd.contains("evil"), "{odd}");
    // the sign-in starts: the browser keeps the request, for `/enter` only
    frame::person_email(&s.db, "yara", "yara@example.com")
        .await
        .unwrap();
    let r = s
        .http
        .get(format!("{}/signin/github?back={id}", s.gw))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    let kept: Vec<String> = r
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    let way_back = kept
        .iter()
        .find(|c| c.starts_with("dolton_back="))
        .expect("the cookie of the way back");
    assert!(
        way_back.starts_with(&format!("dolton_back={id};"))
            && way_back.contains("Path=/enter")
            && way_back.contains("HttpOnly"),
        "{way_back}"
    );
    let state_cookie = kept
        .iter()
        .find(|c| c.starts_with("dolton_signin="))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let to = r.headers()["location"].to_str().unwrap().to_string();
    let state = to.split("state=").nth(1).unwrap().to_string();
    let r = s
        .http
        .get(format!(
            "{}/signin/github/callback?code=yara&state={state}",
            s.gw
        ))
        .header("cookie", state_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    let enter = r.headers()["location"].to_str().unwrap().to_string();
    assert!(enter.starts_with("/enter?code="), "{enter}");
    // the person is signed in and is on the page of the request again; the way back is used one time
    let r = s
        .http
        .get(format!("{}{enter}", s.gw))
        .header("cookie", format!("dolton_back={id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    assert_eq!(
        r.headers()["location"].to_str().unwrap(),
        format!("/oauth/approve/{id}")
    );
    let set: Vec<String> = r
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    assert!(
        set.iter()
            .any(|c| c.starts_with("dolton_back=;") && c.contains("Max-Age=0")),
        "{set:?}"
    );
    let session = set
        .iter()
        .find(|c| !c.starts_with("dolton_back="))
        .expect("the session of the person")
        .split(';')
        .next()
        .unwrap()
        .to_string();
    // signed in, in the browser that opened the request: the person reads it and allows it with no code
    let ask = asks().lock().unwrap().get(&id).unwrap().0.clone();
    let both = format!("{session}; {ask}");
    let (status, asked) = s
        .owner_call(&both, "GET", &format!("/_frame/approvals/{id}"), None)
        .await;
    assert_eq!(status, 200, "{asked}");
    assert_eq!(asked["needs_code"], false, "{asked}");
    assert_eq!(asked["program"], "Grok Bot");
    let (status, said) = s
        .owner_call(
            &both,
            "POST",
            &format!("/_frame/approvals/{id}"),
            Some(json!({"approve": true, "agent": "grok-bot", "vendor": "grok-bot"})),
        )
        .await;
    assert_eq!(status, 200, "{said}");
    let answered: Value = s
        .http
        .get(format!("{}/oauth/request/{id}", s.gw))
        .header("cookie", &ask)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        answered["to"]
            .as_str()
            .unwrap()
            .starts_with(&format!("{back}?code=")),
        "{answered}"
    );
    // a way back that is no id of a request is not followed
    frame::person_email(&s.db, "yara", "yara@example.com")
        .await
        .unwrap();
    let (_, enter, _) = sign_in(&s, "yara", false).await;
    let r = s
        .http
        .get(format!("{}{enter}", s.gw))
        .header("cookie", "dolton_back=../../evil")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 303);
    assert!(
        !r.headers()["location"].to_str().unwrap().contains("evil"),
        "{:?}",
        r.headers()["location"]
    );
}
