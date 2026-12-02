//! A team for a walk of the flows of a connected product in a test copy of the Dolton
//! app (`QA.md`, step 2): the other side is real. It starts the stand-in product
//! (`product`) and the service of a team in the folder `WALK_DIR`, signs the person in,
//! and lets two agents work: they make items, one call is refused by the product. Then it
//! serves until the file `WALK_DIR/stop` is there. The app of the test copy finds the
//! service by the folder (`dolton-local-team.json`). All of its data is made up.
//!
//!   WALK_DIR=<an empty folder> cargo test -p dolton-agent --test walk -- --ignored

mod product;

use dolton_agent::signin::Signins;
use product::{product, sign_in, AgentSession};
use serde_json::{json, Value};

#[test]
#[ignore = "serves a team for a walk in a test copy: WALK_DIR"]
fn a_team_with_a_stand_in_product_for_a_walk() {
    let dir =
        std::path::PathBuf::from(std::env::var("WALK_DIR").expect("WALK_DIR: an empty folder"));
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let p = product();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Lakeside", "person": "pat",
            "agents": [
                {"name": "claude-code", "role": "", "program": "claude-code", "started": "2026-11-18T08:00:00Z"},
                {"name": "codex", "role": "", "program": "codex", "started": "2026-11-18T08:00:00Z"},
            ],
            "tabs": [{"id": "t1", "title": "Tracker", "kind": "site", "url": "http://127.0.0.1:1/", "connector": connector}],
        })
        .to_string(),
    )
    .unwrap();
    let signins = Signins::with(&dir, None, true).unwrap();
    sign_in(&signins, &p, "t1", "pat", "pat");
    let mut h = dolton_agent::http::Http::new(&dir);
    h.signins = Some(signins);
    let asks = h.inbox.asks.clone();
    let ask = |to: &str, words: &str| -> String {
        asks.open("pat", words, to, &json!({})).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let total = ask(
        "claude-code",
        "The price review found a wrong total on the quote page. File it in Tracker.",
    );
    let october = ask(
        "codex",
        "Move the open faults of October to the new cycle in Tracker, and close cycle 12.",
    );
    let base = dolton_agent::http::serve(0, h).unwrap();
    dolton_agent::service::write_service_file(&dir, &base).unwrap();

    let call = |s: &AgentSession, tool: &str, title: &str, task: &str| {
        s.call(
            "app",
            json!({"tab": "Tracker", "tool": tool, "arguments": {"title": title}, "why": "My person asked for it", "task": task}),
        )
    };
    let say = |agent: &str, thread: &str, text: &str| {
        let answer: Value = ureq::post(&format!("{base}/api/talk/say"))
            .send_json(json!({"agent": agent, "thread": thread, "text": text, "waits": false}))
            .unwrap()
            .into_json()
            .unwrap();
        assert!(answer["error"].is_null(), "{answer}");
    };
    // one item for one conversation
    let claude = AgentSession::open(&base, "claude-code");
    assert!(
        !call(
            &claude,
            "save_issue",
            "The total of the quote page is wrong",
            &total
        )
        .1
    );
    say(
        "claude-code",
        &total,
        "Filed: one issue for the wrong total.",
    );
    // ten items and one refusal of the product for another
    let codex = AgentSession::open(&base, "codex");
    for n in 1..=10 {
        assert!(
            !call(
                &codex,
                "save_issue",
                &format!("Fault {n} of October"),
                &october
            )
            .1
        );
    }
    call(&codex, "close_cycle", "", &october);
    say(
        "codex",
        &october,
        "Moved the ten faults. Cycle 12 did not close: its owner locked it.",
    );
    // and one for no conversation
    assert!(!call(&codex, "save_issue", "A fault that I found on the way", "").1);

    println!("The service: {base}");
    while !dir.join("stop").exists() {
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}
