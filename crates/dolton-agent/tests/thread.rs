//! A person's message to an agent, over the wire: it goes to the agent's inbox as a
//! conversation of the team, a second message continues the open conversation, the
//! agent's answer lands in the same conversation, the person answers a question of the
//! agent there, and bad input is refused in a sentence.

use dolton_agent::http::{self, Http};
use serde_json::{json, Value};

fn call(method: &str, url: &str, body: Option<Value>) -> (u16, Value) {
    let req = ureq::request(method, url);
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    match resp {
        Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
        Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
        Err(e) => panic!("{url}: {e}"),
    }
}

/// One session of an agent at the team: a way to call its tools.
fn agent(base: &str, name: &str) -> impl Fn(&str, Value) -> (String, bool) {
    let url = format!("{base}/mcp?agent={name}");
    let r = ureq::post(&url)
        .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "0"}}}))
        .unwrap();
    let session = r.header("mcp-session-id").unwrap().to_string();
    move |tool: &str, args: Value| {
        let v: Value = ureq::post(&url)
            .set("mcp-session-id", &session)
            .send_json(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": args}}))
            .unwrap()
            .into_json()
            .unwrap();
        let r = &v["result"];
        (
            r["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            r["isError"] == true,
        )
    }
}

#[test]
fn a_message_to_an_agent_reaches_its_inbox_and_its_answer_lands_in_the_same_conversation() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("acme");
    std::fs::create_dir_all(&ws).unwrap();
    let file = json!({"name": "Acme", "person": "pat",
        "agents": [{"name": "ops", "role": "Runs orders"}, {"name": "gtm", "displayName": "GTM", "role": "Sales"}],
        "tabs": []});
    std::fs::write(ws.join("workspace.json"), file.to_string()).unwrap();
    let base = http::serve(0, Http::new(&ws)).unwrap();
    dolton_agent::service::write_service_file(&ws, &base).unwrap();

    let (code, sent) = call(
        "POST",
        &format!("{base}/api/agents/ops/messages"),
        Some(json!({"text": "The Pilbara order is paid. Ship it."})),
    );
    assert_eq!(code, 201, "{sent}");
    let thread = sent["thread"].as_str().unwrap().to_string();
    assert!(thread.starts_with("ws#"), "{sent}");

    // the agent's inbox has it
    let (_, inbox) = call("GET", &format!("{base}/api/inbox"), None);
    let item = &inbox["items"][0];
    assert_eq!(
        (
            item["agent"].as_str(),
            item["thread"].as_str(),
            item["state"].as_str()
        ),
        (Some("ops"), Some(thread.as_str()), Some("queued")),
        "{inbox}"
    );

    // a second message continues the open conversation
    let (_, again) = call(
        "POST",
        &format!("{base}/api/agents/ops/messages"),
        Some(json!({"text": "Use DHL."})),
    );
    assert_eq!(again["thread"], thread.as_str());

    // the agent takes it, and asks the person something
    let ops = agent(&base, "ops");
    let (work, refused) = ops("wait_for_work", json!({"timeout_s": 1}));
    assert!(
        !refused
            && work.contains("The Pilbara order is paid. Ship it.")
            && work.contains("Use DHL.")
            && work.contains(&format!("Answer with reply (thread \"{thread}\", text)")),
        "{work}"
    );
    let (said, refused) = ops(
        "reply",
        json!({"thread": thread, "text": "The rule needs a tracking number: which one?", "waits": true}),
    );
    assert!(
        !refused && said.contains("shows in their Needs you"),
        "{said}"
    );

    // the person's screen: one conversation that needs the person, with each message
    let conversation = || {
        let (_, v) = call("GET", &format!("{base}/api/talk/conversations"), None);
        v["conversations"][0].clone()
    };
    let c = conversation();
    assert_eq!(
        (c["id"].as_str(), c["state"].as_str(), c["to_name"].as_str()),
        (Some(thread.as_str()), Some("needs_you"), Some("Ops")),
        "{c}"
    );
    let said: Vec<(&str, &str, bool)> = c["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["author_kind"].as_str().unwrap(),
                m["text"].as_str().unwrap(),
                m["question"] == true,
            )
        })
        .collect();
    assert_eq!(
        said,
        [
            ("person", "The Pilbara order is paid. Ship it.", false),
            ("person", "Use DHL.", false),
            (
                "agent",
                "The rule needs a tracking number: which one?",
                true
            ),
        ]
    );

    // the person answers on the conversation: it waits for the agent again
    let (code, _) = call(
        "POST",
        &format!("{base}/api/messages"),
        Some(json!({"thread": thread, "body": "DHL 4471."})),
    );
    assert_eq!(code, 201);
    let c = conversation();
    assert_eq!(
        (c["state"].as_str(), c["turn"].as_str()),
        (Some("waiting"), Some("ops")),
        "{c}"
    );
    // the inbox reads the conversations again within a second
    let start = std::time::Instant::now();
    while call("GET", &format!("{base}/api/inbox"), None).1["items"]
        .as_array()
        .is_none_or(|items| items.is_empty())
    {
        assert!(
            start.elapsed().as_secs() < 5,
            "the answer did not reach the inbox"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // the agent hears of it after its next call, and takes it
    let (news, _) = ops("agents", json!({}));
    assert!(
        news.contains("1 new thing waits for you") && news.contains("pat: “DHL 4471.”"),
        "{news}"
    );
    let (work, _) = ops("wait_for_work", json!({"timeout_s": 1}));
    assert!(work.contains("pat: “DHL 4471.”"), "{work}");
    assert_eq!(
        conversation()["state"],
        "working",
        "the session of ops holds it"
    );

    // another agent has nothing of it
    let gtm = agent(&base, "gtm");
    let (work, _) = gtm("wait_for_work", json!({"timeout_s": 1}));
    assert!(work.starts_with("The inbox is empty"), "{work}");
    let (no, refused) = gtm("reply", json!({"thread": thread, "text": "I take it."}));
    assert!(refused && no.contains("is taken by ops"), "{no}");

    // refusals in sentences
    let (code, e) = call(
        "POST",
        &format!("{base}/api/agents/nobody/messages"),
        Some(json!({"text": "hi"})),
    );
    assert_eq!(code, 400);
    assert_eq!(e["error"], "There is no agent named “nobody” in Acme.");
    let (code, e) = call(
        "POST",
        &format!("{base}/api/agents/ops/messages"),
        Some(json!({"text": "  "})),
    );
    assert_eq!(code, 400);
    assert_eq!(e["error"], "Write the message first.");
    let (code, e) = call(
        "POST",
        &format!("{base}/api/messages"),
        Some(json!({"thread": "ws#99", "body": "x"})),
    );
    assert_eq!(code, 400);
    assert!(
        e["error"].as_str().unwrap().contains("no conversation"),
        "{e}"
    );
}
