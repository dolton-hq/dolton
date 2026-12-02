//! The findings of the second reader (30 Nov 2026), each as a test: a finding becomes a
//! rule. The things of the firm are plain files since the simpler model, so the findings
//! on kinds and proposals are gone with them; these are the ones on the drive.

mod common;

use common::{api, drive, team, Mcp};
use serde_json::{json, Value};

/// The history of a folder gives no change of a thing that a rule closes to the reader,
/// and Dolton gives the reader no news of it, also when the file names the reader.
#[test]
fn the_history_and_the_news_of_a_file_do_not_pass_the_rule_of_a_path() {
    let (_tmp, base, _h) = team();
    let (said, refused) = api(
        &base,
        "/api/drive/access",
        json!({"path": "/drive/team/objects/Firm", "read": ["claude-code", "gtm"], "write": ["claude-code"]}),
    );
    assert!(!refused || said.contains("rules"), "{said}");
    // the file names the agent that the folder is closed to
    let (made, refused) = drive(
        &base,
        "claude-code",
        json!({"command": "write", "path": "/drive/team/objects/Firm/northwind-pay.json", "text": "{\"name\": \"Northwind Pay\", \"owner\": \"website\"}", "why": "a reason that is the team's"}),
    );
    assert!(!refused, "{made}");
    for path in ["/drive/team/objects", "/drive/team", ""] {
        let (hist, _) = drive(
            &base,
            "website",
            json!({"command": "history", "path": path}),
        );
        assert!(
            !hist.contains("northwind") && !hist.contains("a reason that is the team's"),
            "{path}: {hist}"
        );
    }
    let (found, _) = drive(
        &base,
        "website",
        json!({"command": "find", "query": "Northwind"}),
    );
    assert!(!found.contains("northwind-pay"), "{found}");
    // who may read it reads it there
    let (hist, _) = drive(
        &base,
        "gtm",
        json!({"command": "history", "path": "/drive/team/objects"}),
    );
    assert!(
        hist.contains("northwind-pay.json") && hist.contains("a reason that is the team's"),
        "{hist}"
    );
    // no news of the file, also not of its delete
    let (gone, refused) = drive(
        &base,
        "claude-code",
        json!({"command": "delete", "path": "/drive/team/objects/Firm/northwind-pay.json", "if_version": 1}),
    );
    assert!(!refused, "{gone}");
    let (work, _) =
        Mcp::open(&base, "website", "claude-code").call("wait_for_work", json!({"timeout_s": 1}));
    assert!(work.contains("The inbox is empty"), "{work}");
}

/// A workspace that the person's app started has a key of the app. There a call to the
/// service's port that names no agent is not the person: it passes no limit. The tools
/// of an agent work as before, and the person's app, with its key, is the person.
#[test]
fn a_call_with_no_name_and_no_key_of_the_person_is_not_the_person() {
    const KEY: &str = "the key of the app";
    const HASH: &str = "cb8449205c46356f94c32b4ead2f05a8d0494875099bd9d84a3c105175fba358";
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("workspace.json"), json!({"name": "Dolton", "person": "yara", "agents": common::AGENTS.iter().map(|a| json!({"name": a, "role": ""})).collect::<Vec<_>>()}).to_string()).unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    std::fs::write(dir.join(dolton_agent::guard::PERSON_FILE), HASH).unwrap();
    let h = dolton_agent::http::Http::new(dir);
    let base = dolton_agent::http::serve(0, h).unwrap();
    dolton_agent::service::write_service_file(dir, &base).unwrap();
    let as_app = |path: &str, body: Value| -> Value {
        match ureq::post(&format!("{base}{path}"))
            .set(dolton_agent::guard::PERSON_HEADER, KEY)
            .send_json(body)
        {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r.into_json().unwrap_or(Value::Null),
            Err(e) => panic!("{e}"),
        }
    };
    // the person's app keeps the approvals in a folder that only people write
    let v = as_app(
        "/api/drive/access",
        json!({"path": "/drive/team/approved", "read": ["*"], "write": []}),
    );
    assert!(v["error"].is_null(), "{v}");
    let v = as_app(
        "/api/drive",
        json!({"command": "write", "path": "/drive/team/approved/first.md", "text": "Draft."}),
    );
    assert!(v["text"].is_string(), "{v}");
    // an agent with a shell calls the port with no name, to pass as the person
    for (path, body) in [
        (
            "/api/drive",
            json!({"command": "write", "path": "/drive/team/approved/first.md", "text": "Sent.", "if_version": 1}),
        ),
        (
            "/api/drive",
            json!({"command": "write", "path": "/drive/team/plan.md", "text": "as the person"}),
        ),
        (
            "/api/drive/access",
            json!({"path": "/drive/team/approved", "read": ["*"], "write": ["*"]}),
        ),
        ("/api/feeds", json!({"remove": "f1"})),
    ] {
        let (no, refused) = api(&base, path, body.clone());
        assert!(
            refused && (no.contains("no agent") || no.contains("for the person's Dolton app only")),
            "{path} {body}: {no}"
        );
    }
    assert!(!dir.join("drive/plan.md").exists());
    // with the name of an agent it is that agent, and the rule of the folder holds
    let (no, refused) = drive(
        &base,
        "gtm",
        json!({"command": "write", "path": "/drive/team/approved/first.md", "text": "Sent.", "if_version": 1}),
    );
    assert!(refused && no.contains("gtm cannot change it"), "{no}");
    // the tools of an agent work as before, by MCP
    let gtm = Mcp::open(&base, "gtm", "grok-bot");
    let (ok, refused) = gtm.call(
        "files",
        json!({"command": "read", "path": "/drive/team/approved/first.md"}),
    );
    assert!(!refused && ok.contains("Draft."), "{ok}");
    // the page for a new agent needs no key
    assert!(ureq::get(&format!("{base}/prompt"))
        .call()
        .unwrap()
        .into_string()
        .unwrap()
        .contains("Guide version"));
    // the person's app, with its key, is the person
    let v = as_app(
        "/api/drive",
        json!({"command": "write", "path": "/drive/team/approved/first.md", "text": "Approved by Yara.", "if_version": 1}),
    );
    assert_eq!(
        v["text"], "Wrote /drive/team/approved/first.md, version 2.",
        "{v}"
    );
}
