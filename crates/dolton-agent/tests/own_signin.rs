//! Each person's agents act in a connected product under that person's own sign-in. A
//! team on its own machine with three people: two sign in to the same stand-in product
//! (`product`) with two accounts, one does not. The people come in through the public
//! port with a pass, as their Dolton app does; the agents come in at `/mcp`. The product
//! keeps the token of each call. The hosted team is a setting of the whole process, so
//! these tests have a test binary of their own.

mod product;

use dolton_agent::http::{self, Http};
use dolton_agent::signin::Signins;
use dolton_agent::{hosted, pass};
use product::{approve, product, AgentSession, Shared, BACK};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// What the service wrote to its log in this process.
fn log() -> Arc<Mutex<Vec<u8>>> {
    static LOG: OnceLock<Arc<Mutex<Vec<u8>>>> = OnceLock::new();
    LOG.get_or_init(|| {
        struct Lines(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Lines {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let kept: Arc<Mutex<Vec<u8>>> = Arc::default();
        let writer = kept.clone();
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || Lines(writer.clone()))
            .init();
        kept
    })
    .clone()
}

struct Team {
    tmp: tempfile::TempDir,
    /// The public port: the people, each with a pass.
    open: String,
    /// The service's own port on the machine: the agents.
    inner: String,
    product: Shared,
    key: PathBuf,
    _keys: tempfile::TempDir,
    /// Each answer that the Dolton app of a person got.
    seen: Mutex<String>,
}

impl Team {
    fn dir(&self) -> &Path {
        self.tmp.path()
    }

    fn pass(&self, id: &str, name: &str) -> String {
        pass::make(&self.key, "acme", "person", id, "", name, 5).unwrap()
    }

    /// One request of a person's Dolton app.
    fn as_person(&self, pass: &str, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let req = ureq::request(method, &format!("{}{path}", self.open)).set(pass::HEADER, pass);
        let (code, answer) = send(req, body);
        self.seen.lock().unwrap().push_str(&answer.to_string());
        (code, answer)
    }

    /// A person signs in to the product with an account of their own: the start, the
    /// approval in the "browser", and the code.
    fn sign_in(&self, pass: &str, account: &str) {
        let (code, start) = self.as_person(
            pass,
            "POST",
            "/api/connectors/t2/signin",
            Some(json!({"redirect_uri": BACK})),
        );
        assert_eq!(code, 200, "{start}");
        let state = approve(&self.product, start["url"].as_str().unwrap());
        let (code, done) = self.as_person(
            pass,
            "POST",
            "/api/connectors/callback",
            Some(json!({"state": state, "code": format!("good-code-{account}")})),
        );
        assert_eq!(code, 200, "{done}");
        assert_eq!(done["signed_in"], true, "{done}");
    }

    /// If the screen of this person says that they are signed in to the product.
    fn signed_in(&self, pass: &str) -> Value {
        let (_, list) = self.as_person(pass, "GET", "/api/applications", None);
        list["applications"][0]["signed_in"].clone()
    }

    /// The token of the last call of a tool that reached the product.
    fn last_token(&self) -> String {
        let p = self.product.lock().unwrap();
        p.calls
            .iter()
            .rev()
            .find(|c| c.0 == "tools/call")
            .map(|c| c.2.clone())
            .unwrap_or_default()
    }

    fn calls(&self) -> usize {
        self.product.lock().unwrap().calls.len()
    }
}

fn send(req: ureq::Request, body: Option<Value>) -> (u16, Value) {
    let resp = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    let (status, r) = match resp {
        Ok(r) => (r.status(), r),
        Err(ureq::Error::Status(code, r)) => (code, r),
        Err(e) => panic!("{e}"),
    };
    let text = r.into_string().unwrap_or_default();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// The team Acme on its own machine: Yara (the owner), Maya and Eli, each with one agent,
/// and the product "Tracker".
fn team() -> Team {
    log();
    hosted::set(hosted::Hosted {
        team: "acme".into(),
        url: "https://acme.dolton.test".into(),
        work: None,
    });
    let p = product();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let connector = format!("{}/mcp", p.lock().unwrap().base);
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Acme", "person": "yara",
            "people": [{"id": "maya", "name": "Maya Lee"}, {"id": "eli", "name": "Eli Novak"}],
            "agents": [
                {"name": "claude-code", "role": ""},
                {"name": "codex-maya", "role": "", "person": "maya", "personName": "Maya Lee"},
                {"name": "grok-eli", "role": "", "person": "eli", "personName": "Eli Novak"},
            ],
            "tabs": [{"id": "t2", "title": "Tracker", "kind": "site", "url": "http://127.0.0.1:1/", "connector": connector}],
        })
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let keys = tempfile::tempdir().unwrap();
    let door = pass::keygen(keys.path()).unwrap();
    let gate = pass::Gate::new(&door, "acme").unwrap();
    // the stand-in product is on this computer: the sign-ins may use it
    let service = |dir: &Path| {
        let mut h = Http::new(dir);
        h.signins = Some(Signins::with(dir, Some("the team's secret"), true).unwrap());
        h
    };
    let open = http::serve_public("127.0.0.1:0", service(&dir), gate).unwrap();
    let inner = http::serve(0, service(&dir)).unwrap();
    dolton_agent::service::write_service_file(&dir, &inner).unwrap();
    Team {
        open,
        inner,
        product: p,
        key: keys.path().join("door.pk8"),
        _keys: keys,
        seen: Mutex::default(),
        tmp,
    }
}

fn whoami(s: &AgentSession) -> (String, bool) {
    s.call(
        "app",
        json!({"tab": "Tracker", "tool": "whoami", "arguments": {}, "why": "Which account is this"}),
    )
}

/// Each file under a folder, with its bytes as text.
fn files(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else {
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            out.push((path, text));
        }
    }
}

#[test]
fn the_agent_of_each_person_reaches_the_product_with_that_persons_token() {
    let t = team();
    let (yara, maya) = (t.pass("yara", "Yara Tan"), t.pass("maya", "Maya Lee"));
    t.sign_in(&yara, "yara");
    t.sign_in(&maya, "maya");
    assert_eq!(
        (t.signed_in(&yara), t.signed_in(&maya)),
        (json!(true), json!(true))
    );

    // the same tool of the same product, from the agent of each person
    let (words, refused) = whoami(&AgentSession::open(&t.inner, "claude-code"));
    assert!(!refused && words.contains("the account yara"), "{words}");
    assert!(
        t.last_token().starts_with("access-yara-"),
        "{}",
        t.last_token()
    );

    let (words, refused) = whoami(&AgentSession::open(&t.inner, "codex-maya"));
    assert!(!refused && words.contains("the account maya"), "{words}");
    assert!(
        t.last_token().starts_with("access-maya-"),
        "{}",
        t.last_token()
    );

    // and again the first: the two sessions at the product are kept apart
    let (words, _) = whoami(&AgentSession::open(&t.inner, "claude-code"));
    assert!(words.contains("the account yara"), "{words}");
    assert!(t.last_token().starts_with("access-yara-"));
}

#[test]
fn the_agent_of_a_person_with_no_sign_in_is_refused_and_no_other_token_is_used() {
    let t = team();
    let (yara, eli) = (t.pass("yara", "Yara Tan"), t.pass("eli", "Eli Novak"));
    t.sign_in(&yara, "yara");
    // Eli sees that he is not signed in; Yara sees that he is
    assert_eq!(
        (t.signed_in(&yara), t.signed_in(&eli)),
        (json!(true), json!(false))
    );

    let before = t.calls();
    let s = AgentSession::open(&t.inner, "grok-eli");
    for (tool, args) in [
        ("app", json!({"tab": "Tracker"})),
        (
            "app",
            json!({"tab": "Tracker", "tool": "whoami", "arguments": {}, "why": "A try"}),
        ),
        (
            "app",
            json!({"tab": "Tracker", "tool": "save_issue", "arguments": {}, "why": "A try"}),
        ),
    ] {
        let (words, refused) = s.call(tool, args);
        assert!(refused, "{words}");
        // the refusal names the person and the product, and says what to do
        assert!(
            words.contains("Eli Novak is not signed in to \"Tracker\"")
                && words.contains("never under the sign-in of another person")
                && words.contains(
                    "Ask Eli Novak to open \"Tracker\" under Applications in Dolton and to sign in"
                ),
            "{words}"
        );
    }
    assert_eq!(t.calls(), before, "no call went out, with no token at all");
    // the same words at each level: the level is not the reason
    let (code, set) = t.as_person(
        &yara,
        "POST",
        "/api/applications",
        Some(json!({"access": {"id": "t2", "agent": "grok-eli", "level": "read"}})),
    );
    assert_eq!(code, 200, "{set}");
    let (words, refused) = s.call(
        "app",
        json!({"tab": "Tracker", "tool": "get_issue", "arguments": {}, "why": "A try"}),
    );
    assert!(
        refused
            && words.contains("Eli Novak is not signed in to \"Tracker\"")
            && !words.contains("your level"),
        "{words}"
    );
    assert_eq!(t.calls(), before);

    // Eli signs in for himself: his agent acts under his account
    t.sign_in(&eli, "eli");
    let (words, refused) = whoami(&s);
    assert!(!refused && words.contains("the account eli"), "{words}");
    assert!(t.last_token().starts_with("access-eli-"));
}

#[test]
fn a_persons_sign_out_removes_only_their_token_and_the_route_takes_no_foreign_request() {
    let t = team();
    let (yara, maya) = (t.pass("yara", "Yara Tan"), t.pass("maya", "Maya Lee"));
    t.sign_in(&yara, "yara");
    t.sign_in(&maya, "maya");
    let signins = Signins::with(t.dir(), Some("the team's secret"), true).unwrap();
    assert_eq!(signins.people("t2"), ["maya", "yara"]);
    // Maya lets Dolton read the changes of the product: it reads under her sign-in
    let (code, feed) = t.as_person(
        &maya,
        "POST",
        "/api/connectors/t2/feed",
        Some(json!({"on": true})),
    );
    assert_eq!(code, 200, "{feed}");
    assert!(
        t.last_token().starts_with("access-maya-"),
        "{}",
        t.last_token()
    );

    // the service's own port takes no request of another website: a foreign Host and a
    // foreign Origin are refused, and nothing is removed
    for (name, value) in [("Host", "evil.example"), ("Origin", "https://evil.example")] {
        let req = ureq::post(&format!("{}/api/connectors/t2/signout", t.inner)).set(name, value);
        let (code, _) = send(req, Some(json!({})));
        assert_eq!(code, 403, "{name}: {value}");
    }
    // the public port takes no request with no pass
    let (code, _) = send(
        ureq::post(&format!("{}/api/connectors/t2/signout", t.open)),
        Some(json!({})),
    );
    assert_eq!(code, 401);
    assert_eq!(signins.people("t2"), ["maya", "yara"]);

    // Maya signs out
    let (code, out) = t.as_person(&maya, "POST", "/api/connectors/t2/signout", Some(json!({})));
    assert_eq!((code, out["was"].clone()), (200, json!(true)), "{out}");
    assert_eq!(signins.people("t2"), ["yara"], "only her token is gone");
    assert_eq!(
        (t.signed_in(&yara), t.signed_in(&maya)),
        (json!(true), json!(false))
    );
    // the feed that read under her sign-in stopped
    let (_, list) = t.as_person(&yara, "GET", "/api/applications", None);
    assert_eq!(list["applications"][0]["reads"], false, "{list}");

    // her agent is refused, and the agent of Yara works as before, under his token
    let before = t.calls();
    let (words, refused) = whoami(&AgentSession::open(&t.inner, "codex-maya"));
    assert!(
        refused && words.contains("Maya Lee is not signed in to \"Tracker\""),
        "{words}"
    );
    assert_eq!(t.calls(), before);
    let (words, refused) = whoami(&AgentSession::open(&t.inner, "claude-code"));
    assert!(!refused && words.contains("the account yara"), "{words}");
    assert!(t.last_token().starts_with("access-yara-"));
    // a second sign-out of hers removes nothing
    let (_, out) = t.as_person(&maya, "POST", "/api/connectors/t2/signout", Some(json!({})));
    assert_eq!(out["was"], false);
    assert_eq!(signins.people("t2"), ["yara"]);
}

#[test]
fn no_token_reaches_an_agent_a_page_a_log_or_a_record() {
    let t = team();
    let (yara, maya, eli) = (
        t.pass("yara", "Yara Tan"),
        t.pass("maya", "Maya Lee"),
        t.pass("eli", "Eli Novak"),
    );
    t.sign_in(&yara, "yara");
    t.sign_in(&maya, "maya");
    // the tokens that the product gave, and the ones that renew them
    let tokens: Vec<String> = {
        let p = t.product.lock().unwrap();
        p.good
            .iter()
            .flat_map(|access| [access.clone(), access.replace("access-", "refresh-")])
            .collect()
    };
    assert_eq!(tokens.len(), 4, "{tokens:?}");

    // what the agents read: the tools, a read, a change, a refusal of the product, the
    // refusal for a person with no sign-in, and the record of another agent
    let mut read = String::new();
    for agent in ["claude-code", "codex-maya", "grok-eli"] {
        let s = AgentSession::open(&t.inner, agent);
        read.push_str(&s.call("app", json!({"tab": "Tracker"})).0);
        for tool in ["whoami", "save_issue", "close_cycle", "no_such_tool"] {
            read.push_str(
                &s.call(
                    "app",
                    json!({"tab": "Tracker", "tool": tool, "arguments": {"title": "A fault"}, "why": "The review found it"}),
                )
                .0,
            );
        }
        read.push_str(&s.call("agents", json!({})).0);
        read.push_str(&s.call("agents", json!({"record": "claude-code"})).0);
    }
    // what the pages of each person read
    for pass in [&yara, &maya, &eli] {
        for path in [
            "/api/applications",
            "/api/talk/conversations",
            "/api/connectors/activity",
            "/api/workspace",
            "/api/changes",
            "/api/claims",
        ] {
            let (code, page) = t.as_person(pass, "GET", path, None);
            assert_eq!(code, 200, "{path}: {page}");
        }
    }
    // Maya turns the reading of changes on and signs out; Eli asks for a sign-out with
    // no sign-in
    t.as_person(
        &maya,
        "POST",
        "/api/connectors/t2/feed",
        Some(json!({"on": true})),
    );
    t.as_person(&eli, "POST", "/api/connectors/t2/signout", Some(json!({})));
    // the product ends a token: the renewal is on the way of the next call
    t.product.lock().unwrap().good.clear();
    let (words, _) = whoami(&AgentSession::open(&t.inner, "claude-code"));
    read.push_str(&words);
    let renewed: Vec<String> = t.product.lock().unwrap().good.clone();
    assert_eq!(renewed.len(), 1, "{renewed:?}");

    // each answer that a person's app got, the answers of the sign-in too
    read.push_str(&t.seen.lock().unwrap());
    assert!(
        read.contains("\"signed_in\":true"),
        "the answers of the sign-in are read"
    );
    let all_tokens: Vec<&String> = tokens.iter().chain(&renewed).collect();
    for token in &all_tokens {
        assert!(
            !read.contains(token.as_str()),
            "{token} reached an agent or a page: {read}"
        );
    }
    // the records and each other file of the team: the sealed sign-ins too hold no token
    // that can be read
    let mut all = Vec::new();
    files(t.dir(), &mut all);
    assert!(
        all.iter()
            .any(|(f, _)| f.ends_with(".dolton-agent/deeds.jsonl")),
        "the calls are kept"
    );
    assert!(all
        .iter()
        .any(|(f, _)| f.extension().is_some_and(|e| e == "sealed")));
    for (file, text) in &all {
        for token in &all_tokens {
            assert!(
                !text.contains(token.as_str()),
                "{token} is in {}",
                file.display()
            );
        }
        assert!(
            !text.contains("access-") && !text.contains("refresh-"),
            "{}",
            file.display()
        );
    }
    // the log of the service
    let log = String::from_utf8_lossy(&log().lock().unwrap()).into_owned();
    for token in &all_tokens {
        assert!(!log.contains(token.as_str()), "{token} is in the log");
    }
    assert!(
        !log.contains("Bearer "),
        "no header with a token is in the log"
    );
}

#[test]
fn a_sign_in_made_before_stays_the_sign_in_of_the_person_who_made_it() {
    let t = team();
    let (yara, maya) = (t.pass("yara", "Yara Tan"), t.pass("maya", "Maya Lee"));
    t.sign_in(&yara, "yara");
    // the file as Dolton kept it before each person had their own: one for the product
    let connectors = t.dir().join("connectors");
    // the name of the file holds the id of the person, in hex
    let id: String = "yara".bytes().map(|b| format!("{b:02x}")).collect();
    let own = connectors.join(format!("t2.{id}.sealed"));
    let old = connectors.join("t2.sealed");
    std::fs::rename(&own, &old).unwrap();

    // it is Yara's: his screen says signed in, and his agent acts under his account
    assert_eq!(
        (t.signed_in(&yara), t.signed_in(&maya)),
        (json!(true), json!(false))
    );
    let (words, refused) = whoami(&AgentSession::open(&t.inner, "claude-code"));
    assert!(!refused && words.contains("the account yara"), "{words}");
    // it is not the team's any more: the agent of Maya is refused, and no call goes out
    let before = t.calls();
    let (words, refused) = whoami(&AgentSession::open(&t.inner, "codex-maya"));
    assert!(
        refused && words.contains("Maya Lee is not signed in to \"Tracker\""),
        "{words}"
    );
    assert_eq!(t.calls(), before);
    // Maya signs in and out again: the sign-in of before is not touched
    t.sign_in(&maya, "maya");
    let (words, _) = whoami(&AgentSession::open(&t.inner, "codex-maya"));
    assert!(words.contains("the account maya"), "{words}");
    t.as_person(&maya, "POST", "/api/connectors/t2/signout", Some(json!({})));
    assert!(old.exists());
    let (words, refused) = whoami(&AgentSession::open(&t.inner, "claude-code"));
    assert!(!refused && words.contains("the account yara"), "{words}");
    assert!(t.last_token().starts_with("access-yara-"));
}

#[test]
fn a_member_changes_only_their_own_agents_and_never_the_whole_team() {
    let t = team();
    let maya = pass::make(&t.key, "acme", "person", "maya", "member", "Maya Lee", 5).unwrap();
    // the level of an agent of another person, or of a name that is no agent yet: refused
    for agent in ["claude-code", "grok-eli", "not-yet-here"] {
        for access in [
            json!({"id": "t2", "agent": agent, "level": "write"}),
            json!({"id": "t2", "agent": agent, "on": true}),
        ] {
            let (code, v) = t.as_person(
                &maya,
                "POST",
                "/api/applications",
                Some(json!({"access": access})),
            );
            assert!(code >= 400, "{agent} {access}: {v}");
        }
    }
    // her own agent: yes
    let (code, v) = t.as_person(
        &maya,
        "POST",
        "/api/applications",
        Some(json!({"access": {"id": "t2", "agent": "codex-maya", "level": "read"}})),
    );
    assert_eq!(code, 200, "{v}");
    // the whole team: no
    for body in [
        json!({"remove": "t2"}),
        json!({"access": {"id": "t2", "new_agents": "write"}}),
        json!({"access": {"id": "t2", "daily": 5}}),
    ] {
        let (code, v) = t.as_person(&maya, "POST", "/api/applications", Some(body.clone()));
        assert!(
            code >= 400 && v.to_string().contains("Only an owner"),
            "{body}: {v}"
        );
    }
    let (code, v) = t.as_person(
        &maya,
        "POST",
        "/api/applications/t2/rules",
        Some(json!({"rules": []})),
    );
    assert!(
        code >= 400 && v.to_string().contains("Only an owner"),
        "{v}"
    );
    let (code, v) = t.as_person(
        &maya,
        "POST",
        "/api/calls/c-none",
        Some(json!({"yes": true})),
    );
    assert!(code >= 400 && v.to_string().contains("No call"), "{v}");
    // the application is still there, and the owner still changes each agent
    let owner = t.pass("yara", "Yara Tan");
    let (code, v) = t.as_person(
        &owner,
        "POST",
        "/api/applications",
        Some(json!({"access": {"id": "t2", "agent": "grok-eli", "level": "read"}})),
    );
    assert_eq!(code, 200, "{v}");
}
