//! What an agent changed in a connected product comes back into the talk: one line in the
//! conversation that the agent works on, with the product, the act and the address of the
//! item. Each test goes the whole way: the agent's tool `app_call`, the stand-in product
//! (`product`), and what the person's screen reads (`GET /api/talk/conversations`).

mod product;

use dolton_agent::signin::Signins;
use product::{agent_call, product, sign_in, Shared};
use serde_json::{json, Value};

/// A team with the product "Tracker" signed in and one conversation (`ws#1`) of the
/// person with the agent `builder`. Gives the folder, the address of the service and the
/// product.
fn team() -> (tempfile::TempDir, String, Shared) {
    let p = product();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Lakeside", "person": "pat",
            "agents": [{"name": "builder", "role": ""}, {"name": "reviewer", "role": ""}],
            "tabs": [{"id": "t2", "title": "Tracker", "kind": "site", "url": "http://127.0.0.1:1/", "connector": connector}],
        })
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let signins = Signins::with(&dir, Some("k"), true).unwrap();
    sign_in(&signins, &p, "t2", "pat", "");
    let mut h = dolton_agent::http::Http::new(&dir);
    h.signins = Some(signins);
    let asked = h
        .inbox
        .asks
        .open(
            "pat",
            "File the faults of the review",
            "builder",
            &json!({}),
        )
        .unwrap();
    assert_eq!(asked["id"], "ws#1");
    let base = dolton_agent::http::serve(0, h).unwrap();
    dolton_agent::service::write_service_file(&dir, &base).unwrap();
    (tmp, base, p)
}

/// One call of a tool of the product by an agent, for the conversation `ws#1`.
fn call(base: &str, agent: &str, tool: &str, arguments: Value) -> (String, bool) {
    agent_call(
        base,
        agent,
        "app",
        json!({"tab": "Tracker", "tool": tool, "arguments": arguments, "why": "The review found it", "task": "ws#1"}),
    )
}

/// What the person's screen reads of the talk.
fn talk(base: &str) -> Value {
    ureq::get(&format!("{base}/api/talk/conversations"))
        .call()
        .unwrap()
        .into_json()
        .unwrap()
}

/// The lines of acts of the conversation `ws#1`.
fn lines(base: &str) -> Vec<Value> {
    let all = talk(base);
    let c = all["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "ws#1")
        .unwrap()
        .clone();
    c["acts"].as_array().unwrap().clone()
}

#[test]
fn an_item_that_an_agent_makes_shows_as_one_line_with_the_product_the_act_and_a_link() {
    let (_tmp, base, _p) = team();
    let (words, refused) = call(
        &base,
        "builder",
        "save_issue",
        json!({"title": "The total is wrong"}),
    );
    assert!(!refused, "{words}");
    let lines = lines(&base);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert_eq!(
        (
            line["agent"].as_str(),
            line["agent_name"].as_str(),
            line["product"].as_str()
        ),
        (Some("builder"), Some("Builder"), Some("Tracker")),
        "{line}"
    );
    assert_eq!(line["failed"], 0);
    let item = &line["items"][0];
    // the act in the product's own words for the tool, and where the item is
    assert_eq!(item["act"], "Make an issue");
    assert_eq!(item["ok"], true);
    assert_eq!(
        item["url"],
        "https://issues.example.test/lakeside/issue/ZAC-201?view=full"
    );
    // the line is in this conversation only, and not among the acts with no conversation
    assert_eq!(talk(&base)["acts"], json!([]));
}

#[test]
fn a_call_that_only_reads_makes_no_line() {
    let (_tmp, base, p) = team();
    for tool in ["get_issue", "list_meetings"] {
        let (words, refused) = call(&base, "builder", tool, json!({}));
        assert!(!refused, "{words}");
    }
    assert!(
        p.lock().unwrap().calls.iter().any(|c| c.1 == "get_issue"),
        "the read reached the product"
    );
    assert_eq!(lines(&base), Vec::<Value>::new());
    assert_eq!(talk(&base)["acts"], json!([]));
}

#[test]
fn ten_changes_in_one_piece_of_work_show_as_one_line_that_holds_the_ten() {
    let (_tmp, base, _p) = team();
    for n in 0..10 {
        let (words, refused) = call(
            &base,
            "builder",
            "save_issue",
            json!({"title": format!("Fault {n}")}),
        );
        assert!(!refused, "{words}");
    }
    let lines = lines(&base);
    assert_eq!(lines.len(), 1, "one line, not ten: {lines:?}");
    let items = lines[0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 10);
    // the oldest first, each with its own item
    assert!(items[0]["url"].as_str().unwrap().contains("ZAC-201"));
    assert!(items[9]["url"].as_str().unwrap().contains("ZAC-210"));
    // an agent that is not in the conversation puts no line into it: its change shows
    // on its own page
    let (_, refused) = call(
        &base,
        "reviewer",
        "save_issue",
        json!({"title": "One more"}),
    );
    assert!(!refused);
    assert_eq!(self::lines(&base).len(), 1);
    assert_eq!(talk(&base)["acts"][0]["agent"], "reviewer");
}

#[test]
fn a_call_that_the_product_refused_shows_as_a_failure_with_the_products_words() {
    let (_tmp, base, _p) = team();
    let (words, _) = call(&base, "builder", "close_cycle", json!({"cycle": 12}));
    assert!(
        words.contains("Cycle 12 is locked"),
        "the agent reads the refusal: {words}"
    );
    let lines = lines(&base);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["failed"], 1);
    let item = &lines[0]["items"][0];
    assert_eq!(item["ok"], false);
    assert_eq!(item["act"], "Close cycle");
    assert!(
        item["error"]
            .as_str()
            .unwrap()
            .starts_with("Cycle 12 is locked by its owner."),
        "{item}"
    );
    assert_eq!(item["url"], Value::Null);
}

#[test]
fn a_line_holds_no_key_and_no_content_of_the_item() {
    let (_tmp, base, p) = team();
    call(
        &base,
        "builder",
        "save_issue",
        json!({"title": "Plan Heron: the price list of the spring"}),
    );
    call(
        &base,
        "builder",
        "close_cycle",
        json!({"note": "Plan Heron"}),
    );
    // an act with no conversation shows on the page of its agent: the same rule holds
    agent_call(
        &base,
        "builder",
        "app",
        json!({"tab": "Tracker", "tool": "save_issue", "arguments": {"title": "Plan Heron, part two"}, "why": "Plan Heron"}),
    );
    let all = talk(&base);
    assert_eq!(all["acts"].as_array().unwrap().len(), 1, "{all}");
    let text = all.to_string();
    let token = p.lock().unwrap().good[0].clone();
    for secret in [
        token.as_str(),
        // the key in the address of the item, and the key in the product's refusal
        "sk_made_up",
        "access_token",
        "9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c",
        // the input of the call, the reason of the agent, and the content of the answer
        "Plan Heron",
        "31 percent",
    ] {
        assert!(
            !text.contains(secret),
            "{secret} is in what the screen reads: {text}"
        );
    }
    // the refusal keeps the product's words, less the key
    assert!(
        text.contains("Cycle 12 is locked by its owner. Request [removed]"),
        "{text}"
    );
}

#[test]
fn an_agent_that_is_turned_off_is_refused_and_no_line_says_that_it_acted() {
    let (_tmp, base, p) = team();
    ureq::post(&format!("{base}/api/applications"))
        .send_json(json!({"access": {"id": "t2", "agent": "builder", "level": "off"}}))
        .unwrap();
    let before = p.lock().unwrap().calls.len();
    let (words, refused) = call(&base, "builder", "save_issue", json!({"title": "A try"}));
    assert!(
        refused && words.contains("A person turned \"Tracker\" off for you"),
        "{words}"
    );
    assert_eq!(
        p.lock().unwrap().calls.len(),
        before,
        "nothing reached the product"
    );
    let all = talk(&base);
    assert_eq!(lines(&base), Vec::<Value>::new());
    assert_eq!(all["acts"], json!([]));
    assert!(!all.to_string().contains("Make an issue"), "{all}");
}

#[test]
fn a_call_that_names_no_conversation_goes_to_the_one_that_the_agents_session_took() {
    let (_tmp, base, _p) = team();
    let s = product::AgentSession::open(&base, "builder");
    let no_task = |s: &product::AgentSession| {
        s.call(
            "app",
            json!({"tab": "Tracker", "tool": "save_issue", "arguments": {"title": "A fault"}, "why": "The review found it"}),
        )
    };
    // the agent has taken no message yet: its act is for no conversation
    assert!(!no_task(&s).1);
    assert_eq!(lines(&base), Vec::<Value>::new());
    assert_eq!(talk(&base)["acts"].as_array().unwrap().len(), 1);
    // it takes the person's message, as each agent does: the next act is for that work
    let (words, _) = s.call("wait_for_work", json!({"timeout_s": 5}));
    assert!(words.contains("File the faults of the review"), "{words}");
    assert!(!no_task(&s).1);
    let lines = lines(&base);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["items"].as_array().unwrap().len(), 1);
    // the line stands after the message that asked for the work, in the same second too
    let all = talk(&base);
    let asked = all["conversations"][0]["messages"][0]["at"]
        .as_str()
        .unwrap();
    let acted = lines[0]["at"].as_str().unwrap();
    let ms = dolton_core::collab::ms_of_rfc3339;
    assert!(ms(acted) > ms(asked), "{acted} is not after {asked}");
}

#[test]
fn the_lines_are_there_after_the_service_starts_again() {
    let (tmp, base, _p) = team();
    call(
        &base,
        "builder",
        "save_issue",
        json!({"title": "The total is wrong"}),
    );
    assert_eq!(lines(&base).len(), 1);
    // a second service on the same folder reads the kept acts
    let again = dolton_agent::http::serve(0, dolton_agent::http::Http::new(tmp.path())).unwrap();
    assert_eq!(lines(&again).len(), 1);
}
