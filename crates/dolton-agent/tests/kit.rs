//! The applications of a workspace on a person's computer, end to end, with the program
//! of this build: `dolton create` makes one from the starter of the kit; `dolton install`
//! installs one that comes with Dolton, one of a folder and one of a repository; the page
//! is served with the kit and reads and writes real records, each change with its writer;
//! the page of an application from outside waits for the yes of a person; an agent does
//! the same with the tool setup; `dolton export` gives a folder that installs again.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;

const EXE: &str = env!("CARGO_BIN_EXE_dolton");

fn dolton(home: &Path) -> Command {
    let mut c = Command::new(EXE);
    for v in [
        "DALTON_PORT",
        "DOLTON_HUB",
        "DOLTON_HOME",
        dolton_agent::guard::PERSON_VAR,
    ] {
        c.env_remove(v);
    }
    c.env("HOME", home)
        .env("DOLTON_MODEL_DOOR", "off")
        .env("DOLTON_UPDATE_CHECK", "off")
        .env("RUST_LOG", "warn")
        .current_dir(home);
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

fn get(url: &str) -> (u16, String, String) {
    match ureq::get(url).call() {
        Ok(r) => {
            let rule = r
                .header("content-security-policy")
                .unwrap_or("")
                .to_string();
            (r.status(), r.into_string().unwrap_or_default(), rule)
        }
        Err(ureq::Error::Status(code, r)) => {
            (code, r.into_string().unwrap_or_default(), String::new())
        }
        Err(e) => panic!("{url}: {e}"),
    }
}

fn json_of(url: &str) -> Value {
    serde_json::from_str(&get(url).1).unwrap_or_default()
}

/// The applications of the workspace, each as (id, title).
fn apps(url: &str) -> Vec<(String, String)> {
    json_of(&format!("{url}/api/applications"))["applications"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            (
                a["id"].as_str().unwrap().to_string(),
                a["title"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// The address of the page of an application, as the page of the workspace gets it.
fn page_of(url: &str, id: &str) -> String {
    let v = json_of(&format!("{url}/api/applications/{id}/page"));
    format!(
        "{url}{}",
        v["url"].as_str().expect("the address of the page")
    )
}

/// A place that answers as GitHub does for the download of a repository: one packed
/// folder with an application in `apps/board`.
fn github(dir: &Path) -> String {
    let repo = dir.join("pack/tools-main/apps/board");
    std::fs::create_dir_all(repo.join("page")).unwrap();
    std::fs::write(
        repo.join("dolton-app.json"),
        r#"{"dolton_application": 1, "title": "Board of another firm", "description": "A test."}"#,
    )
    .unwrap();
    std::fs::write(repo.join("page/index.html"), "<!doctype html><link rel=\"stylesheet\" href=\"kit/kit.css\"><title>{{title}}</title><p>from a repository</p>").unwrap();
    std::fs::write(repo.join("page/more.css"), ".x{color:var(--ink)}").unwrap();
    let pack = dir.join("pack.tar.gz");
    assert!(Command::new("tar")
        .arg("czf")
        .arg(&pack)
        .arg("-C")
        .arg(dir.join("pack"))
        .arg("tools-main")
        .status()
        .unwrap()
        .success());
    let packed = std::fs::read(&pack).unwrap();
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
            let (status, body): (&str, Vec<u8>) = if path == "/acme/tools/tar.gz/main" {
                ("200 OK", packed.clone())
            } else {
                ("404 Not Found", Vec::new())
            };
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = s.write_all(&body);
        }
    });
    format!("http://127.0.0.1:{port}")
}

#[test]
fn a_person_creates_installs_and_exports_applications_and_the_page_uses_the_kit() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let team = home.join("dolton/my-team");
    let hub = github(home);
    let (ok, said) = out(dolton(home)
        .env("DALTON_PORT", "9671")
        .env("DOLTON_GITHUB", &hub)
        .arg("open")
        .arg(&team));
    assert!(ok, "{said}");
    let url = said
        .lines()
        .find_map(|l| l.strip_prefix("The service: "))
        .expect("the address")
        .to_string();

    // create: with no folder named, the workspace that `open` opened last
    let (ok, said) = out(dolton(home).args(["create", "Tasks"]));
    assert!(
        ok && said.contains("The application \"Tasks\" is in the workspace \"my-team\"")
            && said.contains("/home#applications/"),
        "{said}"
    );
    let (ok, said) = out(dolton(home).arg("install"));
    assert!(
        ok && said.contains("dolton install deals") && said.contains("dolton install customers"),
        "{said}"
    );
    let (ok, said) = out(dolton(home).args(["install", "deals", "--title", "Our deals"]));
    assert!(ok && said.contains("\"Our deals\""), "{said}");
    let list = apps(&url);
    let id = |title: &str| {
        list.iter()
            .find(|a| a.1 == title)
            .unwrap_or_else(|| panic!("no {title} in {list:?}"))
            .0
            .clone()
    };
    let (tasks, deals) = (id("Tasks"), id("Our deals"));

    // the page: the starter with the name that the person gave, the kit at its own address
    let page = page_of(&url, &tasks);
    let (code, html, rule) = get(&page);
    assert!(
        code == 200
            && html.contains("<k-app title=\"Tasks\"")
            && html.contains("kit/kit.css")
            && html.contains("kit/kit.js"),
        "{html}"
    );
    assert!(rule.contains("sandbox"), "the page is closed in: {rule}");
    let (code, css, _) = get(&format!("{page}kit/kit.css"));
    assert!(
        code == 200 && css.contains("k-board") && css.contains("(prefers-color-scheme: dark)"),
        "{code}"
    );
    // Dolton answers the question of the page about light and dark, also for the kit
    let (_, dark, _) = get(&format!("{page}?theme=dark"));
    assert!(dark.contains("kit/kit.css?theme=dark\""), "{dark}");
    let (_, css, _) = get(&format!("{page}kit/kit.css?theme=dark"));
    assert!(
        css.contains("@media all") && !css.contains("prefers-color-scheme"),
        "the dark colours hold"
    );
    assert_eq!(get(&format!("{page}kit/kit.js")).0, 200);
    assert_eq!(get(&format!("{page}kit/no-such-file")).0, 404);
    // a browser asks for the picture of the tab in the name of the page, which has no origin
    assert_eq!(
        ureq::get(&format!("{url}/favicon.ico"))
            .set("Origin", "null")
            .set("Sec-Fetch-Site", "cross-site")
            .call()
            .map(|r| r.status())
            .unwrap_or(0),
        200
    );
    assert!(
        ureq::get(&format!("{url}/api/workspace"))
            .set("Origin", "null")
            .call()
            .is_err(),
        "nothing else of the team"
    );

    // an agent writes records; the page reads them, changes one, and reads who changed it
    let agent = |name: &str, call: Value| -> String {
        let (ok, said) = out(dolton(home).args([
            "--url",
            &format!("{url}/mcp?agent={name}"),
            "--agent",
            name,
            "call",
            "app",
            &call.to_string(),
        ]));
        assert!(ok, "{said}");
        said
    };
    agent(
        "codex",
        json!({"tab": "Our deals", "tool": "put_record", "why": "a test", "arguments": {"collection": "deals", "key": "d1", "value": {"name": "Harbor Clinic", "stage": "Lead", "value": 18000}}}),
    );
    let board = page_of(&url, &deals);
    let records = json_of(&format!("{board}api/records/deals"));
    assert_eq!(
        (
            records["records"]["d1"]["name"].as_str(),
            records["records"]["d1"]["_by"].as_str()
        ),
        (Some("Harbor Clinic"), Some("codex"))
    );
    ureq::put(&format!("{board}api/records/deals/d1"))
        .send_json(json!({"name": "Harbor Clinic", "stage": "Talking", "value": 18000}))
        .unwrap();
    let history = json_of(&format!("{board}api/history/deals/d1"));
    let changes = history["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2, "{history}");
    assert_eq!(changes[0]["by"], "codex");
    assert_ne!(
        changes[1]["by"], "codex",
        "the person of the page changed it"
    );
    // the guide of the kit is a part that an agent reads, and no agent writes the kit
    let guide = agent(
        "codex",
        json!({"tab": "Our deals", "tool": "read_file", "why": "a test", "arguments": {"part": "kit", "path": "guide.md"}}),
    );
    assert!(
        guide.contains("The four rules") && guide.contains("<k-board"),
        "{guide}"
    );
    let (ok, no) = out(dolton(home).args(["--url", &format!("{url}/mcp?agent=codex"), "--agent", "codex", "call", "app", &json!({"tab": "Our deals", "tool": "write_file", "why": "a test", "arguments": {"part": "kit", "path": "kit.css", "text": "x"}}).to_string()]));
    assert!(!ok || no.contains("no one writes it"), "{no}");
    // a page that does not follow the kit is written, and the agent is told
    let told = agent(
        "codex",
        json!({"tab": "Tasks", "tool": "write_file", "why": "a test", "arguments": {"path": "index.html", "text": "<!doctype html><body style=\"color:#123456\">mine"}}),
    );
    assert!(
        told.contains("is written") && told.contains("does not follow the kit"),
        "{told}"
    );

    // an agent makes an application and installs one, with the tool setup
    let setup = |name: &str, call: Value| -> String {
        let (ok, said) = out(dolton(home).args([
            "--url",
            &format!("{url}/mcp?agent={name}"),
            "--agent",
            name,
            "call",
            "setup",
            &call.to_string(),
        ]));
        assert!(ok, "{said}");
        said
    };
    let made = setup("codex", json!({"make": "Hiring"}));
    assert!(made.contains("starts as a list with the kit"), "{made}");
    let put = setup("codex", json!({"install": "customers"}));
    assert!(put.contains("\"Customers\" is installed"), "{put}");
    // from a repository: only GitHub is asked, and the page waits for a person
    let far = setup(
        "codex",
        json!({"install": "https://github.com/acme/tools/tree/main/apps/board"}),
    );
    assert!(
        far.contains("\"Board of another firm\" is installed") && far.contains("allow its page"),
        "{far}"
    );
    let (ok, no) = out(dolton(home).args([
        "--url",
        &format!("{url}/mcp?agent=codex"),
        "--agent",
        "codex",
        "call",
        "setup",
        &json!({"install": "https://example.com/acme/tools"}).to_string(),
    ]));
    assert!(
        !ok || no.contains("no address of a repository on GitHub"),
        "{no}"
    );
    let list = apps(&url);
    let id = |title: &str| {
        list.iter()
            .find(|a| a.1 == title)
            .unwrap_or_else(|| panic!("no {title} in {list:?}"))
            .0
            .clone()
    };
    let hiring = page_of(&url, &id("Hiring"));
    assert!(get(&hiring).1.contains("<k-app title=\"Hiring\""));
    let far = id("Board of another firm");
    let far_page = page_of(&url, &far);
    assert!(
        get(&far_page)
            .1
            .contains("<title>Board of another firm</title>"),
        "the name of the application is on its page"
    );
    assert_eq!(get(&format!("{far_page}more.css")).0, 200);
    let (code, words, _) = get(&format!("{far_page}api/records/items"));
    assert!(
        code == 400 && words.contains("came from outside the workspace"),
        "{code} {words}"
    );
    ureq::post(&format!("{url}/api/applications/{far}/allow"))
        .send_json(json!({"on": true}))
        .unwrap();
    assert_eq!(
        get(&format!("{far_page}api/records/items")).0,
        200,
        "after the yes of a person"
    );

    // export: a folder that another person installs; with no terminal the page waits
    let folder = home.join("out/our-deals");
    let (ok, said) = out(dolton(home).args(["export", "Our deals"]).arg(&folder));
    assert!(
        ok && folder.join("dolton-app.json").is_file() && folder.join("page/index.html").is_file(),
        "{said}"
    );
    let (ok, said) = out(dolton(home)
        .arg("install")
        .arg(&folder)
        .args(["--title", "Deals again"])
        .stdin(std::process::Stdio::null()));
    assert!(
        ok && said.contains("\"Deals again\"") && said.contains("allow it there"),
        "{said}"
    );
    let (ok, said) = out(dolton(home)
        .arg("install")
        .arg(&folder)
        .args(["--title", "Deals a third time", "--yes"])
        .stdin(std::process::Stdio::null()));
    assert!(ok && !said.contains("allow it there"), "{said}");
    let list = apps(&url);
    let again = list
        .iter()
        .find(|a| a.1 == "Deals a third time")
        .expect("installed")
        .0
        .clone();
    let again_page = page_of(&url, &again);
    assert_eq!(
        get(&format!("{again_page}api/records/deals")).0,
        200,
        "allowed at the install"
    );
    assert!(
        json_of(&format!("{again_page}api/records/deals"))["records"]
            .as_object()
            .is_some_and(|r| r.is_empty()),
        "an install brings no records"
    );
    // a folder that is no application is refused, and nothing is made
    let n = apps(&url).len();
    let (ok, said) = out(dolton(home)
        .arg("install")
        .arg(home.join("out"))
        .stdin(std::process::Stdio::null()));
    assert!(!ok && said.contains("no file dolton-app.json"), "{said}");
    assert_eq!(apps(&url).len(), n);

    let (ok, said) = out(dolton(home).arg("stop").arg(&team));
    assert!(ok, "{said}");
}
