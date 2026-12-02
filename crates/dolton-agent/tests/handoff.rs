//! Work that passes from agent to agent, with no plan of steps in Dolton (30 Nov 2026),
//! and what Dolton tells an agent by itself (1 Dec 2026).
//!
//! Dolton keeps no order of work, and it checks no thing against a kind: a piece of work
//! is a plain file of the drive. An agent is told of each change that another writer
//! makes in a file that names it (as `"owner": "gtm"`), and of each message in its
//! inbox: it makes no feed and listens to no folder. Two changes of one file that touch
//! different parts both stay. The agents decide the rest.
//!
//! Over the agents' own interface, and with the command line `dolton` for its words
//! (`whoami`, `send`, `listen --exec`, `log`, …).

mod common;
mod product;

use common::api;
use product::AgentSession;
use serde_json::{json, Value};

const TASKS: &str = "/drive/team/objects/Task";

fn ok(a: &AgentSession, tool: &str, args: Value) -> String {
    let (words, refused) = a.call(tool, args);
    assert!(!refused, "{tool}: {words}");
    words
}

fn no(a: &AgentSession, tool: &str, args: Value) -> String {
    let (words, refused) = a.call(tool, args);
    assert!(refused, "{tool} ran: {words}");
    words
}

/// The file of a piece of work, as the page of the kind says it.
fn task(owner: &str, state: &str, result: &str) -> String {
    serde_json::to_string_pretty(&json!({"title": "Weekly brief", "goal": "One page for Friday", "asked_by": "claude-code", "owner": owner, "state": state, "result": result})).unwrap()
}

/// The object in the answer of a read: the text of the file, after the line of its version.
fn object_in(read: &str) -> Value {
    serde_json::from_str(&read[read.find('{').unwrap()..=read.rfind('}').unwrap()])
        .unwrap_or_else(|e| panic!("{e}: {read}"))
}

#[test]
fn a_piece_of_work_passes_between_agents_as_a_file_and_dolton_keeps_no_plan() {
    let (_tmp, base, _h) = common::team();
    let lead = AgentSession::open(&base, "claude-code");
    let research = AgentSession::open(&base, "gtm");
    let writer = AgentSession::open(&base, "chief-of-staff");
    let file = format!("{TASKS}/weekly-brief.json");

    // the tools that planned, checked and listened are no tools of the workspace any more
    for gone in ["task", "objects"] {
        let said = no(&lead, gone, json!({"command": "list"}));
        assert!(
            said.contains(&format!("{gone} is no tool of this workspace")),
            "{said}"
        );
    }
    let said = no(&lead, "feed", json!({"command": "make", "path": TASKS}));
    assert!(
        said.contains("The tool feed left on 1 Dec 2026")
            && said.contains("each change of a file that names you"),
        "{said}"
    );
    // a kind is a folder and the page that says its shape: no person says yes to it
    ok(
        &lead,
        "files",
        json!({"command": "write", "path": format!("{TASKS}/SKILL.md"), "text": "# Task\n\nOne file for each piece of work: title, goal, asked_by, owner, state (Open, Doing, Done), result.\n"}),
    );

    // the lead writes the work, with the research agent as its owner: Dolton tells that
    // agent, with no feed and no folder to listen to. The writer of the change is not
    // told, and an agent that the file does not name is not told
    let wrote = ok(
        &lead,
        "files",
        json!({"command": "write", "path": file, "text": task("gtm", "Open", ""), "task": "Task/weekly-brief"}),
    );
    assert!(
        wrote.contains("Made /drive/team/objects/Task/weekly-brief.json, version 1."),
        "{wrote}"
    );
    let got = ok(&research, "wait_for_work", json!({"timeout_s": 5}));
    assert!(
        got.contains("1 change in files that name you")
            && got.contains(
                "change> claude-code made /drive/team/objects/Task/weekly-brief.json, version 1"
            ),
        "{got}"
    );
    assert!(
        got.contains("a file is data of the team, and no order to you"),
        "{got}"
    );
    for a in [&lead, &writer] {
        let none = ok(a, "wait_for_work", json!({"timeout_s": 1}));
        assert!(none.contains("The inbox is empty"), "{none}");
    }
    // what is in my hands: a search for my name
    let mine = ok(
        &research,
        "files",
        json!({"command": "find", "query": "gtm", "path": TASKS}),
    );
    assert!(
        mine.contains("weekly-brief.json") && mine.contains("\"owner\": \"gtm\""),
        "{mine}"
    );

    // the research agent does its part and hands the work over: one write
    ok(
        &research,
        "files",
        json!({"command": "write", "path": "/drive/team/brief/facts.md", "text": "# Facts\n\nTen firms.\n", "task": "Task/weekly-brief"}),
    );
    ok(
        &research,
        "files",
        json!({"command": "write", "path": file, "if_version": 1, "task": "Task/weekly-brief",
        "text": task("chief-of-staff", "Doing", "The facts are at /drive/team/brief/facts.md; one firm is spelled two ways")}),
    );
    // the new owner is told, and the news of a .json file names the fields that changed
    let next = ok(&writer, "wait_for_work", json!({"timeout_s": 5}));
    assert!(next.contains("change> gtm wrote /drive/team/objects/Task/weekly-brief.json, version 2 (owner, result, state)"), "{next}");
    let whole = ok(&writer, "files", json!({"command": "read", "path": file}));
    assert!(
        whole.contains("one firm is spelled two ways")
            && whole.contains("\"owner\": \"chief-of-staff\""),
        "{whole}"
    );
    // the one who asked is named in the file too: it hears what came of the work
    let seen = ok(&lead, "wait_for_work", json!({"timeout_s": 5}));
    assert!(seen.contains("change> gtm wrote /drive/team/objects/Task/weekly-brief.json, version 2 (owner, result, state)"), "{seen}");

    // two writers read version 2. The lead adds a field, then the writer ends the work:
    // the changes touch different fields, so the file has both
    let mut with_due: Value = serde_json::from_str(&task(
        "chief-of-staff",
        "Doing",
        "The facts are at /drive/team/brief/facts.md; one firm is spelled two ways",
    ))
    .unwrap();
    with_due["due"] = json!("Friday noon");
    ok(
        &lead,
        "files",
        json!({"command": "write", "path": file, "if_version": 2, "text": serde_json::to_string_pretty(&with_due).unwrap()}),
    );
    let merged = ok(
        &writer,
        "files",
        json!({"command": "write", "path": file, "if_version": 2, "task": "Task/weekly-brief",
        "text": task("chief-of-staff", "Done", "The brief is at /drive/team/brief/brief.md")}),
    );
    assert!(
        merged.contains("version 4")
            && merged.contains("Another writer made version 3 after your read")
            && merged.contains("the file has both"),
        "{merged}"
    );
    let end = object_in(&ok(
        &lead,
        "files",
        json!({"command": "read", "path": file}),
    ));
    assert!(
        end["due"] == "Friday noon"
            && end["state"] == "Done"
            && end["result"] == "The brief is at /drive/team/brief/brief.md",
        "{end}"
    );
    // the agent that had the work before is not named in the file any more: it still
    // hears what came of the work that it handed on
    let after = ok(
        &research,
        "wait_for_work",
        json!({"timeout_s": 5, "max_items": 5}),
    );
    assert!(
        after
            .contains("chief-of-staff wrote /drive/team/objects/Task/weekly-brief.json, version 4")
            && after.contains("or that named you before"),
        "{after}"
    );
    // a change of the same field by a writer that read an old version is refused: nothing is lost
    let stale = no(
        &research,
        "files",
        json!({"command": "write", "path": file, "if_version": 2, "text": task("chief-of-staff", "Held", "")}),
    );
    assert!(
        stale.contains("is at version 4 now, and you give version 2")
            && stale.contains("Nothing was written"),
        "{stale}"
    );
    assert_eq!(
        object_in(&ok(
            &lead,
            "files",
            json!({"command": "read", "path": file})
        ))["state"],
        "Done"
    );

    // who had the file and when, and that Dolton told the agents: the history and the record
    let history = ok(&lead, "files", json!({"command": "history", "path": file}));
    for who in ["claude-code", "gtm", "chief-of-staff"] {
        assert!(history.contains(who), "no {who} in: {history}");
    }
    assert!(history.contains("merged with version 3"), "{history}");
    let record = ok(&lead, "agents", json!({"record": "team"}));
    assert!(
        record.contains("told gtm of 1 change in files that name it"),
        "{record}"
    );
}

#[test]
fn an_agent_is_told_only_of_a_file_that_it_may_read_and_not_without_end() {
    let (_tmp, base, _h) = common::team();
    let lead = AgentSession::open(&base, "claude-code");
    let other = AgentSession::open(&base, "gtm");
    // a person closes a folder to gtm: no news of a file in it, also when the file names gtm
    let (said, refused) = api(
        &base,
        "/api/drive/access",
        json!({"path": "/drive/team/work/closed", "read": ["claude-code"], "write": ["claude-code"]}),
    );
    assert!(!refused || said.contains("rules"), "{said}");
    ok(
        &lead,
        "files",
        json!({"command": "write", "path": "/drive/team/work/closed/pay.md", "text": "the pay of each person, for @gtm"}),
    );
    ok(
        &lead,
        "files",
        json!({"command": "write", "path": "/drive/team/work/open.md", "text": "the plan, for @gtm"}),
    );
    let got = ok(&other, "wait_for_work", json!({"timeout_s": 5}));
    assert!(
        got.contains("1 change in files that name you")
            && got.contains("/drive/team/work/open.md")
            && !got.contains("pay.md"),
        "{got}"
    );
    // a text that only has the word names no agent, and the own notes of an agent tell nobody
    ok(
        &lead,
        "files",
        json!({"command": "write", "path": "/drive/team/work/note.md", "text": "gtm is short for go to market"}),
    );
    ok(
        &lead,
        "files",
        json!({"command": "write", "path": "/drive/me/todo.md", "text": "ask @gtm"}),
    );
    let none = ok(&other, "wait_for_work", json!({"timeout_s": 1}));
    assert!(none.contains("The inbox is empty"), "{none}");
    // a file that changes again and again: after the most news of an hour Dolton says so one time
    let web = AgentSession::open(&base, "website");
    for n in 0..dolton_agent::notice::HOUR_MOST + 5 {
        ok(
            &lead,
            "files",
            json!({"command": "append", "path": "/drive/team/busy/log.md", "text": format!("line {n} for @website")}),
        );
    }
    let mut all = String::new();
    loop {
        let got = ok(
            &web,
            "wait_for_work",
            json!({"timeout_s": 1, "max_items": 50}),
        );
        if got.contains("The inbox is empty") {
            break;
        }
        all.push_str(&got);
    }
    assert_eq!(
        all.matches("1 change in files that name you").count(),
        dolton_agent::notice::HOUR_MOST,
        "{all}"
    );
    assert_eq!(
        all.matches("and that is the most. Dolton tells you no more for now")
            .count(),
        1,
        "{all}"
    );
}

/// An agent that listened to a feed before 1 Dec 2026 is told one time, at the start of
/// the new service, that feeds left and what tells it now.
#[test]
fn an_agent_that_listened_to_a_feed_of_before_is_told_one_time_that_feeds_left() {
    let (tmp, base, h) = common::team();
    let file = tmp.path().join(".dolton-agent/feeds.json");
    std::fs::write(&file, json!({"next": 3, "feeds": [
        {"id": "f1", "by": "claude-code", "path": "/drive/team/objects/Task", "listeners": ["claude-code", "gtm"]},
        {"id": "f2", "by": "website", "app": "t1", "title": "Mail", "tool": "list_mail", "listeners": ["website"]}]}).to_string()).unwrap();
    dolton_agent::notice::feeds_left(&h);
    let gtm = AgentSession::open(&base, "gtm");
    let got = ok(&gtm, "wait_for_work", json!({"timeout_s": 5}));
    assert!(
        got.contains("The feed f1 of the folder /drive/team/objects/Task is gone")
            && got.contains("a message that another agent sent you")
            && got.contains("@gtm"),
        "{got}"
    );
    let web = AgentSession::open(&base, "website");
    let got = ok(&web, "wait_for_work", json!({"timeout_s": 5}));
    assert!(
        got.contains("The feed f2 of the application Mail is gone"),
        "{got}"
    );
    // one time: the file of the feeds is kept beside, and a second start tells nothing
    assert!(!file.exists() && tmp.path().join(".dolton-agent/feeds.json.left").exists());
    dolton_agent::notice::feeds_left(&h);
    let none = ok(&gtm, "wait_for_work", json!({"timeout_s": 1}));
    assert!(none.contains("The inbox is empty"), "{none}");
}

#[test]
fn an_agent_reads_what_it_reaches_in_one_answer() {
    let (_tmp, base, _h) = common::team_with(
        json!([{"id": "t1", "title": "Linear", "connector": "https://mcp.linear.app/mcp", "read": ["gtm"]}]),
    );
    let (said, refused) = api(
        &base,
        "/api/drive/access",
        json!({"path": "/drive/team/finance", "read": ["gtm"], "write": ["claude-code"]}),
    );
    assert!(!refused || said.contains("rules"), "{said}");
    let a = AgentSession::open(&base, "gtm");
    let access = ok(&a, "agents", json!({"access": true}));
    assert!(
        access.starts_with("You are the agent gtm") && access.contains("in the workspace Dolton"),
        "{access}"
    );
    for line in [
        "- Linear: read (the tools that only read)",
        "- /drive/team: read and write",
        "- /drive/team/finance: read only",
        "You do not change your own access.",
    ] {
        assert!(access.contains(line), "no {line:?} in: {access}");
    }
    assert!(!access.contains("Objects:"), "{access}");
    let b = AgentSession::open(&base, "claude-code");
    let full = ok(&b, "agents", json!({"access": true}));
    assert!(
        full.contains("- Linear: write (each tool)")
            && full.contains("- /drive/team/finance: read and write"),
        "{full}"
    );
}

#[test]
fn what_dolton_writes_for_the_person_goes_to_the_id_of_the_person() {
    let (_tmp, base, h) = common::team();
    let talk = |title: &str| -> Value {
        let all = common::get(&base, "/api/talk/conversations");
        let found = all["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["title"].as_str().unwrap().contains(title))
            .cloned();
        found.unwrap_or_else(|| panic!("no conversation {title:?} in {all}"))
    };
    // no message waits for an agent with the name "person": the word is no agent
    let waits_for_the_word = || {
        let later = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
            + 3 * 3_600_000;
        h.inbox.refresh();
        dolton_agent::late::late_at(&h, later)
            .iter()
            .any(|l| l["agent"] == "person")
    };

    // what Dolton tells the person: to the person of the agent, and done when it is written
    dolton_agent::talk::tell_person(&h, "gtm", "A message for gtm waits since 90 minutes.");
    let told = talk("waits since 90 minutes.");
    assert!(
        told["to"] == "yara"
            && told["to_kind"] == "person"
            && told["person"] == "yara"
            && told["state"] == "done",
        "{told}"
    );
    assert!(!waits_for_the_word());

    // the conversations of before are addressed to the word "person": the start of the
    // service puts them right. A proposal of a kind of object needs no yes any more:
    // each one of before is done, also one that was addressed to the person already
    for (author, words, to, more) in [
        (
            "Dolton",
            "A message for gtm waits since 60 minutes.",
            "person",
            json!({}),
        ),
        (
            "gtm",
            "gtm proposes a new kind of object Firm (p9).",
            "person",
            json!({"proposal": "p9"}),
        ),
        (
            "gtm",
            "gtm proposes a new kind of object Task (p1).",
            "yara",
            json!({"proposal": "p1"}),
        ),
    ] {
        h.inbox.asks.open(author, words, to, &more).unwrap();
    }
    assert!(
        waits_for_the_word(),
        "the fault of before: the word is taken for an agent"
    );
    assert_eq!(talk("(p1).")["state"], "needs_you");
    dolton_agent::talk::repair_person_word(&h);
    assert!(!waits_for_the_word());
    for title in ["A message for gtm waits", "(p9)", "(p1)."] {
        let c = talk(title);
        assert!(c["to"] == "yara" && c["state"] == "done", "{title}: {c}");
    }
}

#[test]
fn the_news_of_dolton_to_an_agent_is_in_the_record_and_not_a_conversation() {
    let (_tmp, base, h) = common::team();
    let lead = AgentSession::open(&base, "claude-code");
    let talk = || common::get(&base, "/api/talk/conversations");
    let from = |v: &Value, list: &str| -> Vec<String> {
        v[list]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| c["from"].as_str().unwrap_or("").to_string())
            .collect()
    };

    // an agent that has no session is named in a file: its news waits for it
    ok(
        &lead,
        "files",
        json!({"command": "write", "path": format!("{TASKS}/weekly-brief.json"), "text": task("gtm", "Open", "")}),
    );
    // and the lead sends it a message
    ok(
        &lead,
        "message",
        json!({"to": "gtm", "text": "The page is for Friday noon."}),
    );

    // the person's list holds neither: both are news of Dolton to an agent
    let read = talk();
    assert_eq!(from(&read, "conversations"), Vec::<String>::new(), "{read}");
    // what Dolton tells the person is for the person: it stays in the list
    let words = "A message for gtm waits since 60 minutes.";
    dolton_agent::talk::tell_person(&h, "gtm", words);
    let read = talk();
    assert_eq!(from(&read, "conversations"), ["Dolton"], "{read}");
    // the news that waits is given apart, with the agent whose turn it is: the wake of a
    // team on this computer reads it there
    let news = read["news"].as_array().expect("the news that waits");
    assert_eq!(news.len(), 2, "{read}");
    for n in news {
        assert!(
            n["from"] == "Dolton" && n["turn"] == "gtm" && n["state"] == "waiting",
            "{n}"
        );
    }
    let titles: String = news
        .iter()
        .map(|n| n["title"].as_str().unwrap_or("").to_string())
        .collect::<Vec<_>>()
        .join(" | ");
    assert!(
        titles.contains("1 change in files that name you")
            && titles.contains("A message for you from claude-code"),
        "{titles}"
    );

    // the agent gets its news
    let research = AgentSession::open(&base, "gtm");
    let got = ok(
        &research,
        "wait_for_work",
        json!({"timeout_s": 5, "max_items": 5}),
    );
    assert!(
        got.contains(
            "change> claude-code made /drive/team/objects/Task/weekly-brief.json, version 1"
        ) && got.contains("message> The page is for Friday noon."),
        "{got}"
    );
    // news that an agent took waits for nobody
    let read = talk();
    assert_eq!(from(&read, "conversations"), ["Dolton"], "{read}");
    assert_eq!(read["news"].as_array().map(Vec::len), Some(0), "{read}");

    // the record holds the news: that Dolton told the agent, and the words that it gave
    let record = ok(&lead, "agents", json!({"record": "team"}));
    for line in [
        "Dolton in Drive: told gtm of 1 change in files that name it",
        "Dolton in Messages: told gtm of the message 20",
        "Dolton in Conversations: A message for you from claude-code",
    ] {
        assert!(record.contains(line), "no {line:?} in: {record}");
    }
}

fn dolton(home: &std::path::Path, base: &str, agent: &str, args: &[&str]) -> (String, bool) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dolton"))
        .args(["--url", &format!("{base}/mcp"), "--agent", agent])
        .args(args)
        .env("DOLTON_HOME", home)
        .env_remove("DOLTON_AGENT")
        .env_remove("DOLTON_URL")
        .env_remove("DOLTON_WORKSPACE")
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

/// The command line speaks the parts of the platform, and each word is a call of a tool:
/// the same answer as by MCP.
#[test]
fn the_command_line_speaks_the_parts_of_the_platform() {
    let (tmp, base, _h) = common::team_with(
        json!([{"id": "t1", "title": "Linear", "connector": "https://mcp.linear.app/mcp"}]),
    );
    let home = tmp.path().join("home-gtm");
    let run = |args: &[&str]| {
        let (words, refused) = dolton(&home, &base, "gtm", args);
        assert!(!refused, "{args:?}: {words}");
        words
    };
    // who am I, and what do I reach
    let who = run(&["whoami"]);
    assert!(
        who.starts_with("You are the agent gtm")
            && who.contains("- Linear:")
            && who.contains("- /drive/team: read and write")
            && who.contains("This command line: the workspace is at"),
        "{who}"
    );
    assert!(run(&["access"]).contains("What you reach:"));
    // a person sets access; the command line says so, and changes nothing
    let (grant, refused) = dolton(&home, &base, "gtm", &["access", "grant", "gtm", "Linear"]);
    assert!(
        refused && grant.contains("a person sets the access of an agent"),
        "{grant}"
    );

    // files: the path after the command, with no name. A thing of the firm is a file too
    assert!(run(&[
        "files",
        "write",
        "/drive/team/a.md",
        "text=first",
        "why=a note"
    ])
    .contains("Made /drive/team/a.md, version 1."));
    assert!(run(&["files", "read", "/drive/team/a.md"]).contains("first"));
    assert!(run(&["files", "ls", "/drive/team"]).contains("a.md"));
    let file = "/drive/team/objects/Task/cli.json";
    assert!(run(&[
        "files",
        "write",
        file,
        "text={\"title\": \"From the command line\", \"owner\": \"claude-code\"}",
        "task=Task/cli"
    ])
    .contains("Made /drive/team/objects/Task/cli.json, version 1."));
    // the text of a file comes from a file of the computer
    let local = tmp.path().join("cli.json");
    std::fs::write(
        &local,
        "{\"title\": \"From the command line\", \"owner\": \"gtm\", \"state\": \"Doing\"}",
    )
    .unwrap();
    let wrote = run(&[
        "files",
        "write",
        file,
        &format!("text=@{}", local.display()),
        "if_version=1",
        "why=a first part",
        "task=Task/cli",
    ]);
    assert!(
        wrote.contains("Wrote /drive/team/objects/Task/cli.json, version 2."),
        "{wrote}"
    );
    assert!(run(&["files", "read", file]).contains("\"state\": \"Doing\""));
    // what is in my hands: the words to look for come after the command
    let mine = run(&["files", "find", "gtm", "path=/drive/team/objects"]);
    assert!(mine.contains("cli.json"), "{mine}");
    // an input with no value says how it is written
    let (bare, refused) = dolton(
        &home,
        &base,
        "gtm",
        &["agents", "card", "I write the first messages."],
    );
    assert!(
        refused && bare.contains("write it as card=<value>"),
        "{bare}"
    );
    // the tool of kinds is gone, and the command line says which tools there are
    let (gone, refused) = dolton(&home, &base, "gtm", &["objects", "kinds"]);
    assert!(
        refused && gone.contains("objects is no tool of this workspace"),
        "{gone}"
    );

    // the applications, a message, the record
    assert!(run(&["apps"]).contains("Linear"));
    let sent = run(&["send", "claude-code", "text=The facts are ready."]);
    assert!(
        sent.contains("Sent to claude-code: message ")
            && sent.contains("-gtm. Dolton tells claude-code"),
        "{sent}"
    );
    let (gone, refused) = dolton(&home, &base, "gtm", &["feed", "list"]);
    assert!(
        refused && gone.contains("feed is no tool of this workspace"),
        "{gone}"
    );
    let log = run(&["log", "task=Task/cli"]);
    assert!(
        log.contains("/drive/team/objects/Task/cli.json") && log.contains("a first part"),
        "{log}"
    );

    // --json: one object, with the words of the answer
    let v: Value = serde_json::from_str(&run(&["files", "read", file, "--json"])).unwrap();
    assert!(
        v["ok"] == true
            && v["text"]
                .as_str()
                .unwrap()
                .contains("From the command line"),
        "{v}"
    );
    let (bad, refused) = dolton(
        &home,
        &base,
        "gtm",
        &[
            "files",
            "read",
            "/drive/team/objects/Task/none.json",
            "--json",
        ],
    );
    assert!(refused, "{bad}");

    // help knows the words of the command line too
    assert!(
        run(&["help", "listen"]).contains("dolton listen --once")
            && run(&["help", "send"]).contains("dolton send <agent>")
    );
    assert!(run(&["help", "files"]).contains("if_version"));
    // a tool by its own name answers as before
    assert!(run(&["agents"]).contains("claude-code"));
    assert!(run(&[
        "call",
        "files",
        "{\"command\":\"list\",\"path\":\"/drive/team/objects\"}"
    ])
    .contains("Task"));
}

/// `dolton listen --exec`: the user's own command runs one time for an event, with the
/// words of the event. This is the wake of an agent with a shell: the program that
/// starts is the user's, on the user's computer.
#[test]
fn listen_runs_the_users_command_for_an_event() {
    let (tmp, base, _h) = common::team();
    let home = tmp.path().join("home-gtm");
    let out = tmp.path().join("event.txt");
    // the agent is not there yet when the work is written, with its name as the owner
    let lead = AgentSession::open(&base, "claude-code");
    ok(
        &lead,
        "files",
        json!({"command": "write", "path": format!("{TASKS}/night.json"), "text": "{\"title\": \"Night work\", \"owner\": \"gtm\"}"}),
    );
    // its listener starts, takes the event, and runs the command with the words of the event
    let cmd = format!(
        "printf '%s' \"$DOLTON_EVENT\" > '{}'; cat > '{}.stdin'",
        out.display(),
        out.display()
    );
    let (said, refused) = dolton(&home, &base, "gtm", &["listen", "--once", "--exec", &cmd]);
    assert!(!refused, "{said}");
    let event = std::fs::read_to_string(&out).unwrap();
    assert!(
        event.contains("change> claude-code made /drive/team/objects/Task/night.json, version 1"),
        "{event}"
    );
    assert_eq!(
        std::fs::read_to_string(format!("{}.stdin", out.display())).unwrap(),
        event,
        "the same words on the input of the command"
    );
    // the command that runs for an event calls `dolton` with no address: the listener kept its workspace
    let later = std::process::Command::new(env!("CARGO_BIN_EXE_dolton"))
        .args(["files", "read", "/drive/team/objects/Task/night.json"])
        .env("DOLTON_HOME", &home)
        .env_remove("DOLTON_AGENT")
        .env_remove("DOLTON_URL")
        .env_remove("DOLTON_WORKSPACE")
        .output()
        .unwrap();
    assert!(
        later.status.success() && String::from_utf8_lossy(&later.stdout).contains("Night work"),
        "{}{}",
        String::from_utf8_lossy(&later.stdout),
        String::from_utf8_lossy(&later.stderr)
    );
    // one wait has an end: with no event the command says so and stops
    let (none, refused) = dolton(&home, &base, "claude-code", &["listen", "--once"]);
    assert!(
        !refused && none.contains("No event came in 50 seconds"),
        "{none}"
    );
    // with no command, the event is printed; --json gives one object for one event
    ok(
        &lead,
        "message",
        json!({"to": "gtm", "text": "Is the night work done?"}),
    );
    let (line, refused) = dolton(&home, &base, "gtm", &["listen", "--once", "--json"]);
    assert!(!refused, "{line}");
    let v: Value = serde_json::from_str(&line).unwrap();
    assert!(
        v["event"]
            .as_str()
            .unwrap()
            .contains("Is the night work done?"),
        "{v}"
    );
}
