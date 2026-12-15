//! The page of an application of the workspace has versions (1 Dec 2026): each one has
//! its writer, and a person puts an earlier one back.

mod common;
mod product;

use common::api;
use product::AgentSession;
use serde_json::{json, Value};

fn ok(a: &AgentSession, tool: &str, args: Value) -> String {
    let (words, refused) = a.call(tool, args);
    assert!(!refused, "{tool}: {words}");
    words
}

fn get(base: &str, path: &str) -> Value {
    ureq::get(&format!("{base}{path}"))
        .call()
        .unwrap()
        .into_json()
        .unwrap()
}

#[test]
fn each_version_of_a_page_has_its_writer_and_a_person_puts_one_back() {
    let (_tmp, base, h) = common::team();
    let lead = AgentSession::open(&base, "claude-code");
    let other = AgentSession::open(&base, "gtm");
    ok(&lead, "setup", json!({"make": "Board"}));
    let id = get(&base, "/api/applications")["applications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "Board")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let write = |a: &AgentSession, text: &str| {
        ok(
            a,
            "app",
            json!({"tab": "Board", "tool": "write_file", "arguments": {"path": "index.html", "text": text}, "why": "the page"}),
        )
    };
    write(&lead, "<h1>Board</h1>");
    write(&other, "<h1>Board, broken");
    let path = format!("/drive/apps/{id}/page/index.html");
    let page = get(&base, &format!("/api/drive?path={path}"));
    let versions: Vec<(u64, String)> = page["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["version"].as_u64().unwrap(),
                c["by"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        versions,
        [
            (1, "claude-code".to_string()),
            (2, "claude-code".to_string()),
            (3, "gtm".to_string())
        ],
        "version 1 is the starter of the kit, of the agent that made the application: {page}"
    );
    // a person puts the version of the first agent back: it is version 4, and the page that
    // people open has it
    let (said, refused) = api(
        &base,
        "/api/drive",
        json!({"command": "restore", "path": path, "version": 2}),
    );
    assert!(!refused && said.contains("as version 4"), "{said}");
    assert_eq!(
        String::from_utf8(dolton_agent::inapp::read_file(&h, &id, "page", "index.html").unwrap())
            .unwrap(),
        "<h1>Board</h1>"
    );
    // a draft that is published: a new version, of the agent that made the draft
    ok(
        &other,
        "app",
        json!({"tab": "Board", "tool": "start_draft", "arguments": {}, "why": "a change"}),
    );
    ok(
        &other,
        "app",
        json!({"tab": "Board", "tool": "write_file", "arguments": {"part": "draft", "path": "index.html", "text": "<h1>Board 2</h1>"}, "why": "a change"}),
    );
    ok(
        &other,
        "app",
        json!({"tab": "Board", "tool": "publish_draft", "arguments": {}, "why": "a change"}),
    );
    let page = get(&base, &format!("/api/drive?path={path}"));
    let last = page["history"].as_array().unwrap().last().unwrap().clone();
    assert!(last["version"] == 5 && last["by"] == "gtm", "{page}");
    assert_eq!(
        String::from_utf8(dolton_agent::inapp::read_file(&h, &id, "page", "index.html").unwrap())
            .unwrap(),
        "<h1>Board 2</h1>"
    );
}
