//! The sign-in to a connected product on the team's machine, end to end
//! against a stand-in product (`product`). The person's browser is the test itself.

mod product;

use dolton_agent::signin::Signins;
use product::{agent_call, approve, product, BACK};
use serde_json::{json, Value};

#[test]
fn a_person_signs_in_once_and_the_team_reads_the_product_with_no_app_open() {
    let p = product();
    let dir = tempfile::tempdir().unwrap();
    let signins = Signins::with(dir.path(), Some("the team's secret"), true).unwrap();
    let connector = format!("{}/mcp", p.lock().unwrap().base);

    // no sign-in yet: nothing runs
    assert!(signins.get("t2", "yara").is_none());
    assert!(signins
        .tools("t2", "yara")
        .unwrap_err()
        .to_string()
        .contains("yara is not signed in"));

    // the start: the product's own approval page, and Dolton registered with where the browser comes back
    let start = signins.begin("t2", &connector, BACK, "yara").unwrap();
    let state = approve(&p, start["url"].as_str().unwrap());
    assert_eq!(state, start["state"]);
    assert_eq!(
        p.lock().unwrap().registered[0]["redirect_uris"],
        json!([BACK])
    );
    assert_eq!(
        p.lock().unwrap().registered[0]["token_endpoint_auth_method"],
        "none"
    );

    // a wrong code is refused by the product, and the sign-in must start again
    let e = signins.finish(&state, "bad-code").unwrap_err().to_string();
    assert!(e.contains("gave no token"), "{e}");
    assert!(signins
        .finish(&state, "good-code")
        .unwrap_err()
        .to_string()
        .contains("not open any more"));

    let start = signins.begin("t2", &connector, BACK, "yara").unwrap();
    let state = approve(&p, start["url"].as_str().unwrap());
    let (tab, kept) = signins.finish(&state, "good-code").unwrap();
    assert_eq!(
        (tab.as_str(), kept.by.as_str(), kept.tools, kept.views),
        ("t2", "yara", 9, false)
    );
    // a state works once
    assert!(signins.finish(&state, "good-code").is_err());

    // the token is on disk only sealed
    let sealed = std::fs::read(dir.path().join(format!(
        "connectors/t2.{}.sealed",
        "yara".bytes().map(|b| format!("{b:02x}")).collect::<String>()
    )))
    .unwrap();
    let text = String::from_utf8_lossy(&sealed);
    assert!(
        !text.contains("access-") && !text.contains("refresh-"),
        "the file is sealed"
    );

    // the team reads the product: the tools, and one call, through an event stream
    let tools = signins.tools("t2", "yara").unwrap();
    assert_eq!(
        tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "list_meetings",
            "delete_meeting",
            "firm_rows",
            "save_issue",
            "get_issue",
            "rename_board",
            "close_cycle",
            "whoami",
            "list_mail"
        ]
    );
    let got = signins
        .call(
            "t2",
            "yara",
            "list_meetings",
            &json!({"since": "2026-11-01"}),
        )
        .unwrap();
    assert!(got["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Gulf Haul"));
    assert!(
        p.lock().unwrap().calls.iter().all(|c| c.2 == "access-1"),
        "each call carried the token"
    );

    // a long answer is cut, and says so
    let long = signins.call("t2", "yara", "long", &json!({})).unwrap();
    let parts = long["content"].as_array().unwrap();
    assert_eq!(
        parts[0]["text"].as_str().unwrap().chars().count(),
        dolton_agent::signin::TEXT_MOST
    );
    assert!(parts[1]["text"].as_str().unwrap().contains("is cut here"));

    // the product stops taking the token (it ended): the machine renews it once and goes on
    p.lock().unwrap().good.clear();
    let again = signins
        .call("t2", "yara", "list_meetings", &json!({}))
        .unwrap();
    assert!(again["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Gulf Haul"));
    assert_eq!(p.lock().unwrap().refreshes, 1);
    assert_eq!(signins.get("t2", "yara").unwrap().access_token, "access-2");

    // a new start of the machine: the sign-in is still there
    let later = Signins::with(dir.path(), Some("the team's secret"), true).unwrap();
    assert_eq!(later.tools("t2", "yara").unwrap().len(), 9);

    // the person ends the sign-in: nothing runs any more
    assert!(later.remove("t2", "yara"));
    assert!(later.tools("t2", "yara").is_err());
}

#[test]
fn a_sign_in_that_the_product_ends_is_said_and_not_tried_again() {
    let p = product();
    p.lock().unwrap().expires_in = 30;
    let dir = tempfile::tempdir().unwrap();
    let signins = Signins::with(dir.path(), Some("k"), true).unwrap();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    let start = signins.begin("t3", &connector, BACK, "yara").unwrap();
    let state = approve(&p, start["url"].as_str().unwrap());
    signins.finish(&state, "good-code").unwrap();
    assert_eq!(
        dolton_agent::signin::public("t3", &signins.get("t3", "yara").unwrap())["signed_in"],
        true
    );
    // the product refuses the renewal: the screens say that the sign-in ended, with why
    p.lock().unwrap().no_renewal = true;
    let e = signins
        .call("t3", "yara", "list_meetings", &json!({}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("could not be renewed"), "{e}");
    let shown = dolton_agent::signin::public("t3", &signins.get("t3", "yara").unwrap());
    assert_eq!(shown["signed_in"], false, "{shown}");
    assert!(
        shown["ended"]
            .as_str()
            .unwrap()
            .contains("the code or its proof is wrong"),
        "{shown}"
    );
    // and the product is not asked again with a sign-in that ended
    let tries = p.lock().unwrap().refreshes;
    let e = signins
        .call("t3", "yara", "list_meetings", &json!({}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("ended") && e.contains("signs in again"), "{e}");
    assert_eq!(p.lock().unwrap().refreshes, tries);
    // a new sign-in of the person makes it good again
    p.lock().unwrap().no_renewal = false;
    let start = signins.begin("t3", &connector, BACK, "yara").unwrap();
    let state = approve(&p, start["url"].as_str().unwrap());
    signins.finish(&state, "good-code").unwrap();
    assert_eq!(
        dolton_agent::signin::public("t3", &signins.get("t3", "yara").unwrap())["signed_in"],
        true
    );
}

#[test]
fn a_token_that_ends_soon_is_renewed_before_the_call() {
    let p = product();
    p.lock().unwrap().expires_in = 30;
    let dir = tempfile::tempdir().unwrap();
    let signins = Signins::with(dir.path(), Some("k"), true).unwrap();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    let start = signins.begin("t3", &connector, BACK, "yara").unwrap();
    let state = approve(&p, start["url"].as_str().unwrap());
    signins.finish(&state, "good-code").unwrap();
    // it ends in 30 seconds: each use renews it first
    let before = p.lock().unwrap().refreshes;
    assert!(
        before >= 1,
        "the read of the tools at the sign-in renewed it"
    );
    signins
        .call("t3", "yara", "list_meetings", &json!({}))
        .unwrap();
    assert!(p.lock().unwrap().refreshes > before);
    let last = p.lock().unwrap().calls.last().unwrap().2.clone();
    assert_eq!(last, signins.get("t3", "yara").unwrap().access_token);
}

#[test]
fn an_agent_reads_and_changes_data_at_any_time_with_the_sign_in_of_the_team() {
    let p = product();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("workspace.json"),
        r#"{"name": "ACME", "person": "yara", "agents": [], "tabs": []}"#,
    )
    .unwrap();
    let mut h = dolton_agent::http::Http::new(dir.path());
    let signins = Signins::with(dir.path(), Some("k"), true).unwrap();
    h.signins = Some(signins.clone());
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    let call = |op: Value| dolton_agent::http::signed_in_call(&h, "t2", "Granola", "yara", &op);

    // no sign-in on the machine: the call goes the old way (the Dolton app)
    assert!(call(json!({"tools": true})).unwrap().is_none());

    let start = signins.begin("t2", &connector, BACK, "yara").unwrap();
    let state = approve(&p, start["url"].as_str().unwrap());
    signins.finish(&state, "good-code").unwrap();

    let tools = call(json!({"tools": true})).unwrap().unwrap();
    assert_eq!(tools["server"][0]["name"], "list_meetings");
    assert_eq!(
        (
            tools["server"][0]["reads"].clone(),
            tools["server"][1]["reads"].clone()
        ),
        (json!(true), json!(false))
    );

    let read = call(json!({"call": "list_meetings", "arguments": {}, "why": "context"}))
        .unwrap()
        .unwrap();
    assert!(read["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Gulf Haul"));

    // a tool that changes data runs at any time too: Dolton is the gateway, and nobody
    // keeps its app open
    assert!(
        call(json!({"call": "delete_meeting", "arguments": {}, "why": "x"}))
            .unwrap()
            .is_some()
    );
    assert!(p
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|c| c.1 == "delete_meeting"));

    let e = call(json!({"call": "no_such_tool", "arguments": {}, "why": "x"}))
        .unwrap_err()
        .to_string();
    assert!(e.contains("has no tool"), "{e}");
}

/// The gateway (16 Nov 2026): an agent of a team reaches a product through Dolton, with the
/// sign-in of the team and no Dolton app open, and Dolton keeps each call for the person.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_of_a_team_uses_a_product_through_dolton_and_each_call_is_kept() {
    let p = product();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Lakeside", "person": "pat", "agents": [{"name": "builder", "role": ""}, {"name": "reviewer", "role": ""}], "tabs": [
            {"id": "t2", "title": "Granola", "kind": "site", "url": "http://127.0.0.1:1/", "connector": connector},
        ]})
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let signins = Signins::with(&dir, Some("k"), true).unwrap();
    let start = signins.begin("t2", &connector, BACK, "pat").unwrap();
    let state = approve(&p, start["url"].as_str().unwrap());
    signins.finish(&state, "good-code").unwrap();

    let ws = dir.clone();
    tokio::task::spawn_blocking(move || {
        let mut h = dolton_agent::http::Http::new(&ws);
        h.signins = Some(signins);
        let base = dolton_agent::http::serve(0, h).unwrap();
        dolton_agent::service::write_service_file(&ws, &base).unwrap();

        // the tools of the product are there for the agent
        let (words, refused) = agent_call(&base, "builder", "app", json!({"tab": "Granola"}));
        assert!(
            !refused && words.contains("list_meetings (only reads)") && words.contains("delete_meeting"),
            "{words}"
        );
        // a call says why; with no reason nothing runs
        let (words, refused) = agent_call(
            &base,
            "builder",
            "app",
            json!({"tab": "Granola", "tool": "list_meetings", "arguments": {}}),
        );
        assert!(refused && words.contains("Give why"), "{words}");
        let (words, refused) = agent_call(
            &base,
            "builder",
            "app",
            json!({"tab": "Granola", "tool": "list_meetings", "arguments": {}, "why": "Read the last meeting with the customer"}),
        );
        assert!(!refused && words.contains("Gulf Haul"), "{words}");
        // a tool that changes data runs too, and a tool that the product does not have is said
        let (words, refused) = agent_call(
            &base,
            "builder",
            "app",
            json!({"tab": "Granola", "tool": "delete_meeting", "arguments": {}, "why": "The meeting was a test"}),
        );
        // a tool that deletes waits for the yes of the person (`consent`)
        assert!(refused && words.contains("person_said_yes true"), "{words}");
        let (words, refused) = agent_call(
            &base,
            "builder",
            "app",
            json!({"tab": "Granola", "tool": "delete_meeting", "arguments": {}, "why": "The meeting was a test", "person_said_yes": true}),
        );
        assert!(!refused, "{words}");
        let (words, refused) = agent_call(
            &base,
            "builder",
            "app",
            json!({"tab": "Granola", "tool": "no_such_tool", "arguments": {}, "why": "A try"}),
        );
        assert!(refused && words.contains("has no tool"), "{words}");

        // the person sees each call: who, the tool, the reason, and if it ran
        let lines: Vec<Value> = std::fs::read_to_string(ws.join(dolton_agent::connector::DEEDS))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let did = json!({"activity": lines});
        let kept: Vec<(&str, &str, &str, bool)> = did["activity"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                (
                    d["agent"].as_str().unwrap(),
                    d["tool"].as_str().unwrap(),
                    d["why"].as_str().unwrap(),
                    d["ok"] == true,
                )
            })
            .collect();
        assert_eq!(
            kept,
            [
                ("builder", "list_meetings", "Read the last meeting with the customer", true),
                // the call that was held is kept too, as one that did not run
                ("builder", "delete_meeting", "The meeting was a test", false),
                ("builder", "delete_meeting", "The meeting was a test", true),
                ("builder", "no_such_tool", "A try", false),
            ],
            "{did}"
        );
        assert!(did["activity"].as_array().unwrap().iter().all(|d| d["tab"] == "t2"));
        // a workspace with one person: its agents have no person of their own, and each
        // call went out under the sign-in of the one person, with nothing new to do
        assert!(p.lock().unwrap().calls.iter().all(|c| c.2 == "access-1"));
        assert!(p.lock().unwrap().calls.iter().any(|c| c.1 == "delete_meeting"));

        // access: a person turns this agent off for the product. Nothing of it runs for
        // that agent, and nothing reaches the product; another agent uses it as before
        let access = |on: bool| {
            ureq::post(&format!("{base}/api/applications"))
                .send_json(json!({"access": {"id": "t2", "agent": "builder", "on": on}}))
                .unwrap()
                .into_json::<Value>()
                .unwrap()
        };
        assert_eq!(access(false)["off"], json!(["builder"]));
        let before = p.lock().unwrap().calls.len();
        let (words, refused) = agent_call(
            &base,
            "builder",
            "app",
            json!({"tab": "Granola", "tool": "list_meetings", "arguments": {}, "why": "A try"}),
        );
        assert!(
            refused && words.contains("A person turned \"Granola\" off for you"),
            "{words}"
        );
        assert_eq!(p.lock().unwrap().calls.len(), before, "it did not reach the product");
        let (words, refused) = agent_call(
            &base,
            "reviewer",
            "app",
            json!({"tab": "Granola", "tool": "list_meetings", "arguments": {}, "why": "Read the meetings"}),
        );
        assert!(!refused && words.contains("Gulf Haul"), "{words}");
        assert_eq!(access(true)["off"], json!([]));
        let (_, refused) = agent_call(&base, "builder", "app", json!({"tab": "Granola"}));
        assert!(!refused);
    })
    .await
    .unwrap();
}

#[test]
fn the_question_that_asks_for_a_sign_in_ends_when_the_team_has_the_sign_in() {
    let p = product();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("workspace.json"),
        r#"{"name": "ACME", "person": "yara", "agents": [{"name": "builder", "role": ""}], "tabs": [{"id": "t2", "title": "Granola"}]}"#,
    )
    .unwrap();
    let mut h = dolton_agent::http::Http::new(dir.path());
    let signins = Signins::with(dir.path(), Some("k"), true).unwrap();
    h.signins = Some(signins.clone());
    let ask = |words: &str| {
        h.inbox
            .asks
            .open("builder", words, "yara", &json!({}))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let for_sign_in = ask(&format!(
        "{} open Granola under Applications and press Sign in.",
        dolton_agent::talk::signin_ask("Granola")
    ));
    let other = ask("Which price is right for the plan?");
    let done = |id: &str| -> bool {
        dolton_agent::talk::conversations(&h)
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap()["done"]
            == true
    };
    // no sign-in yet: the question waits for the person
    assert!(!done(&for_sign_in) && !done(&other));

    let connector = format!("{}/mcp", p.lock().unwrap().base);
    let start = signins.begin("t2", &connector, BACK, "yara").unwrap();
    let state = approve(&p, start["url"].as_str().unwrap());
    signins.finish(&state, "good-code").unwrap();

    // the team has the sign-in: the question is done, and nobody had to answer it; a
    // question about another thing stays
    assert!(done(&for_sign_in));
    assert!(!done(&other));
}

/// A product that asks for no sign-in (a public server): a person is in at once with no
/// token, and its tools run. A product that asks for a sign-in is not open.
#[test]
fn a_product_that_asks_for_no_sign_in_is_open_with_no_token() {
    let p = product();
    let dir = tempfile::tempdir().unwrap();
    let signins = Signins::with(dir.path(), Some("the team's secret"), true).unwrap();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    // it asks for a sign-in: it is not open, and nothing is kept
    assert!(!signins.open_to("t2", &connector, "yara").unwrap());
    assert!(signins.get("t2", "yara").is_none());
    // now the product takes a call with no token
    p.lock().unwrap().good.push(String::new());
    assert!(signins.open_to("t2", &connector, "yara").unwrap());
    let kept = signins.get("t2", "yara").unwrap();
    assert!(kept.is_open() && kept.tools == 9, "{} tools", kept.tools);
    assert_eq!(dolton_agent::signin::public("t2", &kept)["open"], true);
    assert_eq!(signins.tools("t2", "yara").unwrap().len(), 9);
    // no token went to the product
    assert!(p
        .lock()
        .unwrap()
        .calls
        .iter()
        .all(|(_, _, token)| token.is_empty()));
    // a sign-in to it cannot start: it needs none
    let e = signins
        .begin("t2", &connector, BACK, "yara")
        .unwrap_err()
        .to_string();
    assert!(e.contains("did not ask for a sign-in"), "{e}");
}
