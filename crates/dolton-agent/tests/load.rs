//! The load test of one team (V2): many agents on one service at the same time. It
//! measures the time of each kind of call, the writes that were lost, and the memory of
//! the process. It is not run with the other tests:
//!
//! ```bash
//! cargo test --release -p dolton-agent --test load -- --ignored --nocapture
//! AGENTS=80 ROUNDS=10 cargo test --release -p dolton-agent --test load -- --ignored --nocapture
//! ```

mod product;

use dolton_agent::http::Http;
use product::AgentSession;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn rss_mb() -> f64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok();
    out.and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map_or(0.0, |kb| kb / 1024.0)
}

type Times = Arc<Mutex<BTreeMap<&'static str, Vec<Duration>>>>;

fn timed(
    times: &Times,
    kind: &'static str,
    a: &AgentSession,
    tool: &str,
    args: serde_json::Value,
) -> (String, bool) {
    let began = Instant::now();
    let r = a.call(tool, args);
    times
        .lock()
        .unwrap()
        .entry(kind)
        .or_default()
        .push(began.elapsed());
    r
}

#[test]
#[ignore]
fn many_agents_on_one_team() {
    let agents: usize = std::env::var("AGENTS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(80);
    let rounds: usize = std::env::var("ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10);
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        json!({"name": "Load", "person": "dana"}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(tmp.path().join(".dolton-agent")).unwrap();
    let base = dolton_agent::http::serve(0, Http::new(tmp.path())).unwrap();
    dolton_agent::service::write_service_file(tmp.path(), &base).unwrap();
    let before = rss_mb();
    let times: Times = Arc::default();
    let refused: Arc<Mutex<BTreeMap<String, usize>>> = Arc::default();
    let began = Instant::now();

    // each agent joins: its start text, and its card
    let mut joins = Vec::new();
    for n in 0..agents {
        let (base, times) = (base.clone(), times.clone());
        joins.push(std::thread::spawn(move || {
            let t = Instant::now();
            let a = AgentSession::open(&base, &format!("agent-{n}"));
            times.lock().unwrap().entry("join (start text)").or_default().push(t.elapsed());
            timed(&times, "set card", &a, "agents", json!({"card": format!("I am agent {n} of the load test. I answer what agent {} asks.", (n + 1) % 80)}));
            a
        }));
    }
    let sessions: Vec<AgentSession> = joins.into_iter().map(|j| j.join().unwrap()).collect();
    let start_chars = AgentSession::open(&base, "agent-0").start.chars().count();
    let joined = began.elapsed();

    // the work: each agent, at the same time, for some rounds
    let mut work = Vec::new();
    for (n, a) in sessions.into_iter().enumerate() {
        let (times, refused) = (times.clone(), refused.clone());
        work.push(std::thread::spawn(move || {
            let count = |words: &str| {
                let key: String = words.split(|c: char| c.is_ascii_digit()).next().unwrap_or("").chars().take(60).collect();
                *refused.lock().unwrap().entry(key).or_default() += 1;
            };
            let own = format!("/drive/team/agents/agent-{n}.md");
            let mut version = 0u64;
            for r in 0..rounds {
                // a line in one file that every agent writes to
                let (w, no) = timed(&times, "files append (one shared file)", &a, "files", json!({"command": "append", "path": "/drive/team/log.md", "text": format!("agent-{n} round {r}")}));
                if no { count(&w); }
                // its own file, with the version that it read
                let mut args = json!({"command": "write", "path": own, "text": format!("round {r}\n")});
                if version > 0 { args["if_version"] = json!(version); }
                let (w, no) = timed(&times, "files write (own file)", &a, "files", args);
                if no { count(&w); } else { version += 1; }
                timed(&times, "files read", &a, "files", json!({"command": "read", "path": "/drive/team/log.md", "from_line": 1}));
                // a message to the next agent, and the messages for this one
                let (w, no) = timed(&times, "message", &a, "message", json!({"to": format!("agent-{}", (n + 1) % agents), "text": format!("Round {r}: what is your number?")}));
                if no { count(&w); }
                let (work, _) = timed(&times, "wait_for_work", &a, "wait_for_work", json!({"timeout_s": 1, "max_items": 3}));
                // an answer for each message of this round that names its writer
                for from in work.split("A message for you from ").skip(1).filter_map(|p| p.split([' ', ':']).next()).filter(|t| t.starts_with("agent-")).take(1) {
                    timed(&times, "answer (a message)", &a, "message", json!({"to": from, "text": format!("I am {n}.")}));
                }
                if r % 3 == 0 {
                    timed(&times, "agents (the roster)", &a, "agents", json!({}));
                    timed(&times, "record (of one agent)", &a, "agents", json!({"record": "team", "agent": format!("agent-{n}"), "day": "today"}));
                }
            }
        }));
    }
    for w in work {
        w.join().unwrap();
    }
    let total = began.elapsed();

    // the writes that were lost: each line of each agent must be in the shared file
    let log = std::fs::read_to_string(tmp.path().join("drive/log.md")).unwrap_or_default();
    let mut lost = 0;
    for n in 0..agents {
        for r in 0..rounds {
            if !log.lines().any(|l| l == format!("agent-{n} round {r}")) {
                lost += 1;
            }
        }
    }
    let history = std::fs::read_to_string(tmp.path().join(".dolton-agent/drive/history.jsonl"))
        .unwrap_or_default()
        .lines()
        .count();

    println!("\n=== {agents} agents, {rounds} rounds, one team, one process ===");
    println!(
        "all joined in {:.1} s; all work in {:.1} s",
        joined.as_secs_f64(),
        total.as_secs_f64()
    );
    println!("the start text of an agent: {start_chars} characters");
    println!(
        "memory of the process: {before:.0} MB before, {:.0} MB after",
        rss_mb()
    );
    println!(
        "lines lost in the shared file: {lost} of {}; lines of drive history: {history}",
        agents * rounds
    );
    println!(
        "{:<34} {:>7} {:>9} {:>9} {:>9}",
        "call", "count", "p50 ms", "p95 ms", "max ms"
    );
    let mut all_calls = 0;
    for (kind, list) in times.lock().unwrap().iter_mut() {
        list.sort();
        all_calls += list.len();
        let at = |q: f64| {
            list[((list.len() as f64 * q) as usize).min(list.len() - 1)].as_secs_f64() * 1000.0
        };
        println!(
            "{kind:<34} {:>7} {:>9.1} {:>9.1} {:>9.1}",
            list.len(),
            at(0.5),
            at(0.95),
            at(1.0)
        );
    }
    println!(
        "calls: {all_calls}, or {:.0} in a second",
        all_calls as f64 / total.as_secs_f64()
    );
    let refused = refused.lock().unwrap();
    if !refused.is_empty() {
        println!("refused:");
        for (words, n) in refused.iter() {
            println!("  {n} x {words}");
        }
    }
    assert_eq!(lost, 0, "a write was lost");
}
