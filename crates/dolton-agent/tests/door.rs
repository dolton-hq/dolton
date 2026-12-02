//! The door of a hosted app, end to end against a stand-in app: an app on
//! this computer that says that it has a door, checks each pass with the
//! team's public key (it holds no secret of Dolton), and gives three tools.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dolton_agent::door::{check, Doors};
use dolton_agent::http::{web_call, Http};
use dolton_agent::workspace::Tab;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct App {
    base: String,
    /// The team's public key, as the owner of the app put it in the app's settings.
    key: String,
    /// False: an app with its own sign-in only.
    door: bool,
    /// False: a door for agents only (the app keeps its own sign-in for people).
    enter: bool,
    /// True: an app whose part is wrong: it does not check the pass.
    lax: bool,
    /// Who called which tool: (kind, id, tool).
    calls: Vec<(String, String, String)>,
}

type Shared = Arc<Mutex<App>>;

fn now() -> u64 {
    dolton_core::pass::now_s()
}

async fn well_known(State(a): State<Shared>) -> Response {
    let a = a.lock().unwrap();
    if !a.door {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut door = json!({"dolton": 1, "tools": "/api/dolton/mcp"});
    if a.enter {
        door["enter"] = json!("/dolton/enter");
    }
    Json(door).into_response()
}

async fn tools(State(a): State<Shared>, h: HeaderMap, Json(m): Json<Value>) -> Response {
    let mut a = a.lock().unwrap();
    let pass = h
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let who = match check(&a.key, pass, &a.base, now()) {
        _ if a.lax => json!({"kind": "agent", "sub": "anyone"}),
        Ok(who) => who,
        Err(e) => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": {"message": e}})),
            )
                .into_response()
        }
    };
    if who["kind"] != "agent" {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": {"message": "the tools are for agents"}})),
        )
            .into_response();
    }
    let tool = m["params"]["name"].as_str().unwrap_or("").to_string();
    let answer = match m["method"].as_str().unwrap_or("") {
        "tools/list" => json!({"result": {"tools": [
            {"name": "list_deals", "description": "The open deals", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": true}},
            {"name": "add_deal_note", "description": "Add a note to a deal", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": false}},
            {"name": "remove_deal", "description": "Remove a deal", "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": false, "destructiveHint": true}},
        ]}}),
        "tools/call" if ["list_deals", "add_deal_note", "remove_deal"].contains(&tool.as_str()) => {
            a.calls.push((
                who["kind"].as_str().unwrap().into(),
                who["sub"].as_str().unwrap().into(),
                tool.clone(),
            ));
            json!({"result": {"content": [{"type": "text", "text": format!("{tool} ran for {}", who["sub"].as_str().unwrap())}]}})
        }
        _ => json!({"error": {"code": -32602, "message": format!("the app has no tool {tool:?}")}}),
    };
    Json(json!({"jsonrpc": "2.0", "id": m["id"], "result": answer["result"], "error": answer["error"]}))
        .into_response()
}

/// The stand-in app on a port of this computer.
fn app(door: bool) -> Shared {
    let shared: Shared = Arc::new(Mutex::new(App {
        door,
        enter: true,
        ..Default::default()
    }));
    let state = shared.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap()).unwrap();
                let app = Router::new()
                    .route("/.well-known/dolton", get(well_known))
                    .route("/api/dolton/mcp", post(tools))
                    .with_state(state);
                axum::serve(listener, app).await.unwrap();
            });
    });
    let addr = rx.recv().unwrap();
    shared.lock().unwrap().base = format!("http://{addr}");
    shared
}

#[test]
fn an_app_with_a_door_lets_in_the_agents_of_its_team_only() {
    let a = app(true);
    let base = a.lock().unwrap().base.clone();
    let dir = tempfile::tempdir().unwrap();
    let doors = Doors::with(dir.path(), true).unwrap();
    // the owner of the app puts the team's public key in the app's settings
    a.lock().unwrap().key = doors.public();
    let web = format!("{base}/deals");

    // an agent: the app's tools, each call under the agent's own id
    let tools = doors.tools(&web, "chief-of-staff").unwrap();
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, ["list_deals", "add_deal_note", "remove_deal"]);
    let got = doors
        .call(&web, "chief-of-staff", "list_deals", &json!({}))
        .unwrap();
    assert_eq!(
        got["content"][0]["text"],
        "list_deals ran for chief-of-staff"
    );
    assert_eq!(
        a.lock().unwrap().calls,
        [("agent".into(), "chief-of-staff".into(), "list_deals".into())]
    );
    // the app's refusal comes back in its own words
    let e = doors
        .call(&web, "chief-of-staff", "drop_all", &json!({}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("the app has no tool \"drop_all\""), "{e}");

    // another team's key opens nothing
    let other = Doors::with(tempfile::tempdir().unwrap().path(), true).unwrap();
    let e = other.tools(&web, "sales").unwrap_err().to_string();
    assert!(
        e.contains("401") && e.contains("not signed by the team"),
        "{e}"
    );
    assert_eq!(a.lock().unwrap().calls.len(), 1);
}

#[test]
fn a_website_with_no_door_keeps_its_own_sign_in() {
    let a = app(false);
    let base = a.lock().unwrap().base.clone();
    let doors = Doors::with(tempfile::tempdir().unwrap().path(), true).unwrap();
    assert!(doors.found(&base).is_none());
    let e = doors.tools(&base, "sales").unwrap_err().to_string();
    assert!(e.contains("no door"), "{e}");
    // an address that is not https and not this computer is never asked
    let far = Doors::with(tempfile::tempdir().unwrap().path(), false).unwrap();
    assert!(far.found(&base).is_none());
}

#[test]
fn the_agents_of_a_team_use_the_tools_of_its_hosted_app_with_no_app_open() {
    let a = app(true);
    let base = a.lock().unwrap().base.clone();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        r#"{"name": "x", "person": "yara", "agents": [], "tabs": []}"#,
    )
    .unwrap();
    let mut h = Http::new(tmp.path());
    let doors = Doors::with(tmp.path(), true).unwrap();
    a.lock().unwrap().key = doors.public();
    h.doors = Some(doors);
    let tab: Tab = serde_json::from_value(json!({
        "id": "t1", "title": "Sales desk", "web": format!("{base}/"),
    }))
    .unwrap();

    // the list: the read of the page, then the app's own tools; a tool that only reads says so
    let tools = web_call(&h, &tab, "sales", &json!({"tools": true})).unwrap();
    let list: Vec<(&str, bool)> = tools["server"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["name"].as_str().unwrap(), t["reads"] == true))
        .collect();
    assert_eq!(
        list,
        [
            ("read_page", true),
            ("list_deals", true),
            ("add_deal_note", false),
            ("remove_deal", false)
        ]
    );

    // a tool of the app runs from the team's machine: no Dolton app is open here
    let op = json!({"call": "add_deal_note", "arguments": {"deal": "d1", "note": "called"}, "why": "the call of today"});
    let got = web_call(&h, &tab, "sales", &op).unwrap();
    assert_eq!(got["content"][0]["text"], "add_deal_note ran for sales");
    // the person sees what the agent did, and why
    let did = h.connector.did(0);
    assert_eq!(
        (
            did[0]["agent"].as_str(),
            did[0]["tool"].as_str(),
            did[0]["why"].as_str(),
            did[0]["ok"].as_bool()
        ),
        (
            Some("sales"),
            Some("add_deal_note"),
            Some("the call of today"),
            Some(true)
        )
    );
    // the read of the page still needs the person's open app
    let e = web_call(&h, &tab, "sales", &json!({"call": "read_page", "why": "x"}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("reads no web page by itself"), "{e}");
    // each call is kept with the names of its inputs and never a value, and a refusal with
    // its first words: the lessons of the calls come from these
    let did = h.connector.did(0);
    assert_eq!(did[0]["keys"], json!(["deal", "note"]));
    // the record is the team's own and is never cut: it has the input with its values,
    // what came back, and how long the call took
    assert!(
        did[0]["arguments"]
            .as_str()
            .unwrap()
            .contains("\"note\":\"called\""),
        "{}",
        did[0]
    );
    assert_eq!(did[0]["result"], "add_deal_note ran for sales");
    assert!(did[0]["ms"].is_u64());
    // another agent reads the whole record of an agent from the file, the newest first
    let whole = h.connector.record_of("sales", 10);
    assert_eq!(whole.len(), 2);
    assert_eq!(whole[1]["tool"], "add_deal_note");
    assert!(
        did[1]["error"]
            .as_str()
            .unwrap()
            .contains("reads no web page"),
        "{}",
        did[1]
    );
    // a tool whose last calls all failed: the team's agents are told so with the tools
    assert!(h.connector.lessons("t1").is_empty());
    for _ in 0..2 {
        let _ = web_call(&h, &tab, "sales", &json!({"call": "read_page", "why": "x"}));
    }
    let taught = h.connector.lessons("t1");
    assert_eq!(taught.len(), 1, "{taught:?}");
    assert!(
        taught[0].starts_with("read_page: its last 3 calls failed"),
        "{taught:?}"
    );
}

#[test]
fn a_door_with_tools_only_leaves_the_apps_own_sign_in_to_people() {
    let a = app(true);
    a.lock().unwrap().enter = false;
    let base = a.lock().unwrap().base.clone();
    let doors = Doors::with(tempfile::tempdir().unwrap().path(), true).unwrap();
    a.lock().unwrap().key = doors.public();
    let door = doors.found(&base).unwrap();
    assert_eq!((door.enter, door.tools.as_str()), (None, "/api/dolton/mcp"));
    // the agents have the tools
    assert_eq!(doors.tools(&base, "sales").unwrap().len(), 3);
}

#[test]
fn dolton_checks_that_the_part_of_an_app_follows_the_standard() {
    // an app that took the standard part: nothing to say
    let a = app(true);
    let base = a.lock().unwrap().base.clone();
    let doors = Doors::with(tempfile::tempdir().unwrap().path(), true).unwrap();
    a.lock().unwrap().key = doors.public();
    assert_eq!(doors.problems(&base), Vec::<String>::new());

    // an app that does not check the pass lets anyone in: Dolton says each case
    let b = app(true);
    let base = b.lock().unwrap().base.clone();
    b.lock().unwrap().key = doors.public();
    b.lock().unwrap().lax = true;
    let problems = doors.problems(&base);
    for what in [
        "a call with no pass",
        "a pass for another app",
        "a pass that is out of date",
        "a pass that the team did not sign",
    ] {
        assert!(
            problems
                .iter()
                .any(|p| p.contains(what) && p.contains("must refuse with 401")),
            "{what}: {problems:?}"
        );
    }
    // the answer is kept: the app is not asked again at once
    b.lock().unwrap().lax = false;
    assert_eq!(doors.problems(&base).len(), problems.len());
}

/// The team's service on a port of this computer.
fn service(h: &Http) -> String {
    let served = h.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap()).unwrap();
                axum::serve(listener, dolton_agent::http::router(served))
                    .await
                    .unwrap();
            });
    });
    format!("http://{}", rx.recv().unwrap())
}

#[test]
fn each_tool_of_an_app_has_a_rule_and_the_person_sees_what_the_agents_did() {
    let a = app(true);
    let base = a.lock().unwrap().base.clone();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        json!({"name": "x", "person": "pat", "agents": [{"name": "sales", "role": "Sales"}], "tabs": [
            {"id": "t1", "title": "Sales desk", "web": format!("{base}/"), "repo": "https://github.com/acme/desk"},
        ]})
        .to_string(),
    )
    .unwrap();
    let h = Http::new(tmp.path());
    a.lock().unwrap().key = h.doors.as_ref().unwrap().public();
    let tab = dolton_agent::workspace::Workspace::load(tmp.path())
        .unwrap()
        .tabs[0]
        .clone();
    let call = |tool: &str, input: Value| {
        web_call(
            &h,
            &tab,
            "sales",
            &json!({"call": tool, "arguments": input, "why": "the reply of today"}),
        )
    };
    let ran = |a: &Shared| -> Vec<String> {
        a.lock()
            .unwrap()
            .calls
            .iter()
            .map(|c| c.2.clone())
            .collect()
    };
    let rules = || -> Vec<String> {
        web_call(&h, &tab, "sales", &json!({"tools": true})).unwrap()["server"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .map(|t| t["rule"].as_str().unwrap().to_string())
            .collect()
    };
    // a tool that the app marks as one that cannot be undone asks first; the others run
    assert_eq!(rules(), ["allowed", "allowed", "ask"]);

    // a tool that runs: the call is kept with the agent and its reason
    call("add_deal_note", json!({"deal": "d1"})).unwrap();
    assert_eq!(ran(&a), ["add_deal_note"]);

    // a tool that asks: nothing runs, and the agent reads why
    let e = call("remove_deal", json!({"deal": "d1"}))
        .unwrap_err()
        .to_string();
    assert!(
        e.starts_with("Nothing ran: the person must say yes to each call of remove_deal")
            && e.contains("ask with to person"),
        "{e}"
    );
    assert_eq!(ran(&a), ["add_deal_note"]);

    // a rule that a person set before (the file of the team keeps it) holds
    std::fs::write(
        tmp.path().join(dolton_agent::door::RULES),
        json!({"t1": {"add_deal_note": "off", "remove_deal": "allowed"}}).to_string(),
    )
    .unwrap();
    assert_eq!(rules(), ["allowed", "off", "allowed"]);
    let e = call("add_deal_note", json!({})).unwrap_err().to_string();
    assert!(e.contains("turned add_deal_note off"), "{e}");
    call("remove_deal", json!({"deal": "d1"})).unwrap();
    assert_eq!(ran(&a), ["add_deal_note", "remove_deal"]);

    // what the agents did stays after the service starts again, also what did not run
    let did: Vec<(String, bool)> = dolton_agent::connector::Relay::kept(tmp.path())
        .did(0)
        .iter()
        .map(|d| (d["tool"].as_str().unwrap().to_string(), d["ok"] == true))
        .collect();
    assert_eq!(
        did,
        [
            ("add_deal_note".to_string(), true),
            ("remove_deal".to_string(), false),
            ("add_deal_note".to_string(), false),
            ("remove_deal".to_string(), true),
        ]
    );
    // the person's screen reads the same record
    let at = service(&h);
    let seen: Value = ureq::get(&format!("{at}/api/connectors/activity"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    let list = seen["activity"].as_array().unwrap();
    assert_eq!(list.len(), 4, "{seen}");
    assert_eq!(
        (list[0]["tool"].as_str(), list[0]["why"].as_str()),
        (Some("add_deal_note"), Some("the reply of today"))
    );
}

/// A proof against a running app, not a stand-in. `DOOR_PROOF_DIR` is a folder
/// that keeps a test team's key; the test prints the public key, which the
/// app takes as `DOLTON_TEAM_KEY`. With `DOOR_PROOF_APP` (the app's address
/// on this computer) it then goes the whole way: the door, the tools, one call of
/// each tool that only reads, a refusal, and another team's key. It prints counts,
/// never the rows of the app.
#[test]
#[ignore = "needs a running app: DOOR_PROOF_DIR, DOOR_PROOF_APP"]
fn proof_against_a_running_app() {
    let dir = std::env::var("DOOR_PROOF_DIR").expect("DOOR_PROOF_DIR");
    std::fs::create_dir_all(&dir).unwrap();
    let doors = Doors::with(std::path::Path::new(&dir), true).unwrap();
    println!("KEY {}", doors.public());
    let Ok(app) = std::env::var("DOOR_PROOF_APP") else {
        return;
    };
    let door = doors.found(&app).expect("the app says that it has a door");
    println!("DOOR {door:?}");
    let tools = doors.tools(&app, "chief-of-staff").unwrap();
    for t in &tools {
        let reads = t["annotations"]["readOnlyHint"] == true;
        let name = t["name"].as_str().unwrap();
        let needs = !t["inputSchema"]["required"].is_null();
        if !reads || needs {
            println!("TOOL {name} reads={reads}");
            continue;
        }
        let got = doors
            .call(&app, "chief-of-staff", name, &json!({"limit": 1}))
            .unwrap();
        let out: Value =
            serde_json::from_str(got["content"][0]["text"].as_str().unwrap_or("")).unwrap();
        println!(
            "TOOL {name} reads=true ran: total {} shown {}",
            out["total"], out["shown"]
        );
    }
    // a refusal comes back as the app's own words, not as a failure of the call
    if let Some(first) = tools
        .iter()
        .find(|t| !t["inputSchema"]["required"].is_null())
    {
        let got = doors
            .call(
                &app,
                "chief-of-staff",
                first["name"].as_str().unwrap(),
                &json!({}),
            )
            .unwrap();
        println!(
            "REFUSAL isError={} {}",
            got["isError"], got["content"][0]["text"]
        );
    }
    // one more call, when the test is given one: `{"tool": …, "arguments": {…}}`
    if let Ok(call) = std::env::var("DOOR_PROOF_CALL") {
        let call: Value = serde_json::from_str(&call).unwrap();
        let got = doors
            .call(
                &app,
                "chief-of-staff",
                call["tool"].as_str().unwrap(),
                &call["arguments"],
            )
            .unwrap();
        println!(
            "CALL isError={} {}",
            got["isError"], got["content"][0]["text"]
        );
    }
    let other = Doors::with(tempfile::tempdir().unwrap().path(), true).unwrap();
    println!("OTHER TEAM {}", other.tools(&app, "sales").unwrap_err());
}

/// One call of an agent at the team's service, as the hub of its session makes it: the
/// answer, or the words of the refusal.
fn agent_call(at: &str, agent: &str, op: Value) -> Result<Value, String> {
    match ureq::post(&format!("{at}/api/connector/call"))
        .send_json(json!({"tab": "t1", "agent": agent, "op": op}))
    {
        Ok(r) => Ok(r.into_json().unwrap()),
        Err(ureq::Error::Status(_, r)) => Err(r.into_string().unwrap()),
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn a_person_sets_an_agent_to_read_and_sets_a_limit_for_one_day() {
    let a = app(true);
    let base = a.lock().unwrap().base.clone();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        json!({"name": "x", "person": "pat", "agents": [{"name": "sales", "role": "Sales"}, {"name": "ops", "role": "Ops"}], "tabs": [
            {"id": "t1", "title": "Desk", "web": format!("{base}/"), "repo": "https://github.com/acme/desk"},
        ]})
        .to_string(),
    )
    .unwrap();
    let h = Http::new(tmp.path());
    a.lock().unwrap().key = h.doors.as_ref().unwrap().public();
    let at = service(&h);
    let set = |access: Value| -> Value {
        ureq::post(&format!("{at}/api/applications"))
            .send_json(json!({"access": access}))
            .unwrap()
            .into_json()
            .unwrap()
    };
    let note = |agent: &str| {
        agent_call(
            &at,
            agent,
            json!({"call": "add_deal_note", "arguments": {"deal": "d1"}, "why": "a note", "task": "ws#3"}),
        )
    };
    let list = |agent: &str| {
        agent_call(
            &at,
            agent,
            json!({"call": "list_deals", "arguments": {}, "why": "look"}),
        )
    };

    // write is the level of each agent at first: each tool runs
    note("sales").unwrap();

    // Read: the tools that only read run, and a tool that changes a thing does not
    assert_eq!(
        set(json!({"id": "t1", "agent": "sales", "level": "read"}))["read"],
        json!(["sales"])
    );
    list("sales").unwrap();
    let e = note("sales").unwrap_err();
    assert!(
        e.contains("your level in \\\"Desk\\\" is Read")
            && e.contains("add_deal_note changes a thing"),
        "{e}"
    );
    // its list of tools says which are not for it; another agent is not touched
    let tools = agent_call(&at, "sales", json!({"tools": true})).unwrap();
    let rules: Vec<(&str, &str)> = tools["server"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["name"].as_str().unwrap(),
                t["rule"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert!(
        rules.contains(&("add_deal_note", "off")) && !rules.contains(&("list_deals", "off")),
        "{rules:?}"
    );
    note("ops").unwrap();

    // a wrong level is refused, and write gives each tool back
    assert!(ureq::post(&format!("{at}/api/applications"))
        .send_json(json!({"access": {"id": "t1", "agent": "sales", "level": "all"}}))
        .is_err());
    assert_eq!(
        set(json!({"id": "t1", "agent": "sales", "level": "write"}))["read"],
        json!([])
    );
    note("sales").unwrap();

    // the limit of one day is for each agent: sales made 3 calls that ran or were refused
    // by the app's side, ops made 1
    assert_eq!(set(json!({"id": "t1", "daily": 3}))["daily"], 3);
    let e = list("sales").unwrap_err();
    assert!(e.contains("the person set 3 for one day"), "{e}");
    list("ops").unwrap();
    assert_eq!(set(json!({"id": "t1", "daily": 0}))["daily"], 0);
    list("sales").unwrap();

    // the record keeps the task that a call was for
    let did = h.connector.record_of("sales", 50);
    assert!(did.iter().any(|d| d["task"] == "ws#3"), "{did:?}");
}
