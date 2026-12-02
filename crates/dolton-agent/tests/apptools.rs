//! One agent builds an application in the workspace and declares its tools; a second
//! agent of another program uses the application by those tools, with no word of the
//! first agent. A tool that removes a record is marked as one that deletes.

mod product;

use dolton_agent::http::Http;
use product::AgentSession;
use serde_json::json;

fn team() -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        json!({"name": "Lakeside", "person": "dana"}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(tmp.path().join(".dolton-agent")).unwrap();
    let base = dolton_agent::http::serve(0, Http::new(tmp.path())).unwrap();
    dolton_agent::service::write_service_file(tmp.path(), &base).unwrap();
    (tmp, base)
}

fn ok(a: &AgentSession, tool: &str, args: serde_json::Value) -> String {
    let (words, refused) = a.call(tool, args);
    assert!(!refused, "{tool}: {words}");
    words
}

#[test]
fn an_agent_builds_an_application_and_a_second_agent_uses_its_tools() {
    let (_tmp, base) = team();
    let builder = AgentSession::open(&base, "builder");
    ok(&builder, "setup", json!({"make": "Cases"}));
    // the list of tools says how an application declares tools of its own
    let tools = ok(&builder, "app", json!({"tab": "Cases"}));
    assert!(
        tools.contains("can declare tools of its own") && tools.contains("tools.json"),
        "{tools}"
    );
    let declared = json!([
        {"name": "open_case", "description": "Open a case for a customer", "does": "put_record", "collection": "cases",
         "input": {"customer": {"type": "string"}, "amount": {"type": "number"}}, "required": ["customer"],
         "key": "{new_id}", "value": {"customer": "{customer}", "amount": "{amount}", "state": "open", "note": "opened by {agent}"}},
        {"name": "open_cases", "description": "The cases that are open", "does": "records", "collection": "cases", "where": {"state": "open"}},
        {"name": "close_case", "description": "Close a case", "does": "update_record", "collection": "cases",
         "input": {"id": {"type": "string"}, "outcome": {"type": "string"}}, "required": ["id"],
         "key": "{id}", "value": {"state": "closed", "outcome": "{outcome}"}},
        {"name": "drop_case", "description": "Remove a case that was opened by mistake", "does": "remove_record", "collection": "cases",
         "input": {"id": {"type": "string"}}, "required": ["id"], "key": "{id}"},
        // a tool with the name of a built-in tool, and one with an act that is not known, are left out
        {"name": "write_file", "does": "put_record", "collection": "cases"},
        {"name": "run_code", "does": "shell", "collection": "cases"},
    ]);
    ok(
        &builder,
        "app",
        json!({"tab": "Cases", "tool": "write_file", "arguments": {"part": "page", "path": "tools.json", "text": declared.to_string()}, "why": "the tools of the application"}),
    );

    // the second agent: it reads the tools of the application, and works by them
    let desk = AgentSession::open(&base, "desk");
    let tools = ok(&desk, "app", json!({"tab": "Cases"}));
    assert!(tools.contains("This application declares tools of its own (open_case, open_cases, close_case, drop_case)"), "{tools}");
    assert!(
        tools.contains("- open_cases (only reads): The cases that are open"),
        "{tools}"
    );
    assert!(
        tools
            .lines()
            .any(|l| l.starts_with("- drop_case (it deletes")),
        "{tools}"
    );
    assert!(!tools.contains("run_code"), "{tools}");

    let (no, refused) = desk.call("app", json!({"tab": "Cases", "tool": "open_case", "arguments": {"amount": 40}, "why": "a new case"}));
    assert!(refused && no.contains("open_case needs customer"), "{no}");
    ok(
        &desk,
        "app",
        json!({"tab": "Cases", "tool": "open_case", "arguments": {"customer": "Gulf Haul", "amount": 40}, "why": "a refund request"}),
    );
    ok(
        &desk,
        "app",
        json!({"tab": "Cases", "tool": "open_case", "arguments": {"customer": "North Pier"}, "why": "a refund request"}),
    );
    let open = ok(
        &desk,
        "app",
        json!({"tab": "Cases", "tool": "open_cases", "why": "what is open"}),
    );
    let cases: serde_json::Value = serde_json::from_str(&open).unwrap();
    assert_eq!(cases.as_object().unwrap().len(), 2, "{open}");
    let (id, gulf) = cases
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, c)| c["customer"] == "Gulf Haul")
        .unwrap();
    // a number stays a number, and the agent is in the text
    assert_eq!(gulf["amount"], 40, "{open}");
    assert_eq!(gulf["note"], "opened by desk", "{open}");

    // close one: the fields of the tool go over the record, and the rest stays
    ok(
        &desk,
        "app",
        json!({"tab": "Cases", "tool": "close_case", "arguments": {"id": id, "outcome": "refunded"}, "why": "the refund went out"}),
    );
    let open = ok(
        &desk,
        "app",
        json!({"tab": "Cases", "tool": "open_cases", "why": "what is open"}),
    );
    assert!(
        !open.contains("Gulf Haul") && open.contains("North Pier"),
        "{open}"
    );
    let all = ok(
        &builder,
        "app",
        json!({"tab": "Cases", "tool": "records", "arguments": {"collection": "cases"}, "why": "a check"}),
    );
    assert!(
        all.contains("\"outcome\": \"refunded\"") && all.contains("\"customer\": \"Gulf Haul\""),
        "{all}"
    );
    let (no, refused) = desk.call(
        "app",
        json!({"tab": "Cases", "tool": "close_case", "arguments": {"id": "nothing"}, "why": "x"}),
    );
    assert!(refused && no.contains("has no record"), "{no}");

    // the tool that removes a record waits for the yes of the person
    let (no, refused) = desk.call(
        "app",
        json!({"tab": "Cases", "tool": "drop_case", "arguments": {"id": id}, "why": "a mistake"}),
    );
    assert!(refused && no.contains("person_said_yes true"), "{no}");
    ok(
        &desk,
        "app",
        json!({"tab": "Cases", "tool": "drop_case", "arguments": {"id": id}, "why": "a mistake", "person_said_yes": true}),
    );
    let all = ok(
        &builder,
        "app",
        json!({"tab": "Cases", "tool": "records", "arguments": {"collection": "cases"}, "why": "a check"}),
    );
    assert!(!all.contains("Gulf Haul"), "{all}");

    // the application is a folder of the drive too: its tools and its records are read there
    let files = ok(
        &desk,
        "files",
        json!({"command": "read", "path": "/drive/apps"}),
    );
    assert!(files.contains("\"Cases\""), "{files}");
}
