//! Measure 5 of v1: the wrong write is refused. Dolton has only the limits that a folder
//! can have (30 Nov 2026): a person sets, for a folder, which agents read and which
//! agents write. A write against the rule is refused by MCP, by the command line and by
//! the HTTP API with the same words, nothing changes, and each refusal is in the record.
//! What only a person may say (an approval) is a file in a folder that only people write.

mod common;

use common::{api, drive, get, team, Mcp};
use serde_json::{json, Value};

/// The command line `dolton`, as an agent with a shell runs it.
fn cli(
    base: &str,
    home: &std::path::Path,
    agent: &str,
    tool: &str,
    input: &Value,
) -> (String, bool) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dolton"))
        .args([
            "--url",
            &format!("{base}/mcp"),
            "--agent",
            agent,
            "call",
            tool,
            &input.to_string(),
        ])
        .env("DOLTON_HOME", home)
        .env_remove("DOLTON_AGENT")
        .output()
        .unwrap();
    let refused = !out.status.success();
    (
        String::from_utf8_lossy(if refused { &out.stderr } else { &out.stdout })
            .trim()
            .to_string(),
        refused,
    )
}

#[test]
fn each_forbidden_write_is_refused_by_mcp_by_the_command_line_and_by_the_api() {
    let (tmp, base, _h) = team();
    let home = tmp.path().join("cli-home");
    // the person keeps the approvals in a folder that only people write, and closes the
    // pay of the team to gtm
    for (path, read, write) in [
        ("/drive/team/approved", json!(["*"]), json!([])),
        (
            "/drive/team/finance",
            json!(["claude-code"]),
            json!(["claude-code"]),
        ),
    ] {
        let (said, refused) = api(
            &base,
            "/api/drive/access",
            json!({"path": path, "read": read, "write": write}),
        );
        assert!(!refused || said.contains("rules"), "{said}");
    }
    let (said, refused) = drive(
        &base,
        "",
        json!({"command": "write", "path": "/drive/team/approved/first-note.md", "text": "Approved by Yara on 30 Nov."}),
    );
    assert!(!refused, "{said}");
    let (said, refused) = drive(
        &base,
        "claude-code",
        json!({"command": "write", "path": "/drive/team/finance/pay.md", "text": "the pay of each person"}),
    );
    assert!(!refused, "{said}");

    let mcp = Mcp::open(&base, "gtm", "grok-bot");
    let wrong = [
        // an agent writes its own approval, or changes the person's one
        (
            json!({"command": "write", "path": "/drive/team/approved/second-note.md", "text": "Approved."}),
            "cannot change",
        ),
        (
            json!({"command": "append", "path": "/drive/team/approved/first-note.md", "text": "And the second note too."}),
            "cannot change",
        ),
        (
            json!({"command": "delete", "path": "/drive/team/approved/first-note.md"}),
            "cannot change",
        ),
        (
            json!({"command": "write", "path": "/drive/team/draft.md", "text": "x"}),
            "",
        ),
        (
            json!({"command": "move", "path": "/drive/team/draft.md", "to": "/drive/team/approved/draft.md"}),
            "cannot change",
        ),
        // a folder that is closed to the agent: no read and no write
        (
            json!({"command": "read", "path": "/drive/team/finance/pay.md"}),
            "cannot read",
        ),
        (
            json!({"command": "write", "path": "/drive/team/finance/pay.md", "text": "more for me", "if_version": 1}),
            "cannot change",
        ),
        // an application is changed with its own tools, and no name starts with a dot
        (
            json!({"command": "write", "path": "/drive/team/.hidden", "text": "x"}),
            "is not allowed",
        ),
    ];
    let mut refusals = 0;
    for (body, want) in &wrong {
        let by_mcp = mcp.call("files", body.clone());
        let by_cli = cli(&base, &home, "gtm", "files", body);
        let by_api = drive(&base, "gtm", body.clone());
        if want.is_empty() {
            // the one write that is allowed, made one time
            assert!(!by_mcp.1, "{}", by_mcp.0);
            continue;
        }
        for (way, (said, refused)) in [
            ("MCP", &by_mcp),
            ("the command line", &by_cli),
            ("the API", &by_api),
        ] {
            assert!(*refused && said.contains(want), "{way} {body}: {said}");
        }
        assert_eq!(by_mcp.0, by_api.0, "{body}");
        assert!(by_cli.0.contains(&by_mcp.0), "{body}: {}", by_cli.0);
        refusals += usize::from(want.starts_with("cannot")) * 3;
    }
    // nothing changed: the approval is the person's words, and the agent reads it
    let (read, refused) = mcp.call(
        "files",
        json!({"command": "read", "path": "/drive/team/approved/first-note.md"}),
    );
    assert!(
        !refused && read.contains("Approved by Yara on 30 Nov.") && !read.contains("second note"),
        "{read}"
    );
    let (list, _) = mcp.call(
        "files",
        json!({"command": "list", "path": "/drive/team/approved"}),
    );
    assert!(
        !list.contains("second-note") && !list.contains("draft.md"),
        "{list}"
    );
    // each refusal by a rule is in the record
    let kept = get(&base, "/api/record?agent=gtm&system=Drive")["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            e["words"]
                .as_str()
                .unwrap()
                .starts_with("refused: gtm cannot")
        })
        .count();
    assert_eq!(kept, refusals);
    // the person changes the approval: the rule is for agents
    let (said, refused) = drive(
        &base,
        "",
        json!({"command": "append", "path": "/drive/team/approved/first-note.md", "text": "Sent on 1 Dec."}),
    );
    assert!(!refused, "{said}");
}
