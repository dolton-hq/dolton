//! Each application has its own tools. The tools of an issue tracker are not the tools
//! of a meeting recorder, and neither are the tools of an application that lives in the
//! workspace. An agent asks one application for its tools (the tool `app` with `tab`)
//! and gets these and no other; a tool of one application does not run in another.

mod product;

use dolton_agent::http::Http;
use dolton_agent::signin::Signins;
use product::{product, sign_in, AgentSession};
use serde_json::{json, Value};

fn tool(name: &str, about: &str, reads: bool, input: Value) -> Value {
    json!({"name": name, "description": about, "inputSchema": {"type": "object", "properties": input}, "annotations": {"readOnlyHint": reads}})
}

#[test]
fn each_application_gives_an_agent_its_own_tools() {
    // two products, each with the MCP server of its own
    let (tracker, recorder) = (product(), product());
    tracker.lock().unwrap().tools = Some(vec![
        tool(
            "list_issues",
            "The issues of a team",
            true,
            json!({"team": {"type": "string"}}),
        ),
        tool(
            "save_issue",
            "Make an issue or change one",
            false,
            json!({"title": {"type": "string"}}),
        ),
        tool("list_cycles", "The cycles of a team", true, json!({})),
    ]);
    recorder.lock().unwrap().tools = Some(vec![
        tool(
            "list_meetings",
            "The meetings of a time range",
            true,
            json!({"from": {"type": "string"}}),
        ),
        tool(
            "get_transcript",
            "The words of one meeting",
            true,
            json!({"meeting": {"type": "string"}}),
        ),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Lakeside", "person": "pat", "agents": [{"name": "desk", "role": ""}],
            "tabs": [
                {"id": "t1", "title": "Linear", "connector": format!("{}/mcp", tracker.lock().unwrap().base)},
                {"id": "t2", "title": "Granola", "connector": format!("{}/mcp", recorder.lock().unwrap().base)},
            ]})
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let signins = Signins::with(&dir, Some("k"), true).unwrap();
    sign_in(&signins, &tracker, "t1", "pat", "");
    sign_in(&signins, &recorder, "t2", "pat", "");
    let mut h = Http::new(&dir);
    h.signins = Some(signins);
    let base = dolton_agent::http::serve(0, h.clone()).unwrap();
    dolton_agent::service::write_service_file(&dir, &base).unwrap();
    // the person lets the agent act in both
    for tab in ["t1", "t2"] {
        ureq::post(&format!("{base}/api/agents/desk/access"))
            .send_json(json!({"levels": {tab: "write"}}))
            .unwrap();
    }
    let desk = AgentSession::open(&base, "desk");
    // and one application that lives in the workspace
    let (made, refused) = desk.call("setup", json!({"make": "Notes"}));
    assert!(!refused, "{made}");

    // the start text names the three applications, and the one tool that reaches each
    assert!(
        desk.start.contains("The applications of the team: Linear")
            && desk.start.contains("Granola")
            && desk
                .start
                .contains("app with tab (its name) lists its tools"),
        "{}",
        desk.start
    );
    // the list of an agent's own tools does not change with the applications: one tool, app
    let names = |tools: &str| -> Vec<String> {
        tools
            .lines()
            .filter_map(|l| l.strip_prefix("- "))
            .map(|l| l.split([' ', ':']).next().unwrap().to_string())
            .collect()
    };

    let (linear, refused) = desk.call("app", json!({"tab": "Linear"}));
    assert!(!refused, "{linear}");
    assert_eq!(
        names(&linear),
        ["list_issues", "save_issue", "list_cycles"],
        "{linear}"
    );
    assert!(
        linear.contains("- list_issues (only reads): The issues of a team")
            && linear.contains("\"team\""),
        "{linear}"
    );
    let (granola, refused) = desk.call("app", json!({"tab": "Granola"}));
    assert!(!refused, "{granola}");
    assert_eq!(
        names(&granola),
        ["list_meetings", "get_transcript"],
        "{granola}"
    );
    assert!(
        granola.contains("- get_transcript (only reads): The words of one meeting")
            && granola.contains("\"meeting\""),
        "{granola}"
    );
    let (notes, refused) = desk.call("app", json!({"tab": "Notes"}));
    assert!(!refused, "{notes}");
    let own = names(&notes);
    assert!(
        own.contains(&"put_record".to_string())
            && own.contains(&"write_file".to_string())
            && own.contains(&"start_draft".to_string()),
        "{notes}"
    );
    // no tool of one application is in the list of another
    for (list, others) in [
        (&linear, ["list_meetings", "get_transcript", "put_record"]),
        (&granola, ["list_issues", "save_issue", "put_record"]),
        (&notes, ["list_issues", "list_meetings", "get_transcript"]),
    ] {
        for other in others {
            assert!(
                !names(list).contains(&other.to_string()),
                "{other} is in the wrong list:\n{list}"
            );
        }
    }
    // the same by the name of the application in other letters, and by its id
    assert_eq!(
        names(&desk.call("app", json!({"tab": "granola"})).0),
        ["list_meetings", "get_transcript"]
    );
    assert_eq!(
        names(&desk.call("app", json!({"tab": "t1"})).0),
        ["list_issues", "save_issue", "list_cycles"]
    );

    // a call runs in the application that has the tool, under its own sign-in
    let (out, refused) = desk.call("app", json!({"tab": "Granola", "tool": "get_transcript", "arguments": {"meeting": "m1"}, "why": "the notes of the call"}));
    assert!(!refused, "{out}");
    let (out, refused) = desk.call("app", json!({"tab": "Linear", "tool": "save_issue", "arguments": {"title": "Send the pilot plan"}, "why": "the next step of the call"}));
    assert!(!refused, "{out}");
    // a tool of one application does not run in another: nothing reaches the product
    for (tab, tool) in [
        ("Linear", "get_transcript"),
        ("Granola", "save_issue"),
        ("Granola", "put_record"),
        ("Notes", "list_issues"),
        ("Linear", "write_file"),
    ] {
        let (no, refused) = desk.call("app", json!({"tab": tab, "tool": tool, "arguments": {}, "why": "a tool of another application"}));
        assert!(refused && no.contains("no tool"), "{tool} in {tab}: {no}");
    }
    let called = |p: &product::Shared| -> Vec<String> {
        p.lock()
            .unwrap()
            .calls
            .iter()
            .filter(|c| c.0 == "tools/call")
            .map(|c| c.1.clone())
            .collect()
    };
    assert_eq!(called(&tracker), ["save_issue"]);
    assert_eq!(called(&recorder), ["get_transcript"]);
    // each list came from the server of its own product
    for p in [&tracker, &recorder] {
        assert!(p.lock().unwrap().calls.iter().any(|c| c.0 == "tools/list"));
    }

    // a product changes its tools: the agent gets the new list, and the other application is as it was
    recorder.lock().unwrap().tools.as_mut().unwrap().push(tool(
        "list_folders",
        "The folders of the notes",
        true,
        json!({}),
    ));
    let again = desk.call("app", json!({"tab": "Granola"})).0;
    let fresh = AgentSession::open(&base, "desk")
        .call("app", json!({"tab": "Granola"}))
        .0;
    assert_eq!(
        names(&desk.call("app", json!({"tab": "Linear"})).0),
        ["list_issues", "save_issue", "list_cycles"]
    );
    assert_eq!(
        names(&again),
        ["list_meetings", "get_transcript", "list_folders"],
        "the list is read from the product at each ask"
    );
    assert_eq!(names(&fresh), names(&again));
    // the record names the application of each call
    let record: Value = ureq::get(&format!("{base}/api/record?agent=desk"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    let by_system = &record["by_system"];
    assert!(
        by_system["Linear"].as_u64().unwrap() >= 1 && by_system["Granola"].as_u64().unwrap() >= 1,
        "{record}"
    );
}
