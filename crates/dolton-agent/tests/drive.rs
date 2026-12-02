//! The drive of a team: two agents of two programs read and write the same folder, each
//! change shows who made it and where its fact comes from, no write is lost, and a
//! person's rule on a path holds. End to end over the agents' own interface.

use dolton_agent::http::{self, Http};
use serde_json::{json, Value};

struct Agent {
    url: String,
    session: String,
    start: String,
}

fn rpc(url: &str, session: Option<&str>, body: Value) -> (Value, Option<String>) {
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

impl Agent {
    fn start(base: &str, name: &str, program: &str) -> Agent {
        let url = format!("{base}/mcp?agent={name}");
        let (v, session) = rpc(
            &url,
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": program, "version": "0"}}}),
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

    /// The words of a call of `files`, and whether it was refused.
    fn files(&self, args: Value) -> (String, bool) {
        let (v, _) = rpc(
            &self.url,
            Some(&self.session),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "files", "arguments": args}}),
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

fn team() -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("workspace.json"),
        json!({"name": "Lakeside", "person": "dana"}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(tmp.path().join(".dolton-agent")).unwrap();
    let base = http::serve(0, Http::new(tmp.path())).unwrap();
    dolton_agent::service::write_service_file(tmp.path(), &base).unwrap();
    (tmp, base)
}

#[test]
fn two_agents_of_two_programs_share_one_folder() {
    let (tmp, base) = team();
    let claude = Agent::start(&base, "claude-code", "claude-code");
    let codex = Agent::start(&base, "codex", "codex-cli");
    // a new agent reads at its start that the team has a drive
    assert!(claude.start.contains("/drive/team"), "{}", claude.start);

    // one agent writes a procedure, with the source of its fact
    let (made, refused) = claude.files(json!({
        "command": "write", "path": "/drive/team/procedures/refunds.md",
        "text": "# Refunds\n\nA refund above 500 USD needs the yes of Dana.\n",
        "why": "the rule for refunds", "source": "the word of Dana on 24 Nov",
    }));
    assert!(!refused && made.contains("version 1"), "{made}");
    // it is a plain file of the team's folder
    let on_disk = tmp.path().join("drive/procedures/refunds.md");
    assert!(std::fs::read_to_string(&on_disk)
        .unwrap()
        .contains("500 USD"));

    // the agent of the other program reads it, with who wrote it and the source
    let (read, _) =
        codex.files(json!({"command": "read", "path": "/drive/team/procedures/refunds.md"}));
    assert!(
        read.contains("version 1") && read.contains("by claude-code"),
        "{read}"
    );
    assert!(
        read.contains("source: the word of Dana on 24 Nov"),
        "{read}"
    );
    assert!(read.contains("needs the yes of Dana"), "{read}");

    // a write over it with no version is refused: nothing is lost
    let (lost, refused) = codex.files(
        json!({"command": "write", "path": "/drive/team/procedures/refunds.md", "text": "other"}),
    );
    assert!(refused && lost.contains("if_version 1"), "{lost}");
    // with the version it goes through, and the first agent's old version then fails
    let (ok, refused) = codex.files(json!({
        "command": "write", "path": "/drive/team/procedures/refunds.md", "if_version": 1,
        "text": "# Refunds\n\nA refund above 300 USD needs the yes of Dana.\n",
        "source": "the finance policy, page 4",
    }));
    assert!(!refused && ok.contains("version 2"), "{ok}");
    let (late, refused) = claude.files(json!({"command": "write", "path": "/drive/team/procedures/refunds.md", "if_version": 1, "text": "late"}));
    assert!(
        refused && late.contains("another writer was first"),
        "{late}"
    );

    // a change of a part needs no version
    let (edit, refused) = claude.files(json!({"command": "edit", "path": "/drive/team/procedures/refunds.md", "old": "300 USD", "new": "250 USD", "why": "the new limit"}));
    assert!(!refused && edit.contains("version 3"), "{edit}");

    // the history says who made each change, and why, and from where
    let (history, _) =
        codex.files(json!({"command": "history", "path": "/drive/team/procedures/refunds.md"}));
    assert!(
        history.contains("version 1: written by claude-code"),
        "{history}"
    );
    assert!(history.contains("version 2: written by codex"), "{history}");
    assert!(
        history.contains("version 3: a part changed by claude-code"),
        "{history}"
    );
    assert!(
        history.contains("source: the finance policy, page 4"),
        "{history}"
    );

    // an earlier version is read, and put back
    let (old, _) = codex.files(
        json!({"command": "read", "path": "/drive/team/procedures/refunds.md", "version": 1}),
    );
    assert!(old.contains("500 USD"), "{old}");
    let (back, refused) = codex.files(
        json!({"command": "restore", "path": "/drive/team/procedures/refunds.md", "version": 1}),
    );
    assert!(!refused && back.contains("as version 4"), "{back}");
    assert!(std::fs::read_to_string(&on_disk)
        .unwrap()
        .contains("500 USD"));

    // find gives the line and its file
    let (found, _) = claude.files(json!({"command": "find", "query": "refund dana"}));
    assert!(
        found.contains("/drive/team/procedures/refunds.md:3:"),
        "{found}"
    );

    // a person changes the file in an editor: the history says so at the next read
    std::fs::write(&on_disk, "# Refunds\n\nNo refund on a Sunday.\n").unwrap();
    let (read, _) =
        claude.files(json!({"command": "read", "path": "/drive/team/procedures/refunds.md"}));
    assert!(
        read.contains("version 5") && read.contains("a writer that Dolton does not know"),
        "{read}"
    );
}

#[test]
fn a_rule_of_a_person_on_a_path_holds() {
    let (_tmp, base) = team();
    let claude = Agent::start(&base, "claude-code", "claude-code");
    let codex = Agent::start(&base, "codex", "codex-cli");
    claude.files(json!({"command": "write", "path": "/drive/team/finance/limits.md", "text": "The limit of a day is 10,000 USD.\n"}));
    claude.files(json!({"command": "write", "path": "/drive/team/finance/payroll/pay.md", "text": "Private.\n"}));

    // no agent sets a rule
    let (code, v) = post(
        &base,
        "/api/drive/access",
        json!({"agent": "codex", "path": "/drive/team/finance", "read": ["*"], "write": ["codex"]}),
    );
    assert_eq!(code, 400, "{v}");
    // a person: each agent reads the folder, one agent writes it, and one folder inside
    // is for that agent alone
    let (code, v) = post(
        &base,
        "/api/drive/access",
        json!({"path": "/drive/team/finance", "read": ["*"], "write": ["claude-code"]}),
    );
    assert_eq!(code, 200, "{v}");
    let (code, _) = post(
        &base,
        "/api/drive/access",
        json!({"path": "/drive/team/finance/payroll", "read": ["claude-code"], "write": ["claude-code"]}),
    );
    assert_eq!(code, 200);
    // an agent that the team does not have is refused
    let (code, _) = post(
        &base,
        "/api/drive/access",
        json!({"path": "/drive/team/finance", "read": ["nobody"], "write": []}),
    );
    assert_eq!(code, 400);

    let (read, refused) =
        codex.files(json!({"command": "read", "path": "/drive/team/finance/limits.md"}));
    assert!(!refused && read.contains("10,000 USD"), "{read}");
    let (no, refused) = codex.files(
        json!({"command": "append", "path": "/drive/team/finance/limits.md", "text": "more"}),
    );
    assert!(refused && no.contains("A person set a rule"), "{no}");
    let (no, refused) =
        codex.files(json!({"command": "read", "path": "/drive/team/finance/payroll/pay.md"}));
    assert!(refused && no.contains("cannot read"), "{no}");
    // what an agent cannot read is in no list, no search and no history of it
    let (list, _) = codex.files(json!({"command": "list", "path": "/drive/team/finance"}));
    assert!(
        list.contains("limits.md")
            && list.contains("read only for you")
            && !list.contains("payroll"),
        "{list}"
    );
    let (found, _) = codex.files(json!({"command": "find", "query": "private"}));
    assert!(!found.contains("pay.md"), "{found}");
    let (history, _) = codex.files(json!({"command": "history"}));
    assert!(
        history.contains("limits.md") && !history.contains("pay.md"),
        "{history}"
    );
    // a move out of a closed folder, or into one, is refused
    let (no, refused) = codex.files(json!({"command": "move", "path": "/drive/team/finance/limits.md", "to": "/drive/team/limits.md"}));
    assert!(refused, "{no}");
    // the writer still writes
    let (ok, refused) = claude.files(json!({"command": "append", "path": "/drive/team/finance/limits.md", "text": "The limit of one payment is 2,000 USD."}));
    assert!(!refused && ok.contains("version 2"), "{ok}");
}

#[test]
fn a_path_stays_inside_the_drive() {
    let (tmp, base) = team();
    let claude = Agent::start(&base, "claude-code", "claude-code");
    for path in [
        "/drive/team/../workspace.json",
        "/etc/passwd",
        "/drive/team/.secret",
        "/drive/other/x.md",
        "/drive/team/a%2e%2e/x",
    ] {
        let (words, refused) = claude.files(json!({"command": "read", "path": path}));
        assert!(refused, "{path}: {words}");
        let (words, refused) = claude.files(json!({"command": "write", "path": path, "text": "x"}));
        assert!(refused, "{path}: {words}");
    }
    assert!(!tmp.path().join("drive/.secret").exists());
    // an agent's own folder is its own
    let (ok, refused) =
        claude.files(json!({"command": "write", "path": "/drive/me/todo.md", "text": "one\n"}));
    assert!(!refused, "{ok}");
    let codex = Agent::start(&base, "codex", "codex-cli");
    let (list, _) = codex.files(json!({"command": "list", "path": "/drive/me"}));
    assert!(!list.contains("todo.md"), "{list}");
    // the shared notes are a folder of the drive too
    std::fs::create_dir_all(tmp.path().join("memory")).unwrap();
    std::fs::write(
        tmp.path().join("memory/MEMORY.md"),
        "The team sells bikes.\n",
    )
    .unwrap();
    let (read, _) = codex.files(json!({"command": "read", "path": "/drive/notes/MEMORY.md"}));
    assert!(read.contains("sells bikes"), "{read}");
}

fn call(a: &Agent, tool: &str, args: Value) -> (String, bool) {
    let (v, _) = rpc(
        &a.url,
        Some(&a.session),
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

/// One record answers "what did this agent do today?": its messages and its file changes
/// in one list by time, for an agent in words and for the person's screen as data.
#[test]
fn one_record_answers_what_an_agent_did_today() {
    let (_tmp, base) = team();
    let claude = Agent::start(&base, "claude-code", "claude-code");
    let codex = Agent::start(&base, "codex", "codex-cli");
    claude.files(json!({"command": "write", "path": "/drive/team/plan.md", "text": "Step 1.\n", "why": "the plan of the week"}));
    let (said, refused) = call(
        &claude,
        "message",
        json!({"to": "codex", "text": "Read the plan and tell me what is missing."}),
    );
    assert!(!refused, "{said}");
    codex.files(json!({"command": "append", "path": "/drive/team/plan.md", "text": "Step 2."}));
    claude.files(json!({"command": "write", "path": "/drive/me/private.md", "text": "mine\n"}));

    let (record, refused) = call(
        &codex,
        "agents",
        json!({"record": "team", "agent": "claude-code", "day": "today"}),
    );
    assert!(!refused, "{record}");
    assert!(
        record.contains(
            "claude-code in Drive: wrote version 1: the plan of the week [/drive/team/plan.md]"
        ),
        "{record}"
    );
    assert!(
        record.contains("claude-code in Messages: sent a message to codex ["),
        "{record}"
    );
    // not the other agent's lines, and nothing of an agent's own folder
    assert!(
        !record.contains("codex in Drive") && !record.contains("private.md"),
        "{record}"
    );
    // by system
    let (record, _) = call(
        &claude,
        "agents",
        json!({"record": "team", "system": "Drive"}),
    );
    assert!(
        record.contains("codex in Drive: added lines to version 2") && !record.contains("Messages"),
        "{record}"
    );
    // a day with nothing
    let (record, _) = call(
        &claude,
        "agents",
        json!({"record": "team", "day": "2001-01-01"}),
    );
    assert!(record.contains("nothing is kept"), "{record}");

    // the person's screen: data, with a count for each agent and system
    let v: Value = ureq::get(&format!("{base}/api/record?agent=claude-code&day=today"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(v["by_who"]["claude-code"], 2, "{v}");
    assert_eq!(v["by_system"]["Drive"], 1, "{v}");
    assert_eq!(v["by_system"]["Messages"], 1, "{v}");
    // by person: the person's agents
    let v: Value = ureq::get(&format!("{base}/api/record?person=dana"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert!(v["entries"].as_array().unwrap().len() >= 3, "{v}");
}

/// The pages of the workspace: one page that holds no data of the team, and the drive as
/// data for it and for a program of the firm.
#[test]
fn the_workspace_page_and_the_drive_as_data() {
    let (_tmp, base) = team();
    let claude = Agent::start(&base, "claude-code", "claude-code");
    claude.files(json!({"command": "write", "path": "/drive/team/plan.md", "text": "Step 1.\n", "source": "the meeting of 24 Nov"}));
    claude.files(json!({"command": "write", "path": "/drive/me/own.md", "text": "mine\n"}));
    let page = ureq::get(&format!("{base}/admin")).call().unwrap();
    assert!(page
        .header("content-security-policy")
        .unwrap()
        .contains("connect-src 'self'"));
    let html = page.into_string().unwrap();
    assert!(
        html.contains("<title>Dolton</title>") && !html.contains("plan.md"),
        "the page holds no data"
    );
    // the parts of the page, and the same page at /home; no part to write a file or a message
    for part in [
        "#applications",
        "#files",
        "#people",
        "#activity",
        "#agents",
        "#settings",
    ] {
        assert!(html.contains(&format!("<a href=\"{part}\">")), "{part}");
    }
    assert!(
        !html.contains("<textarea")
            && !html.contains("/api/messages")
            && !html.contains("command: \"write\""),
        "the page has no editor"
    );
    assert_eq!(
        ureq::get(&format!("{base}/home"))
            .call()
            .unwrap()
            .into_string()
            .unwrap(),
        html
    );
    let folder: Value = ureq::get(&format!("{base}/api/drive?path=/drive/team"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(folder["entries"][0]["name"], "plan.md", "{folder}");
    assert_eq!(
        folder["entries"][0]["change"]["by"], "claude-code",
        "{folder}"
    );
    let file: Value = ureq::get(&format!("{base}/api/drive?path=/drive/team/plan.md"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(file["text"], "Step 1.\n", "{file}");
    assert_eq!(
        file["history"][0]["source"], "the meeting of 24 Nov",
        "{file}"
    );
    // the own folder of an agent is not a folder of a person
    assert!(ureq::get(&format!("{base}/api/drive?path=/drive/me"))
        .call()
        .is_err());
    assert!(ureq::get(&format!(
        "{base}/api/drive?path=/drive/team/../workspace.json"
    ))
    .call()
    .is_err());
}

/// A person drops a file of any kind into the drive. The agents read and find the text
/// inside a Word file; they do not write it. `find` gives the files that have each word
/// anywhere, the best match first, also after a file changed with no word to the drive.
#[test]
fn a_person_drops_a_document_in_and_the_agents_find_and_read_its_text() {
    use std::io::Write;
    let (tmp, base) = team();
    let claude = Agent::start(&base, "claude-code", "claude-code");
    let upload = |path: &str, bytes: &[u8]| -> Value {
        match ureq::post(&format!(
            "{base}/api/drive/upload?path={path}&why=the+contract+of+Acme"
        ))
        .send_bytes(bytes)
        {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r.into_json().unwrap_or(Value::Null),
            Err(e) => panic!("{e}"),
        }
    };
    // a Word file, made here as the zip of XML parts that it is
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        "word/document.xml",
        zip::write::SimpleFileOptions::default(),
    )
    .unwrap();
    zip.write_all(b"<w:document><w:body><w:p><w:r><w:t>Master agreement with Acme Rentals</w:t></w:r></w:p><w:p><w:r><w:t>The notice period is ninety days.</w:t></w:r></w:p></w:body></w:document>").unwrap();
    let docx = zip.finish().unwrap().into_inner();
    let kept = upload("/drive/team/contracts/acme.docx", &docx);
    assert!(
        kept["text"].as_str().is_some_and(|t| t
            .starts_with("Kept /drive/team/contracts/acme.docx, version 1")
            && t.contains("It is a Word file: the agents read and find its text.")),
        "{kept}"
    );
    // a file with no text that the drive reads: kept, and the agents see its name only
    let kept = upload(
        "/drive/team/contracts/scan.pdf",
        b"%PDF-1.4 this is no real pdf",
    );
    assert!(
        kept["text"]
            .as_str()
            .is_some_and(|t| t.contains("no text that can be read")),
        "{kept}"
    );
    // an agent does not drop a file in, and no file goes outside the files of the team
    let (said, refused) = claude.files(json!({"command": "write", "path": "/drive/team/contracts/acme.docx", "text": "my own words"}));
    assert!(
        refused && said.contains("is a Word file") && said.contains("Nothing was done"),
        "{said}"
    );
    assert!(upload("/drive/notes/x.pdf", b"x")["error"]
        .as_str()
        .is_some_and(|e| e.contains("under /drive/team")));

    // the agent reads the text inside, with a line that says what it is
    let (read, refused) =
        claude.files(json!({"command": "read", "path": "/drive/team/contracts/acme.docx"}));
    assert!(
        !refused
            && read.contains("This is the text inside a Word file")
            && read.contains("The notice period is ninety days."),
        "{read}"
    );
    // with the numbers of the lines, to name a line to another agent
    let (read, _) = claude.files(
        json!({"command": "read", "path": "/drive/team/contracts/acme.docx", "numbers": true}),
    );
    assert!(
        read.contains(
            "    1  Master agreement with Acme Rentals\n    2  The notice period is ninety days."
        ),
        "{read}"
    );
    let (none, refused) =
        claude.files(json!({"command": "read", "path": "/drive/team/contracts/scan.pdf"}));
    assert!(
        refused && none.contains("no text that can be read"),
        "{none}"
    );
    // the history says who dropped it in, and why
    let (history, _) =
        claude.files(json!({"command": "history", "path": "/drive/team/contracts/acme.docx"}));
    assert!(history.contains("the contract of Acme"), "{history}");

    // find: each word anywhere in the file or in its path, the best match first
    claude.files(json!({"command": "write", "path": "/drive/team/notes/acme-call.md", "text": "# Call with Acme\n\nThey ask about the notice period.\nNinety days is too long for them.\n"}));
    claude.files(json!({"command": "write", "path": "/drive/team/notes/other.md", "text": "Ninety firms are on the list.\n"}));
    let (found, _) = claude.files(json!({"command": "find", "query": "notice ninety"}));
    assert!(
        found.starts_with("2 files with the words, the best match first:"),
        "{found}"
    );
    // the file with both words in one line is first; the words in two lines are found too
    let first = found
        .find("/drive/team/contracts/acme.docx:2: The notice period is ninety days.")
        .expect(&found);
    let second = found
        .find("/drive/team/notes/acme-call.md:3: They ask about the notice period.")
        .expect(&found);
    assert!(
        first < second
            && found
                .contains("/drive/team/notes/acme-call.md:4: Ninety days is too long for them."),
        "{found}"
    );
    assert!(!found.contains("other.md"), "{found}");
    // a word in the path counts, and a file with no text is found by its name
    let (found, _) = claude.files(json!({"command": "find", "query": "scan contracts"}));
    assert!(
        found.contains("/drive/team/contracts/scan.pdf: the words are in its path"),
        "{found}"
    );
    // a file that changes with no word to the drive is found by its new words
    std::fs::write(
        tmp.path().join("drive/notes/other.md"),
        "Ninety firms, and the notice of the fair.\n",
    )
    .unwrap();
    let (found, _) = claude.files(json!({"command": "find", "query": "notice ninety"}));
    assert!(
        found.starts_with("3 files") && found.contains("/drive/team/notes/other.md:1:"),
        "{found}"
    );
    let (none, _) = claude.files(json!({"command": "find", "query": "nothing-of-this-kind"}));
    assert!(
        none.starts_with("No file of the drive has the words"),
        "{none}"
    );
}

/// The bytes of all files under a folder.
fn size(dir: &std::path::Path) -> u64 {
    let Ok(read) = std::fs::read_dir(dir) else {
        return 0;
    };
    read.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

#[test]
fn many_versions_of_a_long_file_take_little_room_and_each_one_reads() {
    let (tmp, base) = team();
    let a = Agent::start(&base, "claude-code", "claude-code");
    let path = "/drive/team/logs/orders.md";
    let body: String = (0..3000)
        .map(|n| {
            format!(
                "{n:05} order {n} of customer c{} was shipped from the east store\n",
                n % 97
            )
        })
        .collect();
    let (made, refused) =
        a.files(json!({"command": "write", "path": path, "text": body, "why": "the log"}));
    assert!(!refused && made.contains("version 1"), "{made}");
    // 60 changes, one line each: a line at the end, or a line in the middle
    for v in 1..=60 {
        let args = if v % 2 == 0 {
            json!({"command": "append", "path": path, "text": format!("added at version {}", v + 1), "if_version": v})
        } else {
            json!({"command": "edit", "path": path, "old": format!("{v:05} order {v} of"), "new": format!("{v:05} ORDER {v} of"), "if_version": v})
        };
        let (said, refused) = a.files(args);
        assert!(
            !refused && said.contains(&format!("version {}", v + 1)),
            "{said}"
        );
    }
    // 61 versions of 200 KB each would be 12 MB as whole files
    let kept = size(&tmp.path().join(".dolton-agent/drive/blobs"));
    assert!(kept < 300_000, "the kept versions take {kept} bytes");
    // each old version reads as it was: before the first change, in the middle, the 50th
    let (v1, _) = a.files(json!({"command": "read", "path": path, "version": 1}));
    assert!(
        v1.contains("00001 order 1 of") && !v1.contains("ORDER"),
        "{}",
        &v1[..300]
    );
    let (v30, _) = a.files(json!({"command": "read", "path": path, "version": 30}));
    assert!(
        v30.contains("00029 ORDER 29 of") && v30.contains("00031 order 31 of"),
        "{}",
        &v30[..300]
    );
    let (v50, _) =
        a.files(json!({"command": "read", "path": path, "version": 50, "from_line": 3001}));
    assert!(
        v50.contains("added at version 49") && !v50.contains("added at version 51"),
        "{v50}"
    );
    // and an old version goes back as the newest one
    let (back, refused) = a.files(json!({"command": "restore", "path": path, "version": 1}));
    assert!(!refused, "{back}");
    let now = std::fs::read_to_string(tmp.path().join("drive/logs/orders.md")).unwrap();
    assert_eq!(now, body);
    let (v61, _) =
        a.files(json!({"command": "read", "path": path, "version": 61, "from_line": 3001}));
    assert!(v61.contains("added at version 61"), "{v61}");
}

#[test]
fn the_service_proves_that_it_works_with_its_data() {
    let (tmp, base) = team();
    let check = || match ureq::get(&format!("{base}/api/check")).call() {
        Ok(r) => (r.status(), r.into_json::<Value>().unwrap()),
        Err(ureq::Error::Status(code, r)) => (code, r.into_json::<Value>().unwrap()),
        Err(e) => panic!("{e}"),
    };
    // a new workspace with no file is well
    let (code, v) = check();
    assert!(code == 200 && v["ok"] == true, "{v}");
    let a = Agent::start(&base, "claude-code", "claude-code");
    let text: String = (0..400)
        .map(|n| format!("line {n} of the plan\n"))
        .collect();
    a.files(json!({"command": "write", "path": "/drive/team/plan.md", "text": text}));
    let (code, v) = check();
    assert!(
        code == 200 && v["ok"] == true && v["steps"].as_array().unwrap().len() == 5,
        "{v}"
    );
    assert!(
        v["steps"][2]["said"]
            .as_str()
            .unwrap()
            .contains("/drive/team/plan.md"),
        "{v}"
    );
    assert!(!tmp.path().join(".dolton-agent/check").exists());
    // the kept version of the newest file is damaged: the check says which step is not well
    let blobs = tmp.path().join(".dolton-agent/drive/blobs");
    for f in std::fs::read_dir(&blobs).unwrap().flatten() {
        std::fs::write(f.path(), b"not the content").unwrap();
    }
    let (code, v) = check();
    assert!(code == 500 && v["ok"] == false, "{v}");
    assert!(
        v["steps"][2]["ok"] == false
            && v["steps"][2]["what"] == "the kept version of the newest file",
        "{v}"
    );
    assert!(v["steps"][3]["ok"] == true, "{v}");
}

#[test]
fn the_old_memory_tool_does_not_pass_the_rules_of_the_notes() {
    let (_tmp, base) = team();
    let sales = Agent::start(&base, "sales", "claude-code");
    let _cfo = Agent::start(&base, "cfo", "codex-cli");
    // the person writes a note of the team, and closes its folder to each agent but cfo
    let (_, refused) = crate_person_write(
        &base,
        "/drive/notes/finance/payroll.md",
        "The salary of Ana is 9000.",
    );
    assert!(!refused);
    let (code, v) = post(
        &base,
        "/api/drive/access",
        json!({"path": "/drive/notes/finance", "read": ["cfo"], "write": []}),
    );
    assert_eq!(code, 200, "{v}");
    let (said, refused) =
        sales.files(json!({"command": "read", "path": "/drive/notes/finance/payroll.md"}));
    assert!(refused && !said.contains("9000"), "{said}");
    // the old tool memory, hidden but still callable, keeps the agent's own notes only
    for args in [
        json!({"command": "view", "path": "/memories/workspace/finance/payroll.md"}),
        json!({"command": "view", "path": "/memories//workspace/finance/payroll.md"}),
        json!({"command": "view", "path": "/memories"}),
        json!({"command": "view"}),
        json!({"command": "str_replace", "path": "/memories/workspace/finance/payroll.md", "old_str": "9000", "new_str": "1"}),
        json!({"command": "delete", "path": "/memories/workspace/finance/payroll.md"}),
        json!({"command": "rename", "old_path": "/memories/workspace/finance/payroll.md", "new_path": "/memories/agent/mine.md"}),
    ] {
        let (said, refused) = call(&sales, "memory", args.clone());
        assert!(
            refused && said.contains("under /drive/notes") && !said.contains("9000"),
            "{args}: {said}"
        );
    }
    let (said, refused) = call(
        &sales,
        "memory",
        json!({"command": "create", "path": "/memories/agent/todo.md", "file_text": "my own note"}),
    );
    assert!(!refused, "{said}");
    // the note of the team is as it was
    let (said, _) = crate_person_read(&base, "/drive/notes/finance/payroll.md");
    assert!(said.contains("The salary of Ana is 9000."), "{said}");
}

/// A command of the drive by the person at this computer.
fn crate_person_write(base: &str, path: &str, text: &str) -> (String, bool) {
    let (code, v) = post(
        base,
        "/api/drive",
        json!({"command": "write", "path": path, "text": text, "why": "a note"}),
    );
    (v.to_string(), code != 200 || v["error"].is_string())
}

fn crate_person_read(base: &str, path: &str) -> (String, bool) {
    let (code, v) = post(base, "/api/drive", json!({"command": "read", "path": path}));
    (v.to_string(), code != 200 || v["error"].is_string())
}
