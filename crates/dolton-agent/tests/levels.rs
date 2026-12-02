//! The level of each agent in a connected product: off, read, or read and change. Each
//! test goes the whole way: what the person's app sends (`POST /api/applications`), the
//! agent's tools `app_tools` and `app_call`, and the stand-in product (`product`), which
//! keeps each call that reached it.

mod product;

use dolton_agent::signin::Signins;
use product::{product, sign_in, AgentSession, Shared};
use serde_json::{json, Value};

/// A team with the product "Tracker" signed in and the agent `builder`. Gives the folder,
/// the address of the service and the product.
fn team() -> (tempfile::TempDir, String, Shared) {
    team_with(None)
}

/// The same team; with `person`, the hash of the key of the person's app, as the app
/// gives it at the start of the service.
fn team_with(person: Option<&str>) -> (tempfile::TempDir, String, Shared) {
    let p = product();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Lakeside", "person": "pat",
            "people": [{"id": "pat", "name": "Pat Lake"}],
            "agents": [{"name": "builder", "role": ""}],
            "tabs": [{"id": "t2", "title": "Tracker", "kind": "site", "url": "http://127.0.0.1:1/", "connector": connector}],
        })
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    if let Some(hash) = person {
        std::fs::write(dir.join(dolton_agent::guard::PERSON_FILE), hash).unwrap();
    }
    let signins = Signins::with(&dir, Some("k"), true).unwrap();
    sign_in(&signins, &p, "t2", "pat", "");
    let mut h = dolton_agent::http::Http::new(&dir);
    h.signins = Some(signins);
    let base = dolton_agent::http::serve(0, h).unwrap();
    dolton_agent::service::write_service_file(&dir, &base).unwrap();
    (tmp, base, p)
}

/// What the person's app sends for "Accessible by".
fn access(base: &str, access: Value) -> Value {
    ureq::post(&format!("{base}/api/applications"))
        .send_json(json!({"access": access}))
        .unwrap()
        .into_json()
        .unwrap()
}

/// The product "Tracker" as the person's screen reads it.
fn shown(base: &str) -> Value {
    let all: Value = ureq::get(&format!("{base}/api/applications"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    all["applications"][0].clone()
}

fn tool(s: &AgentSession, tool: &str) -> (String, bool) {
    s.call(
        "app",
        json!({"tab": "Tracker", "tool": tool, "arguments": {"title": "The total is wrong"}, "why": "The review found it"}),
    )
}

/// How many calls of this tool reached the product.
fn reached(p: &Shared, tool: &str) -> usize {
    p.lock()
        .unwrap()
        .calls
        .iter()
        .filter(|c| c.1 == tool)
        .count()
}

#[test]
fn an_agent_at_read_lists_and_reads_and_a_change_is_refused_with_why_and_who() {
    let (_tmp, base, p) = team();
    assert_eq!(
        access(
            &base,
            json!({"id": "t2", "agent": "builder", "level": "read"})
        )["read"],
        json!(["builder"])
    );
    let s = AgentSession::open(&base, "builder");
    let (words, refused) = s.call("app", json!({"tab": "Tracker"}));
    assert!(
        !refused && words.contains("get_issue (only reads)") && words.contains("save_issue"),
        "{words}"
    );
    let (words, refused) = tool(&s, "get_issue");
    assert!(!refused && words.contains("ZAC-201"), "{words}");
    let (words, refused) = tool(&s, "save_issue");
    assert!(refused, "{words}");
    // why: the level and what the tool does; who: the person of the agent, and where
    for part in [
        "Nothing ran: your level in \"Tracker\" is Read",
        "save_issue changes a thing there",
        "Only a person changes your level: Pat Lake sets it on the page of \"Tracker\" under Applications, at \"Accessible by\"",
    ] {
        assert!(words.contains(part), "{part} is not in: {words}");
    }
    assert_eq!(
        reached(&p, "save_issue"),
        0,
        "the change did not reach the product"
    );
    assert_eq!(reached(&p, "get_issue"), 1);
}

#[test]
fn an_agent_at_read_and_change_does_both() {
    let (_tmp, base, p) = team();
    access(
        &base,
        json!({"id": "t2", "agent": "builder", "level": "write"}),
    );
    let s = AgentSession::open(&base, "builder");
    let (words, refused) = tool(&s, "get_issue");
    assert!(!refused, "{words}");
    let (words, refused) = tool(&s, "save_issue");
    assert!(!refused && words.contains("ZAC-201"), "{words}");
    assert_eq!(
        (reached(&p, "get_issue"), reached(&p, "save_issue")),
        (1, 1)
    );
}

#[test]
fn a_tool_that_the_product_does_not_mark_is_treated_as_one_that_changes_a_thing() {
    let (_tmp, base, p) = team();
    access(
        &base,
        json!({"id": "t2", "agent": "builder", "level": "read"}),
    );
    let s = AgentSession::open(&base, "builder");
    // the product says nothing of rename_board
    let (words, refused) = tool(&s, "rename_board");
    assert!(
        refused
            && words.contains("rename_board changes a thing there")
            && words.contains("unless the product says that it only reads"),
        "{words}"
    );
    assert_eq!(reached(&p, "rename_board"), 0);
    // and the list of the tools says to the agent that it is not for it
    let (words, _) = s.call("app", json!({"tab": "Tracker"}));
    assert!(
        words.contains("rename_board (the person turned it off)"),
        "{words}"
    );
    // at read and change it runs
    access(
        &base,
        json!({"id": "t2", "agent": "builder", "level": "write"}),
    );
    let (words, refused) = tool(&s, "rename_board");
    assert!(!refused, "{words}");
    assert_eq!(reached(&p, "rename_board"), 1);
}

#[test]
fn the_level_shows_for_the_person_and_the_next_call_of_the_same_session_follows_it() {
    let (_tmp, base, p) = team();
    // one session of the agent for the whole test: nothing starts again
    let s = AgentSession::open(&base, "builder");
    let level = |level: &str| {
        access(
            &base,
            json!({"id": "t2", "agent": "builder", "level": level}),
        )
    };

    assert_eq!(
        (shown(&base)["off"].clone(), shown(&base)["read"].clone()),
        (json!([]), json!([])),
        "an agent of the team from before is at read and change"
    );
    assert!(!tool(&s, "save_issue").1);

    level("read");
    assert_eq!(shown(&base)["read"], json!(["builder"]));
    assert!(tool(&s, "save_issue").1, "the next call is refused");
    assert!(!tool(&s, "get_issue").1);

    level("off");
    assert_eq!(
        (shown(&base)["off"].clone(), shown(&base)["read"].clone()),
        (json!(["builder"]), json!([]))
    );
    let (words, refused) = tool(&s, "get_issue");
    assert!(
        refused && words.contains("turned \"Tracker\" off for you"),
        "{words}"
    );

    level("write");
    assert_eq!(
        (shown(&base)["off"].clone(), shown(&base)["read"].clone()),
        (json!([]), json!([]))
    );
    assert!(!tool(&s, "save_issue").1);
    assert_eq!(reached(&p, "save_issue"), 2);
    // a word that is no level is refused
    let no = ureq::post(&format!("{base}/api/applications"))
        .send_json(json!({"access": {"id": "t2", "agent": "builder", "level": "admin"}}));
    assert!(matches!(no, Err(ureq::Error::Status(400, _))));
}

#[test]
fn a_new_agent_starts_at_the_level_for_new_agents_and_never_above_read_without_a_choice() {
    let (tmp, base, p) = team();
    let read_file = || -> Value {
        serde_json::from_slice(&std::fs::read(tmp.path().join("workspace.json")).unwrap()).unwrap()
    };
    // the person made no choice: the screen shows Read for new agents
    assert_eq!(shown(&base)["new_agents"], "read");

    // a new agent joins with its first session: it reads, and it does not change
    let scout = AgentSession::open(&base, "scout");
    assert!(!tool(&scout, "get_issue").1);
    let (words, refused) = tool(&scout, "save_issue");
    assert!(
        refused && words.contains("your level in \"Tracker\" is Read"),
        "{words}"
    );
    assert_eq!(reached(&p, "save_issue"), 0);
    // the person sees the new agent at Read, and the agent from before keeps its level
    assert_eq!(shown(&base)["read"], json!(["scout"]));
    assert!(read_file()["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["name"] == "scout"));
    assert!(!tool(&AgentSession::open(&base, "builder"), "save_issue").1);

    // the person chooses read and change for new agents: the next new agent has it, and
    // the agent that joined before keeps Read
    assert_eq!(
        access(&base, json!({"id": "t2", "new_agents": "write"}))["new_agents"],
        "write"
    );
    assert_eq!(shown(&base)["new_agents"], "write");
    let writer = AgentSession::open(&base, "writer");
    assert!(!tool(&writer, "save_issue").1);
    assert!(tool(&scout, "save_issue").1);

    // the person chooses off for new agents
    access(&base, json!({"id": "t2", "new_agents": "off"}));
    let late = AgentSession::open(&base, "late");
    let (words, refused) = tool(&late, "get_issue");
    assert!(refused && words.contains("off for you"), "{words}");
    assert_eq!(shown(&base)["off"], json!(["late"]));

    // an agent that the team does not list has the level of a new agent too
    access(&base, json!({"id": "t2", "new_agents": "read"}));
    let answer = ureq::post(&format!("{base}/api/connector/call"))
        .send_json(json!({"tab": "Tracker", "agent": "nobody", "op": {"call": "save_issue", "arguments": {}, "why": "a try"}}));
    assert!(
        matches!(answer, Err(ureq::Error::Status(_, _))),
        "a change is refused"
    );
    assert!(!read_file()["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["name"] == "nobody"));
    assert_eq!(
        reached(&p, "save_issue"),
        2,
        "builder and writer, and no other"
    );
}

/// Fault of the security read (ZAC-141, 5): the port on the person's computer did not
/// tell the person from an agent, so an agent that called the port gave itself a level,
/// wrote as the person, or took an agent out. With the key of the person's app, the
/// addresses of the person answer the app only; the tools of an agent work as before.
#[test]
fn an_agent_that_calls_the_port_is_not_the_person() {
    const KEY: &str = "the key of the app";
    const HASH: &str = "cb8449205c46356f94c32b4ead2f05a8d0494875099bd9d84a3c105175fba358";
    let (_tmp, base, p) = team_with(Some(HASH));
    let code = |r: Result<ureq::Response, ureq::Error>| match r {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(e) => panic!("{e}"),
    };
    let level = json!({"access": {"tab": "t2", "agent": "builder", "level": "act"}});
    // no key, and a wrong key: the addresses of the person do not answer
    for key in [None, Some("another key")] {
        let with = |r: ureq::Request| match key {
            Some(k) => r.set(dolton_agent::guard::PERSON_HEADER, k),
            None => r,
        };
        for (method, path) in [
            ("POST", "/api/applications"),
            ("GET", "/api/applications"),
            ("POST", "/api/agents/builder/messages"),
            ("POST", "/api/messages"),
            ("DELETE", "/api/agents/builder"),
            ("POST", "/api/workspace/name"),
            ("POST", "/api/applications/t2/allow"),
            ("GET", "/api/talk/conversations"),
        ] {
            let r = with(ureq::request(method, &format!("{base}{path}")));
            let r = if method == "GET" || method == "DELETE" {
                r.call()
            } else {
                r.send_json(level.clone())
            };
            assert_eq!(code(r), 401, "{method} {path} with the key {key:?}");
        }
    }
    let all: Value = ureq::get(&format!("{base}/api/workspace"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert!(
        all["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["name"] == "builder"),
        "the agent is in the team as before: {all}"
    );
    // the app, with its key: the same addresses answer
    let r = ureq::get(&format!("{base}/api/applications"))
        .set(dolton_agent::guard::PERSON_HEADER, KEY)
        .call();
    assert_eq!(code(r), 200, "the person's app reads the applications");
    // a session of an agent, with no key: its tools work, and the calls behind them
    let s = AgentSession::open(&base, "builder");
    let (words, failed) = tool(&s, "get_issue");
    assert!(!failed, "the tool of the agent works: {words}");
    assert_eq!(reached(&p, "get_issue"), 1);
    // the checks of before stay in front: a page of another website gets no answer, also
    // with the key
    for (name, value) in [("Origin", "https://evil.example"), ("Host", "evil.example")] {
        let r = ureq::get(&format!("{base}/api/applications"))
            .set(dolton_agent::guard::PERSON_HEADER, KEY)
            .set(name, value)
            .call();
        assert_eq!(code(r), 403, "{name}: {value}");
    }
}
