//! A later version on the computer of a person, end to end, with the program of this
//! build and a made-up place of releases on this computer: `dolton update` takes the
//! latest release in the place of the program (and refuses a download with a wrong sum);
//! the service of a workspace finds a newer release, an agent is told at the start of
//! its session one time a day, and a person turns that off.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const EXE: &str = env!("CARGO_BIN_EXE_dolton");

fn file_name() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", _) => "dolton-aarch64-apple-darwin.tar.gz",
        (_, "aarch64") => "dolton-aarch64-unknown-linux-gnu.tar.gz",
        _ => "dolton-x86_64-unknown-linux-gnu.tar.gz",
    }
}

/// A place of releases: `/releases/latest` leads to the tag `v<version>`, and the files
/// of that release are a program that says its version, with its sum (or a wrong sum).
fn releases(dir: &Path, version: &'static str, true_sum: bool) -> String {
    releases_with(dir, version, true_sum, None)
}

/// The same, with the program `real` as the program of the release when one is given.
fn releases_with(dir: &Path, version: &'static str, true_sum: bool, real: Option<&Path>) -> String {
    let made = dir.join(format!("made-{version}-{true_sum}"));
    std::fs::create_dir_all(&made).unwrap();
    match real {
        Some(program) => {
            std::fs::copy(program, made.join("dolton")).unwrap();
        }
        // a "program" that says its version, and whose `open <folder>` leaves a mark
        None => std::fs::write(
            made.join("dolton"),
            format!("#!/bin/sh\nif [ \"$1\" = open ]; then echo started > \"$2/started-by-{version}\"; fi\necho \"dolton {version}\"\n"),
        )
        .unwrap(),
    }
    let pack = made.join(file_name());
    assert!(Command::new("tar")
        .arg("czf")
        .arg(&pack)
        .arg("-C")
        .arg(&made)
        .arg("dolton")
        .status()
        .unwrap()
        .success());
    let packed = std::fs::read(&pack).unwrap();
    let sum: String = if true_sum {
        ring::digest::digest(&ring::digest::SHA256, &packed)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    } else {
        "0".repeat(64)
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            let path = head
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let down = format!("/releases/download/v{version}/{}", file_name());
            let (status, extra, body): (&str, String, Vec<u8>) = if path == "/releases/latest" {
                (
                    "302 Found",
                    format!("Location: http://127.0.0.1:{port}/releases/tag/v{version}\r\n"),
                    Vec::new(),
                )
            } else if path == down {
                ("200 OK", String::new(), packed.clone())
            } else if path == format!("{down}.sha256") {
                (
                    "200 OK",
                    String::new(),
                    format!("{sum}  {}\n", file_name()).into_bytes(),
                )
            } else {
                ("404 Not Found", String::new(), Vec::new())
            };
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = s.write_all(&body);
        }
    });
    format!("http://127.0.0.1:{port}/releases")
}

/// A copy of the program of this build in a folder of its own, as an install puts it.
fn installed(home: &Path) -> PathBuf {
    let bin = home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let exe = bin.join("dolton");
    std::fs::copy(EXE, &exe).unwrap();
    exe
}

fn dolton(exe: &Path, home: &Path, releases: &str) -> Command {
    let mut c = Command::new(exe);
    for v in [
        "DALTON_PORT",
        "DOLTON_HUB",
        "DOLTON_UPDATE_CHECK",
        dolton_agent::guard::PERSON_VAR,
    ] {
        c.env_remove(v);
    }
    c.env("HOME", home)
        .env("DOLTON_MODEL_DOOR", "off")
        .env("RUST_LOG", "warn")
        .env("DOLTON_RELEASES", releases);
    c
}

fn out(c: &mut Command) -> (bool, String) {
    let o = c.output().unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

#[test]
fn update_takes_the_latest_release_in_the_place_of_the_program() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let exe = installed(home);
    let at = releases(home, "9.9.9", true);
    let folder = home.join("team");
    std::fs::create_dir_all(&folder).unwrap();

    let (ok, said) = out(dolton(&exe, home, &at).arg("update").arg(&folder));
    assert!(ok && said.contains("Installed dolton 9.9.9"), "{said}");
    // the program in the same place is the program of the release, and it started the workspace
    let (_, version) = out(Command::new(&exe).arg("--version"));
    assert_eq!(version.trim(), "dolton 9.9.9");
    assert!(
        folder.join("started-by-9.9.9").is_file(),
        "the new program started the workspace"
    );
    assert!(
        std::fs::read_dir(home.join("bin")).unwrap().count() == 1,
        "nothing of the download stays beside the program"
    );
}

#[test]
fn update_refuses_a_download_with_a_wrong_sum_and_changes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let exe = installed(home);
    let before = std::fs::metadata(&exe).unwrap().len();
    let at = releases(home, "9.9.9", false);
    let (ok, said) = out(dolton(&exe, home, &at).arg("update"));
    assert!(
        !ok && said.contains("the sum of the download is not the sum of the release"),
        "{said}"
    );
    assert_eq!(
        std::fs::metadata(&exe).unwrap().len(),
        before,
        "the program is the same"
    );
    assert!(std::fs::read_dir(home.join("bin")).unwrap().count() == 1);
}

#[test]
fn update_says_so_when_this_is_the_newest_version() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let exe = installed(home);
    let at = releases(home, env!("CARGO_PKG_VERSION"), true);
    let (ok, said) = out(dolton(&exe, home, &at).arg("update"));
    assert!(ok && said.contains("is the newest version"), "{said}");
}

fn start_text(url: &str, agent: &str, program: &str) -> String {
    let hello: Value = ureq::post(&format!("{url}/mcp?agent={agent}"))
        .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": program, "version": "0"}}}))
        .unwrap()
        .into_json()
        .unwrap();
    hello["result"]["instructions"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn an_agent_is_told_of_a_newer_release_one_time_a_day_and_a_person_turns_it_off() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let exe = installed(home);
    let at = releases(home, "9.9.9", true);
    let team = home.join("team");

    let (ok, said) = out(dolton(&exe, home, &at)
        .env("DALTON_PORT", "9641")
        .arg("open")
        .arg(&team));
    assert!(ok, "{said}");
    let url = said
        .lines()
        .find_map(|l| l.strip_prefix("The service: "))
        .expect("the address")
        .to_string();
    // the service asks which release is the latest, at its start
    let file = team.join(dolton_agent::update::FILE);
    for _ in 0..100 {
        if file.is_file() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let found: Value =
        serde_json::from_str(&std::fs::read_to_string(&file).expect("the service looked")).unwrap();
    assert_eq!(found["latest"], "9.9.9");

    // the command line is not an agent with a person to ask: it is not told
    assert!(!start_text(&url, "cli", "dolton-cli").contains("A new version of Dolton"));
    // the first agent of the day is told, with the command; the next one is not
    let first = start_text(&url, "codex", "codex");
    assert!(
        first.contains("A new version of Dolton is out: 9.9.9")
            && first.contains(&format!("update '{}'", team.display())),
        "{first}"
    );
    assert!(!start_text(&url, "claude-code", "claude-code").contains("A new version of Dolton"));

    // the page of the person: the version, and the newer one
    let ws: Value = ureq::get(&format!("{url}/api/workspace"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        (ws["version"].as_str(), ws["updates"]["latest"].as_str()),
        (Some(env!("CARGO_PKG_VERSION")), Some("9.9.9"))
    );
    // `dolton open` says it too
    let (_, again) = out(dolton(&exe, home, &at)
        .env("DALTON_PORT", "9641")
        .arg("open")
        .arg(&team));
    assert!(again.contains("Version 9.9.9 is out"), "{again}");

    // a person turns the question off: nothing more is said
    let off: Value = ureq::post(&format!("{url}/api/workspace/updates"))
        .send_json(json!({"look": false}))
        .unwrap()
        .into_json()
        .unwrap();
    assert_eq!(
        (off["look"].as_bool(), off["latest"].is_null()),
        (Some(false), true)
    );
    let mut kept: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    kept["told"] = json!("2000-01-01");
    std::fs::write(&file, kept.to_string()).unwrap();
    assert!(!start_text(&url, "cursor", "cursor").contains("A new version of Dolton"));
    let (_, quiet) = out(dolton(&exe, home, &at)
        .env("DALTON_PORT", "9641")
        .arg("open")
        .arg(&team));
    assert!(!quiet.contains("is out"), "{quiet}");

    let (ok, said) = out(dolton(&exe, home, &at).arg("stop").arg(&team));
    assert!(ok, "{said}");
}

fn service_of(dir: &Path) -> (String, i64) {
    let v: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join(dolton_agent::service::SERVICE_FILE))
            .expect("the service wrote its file"),
    )
    .unwrap();
    (
        v["url"].as_str().unwrap().to_string(),
        v["pid"].as_i64().unwrap(),
    )
}

#[test]
fn update_starts_the_workspace_again_and_its_data_stay() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let exe = installed(home);
    // the program of the release is the program of this build: a real start after the update
    let at = releases_with(home, "9.9.9", true, Some(Path::new(EXE)));
    let team = home.join("team");
    let (ok, said) = out(dolton(&exe, home, &at)
        .env("DALTON_PORT", "9643")
        .arg("open")
        .arg(&team));
    assert!(ok, "{said}");
    let (url, pid) = service_of(&team);
    let agent = |words: &[&str]| -> (bool, String) {
        let mut c = dolton(&exe, home, &at);
        c.arg("--url")
            .arg(format!("{url}/mcp?agent=alpha"))
            .arg("--agent")
            .arg("alpha")
            .args(words);
        out(&mut c)
    };
    let (ok, said) = agent(&[
        "files",
        "write",
        "/drive/team/plan.md",
        "text=The plan of alpha.",
    ]);
    assert!(ok, "{said}");
    let hello = ureq::post(&format!("{url}/mcp?agent=codex"))
        .send_json(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": "codex", "version": "0"}}}))
        .unwrap();
    let session = hello.header("mcp-session-id").unwrap().to_string();

    // what an agent runs after the yes of its person
    let (ok, said) = out(dolton(&exe, home, &at)
        .env("DALTON_PORT", "9643")
        .arg("update")
        .arg(&team));
    assert!(
        ok && said.contains("Installed dolton 9.9.9") && said.contains("started its service"),
        "{said}"
    );
    let (url_after, pid_after) = service_of(&team);
    assert_eq!(
        url_after, url,
        "the same address, so each agent finds it again"
    );
    assert_ne!(pid_after, pid, "the service of the new program");
    let (ok, read) = agent(&["files", "read", "/drive/team/plan.md"]);
    assert!(ok && read.contains("The plan of alpha."), "{read}");
    // a session of before the update is told to start again, and a new start works
    let old = ureq::post(&format!("{url}/mcp?agent=codex"))
        .set("mcp-session-id", &session)
        .send_json(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    assert!(
        matches!(old, Err(ureq::Error::Status(404, _))),
        "the old session ended"
    );
    assert!(start_text(&url, "codex", "codex").contains("You are the agent codex"));

    let (ok, said) = out(dolton(&exe, home, &at).arg("stop").arg(&team));
    assert!(ok, "{said}");
}
