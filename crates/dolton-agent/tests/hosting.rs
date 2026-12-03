//! A hosted team, on this computer: the public port answers the passes of the door
//! only, a person's pass reaches what the person's app reads, an agent's pass reaches
//! `/mcp` only, and the service's own port on the machine needs no pass.

use dolton_agent::http::{self, Http};
use dolton_agent::pass;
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
async fn the_public_port_takes_passes_of_the_door_only_and_an_agent_comes_in_at_mcp() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().to_path_buf();
    std::fs::write(
        ws.join("workspace.json"),
        json!({"name": "Acme", "person": "pat", "agents": [], "tabs": [{"id": "t1", "title": "Linear", "connector": "https://mcp.linear.app/mcp"}]}).to_string(),
    )
    .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let door = pass::keygen(keys.path()).unwrap();
    let key = keys.path().join("door.pk8");
    let gate = pass::Gate::new(&door, "acme").unwrap();
    let ws2 = ws.clone();
    let (base, open) = tokio::task::spawn_blocking(move || {
        let h = Http::new(&ws2);
        let public = h.clone();
        let base = http::serve(0, h).unwrap();
        dolton_agent::service::write_service_file(&ws2, &base).unwrap();
        (
            base,
            http::serve_public("127.0.0.1:0", public, gate).unwrap(),
        )
    })
    .await
    .unwrap();
    let a = ureq::AgentBuilder::new().redirects(0).build();
    tokio::task::spawn_blocking(move || {
        // on this computer's own port a request needs no pass
        let (code, own, _) = call(a.get(&format!("{base}/api/workspace")), None);
        assert_eq!((code, own["tabs"][0]["title"].as_str()), (200, Some("Linear")));
        // a request under another name, or of a page of another website, is refused
        assert_eq!(call(a.get(&format!("{base}/api/workspace")).set("Host", "evil.example"), None).0, 403);
        assert_eq!(call(a.post(&format!("{base}/api/messages")).set("Origin", "https://evil.example"), Some(json!({"thread": "ws#1", "body": "x"}))).0, 403);
        assert_eq!(call(a.get(&format!("{base}/api/workspace")).set("Origin", "http://localhost:3000"), None).0, 200);
        // the address with no path leads to the page, and nothing of the old pages answers
        assert_eq!(call(a.get(&format!("{base}/")), None).0, 303);
        for gone in ["/workspace.json", "/tabs/t1/", "/components/ui.js", "/api/tabs"] {
            assert_eq!(call(a.get(&format!("{base}{gone}")), None).0, 404, "{gone}");
        }

        // the public port: no pass, a pass of another team, an agent on the person's side, a person on /mcp
        let mk = |kind: &str, name: &str, team: &str| pass::make(&key, team, kind, name, "", "", 2).unwrap();
        let (person, sales) = (mk("person", "pat", "acme"), mk("agent", "sales", "acme"));
        assert_eq!(call(a.get(&format!("{open}/api/workspace")), None).1["code"], "no_pass");
        assert_eq!(call(a.get(&format!("{open}/components/ui.js")), None).1["code"], "no_pass");
        assert_eq!(call(a.get(&format!("{open}/api/workspace")).set(pass::HEADER, &mk("person", "pat", "globex")), None).1["code"], "bad_pass");
        assert_eq!(call(a.get(&format!("{open}/api/workspace")).set(pass::HEADER, &sales), None).0, 403);
        let (code, through, _) = call(a.get(&format!("{open}/api/workspace")).set(pass::HEADER, &person), None);
        assert_eq!((code, through["person"].as_str()), (200, Some("pat")));
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}});
        assert_eq!(call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &person), Some(init.clone())).0, 403);
        // an agent's pass does not reach an upload address of before
        assert_eq!(call(a.put(&format!("{open}/mcp/files/x")).set(pass::HEADER, &sales), Some(json!({}))).0, 403);

        // an agent over HTTP: a session, the tools, and a call as that agent
        let (code, hello, session) = call(a.post(&format!("{open}/mcp")).set(pass::HEADER, &sales), Some(init.clone()));
        assert_eq!(code, 200, "{hello}");
        assert!(hello["result"]["instructions"].as_str().is_some_and(|i| i.contains("Acme") && i.contains("Linear (https://mcp.linear.app/mcp)")), "{hello}");
        let session = session.expect("a session id");
        let mcp = |p: &str, body: Value| call(a.post(&format!("{open}/mcp")).set(pass::HEADER, p).set("Mcp-Session-Id", &session), Some(body));
        assert_eq!(mcp(&sales, json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).0, 202);
        let (_, tools, _) = mcp(&sales, json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        assert!(tools["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == "wait_for_work"));
        let (_, w, _) = mcp(&sales, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "agents", "arguments": {}}}));
        assert!(w["result"]["content"][0]["text"].as_str().unwrap().contains("Your card is empty"), "{w}");
        assert_eq!(mcp(&mk("agent", "finance", "acme"), json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"})).0, 404, "another agent does not reach the session");
        assert_eq!(a.delete(&format!("{open}/mcp")).set(pass::HEADER, &sales).set("Mcp-Session-Id", &session).call().unwrap().status(), 200);
        assert_eq!(mcp(&sales, json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list"})).0, 404, "the session ended");
        // on this computer's own port, /mcp needs no pass: the session names itself
        let (code, _, local) = call(a.post(&format!("{base}/mcp")), Some(init));
        assert_eq!((code, local.is_some()), (200, true));
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_changes_only_an_agent_of_their_own_and_an_owner_changes_each() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().to_path_buf();
    std::fs::write(
        ws.join("workspace.json"),
        json!({"name": "Acme", "person": "pat", "people": [{"id": "eli", "name": "Eli Novak"}], "agents": [
            {"name": "codex", "role": "", "person": "pat"},
            {"name": "codex-eli", "role": "", "person": "eli"},
            {"name": "old-bot", "role": ""},
        ]})
        .to_string(),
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
    let a = ureq::AgentBuilder::new().redirects(0).build();
    tokio::task::spawn_blocking(move || {
        let mk =
            |name: &str, role: &str| pass::make(&key, "acme", "person", name, role, "", 2).unwrap();
        let names = |p: &str| -> Vec<String> {
            call(
                a.get(&format!("{open}/api/talk/agents"))
                    .set(pass::HEADER, p),
                None,
            )
            .1["agents"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x["name"].as_str().unwrap().to_string())
                .collect()
        };
        let remove = |p: &str, name: &str| {
            call(
                a.delete(&format!("{open}/api/agents/{name}"))
                    .set(pass::HEADER, p),
                None,
            )
        };
        let card = |p: &str, name: &str| {
            call(
                a.post(&format!("{open}/api/talk/card"))
                    .set(pass::HEADER, p),
                Some(json!({"agent": name, "card": "Changed."})),
            )
        };
        let eli = mk("eli", "member");
        // the agent of another person, and the team's agent of no person: refused, and they stay
        for other in ["codex", "old-bot"] {
            let (code, said, _) = remove(&eli, other);
            assert_eq!(code, 400, "{said}");
            assert!(
                said["error"].as_str().unwrap().contains("another person"),
                "{said}"
            );
            assert_eq!(card(&eli, other).0, 400);
        }
        assert_eq!(names(&eli), ["codex", "codex-eli", "old-bot"]);
        // their own agent: its card, and its removal
        assert_eq!(card(&eli, "codex-eli").0, 200);
        assert_eq!(remove(&eli, "codex-eli").0, 200);
        // an owner changes each agent; a pass of a gateway that names no role is as before
        assert_eq!(card(&mk("pat", "owner"), "old-bot").0, 200);
        assert_eq!(remove(&mk("pat", "owner"), "old-bot").0, 200);
        assert_eq!(remove(&mk("pat", ""), "codex").0, 200);
        assert!(names(&eli).is_empty());
    })
    .await
    .unwrap();
}

/// The gateway reads this for the first page of a person (`GET /_frame/needs`), with a
/// pass of that person: so a question shows on the first page of its own person only.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_of_an_agent_needs_its_own_person_and_only_waits_for_the_others() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().to_path_buf();
    std::fs::write(
        ws.join("workspace.json"),
        json!({"name": "Acme", "person": "pat", "people": [{"id": "eli", "name": "Eli Novak"}], "agents": [
            {"name": "codex", "role": "", "person": "pat"},
            {"name": "codex-eli", "role": "", "person": "eli", "personName": "Eli Novak"},
        ]})
        .to_string(),
    )
    .unwrap();
    let keys = tempfile::tempdir().unwrap();
    let door = pass::keygen(keys.path()).unwrap();
    let key = keys.path().join("door.pk8");
    let gate = pass::Gate::new(&door, "acme").unwrap();
    let ws2 = ws.clone();
    let open = tokio::task::spawn_blocking(move || {
        let h = Http::new(&ws2);
        dolton_agent::talk::say(&h, "codex-eli", "person", "Is the budget final?", "").unwrap();
        http::serve_public("127.0.0.1:0", h, gate).unwrap()
    })
    .await
    .unwrap();
    let a = ureq::AgentBuilder::new().redirects(0).build();
    tokio::task::spawn_blocking(move || {
        let state_for = |person: &str, role: &str| {
            let p = pass::make(&key, "acme", "person", person, role, "", 2).unwrap();
            let (code, v, _) = call(
                a.get(&format!("{open}/api/talk/conversations"))
                    .set(pass::HEADER, &p),
                None,
            );
            assert_eq!(code, 200, "{v}");
            let talks = v["conversations"].as_array().unwrap().clone();
            assert_eq!(talks.len(), 1, "{v}");
            (
                talks[0]["state"].as_str().unwrap().to_string(),
                talks[0]["messages"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            )
        };
        assert_eq!(
            state_for("eli", "member"),
            ("needs_you".to_string(), "Is the budget final?".to_string())
        );
        assert_eq!(state_for("pat", "owner").0, "waiting");
    })
    .await
    .unwrap();
}

/// The gateway's runner is no person of the team: its pass opens the one address that
/// does what is due, and its name is not put on the list of the people.
#[tokio::test(flavor = "multi_thread")]
async fn the_pass_of_the_runner_opens_one_address_and_makes_no_person() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().to_path_buf();
    std::fs::write(
        ws.join("workspace.json"),
        json!({"name": "Acme", "person": "pat", "agents": [{"name": "codex", "role": "", "person": "pat"}]}).to_string(),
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
    let a = ureq::AgentBuilder::new().redirects(0).build();
    tokio::task::spawn_blocking(move || {
        let runner = pass::make(
            &key,
            "acme",
            "person",
            dolton_core::pass::RUNNER,
            "runner",
            "Dolton",
            2,
        )
        .unwrap();
        let (code, said, _) = call(
            a.post(&format!("{open}/api/runner/tick"))
                .set(pass::HEADER, &runner),
            Some(json!({})),
        );
        assert_eq!(code, 200, "{said}");
        // each other address is closed for it: the objects, the files, the rules
        for (path, body) in [
            ("/api/objects", Some(json!({"command": "kinds"}))),
            (
                "/api/drive/access",
                Some(json!({"path": "/drive/team", "write": []})),
            ),
            ("/api/workspace", None),
        ] {
            let req = if body.is_some() {
                a.post(&format!("{open}{path}"))
            } else {
                a.get(&format!("{open}{path}"))
            };
            let (code, said, _) = call(req.set(pass::HEADER, &runner), body);
            assert_eq!(code, 403, "{path}: {said}");
            assert_eq!(said["code"], "runner_only", "{path}: {said}");
        }
        // and it is no person of the team
        let kept: Value =
            serde_json::from_str(&std::fs::read_to_string(ws.join("workspace.json")).unwrap())
                .unwrap();
        assert!(
            !kept.to_string().contains(dolton_core::pass::RUNNER),
            "{kept}"
        );
        // a person that the gateway names is put on the list, as before
        let eli = pass::make(&key, "acme", "person", "eli", "member", "Eli Novak", 2).unwrap();
        assert_eq!(
            call(
                a.get(&format!("{open}/api/workspace"))
                    .set(pass::HEADER, &eli),
                None
            )
            .0,
            200
        );
        let kept: Value =
            serde_json::from_str(&std::fs::read_to_string(ws.join("workspace.json")).unwrap())
                .unwrap();
        assert!(kept["people"].to_string().contains("eli"), "{kept}");
    })
    .await
    .unwrap();
}
