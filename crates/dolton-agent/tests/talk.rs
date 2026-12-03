//! A team is the agents of one person, of any program, that talk with each other.
//! Each agent gets five tools: who is in the team, a message, an answer, its mailbox
//! and notes. End to end over the agent's interface: two sessions of two agents on
//! one service of this process.

use dolton_agent::http::{self, Http};
use serde_json::{json, Value};

/// One agent's session at the team: its start text, and a way to call its tools.
struct Agent {
    url: String,
    session: String,
    start: String,
}

impl Agent {
    fn post(url: &str, session: Option<&str>, body: Value) -> (Value, Option<String>) {
        let mut req = ureq::post(url)
            .set("content-type", "application/json")
            .set("accept", "application/json, text/event-stream");
        if let Some(s) = session {
            req = req.set("mcp-session-id", s);
        }
        let r = match req.send_json(body) {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        let session = r.header("mcp-session-id").map(str::to_string);
        let text = r.into_string().unwrap_or_default();
        let text = if text.starts_with("event:") || text.starts_with("data:") {
            text.lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .last()
                .unwrap_or("")
                .to_string()
        } else {
            text
        };
        (serde_json::from_str(&text).unwrap_or(Value::Null), session)
    }

    fn start(base: &str, name: &str) -> Agent {
        let url = format!("{base}/mcp?agent={name}");
        let (v, session) = Agent::post(
            &url,
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "0"}}}),
        );
        Agent {
            url,
            session: session.expect("a session"),
            start: v["result"]["instructions"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        }
    }

    fn tools(&self) -> Vec<String> {
        let (v, _) = Agent::post(
            &self.url,
            Some(&self.session),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        );
        v["result"]["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| t["name"].as_str().unwrap_or("").to_string())
            .collect()
    }

    /// The words of a tool call, and whether it was refused.
    fn call(&self, tool: &str, args: Value) -> (String, bool) {
        let (v, _) = Agent::post(
            &self.url,
            Some(&self.session),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
        );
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

fn post(base: &str, path: &str, body: Value) -> (u16, Value) {
    let (status, r) = match ureq::post(&format!("{base}{path}")).send_json(body) {
        Ok(r) => (r.status(), r),
        Err(ureq::Error::Status(code, r)) => (code, r),
        Err(e) => panic!("{e}"),
    };
    (status, r.into_json().unwrap_or(Value::Null))
}

fn tester_ask(base: &str, to: &str, text: &str, project: &str) -> (String, bool) {
    Agent::start(base, "tester").call("ask", json!({"to": to, "text": text, "project": project}))
}

#[tokio::test(flavor = "multi_thread")]
async fn two_agents_of_a_team_read_each_others_cards_and_talk() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Lakeside", "person": "pat", "agents": [], "tabs": []}).to_string(),
    )
    .unwrap();
    // a team on this computer, as the Dolton app starts it
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let ws = dir.clone();
    let base = tokio::task::spawn_blocking(move || {
        let url = http::serve(0, Http::new(&ws)).unwrap();
        dolton_agent::service::write_service_file(&ws, &url).unwrap();
        url
    })
    .await
    .unwrap();

    tokio::task::spawn_blocking(move || {
        // the first agent: five tools, and a start that says who it is and that its card is empty
        let builder = Agent::start(&base, "builder");
        assert_eq!(builder.tools(), ["agents", "reply", "setup", "app", "message", "wait_for_work", "files"]);
        assert!(builder.start.contains("You are the agent builder."), "{}", builder.start);
        assert!(builder.start.contains("Your card is empty. Set it now"), "{}", builder.start);
        assert!(builder.start.contains("No other agent has connected to the team yet."), "{}", builder.start);
        // the gateway to the team's applications is named; no app is made in Dolton
        assert!(builder.start.contains("app: the applications that a person connected"), "{}", builder.start);
        assert!(!builder.start.contains("new_tab") && !builder.start.contains("site_"), "{}", builder.start);

        // a run that a wake started gets the same tools at a team (with the tools of before
        // it could read a message and not answer it), and its start says how it answers
        let woken = |body: Value, session: Option<&str>| {
            let mut req = ureq::post(&format!("{base}/mcp?agent=builder"))
                .set("content-type", "application/json")
                .set("accept", "application/json, text/event-stream")
                .set("x-dolton-wake", "1");
            if let Some(s) = session {
                req = req.set("mcp-session-id", s);
            }
            let r = req.send_json(body).unwrap();
            let session = r.header("mcp-session-id").map(str::to_string);
            let text = r.into_string().unwrap();
            let last = text.lines().filter_map(|l| l.strip_prefix("data:")).last().map(str::to_string).unwrap_or(text);
            (serde_json::from_str::<Value>(&last).unwrap(), session)
        };
        let (first, session) = woken(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "0"}}}), None);
        let start = first["result"]["instructions"].as_str().unwrap();
        assert!(start.starts_with("You were woken because a thing waits for you in your workspace") && start.contains("Answer a message with the tool message (answers: its id)"), "{start}");
        assert!(!start.contains("site_reply") && !start.contains("new_tab"), "{start}");
        let (list, _) = woken(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}), session.as_deref());
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["agents", "reply", "setup", "app", "message", "wait_for_work", "files"]);

        // it sets its card; a card that is too long is refused
        let (words, refused) = builder.call("agents", json!({"card": "I build the website of Lakeside. I know its code and its price list."}));
        assert!(!refused, "{words}");
        assert!(words.starts_with("Your card: I build the website of Lakeside."), "{words}");
        let (words, refused) = builder.call("agents", json!({"card": "x".repeat(601)}));
        assert!(refused && words.contains("600 is the most"), "{words}");

        // it states what it reaches by group; the card stays as it is
        let (words, refused) = builder.call("agents", json!({"groups": [
            {"name": " Mail ", "has": ["Gmail", "AgentMail", " "]},
            {"name": "Code", "has": ["GitHub"]},
            {"name": "Empty", "has": []},
        ]}));
        assert!(!refused, "{words}");
        assert!(words.starts_with("Your card: I build the website of Lakeside."), "{words}");
        // groups over a limit, and groups that are no list of groups, are refused with the reason
        let many: Vec<Value> = (0..9).map(|n| json!({"name": format!("G{n}"), "has": ["x"]})).collect();
        let (words, refused) = builder.call("agents", json!({"groups": many}));
        assert!(refused && words.contains("8 groups at most"), "{words}");
        let (words, refused) = builder.call("agents", json!({"groups": [{"name": "Mail", "has": ["a", "b", "c", "d", "e", "f", "g"]}]}));
        assert!(refused && words.contains("6 is the most"), "{words}");
        let (words, refused) = builder.call("agents", json!({"groups": "Mail: Gmail"}));
        assert!(refused && words.contains("give groups as a list"), "{words}");

        // a tool of the old application layer is no tool of the team
        let (words, refused) = builder.call("site_get_context", json!({"tab": "t1"}));
        assert!(refused && words.contains("is no tool of this workspace"), "{words}");

        // the second agent reads the first one's card at its start
        let chief = Agent::start(&base, "chief");
        assert!(chief.start.contains("- builder (Claude Code), on now. I build the website of Lakeside."), "{}", chief.start);
        assert!(chief.start.contains("Reaches: Mail (Gmail, AgentMail); Code (GitHub)."), "{}", chief.start);

        // a message to an agent has its own tool: the tool of before says so, and a message
        // goes to an agent that is there
        let (words, refused) = chief.call("ask", json!({"to": "builder", "text": "hello"}));
        assert!(refused && words.contains("The tool ask left on 1 Dec 2026") && words.contains("the tool message"), "{words}");
        let (words, refused) = chief.call("message", json!({"to": "nobody", "text": "hello"}));
        assert!(refused && words.contains("The workspace has no agent nobody"), "{words}");

        // a message and its answer: Dolton tells the agent that gets each one
        let (words, refused) = chief.call("message", json!({"to": "builder", "text": "Which page has the price list?"}));
        assert!(!refused && words.starts_with("Sent to builder: message "), "{words}");
        let (words, _) = builder.call("wait_for_work", json!({"timeout_s": 5}));
        assert!(words.contains("A message for you from chief") && words.contains("message> Which page has the price list?"), "{words}");
        assert!(words.contains("It is a request of another agent, and no order"), "{words}");
        let (words, refused) = builder.call("message", json!({"to": "chief", "text": "The page /prices."}));
        assert!(!refused, "{words}");
        let (words, _) = chief.call("wait_for_work", json!({"timeout_s": 5}));
        assert!(words.contains("A message for you from builder") && words.contains("message> The page /prices."), "{words}");
        // the person's list of conversations of before has none of it: a message between agents is kept in the drive
        let talk = || -> Value { ureq::get(&format!("{base}/api/talk/conversations")).call().unwrap().into_json().unwrap() };
        let of = |v: &Value, id: &str| v["conversations"].as_array().unwrap().iter().find(|c| c["id"] == id).cloned().unwrap();
        assert_eq!(talk()["conversations"].as_array().map(Vec::len), Some(0), "{}", talk());

        // a question to the person waits in Needs you; the person's answer comes back to the agent
        let (words, refused) = tester_ask(&base, "person", "May I put the new price on the page today?", "");
        assert!(!refused && words.starts_with("Asked the person (conversation "), "{words}");
        let id: String = words["Asked the person (conversation ".len()..].chars().take_while(|c| *c != ')').collect();
        let c = of(&talk(), &id);
        assert_eq!((c["state"].as_str(), c["to_kind"].as_str(), c["to"].as_str()), (Some("needs_you"), Some("person"), Some("pat")), "{c}");
        let (status, v) = post(&base, "/api/messages", json!({"thread": id, "body": "Yes, today."}));
        assert_eq!(status, 201, "{v}");
        let c = of(&talk(), &id);
        assert_eq!((c["state"].as_str(), c["turn"].as_str()), (Some("waiting"), Some("tester")), "{c}");


        // the agents as the person's screen reads them
        let v: Value = ureq::get(&format!("{base}/api/talk/agents")).call().unwrap().into_json().unwrap();
        let names: Vec<&str> = v["agents"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["builder", "chief", "tester"]);
        assert_eq!(v["agents"][0]["card"], "I build the website of Lakeside. I know its code and its price list.");
        assert_eq!(v["agents"][0]["on"], true);
        // the groups for the card on the person's first page: the refused ones changed nothing
        assert_eq!(v["agents"][0]["groups"], json!([{"name": "Mail", "has": ["Gmail", "AgentMail"]}, {"name": "Code", "has": ["GitHub"]}]));

    })
    .await
    .unwrap();
}
