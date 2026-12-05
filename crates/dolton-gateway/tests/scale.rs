//! Many workspaces through one gateway (1 Dec 2026). It is a measure, not a check: run it
//! by hand, on this computer only, never against the live gateway:
//!
//! ```bash
//! SURREAL_BIN=<path to surreal> TEAMS=50 AGENTS=10 ROUNDS=20 HOLD_S=10 \
//!   cargo test -p dolton-gateway --test scale -- --ignored --nocapture
//! ```
//!
//! One gateway in this process, a real SurrealDB (in memory), and for each workspace a
//! small stand-in for its machine that checks each pass as the real one does and answers
//! at once. So the numbers are the cost of the gateway itself: to know the caller (a read
//! of the database, kept for 3 seconds), to sign the pass, to pass the request on, and
//! to write the line of the log. The work of a workspace's own machine is measured in
//! `dolton-agent/tests/load.rs`.
//!
//! Two parts. Work: each agent makes its calls one after the other, all agents at the
//! same time. Waiting: each agent holds one call open (as `wait_for_work` does), all at
//! the same time, and one agent makes quick calls meanwhile.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use dolton_core::pass::{Gate, Signer, HEADER};
use dolton_gateway::db::{Db, Login};
use dolton_gateway::wake::Rules;
use dolton_gateway::{frame, serve};
use serde_json::{json, Value};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PASSWORD: &str = "test-only-password";
const GATEWAY_PASSWORD: &str = "test-only-gateway-password-0123";

struct Surreal(Child);
impl Drop for Surreal {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn env(name: &str, or: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(or)
}

fn rss_mb(pid: u32) -> f64 {
    Command::new("ps")
        .args(["-o", "rss=", "-p", &pid.to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map_or(0.0, |kb| kb / 1024.0)
}

/// The stand-in for the machine of one workspace: it checks the pass, and answers at once;
/// the tool `wait` holds the call open for the seconds that it is given.
async fn team_machine(State(gate): State<Gate>, h: HeaderMap, body: Bytes) -> Response {
    let passes: Vec<&str> = h
        .get_all(HEADER)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    if passes.len() != 1 || gate.check(passes[0], dolton_core::pass::now_s()).is_err() {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "no pass"}))).into_response();
    }
    let m: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if m["method"] == "initialize" {
        return (
            [("mcp-session-id", "s1")],
            Json(json!({"jsonrpc": "2.0", "id": m["id"], "result": {}})),
        )
            .into_response();
    }
    if m["params"]["name"] == "wait" {
        tokio::time::sleep(Duration::from_secs(
            m["params"]["arguments"]["seconds"].as_u64().unwrap_or(1),
        ))
        .await;
    }
    Json(json!({"jsonrpc": "2.0", "id": m["id"], "result": {"content": [{"type": "text", "text": "done"}]}})).into_response()
}

/// Why calls failed, by kind, for the report.
static WHY: std::sync::Mutex<std::collections::BTreeMap<String, usize>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn why(kind: String) {
    *WHY.lock().unwrap().entry(kind).or_insert(0) += 1;
}

fn whys(part: &str) {
    let mut w = WHY.lock().unwrap();
    if !w.is_empty() {
        println!(
            "  why ({part}): {}",
            w.iter()
                .map(|(k, n)| format!("{n} x {k}"))
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
    w.clear();
}

/// One call of a tool through the gateway: how long it took, and if it came back well.
async fn one(
    http: reqwest::Client,
    gw: String,
    token: String,
    name: &'static str,
    args: Value,
) -> (f64, bool) {
    let t = Instant::now();
    let r = http.post(format!("{gw}/mcp")).bearer_auth(&token).header("mcp-session-id", "s1")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}})).send().await;
    let ok = match r {
        Ok(r) if r.status() == 200 => match r.bytes().await {
            Ok(_) => true,
            Err(e) => {
                why(format!("body: {}", root(&e)));
                false
            }
        },
        Ok(r) => {
            let status = r.status().as_u16();
            let words: String = r
                .text()
                .await
                .unwrap_or_default()
                .chars()
                .take(70)
                .collect();
            why(format!("status {status} {words}"));
            false
        }
        Err(e) => {
            why(format!(
                "{}: {}",
                if e.is_connect() {
                    "connect"
                } else if e.is_timeout() {
                    "timeout"
                } else {
                    "send"
                },
                root(&e)
            ));
            false
        }
    };
    (t.elapsed().as_secs_f64() * 1000.0, ok)
}

/// The deepest cause of an error, in a few words.
fn root(e: &dyn std::error::Error) -> String {
    let mut at = e;
    while let Some(next) = at.source() {
        at = next
    }
    at.to_string().chars().take(60).collect()
}

async fn serve_on(router: Router) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, router).await.unwrap() });
    format!("http://{at}")
}

fn line(name: &str, mut ms: Vec<f64>) {
    if ms.is_empty() {
        println!("{name:<38} none");
        return;
    }
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |p: f64| ms[((ms.len() as f64 * p) as usize).min(ms.len() - 1)];
    println!(
        "{name:<38} {:>7} {:>9.1} {:>9.1} {:>9.1}",
        ms.len(),
        at(0.5),
        at(0.95),
        ms[ms.len() - 1]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn many_workspaces_through_one_gateway() {
    let (teams, agents, rounds, hold) = (
        env("TEAMS", 50),
        env("AGENTS", 10),
        env("ROUNDS", 20),
        env("HOLD_S", 10),
    );
    let ramp = env("RAMP_MS", 0) as u64;
    let Some(bin) = std::env::var("SURREAL_BIN")
        .ok()
        .filter(|p| std::path::Path::new(p).is_file())
    else {
        println!("SKIPPED: set SURREAL_BIN");
        return;
    };
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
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
    let db_pid = child.id();
    let _surreal = Surreal(child);
    let base = format!("http://127.0.0.1:{port}");
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(4096)
        .build()
        .unwrap();
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(30)
        && !http
            .get(format!("{base}/health"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let root = Db::new(&base, Login::Root, "root", PASSWORD, "dolton", "frame").unwrap();
    root.apply_schema("gateway", GATEWAY_PASSWORD)
        .await
        .unwrap();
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

    // the workspaces, each with its own machine, one person and its agents
    let t = Instant::now();
    let mut tokens: Vec<String> = Vec::new();
    for n in 0..teams {
        let team = format!("team{n}");
        let upstream = serve_on(
            Router::new()
                .route("/mcp", post(team_machine))
                .with_state(Gate::new(&public, &team).unwrap()),
        )
        .await;
        frame::team_add(&db, &team, &format!("Team {n}"), &upstream)
            .await
            .unwrap();
        let person = format!("person{n}");
        frame::person_add(&db, &person, &format!("Person {n}"), &team, "owner")
            .await
            .unwrap();
        for a in 0..agents {
            tokens.push(
                frame::agent_add(&db, &team, &format!("agent{a}"), "", &person, "claude-code")
                    .await
                    .unwrap(),
            );
        }
    }
    println!("=== {teams} workspaces, {agents} agents in each ({} agents), {rounds} calls of each agent, one gateway ===", tokens.len());
    println!(
        "made in {:.1} s ({:.0} ms for one workspace with its agents)",
        t.elapsed().as_secs_f64(),
        t.elapsed().as_secs_f64() * 1000.0 / teams as f64
    );

    let rules = Rules {
        connected: Duration::from_secs(60),
        window: Duration::from_secs(30),
        per_hour: 20,
        retries: vec![],
        hold: Duration::from_secs(4),
        local_minutes: 10,
        item_max: 3,
        item_again: Duration::from_secs(60),
        allow_loopback: true,
    };
    let signer = Signer::from_file(&keys.path().join("door.pk8")).unwrap();
    let gw = serve_on(serve::router(
        serve::Gateway::with_signin(db.clone(), signer, None, None, rules, vec![], None).unwrap(),
    ))
    .await;
    let before = rss_mb(std::process::id());
    let call = {
        let (http, gw) = (http.clone(), gw.clone());
        move |token: String, name: &'static str, args: Value| {
            one(http.clone(), gw.clone(), token, name, args)
        }
    };

    // ---- work: each agent makes its calls one after the other, all agents at the same time
    let t = Instant::now();
    let mut tasks = Vec::new();
    for (n, token) in tokens.iter().cloned().enumerate() {
        let call = call.clone();
        let late = Duration::from_millis(ramp * n as u64 / tokens.len() as u64);
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(late).await;
            let mut out = Vec::new();
            for _ in 0..rounds {
                out.push(call(token.clone(), "echo", json!({"text": "hello"})).await);
            }
            out
        }));
    }
    let mut work = Vec::new();
    let mut failed = 0;
    for task in tasks {
        for (ms, ok) in task.await.unwrap() {
            if ok {
                work.push(ms)
            } else {
                failed += 1
            }
        }
    }
    let secs = t.elapsed().as_secs_f64();
    println!(
        "{:<38} {:>7} {:>9} {:>9} {:>9}",
        "", "count", "p50 ms", "p95 ms", "max ms"
    );
    let done = work.len();
    line("a call, all agents at work", work);
    println!(
        "work: {done} calls in {secs:.1} s, or {:.0} in a second; {failed} failed",
        done as f64 / secs
    );
    whys("work");

    // ---- waiting: each agent holds one call open, and one agent makes quick calls meanwhile
    let t = Instant::now();
    let mut waits = Vec::new();
    for (n, token) in tokens.iter().cloned().enumerate() {
        let call = call.clone();
        let late = Duration::from_millis(ramp * n as u64 / tokens.len() as u64);
        waits.push(tokio::spawn(async move {
            tokio::time::sleep(late).await;
            call(token, "wait", json!({"seconds": hold})).await
        }));
    }
    tokio::time::sleep(Duration::from_millis(2000 + ramp)).await;
    let mut quick = Vec::new();
    let mut quick_failed = 0;
    let probe = Arc::new(tokens[0].clone());
    while t.elapsed() < Duration::from_millis(hold as u64 * 1000 - 1000 + ramp) {
        let (ms, ok) = call.clone()(probe.as_ref().clone(), "echo", json!({"text": "hello"})).await;
        if ok {
            quick.push(ms)
        } else {
            quick_failed += 1
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let during = rss_mb(std::process::id());
    let mut held = 0;
    let mut dropped = 0;
    for w in waits {
        if w.await.unwrap().1 {
            held += 1
        } else {
            dropped += 1
        }
    }
    line("a quick call while all others wait", quick);
    println!("waiting: {held} calls held open for {hold} s at the same time; {dropped} dropped; {quick_failed} quick calls failed");
    whys("waiting");
    println!("memory of this process (the gateway, the stand-ins and the callers): {before:.0} MB before, {during:.0} MB while all wait");
    println!("memory of SurrealDB: {:.0} MB", rss_mb(db_pid));
    // (the log is written behind the answer: give it a moment)
    tokio::time::sleep(Duration::from_secs(2)).await;
    let logged = db
        .last("SELECT count() FROM call GROUP ALL", json!({}))
        .await;
    println!(
        "lines of the log of calls in the database: {}",
        logged
            .map(|v| v.to_string())
            .unwrap_or_else(|e| format!("not read: {e:#}"))
    );
}
