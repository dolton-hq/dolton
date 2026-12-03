//! The start of a team on a person's computer, end to end, with the program of this
//! build: `dolton-agent open <folder>` makes the folder a team, starts its service and
//! prints its address (the Dolton app reads that line); a second `open` finds the
//! service that runs; an agent connects at `/mcp`; `stop` stops the service. The test
//! uses a port of its own.

use dolton_agent::service;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const EXE: &str = env!("CARGO_BIN_EXE_dolton-agent");

/// The program with a home of its own, and nothing of the session that runs the tests.
fn dolton(home: &Path) -> Command {
    let mut c = Command::new(EXE);
    for v in [
        "DALTON_PORT",
        "DOLTON_HUB",
        "DOLTON_MODEL_DOOR",
        dolton_agent::guard::PERSON_VAR,
    ] {
        c.env_remove(v);
    }
    // no door of an own model in a test: its port is one port of the whole computer
    c.env("HOME", home)
        .env("DOLTON_MODEL_DOOR", "off")
        .env("RUST_LOG", "warn");
    c
}

fn run(c: &mut Command) -> String {
    let out = c.output().unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn service_of(dir: &Path) -> Option<(String, i64)> {
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(service::SERVICE_FILE)).ok()?)
            .ok()?;
    Some((v["url"].as_str()?.to_string(), v["pid"].as_i64()?))
}

#[test]
fn open_makes_a_team_starts_its_service_and_finds_it_again() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    let team = home.join("Acme pitch");

    let out = run(dolton(&home)
        .env("DALTON_PORT", "9601")
        .arg("open")
        .arg(&team));
    assert!(
        out.contains("Dolton: a new team \"Acme pitch\"") && out.contains("(started its service)"),
        "{out}"
    );
    assert!(dolton_agent::open::is_workspace(&team) && team.join("brief.md").is_file());
    // the service makes the copy of the day at its start: outside the folder of the team,
    // where a program keeps its own data
    let copies = dolton_agent::copies::store_in(
        &home.join(if cfg!(target_os = "macos") {
            "Library/Application Support/Dolton/copies"
        } else {
            ".local/share/dolton/copies"
        }),
        &team,
    );
    let start = std::time::Instant::now();
    while dolton_agent::copies::days(&copies).is_empty()
        && start.elapsed() < Duration::from_secs(10)
    {
        std::thread::sleep(Duration::from_millis(100));
    }
    let days = dolton_agent::copies::days(&copies);
    assert_eq!(days.len(), 1, "one copy of today in {}", copies.display());
    assert!(copies.join(&days[0]).join("workspace.json").is_file());
    assert!(
        !team.join(".dolton-agent/copies").exists(),
        "no copy in the folder of the team"
    );
    let (url, pid) = service_of(&team).expect("the service wrote its file");
    // the line that the Dolton app reads
    assert!(
        out.lines().any(|l| l == format!("The service: {url}")),
        "{out}"
    );
    let get = |path: &str| -> (u16, String) {
        match ureq::get(&format!("{url}{path}"))
            .timeout(Duration::from_secs(5))
            .call()
        {
            Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
            Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
            Err(e) => panic!("{e}"),
        }
    };
    let (code, ws) = get("/api/workspace");
    let ws: Value = serde_json::from_str(&ws).unwrap();
    assert_eq!((code, ws["name"].as_str()), (200, Some("Acme pitch")));
    // the line for a person, and the address with no path leads to the page
    assert!(
        out.lines().any(|l| l == format!("The page: {url}/home")),
        "{out}"
    );
    let (code, words) = get("/");
    assert!(code == 200 && words.contains("<title>"), "{code} {words}");
    let (code, words) = get("/no-such-page");
    assert!(
        code == 404 && words.contains("The page of the workspace is at /home"),
        "{words}"
    );

    // an agent connects with the address alone, and gets the tools of a team
    let mcp = format!("{url}/mcp?agent=codex");
    let hello = ureq::post(&mcp)
        .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "codex", "version": "0"}}}))
        .unwrap();
    let session = hello.header("mcp-session-id").unwrap().to_string();
    let hello: Value = hello.into_json().unwrap();
    assert!(
        hello["result"]["instructions"].as_str().is_some_and(|i| i
            .contains("Dolton is the workspace of the agents of Acme pitch")
            && i.contains("You are the agent codex")),
        "{hello}"
    );
    let tools: Value = ureq::post(&mcp)
        .set("mcp-session-id", &session)
        .send_json(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
        .unwrap()
        .into_json()
        .unwrap();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        names,
        [
            "agents",
            "reply",
            "setup",
            "app",
            "message",
            "wait_for_work",
            "files"
        ]
    );

    // the same folder again: the service that runs
    let out = run(dolton(&home).arg("open").arg(&team));
    assert!(
        out.contains("Dolton: the team \"Acme pitch\"") && out.contains("(its service runs)"),
        "{out}"
    );
    assert_eq!(
        service_of(&team).unwrap(),
        (url.clone(), pid),
        "one service"
    );

    // the workspace.json of another program is refused, and not changed
    let nx = home.join("nx");
    std::fs::create_dir_all(&nx).unwrap();
    std::fs::write(nx.join("workspace.json"), r#"{"projects": {}}"#).unwrap();
    let o = dolton(&home).arg("open").arg(&nx).output().unwrap();
    assert!(
        !o.status.success()
            && String::from_utf8_lossy(&o.stderr).contains("not a Dalton workspace")
    );
    assert_eq!(
        std::fs::read_to_string(nx.join("workspace.json")).unwrap(),
        r#"{"projects": {}}"#
    );

    let out = run(dolton(&home).arg("stop").arg(&team));
    assert!(out.contains("Stopped the service"), "{out}");
    assert!(dolton_agent::mcp::service_url(&team).is_none());
    let out = run(dolton(&home).arg("stop").arg(&team));
    assert!(out.contains("No service runs"), "{out}");
}

/// The person's app gives the hash of its key with `open`. A service that runs with no
/// key (one of an earlier build) or with the key of another app is stopped, and the new
/// one asks for the key of this app. An `open` with no key (a session of an agent that
/// finds no service) starts a service that asks for the key still.
#[test]
fn open_with_the_key_of_the_app_starts_the_service_again_when_it_runs_with_another() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    let team = home.join("Keys");
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let open = |hash: Option<&str>| {
        let mut c = dolton(&home);
        c.env("DALTON_PORT", "9611").arg("open").arg(&team);
        if let Some(h) = hash {
            c.env(dolton_agent::guard::PERSON_VAR, h);
        }
        run(&mut c)
    };
    let code = |url: &str| match ureq::get(&format!("{url}/api/applications")).call() {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(e) => panic!("{e}"),
    };

    open(None);
    let (url, first) = service_of(&team).unwrap();
    assert_eq!(
        code(&url),
        200,
        "no app gave a key: the port answers as before"
    );

    let out = open(Some(&a));
    let (url, second) = service_of(&team).unwrap();
    assert!(out.contains("(started its service)"), "{out}");
    assert_ne!(first, second, "the service with no key was stopped");
    assert_eq!(code(&url), 401, "the new service asks for the key");

    let out = open(Some(&a));
    assert!(out.contains("(its service runs)"), "the same key: {out}");
    assert_eq!(service_of(&team).unwrap().1, second);

    open(Some(&b));
    let (_, third) = service_of(&team).unwrap();
    assert_ne!(second, third, "the key of another app: a new service");

    // a service that another build of the program started (an update of the app put a
    // new program in place): it is stopped, with the same key too
    let file = team.join(service::SERVICE_FILE);
    let mut said: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(
        said["build"].is_string(),
        "the service says its build: {said}"
    );
    said["build"] = json!("1-1");
    std::fs::write(&file, said.to_string()).unwrap();
    let out = open(Some(&b));
    assert!(out.contains("(started its service)"), "{out}");
    let (after, fourth) = service_of(&team).unwrap();
    assert_ne!(third, fourth, "another build: a new service");
    // the programs of the agents hold the address: it stays the same across each start
    assert_eq!(after, url, "the address of the service after four starts");
    let out = open(Some(&b));
    assert!(out.contains("(its service runs)"), "the same build: {out}");

    // an agent's session finds no service and starts one: it asks for the key still
    run(dolton(&home).arg("stop").arg(&team));
    let out = open(None);
    assert!(out.contains("(started its service)"), "{out}");
    let (url, _) = service_of(&team).unwrap();
    assert_eq!(code(&url), 401);
    run(dolton(&home).arg("stop").arg(&team));
}

/// The worry: a person builds a lot in a workspace, and it is gone. With one copy made,
/// a damaged file and a deleted folder both come back at the next start, by themselves.
/// A person goes back to a day with `restore`, and what was there is kept.
#[test]
fn a_lost_workspace_comes_back_at_the_next_start_and_a_person_goes_back_to_a_day() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().to_path_buf();
    let team = home.join("Bakery");
    let open = || {
        run(dolton(&home)
            .env("DALTON_PORT", "9621")
            .arg("open")
            .arg(&team))
    };
    let stop = || run(dolton(&home).arg("stop").arg(&team));

    open();
    std::fs::create_dir_all(team.join("memory")).unwrap();
    std::fs::write(team.join("memory/MEMORY.md"), "the orders of the week").unwrap();
    stop();
    // the copy of the day was made at the start, before the notes: make the day's copy
    // again from the state with the notes, as the service of the next day does
    let said = run(dolton(&home).arg("copies").arg(&team));
    let day = said
        .split("are of: ")
        .nth(1)
        .and_then(|d| d.split(['.', ',']).next())
        .unwrap_or_else(|| panic!("{said}"))
        .trim()
        .to_string();
    let copies_root = home.join(if cfg!(target_os = "macos") {
        "Library/Application Support/Dolton/copies"
    } else {
        ".local/share/dolton/copies"
    });
    let store = dolton_agent::copies::store_in(&copies_root, &team);
    std::fs::remove_dir_all(store.join(&day)).unwrap();
    assert!(dolton_agent::copies::keep(&team, &store, &day).unwrap());

    // the file of the workspace is damaged: the next start puts the copy back
    std::fs::write(team.join("workspace.json"), "{\"name\": \"Bak").unwrap();
    std::fs::write(team.join("memory/MEMORY.md"), "").unwrap();
    let out = dolton(&home)
        .env("DALTON_PORT", "9621")
        .arg("open")
        .arg(&team)
        .output()
        .unwrap();
    assert!(out.status.success());
    let (said, warned) = (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    );
    assert!(
        said.contains("the team \"Bakery\""),
        "not a new team: {said}"
    );
    assert!(warned.contains("It is back from its copy"), "{warned}");
    assert_eq!(
        std::fs::read_to_string(team.join("memory/MEMORY.md")).unwrap(),
        "the orders of the week"
    );
    stop();

    // the whole folder is gone
    std::fs::remove_dir_all(&team).unwrap();
    let said = open();
    assert!(
        said.contains("the team \"Bakery\""),
        "not a new team: {said}"
    );
    assert_eq!(
        std::fs::read_to_string(team.join("memory/MEMORY.md")).unwrap(),
        "the orders of the week"
    );

    // a person goes back to the day: the service is stopped, and what was there is kept
    std::fs::write(
        team.join("memory/MEMORY.md"),
        "an agent wrote over the notes",
    )
    .unwrap();
    let said = run(dolton(&home)
        .arg("restore")
        .arg(&team)
        .arg("--day")
        .arg(&day));
    assert!(said.contains(&format!("is as it was on {day}")), "{said}");
    assert!(service_of(&team).is_none() || dolton_agent::mcp::service_url(&team).is_none());
    assert_eq!(
        std::fs::read_to_string(team.join("memory/MEMORY.md")).unwrap(),
        "the orders of the week"
    );
    let kept = std::fs::read_dir(&store)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("replaced-"))
        .any(|e| {
            std::fs::read_to_string(e.path().join("memory/MEMORY.md"))
                .ok()
                .as_deref()
                == Some("an agent wrote over the notes")
        });
    assert!(kept, "what the restore replaced is kept beside the copies");
}
