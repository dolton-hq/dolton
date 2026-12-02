//! A team of several people: each agent works for one person.

use serde_json::json;

fn team() -> (tempfile::TempDir, dolton_agent::http::Http) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("workspace.json"),
        r#"{"name": "Northwind", "person": "ana",
            "people": [{"id": "eli", "name": "Eli Novak"}],
            "agents": [
              {"name": "claude-code", "role": ""},
              {"name": "claude-code-eli", "role": "", "person": "eli", "personName": "Eli Novak"}
            ]}"#,
    )
    .unwrap();
    let h = dolton_agent::http::Http::new(dir.path());
    (dir, h)
}

#[test]
fn a_question_to_the_person_goes_to_the_person_of_the_agent_that_asks() {
    let (_dir, h) = team();
    dolton_agent::talk::say(&h, "claude-code-eli", "person", "Is the budget final?", "").unwrap();
    dolton_agent::talk::say(&h, "claude-code", "person", "Is the price final?", "").unwrap();
    let list = dolton_agent::talk::conversations(&h).unwrap();
    let to = |words: &str| {
        list.iter()
            .find(|c| c["title"].as_str().unwrap().contains(words))
            .unwrap()
            .clone()
    };
    let budget = to("budget");
    assert_eq!(
        (
            budget["to"].clone(),
            budget["person"].clone(),
            budget["person_name"].clone()
        ),
        (json!("eli"), json!("eli"), json!("Eli Novak"))
    );
    assert_eq!(to("price")["person"], json!("ana"));
    // one person's agents are known in this team: an agent is named as before
    assert_eq!(budget["from_name"], json!("Claude Code"));
}

#[test]
fn two_people_with_the_same_program_show_as_that_program_with_the_person_beside_it() {
    let (_dir, h) = team();
    let list = dolton_agent::talk::agents(&h).unwrap();
    let eli = list
        .iter()
        .find(|a| a["name"] == "claude-code-eli")
        .unwrap();
    assert_eq!(
        (eli["display"].clone(), eli["person_name"].clone()),
        (json!("Claude Code"), json!("Eli Novak"))
    );
    let words = dolton_agent::talk::agents_words(&list, "claude-code", None);
    assert!(
        words.contains("claude-code-eli, the agent of Eli Novak"),
        "{words}"
    );
}

#[test]
fn the_gateway_s_word_on_whose_agent_it_is_is_kept_and_the_person_joins_the_people() {
    let (_dir, h) = team();
    h.person_is("claude-code", "ana", "Ana Reyes").unwrap();
    let ws = dolton_agent::workspace::Workspace::load(&h.dir).unwrap();
    assert_eq!(ws.person_of_agent("claude-code"), "ana");
    assert_eq!(ws.person_of_agent("claude-code-eli"), "eli");
    // a person that the team did not know yet is one of its people from now on
    std::fs::write(
        h.dir.join("workspace.json"),
        r#"{"name": "N", "person": "ana", "agents": [{"name": "codex", "role": ""}]}"#,
    )
    .unwrap();
    h.person_is("codex", "ben", "Ben Okafor").unwrap();
    let ws = dolton_agent::workspace::Workspace::load(&h.dir).unwrap();
    assert!(ws.people().others.contains(&"ben".to_string()));
    assert_eq!(ws.person_of_agent("codex"), "ben");
}

#[test]
fn more_words_on_a_question_that_the_person_did_not_answer_keep_it_in_needs_you() {
    let (_dir, h) = team();
    dolton_agent::talk::say(&h, "claude-code", "person", "Is the price final?", "").unwrap();
    let id = dolton_agent::talk::conversations(&h).unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let words = dolton_agent::talk::say_more(
        &h,
        "claude-code",
        &id,
        "I need it for the email of today.",
        false,
    )
    .unwrap();
    assert!(words.contains("still shows"), "{words}");
    let c = &dolton_agent::talk::conversations(&h).unwrap()[0];
    assert_eq!(
        (c["done"].clone(), c["state"].clone()),
        (json!(false), json!("needs_you"))
    );
}

#[test]
fn an_agent_tells_its_person_a_thing_and_nothing_waits_for_an_answer() {
    let (_dir, h) = team();
    let words = dolton_agent::talk::say_or_tell(
        &h,
        "claude-code-eli",
        "person",
        "The risk list is written. No answer needed.",
        "",
        true,
    )
    .unwrap();
    assert!(words.contains("nothing waits"), "{words}");
    let c = &dolton_agent::talk::conversations(&h).unwrap()[0];
    assert_eq!(
        (c["to"].clone(), c["done"].clone(), c["state"].clone()),
        (json!("eli"), json!(true), json!("done"))
    );
    // to an agent it is words that need no reply: the agent reads them one time
    let words = dolton_agent::talk::say_or_tell(
        &h,
        "claude-code-eli",
        "claude-code",
        "The price is on the page now.",
        "",
        true,
    )
    .unwrap();
    assert!(
        words.contains("Told claude-code") && words.contains("no answer is expected"),
        "{words}"
    );
    // to a name that is no agent and no person it is refused
    assert!(
        dolton_agent::talk::say_or_tell(&h, "claude-code-eli", "nobody-here", "x", "", true)
            .is_err()
    );
}
