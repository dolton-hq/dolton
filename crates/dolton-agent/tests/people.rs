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

