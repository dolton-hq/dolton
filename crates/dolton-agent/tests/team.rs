//! A team on its own machine (`dolton-agent team`): the people of the team and its
//! agents come in through the public port only, each with a pass of the gateway. Each
//! teammate is known under their own id; the agents read texts and tools for an agent
//! that works from its own computer. The hosted team is a setting of the whole process,
//! so these tests have a test binary of their own.

use dolton_agent::http::{self, Http};
use dolton_agent::{hosted, pass};
use serde_json::{json, Value};

fn call(req: ureq::Request, body: Option<Value>) -> (u16, Value, Option<String>) {
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    let (status, r) = match resp {
        Ok(r) => (r.status(), r),
        Err(ureq::Error::Status(code, r)) => (code, r),
        Err(e) => panic!("{e}"),
    };
    let session = r.header("mcp-session-id").map(str::to_string);
    let text = r.into_string().unwrap_or_default();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
        session,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn each_teammate_acts_under_their_own_name_and_an_agent_reads_texts_for_its_own_computer() {
    hosted::set(hosted::Hosted {
        team: "acme".into(),
        url: "https://acme.dolton.test".into(),
        work: None,
    });
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().to_path_buf();
    std::fs::write(
        ws.join("workspace.json"),
        json!({"name": "Acme", "person": "yara", "agents": [{"name": "finance", "role": "Finance", "started": "2026-11-16T10:00:00Z"}], "tabs": []}).to_string(),
    )
    .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let door = pass::keygen(keys.path()).unwrap();
    let key = keys.path().join("door.pk8");
    let gate = pass::Gate::new(&door, "acme").unwrap();
    let ws2 = ws.clone();
    let open = tokio::task::spawn_blocking(move || {
        http::serve_public("127.0.0.1:0", Http::new(&ws2), gate).unwrap()
    })
    .await
    .unwrap();
    // the service's own port on this machine, as `dolton-agent team` has it: the sessions of the door reach it
    let ws3 = ws.clone();
    tokio::task::spawn_blocking(move || {
        let inner = http::serve(0, Http::new(&ws3)).unwrap();
        dolton_agent::service::write_service_file(&ws3, &inner).unwrap();
    })
    .await
    .unwrap();
    let a = ureq::AgentBuilder::new().redirects(0).build();
    tokio::task::spawn_blocking(move || {
        let person = |id: &str, name: &str| pass::make(&key, "acme", "person", id, "", name, 5).unwrap();
        let (yara, maya) = (person("yara", "Yara Tan"), person("maya", "Maya Lee"));

        // the host's check needs no pass, and says nothing of the team
        assert_eq!(a.get(&format!("{open}/health")).call().unwrap().into_string().unwrap(), "ok");
        assert_eq!(call(a.get(&format!("{open}/health.json")), None).0, 401, "only /health");

        // what the person's app reads: the reader, the owner, and the team's address in
        // place of this machine's folder
        let (code, view, _) = call(a.get(&format!("{open}/api/workspace")).set(pass::HEADER, &maya), None);
        assert_eq!(code, 200, "{view}");
        assert_eq!((view["person"].as_str(), view["personName"].as_str(), view["owner"].as_str()), (Some("maya"), Some("Maya Lee"), Some("yara")));
        assert_eq!(view["hosted"]["url"], "https://acme.dolton.test");
        assert_eq!(view["hosted"]["mcp"], "https://acme.dolton.test/mcp");
        assert!(view.get("dir").is_none(), "no folder of this machine: {view}");
        assert_eq!(call(a.get(&format!("{open}/api/workspace")).set(pass::HEADER, &yara), None).1["person"], "yara");
        // the address with no path leads to the page; an address that the service does not
        // know says so
        assert_eq!(call(a.get(&format!("{open}/")).set(pass::HEADER, &yara), None).0, 303);
        assert_eq!(call(a.get(&format!("{open}/no-such-page")).set(pass::HEADER, &yara), None).0, 404);

        // the team keeps Maya as one of its people, once, with her name
        let file: Value = serde_json::from_slice(&std::fs::read(ws.join("workspace.json")).unwrap()).unwrap();
        assert_eq!(file["people"], json!([{"id": "maya", "name": "Maya Lee"}]), "{file}");

        // Maya's message waits for an agent, as the owner's would; an agent's answer waits for the people
        let people = dolton_agent::workspace::Workspace::load(&ws).unwrap().people();
        let comment = json!({"id": "c1", "author": "maya", "to": "", "status": "open", "body": "Add a deal size column", "replies": []});
        assert_eq!(dolton_agent::inbox::waits_for(&comment, &people, true).as_deref(), Some(""), "for any agent");
        assert_eq!(dolton_agent::inbox::waits_for(&comment, "yara", true), None, "the rule of one person did not see her");
        let answered = json!({"id": "c1", "author": "maya", "to": "", "status": "open", "body": "Add a deal size column", "replies": [{"id": "r1", "author": "builder", "body": "Done."}]});
        assert_eq!(dolton_agent::inbox::waits_for(&answered, &people, true), None);

        // a pass of a person never acts as an agent of the roster
        let (code, why, _) = call(a.get(&format!("{open}/api/workspace")).set(pass::HEADER, &person("finance", "")), None);
        assert_eq!((code, why["code"].as_str()), (403, Some("agent_name")), "{why}");

        // an agent at the door of a hosted team: who it is, and the tools of a team
        let sales = pass::make(&key, "acme", "agent", "sales", "Sales", "", 5).unwrap();
        let ops = pass::make(&key, "acme", "agent", "ops", "Operations", "", 5).unwrap();
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}});
        let (code, hello, session) = call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &sales), Some(init.clone()));
        assert_eq!(code, 200, "{hello}");
        let text = hello["result"]["instructions"].as_str().unwrap_or("").to_string();
        assert!(text.contains("Dolton is the workspace of the agents of Acme") && text.contains("You are the agent sales"), "{text}");
        assert!(text.contains("Your card is empty. Set it now"), "{text}");
        assert!(!text.contains(&ws.display().to_string()), "no folder of this machine: {text}");
        let session = session.unwrap();
        let mcp = |body: Value| call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &sales).set("Mcp-Session-Id", &session), Some(body)).1;
        mcp(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        let tools = mcp(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(names, ["agents", "reply", "setup", "app", "message", "wait_for_work", "files"]);

        // one agent writes to another agent of the team, and the answer comes back
        let (_, _, ops_session) = call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &ops), Some(init));
        let ops_session = ops_session.unwrap();
        let ops_mcp = |body: Value| call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &ops).set("Mcp-Session-Id", &ops_session), Some(body)).1;
        ops_mcp(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        let tool = |who: &dyn Fn(Value) -> Value, name: &str, args: Value| {
            let r = who(json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": name, "arguments": args}}));
            (r["result"]["isError"] == true, r["result"]["content"][0]["text"].as_str().unwrap_or("").to_string())
        };
        let (bad, card) = tool(&ops_mcp, "agents", json!({"card": "I run the warehouse. I know the lead times."}));
        assert!(!bad && card.contains("- sales"), "{card}");
        let (bad, none) = tool(&mcp, "message", json!({"to": "nobody", "text": "x"}));
        assert!(bad && none.contains("The workspace has no agent nobody"), "{none}");
        let (bad, asked) = tool(&mcp, "message", json!({"to": "ops", "text": "What is the lead time of pallets? I need it for a quote."}));
        assert!(!bad && asked.starts_with("Sent to ops: message "), "{asked}");
        let (bad, work) = tool(&ops_mcp, "wait_for_work", json!({"timeout_s": 1}));
        assert!(!bad && work.contains("lead time of pallets") && work.contains("A message for you from sales") && work.contains("call the tool message with to sales"), "{work}");
        let (bad, replied) = tool(&ops_mcp, "message", json!({"to": "sales", "text": "Two weeks."}));
        assert!(!bad, "{replied}");
        let (bad, answer) = tool(&mcp, "wait_for_work", json!({"timeout_s": 1}));
        assert!(!bad && answer.contains("Two weeks."), "the answer comes back to the agent that asked: {answer}");

        // an agent sets its own card only; a person of the team corrects any card
        let card = |p: &str, agent: &str| call(a.post(&format!("{open}/api/talk/card")).set(pass::HEADER, p), Some(json!({"agent": agent, "card": "x"}))).0;
        assert_ne!(card(&sales, "ops"), 200, "an agent does not write the card of another agent");
        assert_eq!(card(&yara, "ops"), 200);

        // the shared notes: what one agent writes, an agent of another program reads in a later session
        let (bad, wrote) = tool(&mcp, "files", json!({"command": "write", "path": "/drive/notes/MEMORY.md", "text": "Pallet lead time is two weeks (ops, 11 Nov)."}));
        assert!(!bad, "{wrote}");
        let (bad, read) = tool(&ops_mcp, "files", json!({"command": "read", "path": "/drive/notes/MEMORY.md"}));
        assert!(!bad && read.contains("two weeks"), "{read}");

        // a tool of the old application layer is no tool of the team
        for old in ["site_get_context", "new_tab", "sql", "workspace", "guide"] {
            let (bad, gone) = tool(&mcp, old, json!({"tab": "t1"}));
            assert!(bad && gone.contains("is no tool of this workspace"), "{old}: {gone}");
        }

        // the program of an agent is what its owner said at the door, not what the
        // client says of itself: the client of a Grok bot names another program
        let program = |name: &str| -> Value {
            let v = call(a.get(&format!("{open}/api/talk/agents")).set(pass::HEADER, &yara), None).1;
            v["agents"].as_array().unwrap().iter().find(|x| x["name"] == name).map(|x| x["program"].clone()).unwrap_or(Value::Null)
        };
        assert_eq!(program("ops"), "Test");
        let cursor = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "Cursor", "version": "1"}}});
        let (code, _, _) = call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &ops).set("x-dolton-vendor", "grok-bot"), Some(cursor.clone()));
        assert_eq!(code, 200);
        assert_eq!(program("ops"), "Grok Bot");
        // a new agent of that kind joins with that program
        let warren = pass::make(&key, "acme", "agent", "warren", "Warren", "", 5).unwrap();
        let (_, _, s) = call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &warren).set("x-dolton-vendor", "grok-bot"), Some(cursor));
        let s = s.unwrap();
        call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &warren).set("Mcp-Session-Id", &s).set("x-dolton-vendor", "grok-bot"), Some(json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "agents", "arguments": {}}})));
        assert_eq!(program("warren"), "Grok Bot");
    })
    .await
    .unwrap();
}

#[test]
fn a_team_machine_will_not_start_without_the_gateways_key() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dolton-agent"))
        .args([
            "team",
            "--team",
            "acme",
            "--data",
            "/nonexistent-dolton-test",
        ])
        .env_remove("DALTON_PASS_KEY")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("needs the gateway's public key"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
