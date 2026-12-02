//! What an agent reaches, set on one page, and the mark on a tool that deletes. The
//! whole way: a new agent joins by the one address, the person's page sets its levels in
//! one step, and a tool that deletes runs only after the agent says that its person
//! said yes. The stand-in product keeps each call that reached it.

mod product;

use dolton_agent::signin::Signins;
use product::{product, sign_in, AgentSession, Shared};
use serde_json::{json, Value};

fn team() -> (tempfile::TempDir, String, Shared) {
    let p = product();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Lakeside", "person": "pat",
            "people": [{"id": "pat", "name": "Pat Lake"}],
            "agents": [{"name": "builder", "role": ""}],
            "tabs": [{"id": "t2", "title": "Tracker", "connector": connector}],
        })
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let signins = Signins::with(&dir, Some("k"), true).unwrap();
    sign_in(&signins, &p, "t2", "pat", "");
    let mut h = dolton_agent::http::Http::new(&dir);
    h.signins = Some(signins);
    let base = dolton_agent::http::serve(0, h).unwrap();
    dolton_agent::service::write_service_file(&dir, &base).unwrap();
    (tmp, base, p)
}

fn reached(p: &Shared, tool: &str) -> usize {
    p.lock()
        .unwrap()
        .calls
        .iter()
        .filter(|c| c.0 == "tools/call" && c.1 == tool)
        .count()
}

fn post(base: &str, path: &str, body: Value) -> (u16, Value) {
    let (status, r) = match ureq::post(&format!("{base}{path}")).send_json(body) {
        Ok(r) => (r.status(), r),
        Err(ureq::Error::Status(code, r)) => (code, r),
        Err(e) => panic!("{e}"),
    };
    (status, r.into_json().unwrap_or(Value::Null))
}

#[test]
fn a_new_agent_joins_with_read_only_access_and_the_person_sets_its_levels_in_one_step() {
    let (_tmp, base, p) = team();
    // a new agent joins by the one address of the team
    let new = AgentSession::open(&base, "codex");
    assert!(
        new.start
            .contains("You have read only access in Tracker until your person chooses"),
        "{}",
        new.start
    );
    // it reads, and it cannot change
    let (list, refused) = new.call(
        "app",
        json!({"tab": "Tracker", "tool": "list_meetings", "why": "the meetings of the week"}),
    );
    assert!(!refused, "{list}");
    let (no, refused) = new.call("app", json!({"tab": "Tracker", "tool": "save_issue", "arguments": {"title": "x"}, "why": "a new issue"}));
    assert!(
        refused && no.contains("your level in \"Tracker\" is Read"),
        "{no}"
    );
    assert_eq!(reached(&p, "save_issue"), 0);

    // the page of the agent: each application with its level
    let v: Value = ureq::get(&format!("{base}/api/agents/codex/access"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(v["applications"][0]["title"], "Tracker", "{v}");
    assert_eq!(v["applications"][0]["level"], "read", "{v}");
    assert!(v["chosen"].is_null(), "{v}");

    // a wrong line changes nothing
    let (code, _) = post(
        &base,
        "/api/agents/codex/access",
        json!({"levels": {"t2": "write", "t9": "read"}}),
    );
    assert_eq!(code, 404);
    let (code, _) = post(
        &base,
        "/api/agents/codex/access",
        json!({"levels": {"t2": "all"}}),
    );
    assert_eq!(code, 400);
    let v: Value = ureq::get(&format!("{base}/api/agents/codex/access"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(v["applications"][0]["level"], "read", "{v}");

    // the person chooses: it holds from the next call on
    let (code, v) = post(
        &base,
        "/api/agents/codex/access",
        json!({"levels": {"t2": "write"}}),
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["applications"][0]["level"], "write", "{v}");
    assert_eq!(v["chosen"]["by"], "pat", "{v}");
    let (ok, refused) = new.call("app", json!({"tab": "Tracker", "tool": "save_issue", "arguments": {"title": "x"}, "why": "a new issue"}));
    assert!(!refused, "{ok}");
    assert_eq!(reached(&p, "save_issue"), 1);
    // the choice is in the record of the team, and the start says no more "until"
    let (record, _) = new.call(
        "agents",
        json!({"record": "team", "system": "Applications"}),
    );
    assert!(
        record.contains("pat in Applications: set what codex reaches: Tracker write"),
        "{record}"
    );
    let again = AgentSession::open(&base, "codex");
    assert!(
        !again.start.contains("until your person chooses"),
        "{}",
        again.start
    );
}

#[test]
fn a_tool_that_deletes_runs_only_after_the_person_said_yes() {
    let (_tmp, base, p) = team();
    let builder = AgentSession::open(&base, "builder");
    // the list of tools marks it
    let (tools, _) = builder.call("app", json!({"tab": "Tracker"}));
    let line = tools
        .lines()
        .find(|l| l.contains("delete_meeting"))
        .unwrap_or("");
    assert!(
        line.contains("it deletes: ask your person first"),
        "{tools}"
    );
    assert!(
        !tools
            .lines()
            .any(|l| l.contains("save_issue") && l.contains("it deletes")),
        "{tools}"
    );

    // the first call does not reach the product, and the words say what to do
    let (no, refused) = builder.call("app", json!({"tab": "Tracker", "tool": "delete_meeting", "arguments": {"id": "m1"}, "why": "a meeting that was made twice"}));
    assert!(
        refused && no.contains("Ask Pat Lake first") && no.contains("person_said_yes true"),
        "{no}"
    );
    assert_eq!(reached(&p, "delete_meeting"), 0);
    // the held call is in the record, as one that did not run
    let (record, _) = builder.call("agents", json!({"record": "team", "agent": "builder"}));
    assert!(
        record.contains("delete_meeting") && record.contains("did not run"),
        "{record}"
    );

    // after the yes of the person it runs
    let (ok, refused) = builder.call("app", json!({"tab": "Tracker", "tool": "delete_meeting", "arguments": {"id": "m1"}, "why": "a meeting that was made twice", "person_said_yes": true}));
    assert!(!refused, "{ok}");
    assert_eq!(reached(&p, "delete_meeting"), 1);
}
