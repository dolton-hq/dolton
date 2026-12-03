//! An application of the workspace is a folder of the drive (1 Dec 2026).
//!
//! Its data are files of the team, one file for each record
//! (`/drive/team/data/<id>/<collection>/<key>.json`): each change has a version and its
//! writer, a search finds it, and the level of an agent in the application holds for it.
//! The files of its page are files of the drive too (`/drive/apps/<id>/page/…`): each
//! version has its writer, and a person puts an earlier one back. The records of before
//! (one file for a collection, inside the application) come over one time. The data stay
//! when the application goes.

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

fn no(a: &AgentSession, tool: &str, args: Value) -> String {
    let (words, refused) = a.call(tool, args);
    assert!(refused, "{tool} ran: {words}");
    words
}

/// A person sets a thing with the HTTP API: the answer as data.
fn set(base: &str, path: &str, body: Value) -> Value {
    ureq::post(&format!("{base}{path}"))
        .send_json(body)
        .unwrap()
        .into_json()
        .unwrap()
}

fn get(base: &str, path: &str) -> Value {
    ureq::get(&format!("{base}{path}"))
        .call()
        .unwrap()
        .into_json()
        .unwrap()
}

#[test]
fn the_records_of_an_application_are_files_of_the_team_with_a_version_and_a_writer() {
    let (tmp, base, h) = common::team();
    let lead = AgentSession::open(&base, "claude-code");
    let other = AgentSession::open(&base, "gtm");
    ok(&lead, "setup", json!({"make": "Notes"}));
    let id = get(&base, "/api/applications")["applications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "Notes")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let put = |a: &AgentSession, key: &str, text: &str| {
        a.call("app", json!({"tab": "Notes", "tool": "put_record", "arguments": {"collection": "notes", "key": key, "value": {"title": key, "text": text}}, "why": "a note"}))
    };

    // a record is one file of the team, and the application's own tool writes it
    let (said, refused) = put(&lead, "launch", "Step 1 is on 8 Dec.");
    assert!(!refused, "{said}");
    let file = tmp
        .path()
        .join(format!("drive/data/{id}/notes/launch.json"));
    assert!(file.is_file(), "the record is a file of the team");
    assert!(
        !tmp.path()
            .join(format!("apps/{id}/records/notes.json"))
            .exists(),
        "no file of the old way"
    );
    let path = format!("/drive/team/data/{id}/notes/launch.json");
    // each agent that the application is open to reads it as a file, and a search finds it
    assert!(
        ok(&other, "files", json!({"command": "read", "path": path}))
            .contains("Step 1 is on 8 Dec.")
    );
    assert!(ok(
        &other,
        "files",
        json!({"command": "find", "query": "8 Dec"})
    )
    .contains("launch.json"));
    // a second change: version 2, each version with its writer, and the first one is kept
    let (said, refused) = put(&other, "launch", "Step 1 is on 9 Dec.");
    assert!(!refused, "{said}");
    let history = ok(&lead, "files", json!({"command": "history", "path": path}));
    assert!(
        history.contains("version 1")
            && history.contains("version 2")
            && history.contains("claude-code")
            && history.contains("gtm"),
        "{history}"
    );
    assert!(ok(
        &lead,
        "files",
        json!({"command": "read", "path": path, "version": 1})
    )
    .contains("8 Dec"));
    // the page of the application and its tool read the same records
    let records = ok(
        &lead,
        "app",
        json!({"tab": "Notes", "tool": "records", "arguments": {"collection": "notes"}, "why": "read"}),
    );
    assert!(
        records.contains("9 Dec")
            && records.contains("\"_by\": \"claude-code\"")
            && records.contains("\"_changed_by\": \"gtm\""),
        "{records}"
    );
    // an agent writes a record as a file too: the same data, with no tool of the application
    ok(
        &other,
        "files",
        json!({"command": "write", "path": format!("/drive/team/data/{id}/notes/plan.json"), "text": "{\"title\": \"plan\", \"text\": \"Ten firms.\"}"}),
    );
    assert!(ok(&lead, "app", json!({"tab": "Notes", "tool": "records", "arguments": {"collection": "notes"}, "why": "read"})).contains("Ten firms."));

    // the level of an agent in the application holds for its data
    set(
        &base,
        "/api/applications",
        json!({"access": {"id": id, "agent": "gtm", "level": "read"}}),
    );
    let closed = no(
        &other,
        "files",
        json!({"command": "write", "path": format!("/drive/team/data/{id}/notes/plan.json"), "text": "{}", "if_version": 1}),
    );
    assert!(closed.contains("gtm cannot change it"), "{closed}");
    assert!(ok(&other, "files", json!({"command": "read", "path": path})).contains("9 Dec"));
    set(
        &base,
        "/api/applications",
        json!({"access": {"id": id, "agent": "gtm", "level": "off"}}),
    );
    assert!(
        no(&other, "files", json!({"command": "read", "path": path})).contains("cannot read it")
    );
    assert!(
        !ok(
            &other,
            "files",
            json!({"command": "find", "query": "9 Dec"})
        )
        .contains("launch.json"),
        "a closed record is not found"
    );
    // a rule on a tool of the application: an agent changes its data with that tool only
    set(
        &base,
        &format!("/api/applications/{id}/rules"),
        json!({"rules": [{"tool": "put_record", "yes": true}]}),
    );
    let past = no(
        &lead,
        "files",
        json!({"command": "write", "path": format!("/drive/team/data/{id}/notes/x.json"), "text": "{}"}),
    );
    assert!(past.contains("claude-code cannot change it"), "{past}");
    let (held, refused) = put(&lead, "x", "waits");
    assert!(
        refused && held.contains("wait for the yes of a person"),
        "{held}"
    );
    set(
        &base,
        &format!("/api/applications/{id}/rules"),
        json!({"rules": []}),
    );

    // the data stay when the application goes, and a new application with its id starts empty
    set(&base, "/api/applications", json!({"remove": id}));
    assert!(!file.exists());
    let kept: Vec<String> = std::fs::read_dir(tmp.path().join("drive/data"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        kept.len() == 1 && kept[0].starts_with(&format!("{id}-removed-")),
        "{kept:?}"
    );
    assert!(tmp
        .path()
        .join(format!("drive/data/{}/notes/launch.json", kept[0]))
        .is_file());
    ok(&lead, "setup", json!({"make": "Notes"}));
    assert!(dolton_agent::inapp::records(&h, &id, "notes")
        .unwrap()
        .is_empty());
}

#[test]
fn the_records_of_before_come_over_one_time() {
    let (tmp, base, h) = common::team();
    let lead = AgentSession::open(&base, "claude-code");
    // an application of before: made with no page (a new one starts from the starter of the kit)
    dolton_agent::applications::make(&h, "Board", "claude-code").unwrap();
    let id = get(&base, "/api/applications")["applications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "Board")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    // a workspace of before: the records of a collection are one file inside the application
    let old = tmp.path().join(format!("apps/{id}/records/items.json"));
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    std::fs::write(&old, json!({"i1": {"text": "one", "_by": "gtm", "_at": "2026-11-20T10:00:00Z"}, "i2": {"text": "two", "_by": "yara", "_changed_by": "claude-code"}}).to_string()).unwrap();
    let all = dolton_agent::inapp::records(&h, &id, "items").unwrap();
    assert!(
        all.len() == 2 && all["i1"]["text"] == "one" && all["i1"]["_by"] == "gtm",
        "{all:?}"
    );
    assert!(
        !old.exists() && old.with_extension("json.moved").is_file(),
        "the old file is kept beside"
    );
    assert!(tmp
        .path()
        .join(format!("drive/data/{id}/items/i2.json"))
        .is_file());
    // each record has the one who changed it last as the writer of its first version
    let history = ok(
        &lead,
        "files",
        json!({"command": "history", "path": format!("/drive/team/data/{id}/items")}),
    );
    assert!(
        history.contains("gtm")
            && history.contains("claude-code")
            && history.contains("kept before as a record inside the application"),
        "{history}"
    );
    // the page of before, written with no version: it becomes version 1 at the first change,
    // so that it can come back
    let page = tmp.path().join(format!("apps/{id}/page/index.html"));
    std::fs::create_dir_all(page.parent().unwrap()).unwrap();
    std::fs::write(&page, "<h1>The page of before</h1>").unwrap();
    ok(
        &lead,
        "app",
        json!({"tab": "Board", "tool": "write_file", "arguments": {"path": "index.html", "text": "<h1>New</h1>"}, "why": "a change"}),
    );
    let versions = h
        .drive
        .history(Some(&format!("/drive/apps/{id}/page/index.html")));
    assert_eq!(
        versions.iter().map(|c| c.version).collect::<Vec<_>>(),
        [1, 2],
        "{versions:?}"
    );
    assert!(ok(&lead, "files", json!({"command": "read", "path": format!("/drive/apps/{id}/page/index.html"), "version": 1})).contains("The page of before"));
    // a second read brings nothing over again
    assert_eq!(
        dolton_agent::inapp::records(&h, &id, "items")
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        h.drive
            .history(Some(&format!("/drive/team/data/{id}/items")))
            .len(),
        2
    );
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
    // an agent changes the page with the tools of the application, not as a file of the drive
    let direct = no(
        &other,
        "files",
        json!({"command": "write", "path": path, "text": "x", "if_version": 3}),
    );
    assert!(direct.contains("read only"), "{direct}");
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
    assert!(
        last["version"] == 5 && last["by"] == "gtm" && page["text"] == "<h1>Board 2</h1>",
        "{page}"
    );
}
