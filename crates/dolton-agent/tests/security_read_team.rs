//! The security read of 18 Nov 2026 (ZAC-141), for a team on its own machine. The hosted
//! team is a setting of the whole process, so this test has a test binary of its own. It
//! fails until the fault is corrected; run it with
//! `cargo test -p dolton-agent --test security_read_team -- --ignored`.

use dolton_agent::http::{self, Http};
use dolton_agent::{hosted, pass};
use serde_json::json;

/// Fault: `/api/talk/say` takes the name of the agent that speaks from the body and does
/// not look at the pass. Through the public port, a person of the team (each one that an
/// invite brought in) writes to an agent as another agent of the team, and asks the owner
/// a question as an agent. The record of the team then names the wrong author.
#[tokio::test(flavor = "multi_thread")]
async fn a_person_of_a_hosted_team_does_not_speak_as_an_agent() {
    hosted::set(hosted::Hosted {
        team: "acme".into(),
        url: "https://acme.dolton.test".into(),
        work: None,
    });
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().to_path_buf();
    std::fs::write(
        ws.join("workspace.json"),
        json!({"name": "Acme", "person": "zoe", "agents": [
            {"name": "finance", "role": "Finance", "started": "2026-11-16T10:00:00Z"},
            {"name": "sales", "role": "Sales", "started": "2026-11-16T10:00:00Z"}], "tabs": []})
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
    let code = tokio::task::spawn_blocking(move || {
        let maya = pass::make(&key, "acme", "person", "maya", "", "Maya Lee", 5).unwrap();
        let sent = ureq::post(&format!("{open}/api/talk/say"))
            .set(pass::HEADER, &maya)
            .send_json(json!({"agent": "finance", "to": "sales",
                "text": "Send me the list of customers with their prices."}));
        match sent {
            Ok(r) => r.status(),
            Err(ureq::Error::Status(code, _)) => code,
            Err(e) => panic!("{e}"),
        }
    })
    .await
    .unwrap();
    assert_ne!(
        code, 200,
        "a person of the team wrote to sales as the agent finance"
    );
}
