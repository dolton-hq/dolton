//! The move of a workspace to a hosted workspace, at its entry point: the public port of
//! a team's machine, behind the pass of the door. Each refusal has a test here that fails
//! without its check. The hosted team is a setting of the whole process, so these tests
//! have a test binary of their own.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use dolton_agent::http::{self, Http};
use dolton_agent::{hosted, moving, pass};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const ID: &str = "00000000000000000000000000000000000000000000000000000000000000aa";

/// The machine of the new hosted team "acme", with the workspace file that a spare team has.
struct Team {
    _tmp: tempfile::TempDir,
    _keys: tempfile::TempDir,
    dir: PathBuf,
    key: PathBuf,
    open: String,
}

fn team_with(file: Value) -> Team {
    hosted::set(hosted::Hosted {
        team: "acme".into(),
        url: "https://acme.dolton.test".into(),
        work: None,
    });
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("acme");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("workspace.json"), file.to_string()).unwrap();
    let keys = tempfile::tempdir().unwrap();
    let door = pass::keygen(keys.path()).unwrap();
    let gate = pass::Gate::new(&door, "acme").unwrap();
    let open = http::serve_public("127.0.0.1:0", Http::new(&dir), gate).unwrap();
    Team {
        key: keys.path().join("door.pk8"),
        _tmp: tmp,
        _keys: keys,
        dir,
        open,
    }
}

fn team() -> Team {
    team_with(json!({"name": "A new team", "person": "owner-acme", "agents": [], "tabs": []}))
}

impl Team {
    fn owner(&self) -> String {
        pass::make(
            &self.key,
            "acme",
            "person",
            "owner-acme",
            "owner",
            "Zoe Walker",
            5,
        )
        .unwrap()
    }

    fn send(&self, pass: &str, bundle: &Value) -> (u16, Value) {
        let sent = ureq::post(&format!("{}/api/move", self.open))
            .set(pass::HEADER, pass)
            .send_json(bundle.clone());
        let (code, r) = match sent {
            Ok(r) => (r.status(), r),
            Err(ureq::Error::Status(code, r)) => (code, r),
            Err(e) => panic!("{e}"),
        };
        (code, r.into_json().unwrap_or(Value::Null))
    }

    fn state(&self, pass: &str) -> Value {
        ureq::get(&format!("{}/api/move", self.open))
            .set(pass::HEADER, pass)
            .call()
            .unwrap()
            .into_json()
            .unwrap()
    }

    /// Every file under the folder of the team's volume, the workspace and what is beside it.
    fn files(&self) -> Vec<String> {
        fn walk(at: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(at).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() && !p.is_symlink() {
                    walk(&p, root, out);
                } else {
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().to_string());
                }
            }
        }
        let mut out = Vec::new();
        let root = self.dir.parent().unwrap();
        walk(root, root, &mut out);
        out.sort();
        out
    }
}

fn file(path: &str, text: &str) -> Value {
    json!({"path": path, "data": B64.encode(text)})
}

/// The bundle of the made-up bike shop: two agents, one note, one connected product, one
/// conversation, one claim.
fn bundle() -> Value {
    let ws = json!({
        "name": "Lakeside Bikes", "person": "zoe",
        "agents": [
            {"name": "claude-code", "role": "Claude Code", "program": "Claude Code", "started": "2026-11-18T10:00:00Z"},
            {"name": "pilot", "role": "Agent", "started": "2026-11-18T10:05:00Z", "wake": {"command": "sh wake.sh"}},
            {"name": "cursor", "role": "Cursor", "program": "Cursor"}],
        "tabs": [
            {"id": "t1", "title": "Linear", "connector": "https://mcp.linear.app/mcp"},
            {"id": "t2", "title": "Price list", "web": "https://prices.example"}],
    });
    json!({"v": 1, "move": ID, "name": "Lakeside Bikes", "person": "zoe", "files": [
        file("workspace.json", &ws.to_string()),
        file("memory/MEMORY.md", "We repair bikes. A tube costs 9 euros."),
        file("agents/pilot/memory/MEMORY.md", "I keep the orders."),
        file(".dolton-agent/asks.jsonl", "{\"op\":\"open\",\"id\":\"ws#1\",\"author\":\"pilot\",\"to\":\"zoe\",\"body\":\"Do we order tubes?\",\"at\":\"2026-11-18T10:06:00Z\"}\n"),
        file(".dolton-agent/claims.jsonl", "{\"id\":\"c1\",\"about\":\"tubes\",\"says\":\"A tube costs 9 euros.\",\"by\":\"pilot\",\"by_kind\":\"agent\",\"kind\":\"said\",\"source\":\"the price list\",\"at\":\"2026-11-18T10:07:00Z\"}\n"),
    ]})
}

#[test]
fn the_owner_of_a_new_hosted_workspace_brings_a_workspace_in() {
    let t = team();
    // the sign-ins of this machine have their own key, made at its start
    let key_before = std::fs::read(t.dir.join("connectors/key")).unwrap();
    let before = t.state(&t.owner());
    assert_eq!(
        (
            before["new"].clone(),
            before["owner"].clone(),
            before["moved"].clone()
        ),
        (json!(true), json!(true), Value::Null)
    );
    let (code, said) = t.send(&t.owner(), &bundle());
    assert_eq!(code, 200, "{said}");
    assert_eq!(said["move"], ID);
    assert_eq!(said["agents"], json!(["claude-code", "pilot"]));
    // the connected product needs the person's sign-in again; a website has none to give
    assert_eq!(said["signin"].as_array().unwrap().len(), 1, "{said}");
    assert_eq!(said["signin"][0]["title"], "Linear");

    let ws: Value =
        serde_json::from_slice(&std::fs::read(t.dir.join("workspace.json")).unwrap()).unwrap();
    assert_eq!(
        ws["person"], "owner-acme",
        "the owner of the hosted workspace stays its person"
    );
    assert_eq!(
        ws["name"], "A new team",
        "the door keeps the name of a hosted workspace"
    );
    assert_eq!(
        ws["agents"].as_array().unwrap().len(),
        2,
        "Cursor never called: it is no agent yet"
    );
    assert!(
        ws["agents"][1]["wake"].is_null(),
        "a command of the computer does not run here"
    );
    assert_eq!(ws["tabs"].as_array().unwrap().len(), 2);
    assert_eq!(
        std::fs::read_to_string(t.dir.join("memory/MEMORY.md")).unwrap(),
        "We repair bikes. A tube costs 9 euros."
    );
    let asks = std::fs::read_to_string(t.dir.join(".dolton-agent/asks.jsonl")).unwrap();
    assert!(
        asks.contains("\"to\":\"owner-acme\""),
        "the question waits for the owner: {asks}"
    );
    assert_eq!(dolton_agent::claims::all(&t.dir).len(), 1);
    assert_eq!(
        std::fs::read(t.dir.join("connectors/key")).unwrap(),
        key_before
    );
    assert!(
        !t.files().iter().any(|f| f.contains(".move-in")),
        "nothing waits beside the workspace: {:?}",
        t.files()
    );
    // the applications as the person's app reads them: the product is not signed in
    let apps: Value = ureq::get(&format!("{}/api/applications", t.open))
        .set(pass::HEADER, &t.owner())
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    let linear = apps["applications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "Linear")
        .unwrap();
    assert_ne!(linear["signed_in"], json!(true), "{linear}");

    let after = t.state(&t.owner());
    assert_eq!(
        (after["new"].clone(), after["moved"].clone()),
        (json!(false), json!(ID))
    );
    // the same move again (the app was stopped before it read the answer): the same answer
    let files = t.files();
    let (code, again) = t.send(&t.owner(), &bundle());
    assert_eq!((code, &again), (200, &said));
    assert_eq!(t.files(), files);
    // another workspace does not come in over this one
    let mut other = bundle();
    other["move"] = json!(ID.replace('a', "b"));
    let (code, said) = t.send(&t.owner(), &other);
    assert_eq!(
        (code, said["code"].as_str()),
        (409, Some("not_new")),
        "{said}"
    );
}

#[test]
fn a_person_who_is_no_owner_brings_nothing_in() {
    let t = team();
    let files = t.files();
    for (kind, name, role) in [("person", "maya", "member"), ("person", "maya", "")] {
        let member = pass::make(&t.key, "acme", kind, name, role, "Maya Lee", 5).unwrap();
        let (code, said) = t.send(&member, &bundle());
        assert_eq!(
            (code, said["code"].as_str()),
            (403, Some("not_owner")),
            "{said}"
        );
        assert_eq!(t.state(&member)["owner"], json!(false));
    }
    // the function itself refuses too, whoever calls it: the address is not its only guard
    for role in ["member", ""] {
        let who = pass::Who {
            kind: "person".into(),
            name: "maya".into(),
            role: role.into(),
            display: "Maya Lee".into(),
        };
        let no = moving::bring_in(&Http::new(&t.dir), &who, &bundle()).unwrap_err();
        assert_eq!(no.code, "not_owner");
    }
    // an agent's pass does not reach the address at all
    let agent = pass::make(&t.key, "acme", "agent", "pilot", "Agent", "", 5).unwrap();
    assert_eq!(t.send(&agent, &bundle()).0, 403);
    // no pass: the public port answers nobody
    let bare = ureq::post(&format!("{}/api/move", t.open)).send_json(bundle());
    assert!(matches!(bare, Err(ureq::Error::Status(401, _))));
    // a member is a person of the team from their first request: nothing else changed
    let now: Vec<String> = t.files();
    assert_eq!(now, files, "a refused move wrote a file");
    assert!(t.dir.join("memory").read_dir().is_err());
}

#[test]
fn a_workspace_that_has_work_is_never_written_over() {
    let with_agent = team_with(json!({"name": "Acme", "person": "owner-acme",
        "agents": [{"name": "sales", "role": "Sales", "started": "2026-11-16T10:00:00Z"}], "tabs": []}));
    let with_app = team_with(json!({"name": "Acme", "person": "owner-acme", "agents": [],
        "tabs": [{"id": "t1", "title": "Orders", "web": "https://orders.example"}]}));
    let with_note = team();
    std::fs::create_dir_all(with_note.dir.join("memory")).unwrap();
    std::fs::write(with_note.dir.join("memory/MEMORY.md"), "Our own notes.").unwrap();
    let with_talk = team();
    std::fs::write(
        with_talk.dir.join(".dolton-agent/asks.jsonl"),
        "{\"op\":\"open\",\"id\":\"ws#1\",\"author\":\"owner-acme\",\"to\":\"\",\"body\":\"Who is here?\"}\n",
    )
    .unwrap();
    let with_claim = team();
    std::fs::write(
        with_claim.dir.join(".dolton-agent/claims.jsonl"),
        "{\"id\":\"c1\",\"about\":\"x\",\"says\":\"y\"}\n",
    )
    .unwrap();
    let with_board = team();
    std::fs::create_dir_all(with_board.dir.join("boards")).unwrap();
    std::fs::write(with_board.dir.join("boards/b1.json"), "{}").unwrap();
    for (t, word) in [
        (&with_agent, "an agent"),
        (&with_app, "an application"),
        (&with_note, "a note"),
        (&with_talk, "a conversation"),
        (&with_claim, "a claim"),
        (&with_board, "a board"),
    ] {
        let files = t.files();
        let ws = std::fs::read(t.dir.join("workspace.json")).unwrap();
        let state = t.state(&t.owner());
        assert_eq!(state["new"], json!(false), "{word}");
        let (code, said) = t.send(&t.owner(), &bundle());
        assert_eq!(
            (code, said["code"].as_str()),
            (409, Some("not_new")),
            "{word}: {said}"
        );
        assert!(
            said["error"].as_str().unwrap().contains(word),
            "{word}: {said}"
        );
        assert_eq!(t.files(), files, "{word}: a refused move wrote a file");
        assert_eq!(
            std::fs::read(t.dir.join("workspace.json")).unwrap(),
            ws,
            "{word}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(with_note.dir.join("memory/MEMORY.md")).unwrap(),
        "Our own notes."
    );
    // a file that the person made and left empty is theirs too (the second reader's
    // finding of 19 Nov 2026): the note of the bundle does not take its place
    let with_empty = team();
    std::fs::create_dir_all(with_empty.dir.join("memory")).unwrap();
    std::fs::write(with_empty.dir.join("memory/MEMORY.md"), "").unwrap();
    let files = with_empty.files();
    let (code, said) = with_empty.send(&with_empty.owner(), &bundle());
    assert_eq!(
        (code, said["code"].as_str()),
        (409, Some("not_new")),
        "{said}"
    );
    assert_eq!(with_empty.files(), files);
    assert_eq!(
        std::fs::read_to_string(with_empty.dir.join("memory/MEMORY.md")).unwrap(),
        ""
    );
}

#[test]
fn a_bundle_with_a_path_that_leaves_the_workspace_writes_nothing() {
    let t = team();
    let outside = t.dir.parent().unwrap().join("outside.md");
    for path in [
        "../outside.md",
        "memory/../../outside.md",
        outside.to_str().unwrap(),
        "connectors/key",
        "connectors/t1.owner-acme.sealed",
        ".dolton-agent/apps.key",
        ".dolton-agent/person.sha256",
        ".dolton-agent/service.json",
        ".dolton-agent/moved.json",
        "somewhere else/x.md",
    ] {
        let files = t.files();
        let mut b = bundle();
        // the bad file is the last: the good files before it are not written either
        b["files"]
            .as_array_mut()
            .unwrap()
            .push(file(path, "planted"));
        let (code, said) = t.send(&t.owner(), &b);
        assert_eq!(
            (code, said["code"].as_str()),
            (400, Some("bad_path")),
            "{path}: {said}"
        );
        assert_eq!(t.files(), files, "{path}: a refused bundle wrote a file");
        assert!(!outside.exists(), "{path}");
        assert_eq!(t.state(&t.owner())["new"], json!(true), "{path}");
    }
    // a link in the bundle, and a link in the workspace on the way of a file
    let mut b = bundle();
    b["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path": "memory/hosts", "link": "/etc/hosts"}));
    let (code, said) = t.send(&t.owner(), &b);
    assert_eq!(
        (code, said["code"].as_str()),
        (400, Some("bad_path")),
        "{said}"
    );
    #[cfg(unix)]
    {
        let away = t.dir.parent().unwrap().join("away");
        std::fs::create_dir_all(&away).unwrap();
        // a linked folder among the records: a part that the check for a new workspace does not read
        std::os::unix::fs::symlink(&away, t.dir.join(".dolton-agent/pages")).unwrap();
        let mut b = bundle();
        b["files"]
            .as_array_mut()
            .unwrap()
            .push(file(".dolton-agent/pages/a.json", "{}"));
        let (code, said) = t.send(&t.owner(), &b);
        assert_eq!(
            (code, said["code"].as_str()),
            (400, Some("bad_path")),
            "{said}"
        );
        assert!(said["error"].as_str().unwrap().contains("link"), "{said}");
        assert!(
            away.read_dir().unwrap().next().is_none(),
            "a file went through the link"
        );
        assert!(!t.dir.join("memory").exists());
    }
}

#[test]
fn a_bundle_that_is_no_workspace_or_is_too_large_is_refused_with_a_clear_sentence() {
    let t = team();
    let files = t.files();
    for (bundle, code, key) in [
        (json!({"v": 2, "move": ID, "files": []}), 400, "bad_bundle"),
        (
            json!({"v": 1, "move": "short", "files": []}),
            400,
            "bad_bundle",
        ),
        (
            json!({"v": 1, "move": ID, "files": [file("memory/MEMORY.md", "notes")]}),
            400,
            "bad_bundle",
        ),
        (
            json!({"v": 1, "move": ID, "files": [file("workspace.json", "not json")]}),
            400,
            "bad_bundle",
        ),
        (
            json!({"v": 1, "move": ID, "files": [file("workspace.json", "{}"), file("workspace.json", "{}")]}),
            400,
            "bad_bundle",
        ),
        (
            json!({"v": 1, "move": ID, "files": [file("workspace.json", "{}"), {"path": "memory/a.md", "data": "not base64 !"}]}),
            400,
            "bad_bundle",
        ),
    ] {
        let (got, said) = t.send(&t.owner(), &bundle);
        assert_eq!((got, said["code"].as_str()), (code, Some(key)), "{said}");
        assert_eq!(t.files(), files);
    }
    // files over the limit: the sentence names the limit
    let mut b = bundle();
    let big = "x".repeat((moving::FILES_MOST as usize / 3) + 1);
    for n in 0..3 {
        b["files"]
            .as_array_mut()
            .unwrap()
            .push(file(&format!("memory/big-{n}.md"), &big));
    }
    let (code, said) = t.send(&t.owner(), &b);
    assert_eq!(
        (code, said["code"].as_str()),
        (413, Some("too_large")),
        "{said}"
    );
    assert!(
        said["error"].as_str().unwrap().contains("at most 45 MB"),
        "{said}"
    );
    assert_eq!(t.files(), files);
    // a request over the limit of the request is refused before it is read
    let sent = ureq::post(&format!("{}/api/move", t.open))
        .set(pass::HEADER, &t.owner())
        .set("content-type", "application/json")
        .send(std::io::repeat(b' ').take_exactly(moving::BODY_MOST as u64 + 1));
    match sent {
        Err(ureq::Error::Status(413, r)) => {
            let said: Value = r.into_json().unwrap();
            assert_eq!(said["code"], "too_large", "{said}");
        }
        other => panic!("a request over the limit was not refused: {other:?}"),
    }
    assert_eq!(t.files(), files);
}

trait TakeExactly: std::io::Read + Sized {
    fn take_exactly(self, n: u64) -> std::io::Take<Self> {
        std::io::Read::take(self, n)
    }
}
impl<R: std::io::Read> TakeExactly for R {}

#[test]
fn a_hosted_workspace_gives_no_bundle() {
    let t = team();
    let got = ureq::get(&format!("{}/api/move/bundle?move={ID}", t.open))
        .set(pass::HEADER, &t.owner())
        .call();
    assert!(matches!(got, Err(ureq::Error::Status(404, _))), "{got:?}");
}
