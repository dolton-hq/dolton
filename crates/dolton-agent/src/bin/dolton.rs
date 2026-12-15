//! `dolton`: the tools of a workspace at the command line, for an agent that has a shell.
//!
//! It has no tools of its own. It is a client of the MCP server of the workspace
//! (`/mcp`): `dolton tools` is `tools/list`, and `dolton <tool> …` is `tools/call`. So a
//! tool does the same thing, with the same limits and the same record, whether an
//! agent calls it by MCP or by this command.
//!
//!   dolton whoami                             who you are here, and what you reach
//!   dolton apps call Linear list_issues       an application, through Dolton
//!   dolton log agent=codex                    what was done, by whom and when
//!   dolton tools / dolton help app            each tool, and one tool with its inputs
//!   dolton call app '{"tab":"Linear"}'        a call with its input as JSON
//!
//! Each word of the command line is a call of a tool of the workspace (`nouns`): no
//! command decides the order of work, and nothing runs on Dolton's side for the agent.
//!
//! This command is no way to join a workspace (1 Dec 2026): an agent connects with the
//! MCP client of its own program, and its person signs in in the browser
//! (`dolton_core::guide`). The command is for a session whose environment holds the
//! agent's token already, and for the tests.
//!
//! Where the workspace is: `--url` / `DOLTON_URL` (the address of its MCP server, as
//! `https://dolton.example.com/mcp`), with the agent's token in `DOLTON_AGENT`; or
//! `--workspace` / `DOLTON_WORKSPACE` (the folder of a workspace on this computer) with
//! `--agent` / `DOLTON_AGENT_NAME`. The address of the command before is kept.

use serde_json::{json, Map, Value};
use std::path::PathBuf;

struct Place {
    url: String,
    token: Option<String>,
    program: String,
}

fn fail(words: &str) -> ! {
    eprintln!("dolton: {words}");
    std::process::exit(2)
}

/// The folder of this agent's own files: the address of its workspace and its session.
fn home() -> PathBuf {
    std::env::var("DOLTON_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".dolton")
        })
}

/// Write a file that only this user reads.
fn keep(name: &str, text: &str) {
    let dir = home();
    let path = dir.join(name);
    let done = std::fs::create_dir_all(&dir).and_then(|_| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            std::io::Write::write_all(&mut f, text.as_bytes())
        }
        #[cfg(not(unix))]
        std::fs::write(&path, text)
    });
    if let Err(e) = done {
        fail(&format!("{} cannot be written: {e}", path.display()));
    }
}

fn kept(name: &str) -> Option<String> {
    std::fs::read_to_string(home().join(name))
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn session_file(p: &Place) -> PathBuf {
    let home = home();
    let key = blake3::hash(format!("{}|{}", p.url, p.token.as_deref().unwrap_or("")).as_bytes())
        .to_hex()[..16]
        .to_string();
    home.join(format!("session-{key}"))
}

/// One JSON-RPC request: the answer, the session that the server names, and the status.
fn rpc(p: &Place, session: Option<&str>, body: &Value) -> (Value, Option<String>, u16) {
    try_rpc(p, session, body)
        .unwrap_or_else(|e| fail(&format!("the workspace at {} did not answer: {e}", p.url)))
}

/// As `rpc`, for a command that stays: a line that fails is an error to wait out, not the end.
fn try_rpc(
    p: &Place,
    session: Option<&str>,
    body: &Value,
) -> Result<(Value, Option<String>, u16), String> {
    let mut req = ureq::post(&p.url)
        .timeout(std::time::Duration::from_secs(900))
        .set("content-type", "application/json")
        .set("accept", "application/json, text/event-stream");
    if let Some(t) = &p.token {
        req = req.set("authorization", &format!("Bearer {t}"));
    }
    if let Some(s) = session {
        req = req.set("mcp-session-id", s);
    }
    let (status, r) = match req.send_json(body) {
        Ok(r) => (r.status(), r),
        Err(ureq::Error::Status(code, r)) => (code, r),
        Err(e) => return Err(e.to_string()),
    };
    let session = r.header("mcp-session-id").map(str::to_string);
    let text = r.into_string().unwrap_or_default();
    let last = text
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .next_back()
        .map(str::to_string)
        .unwrap_or(text);
    Ok((
        serde_json::from_str(&last).unwrap_or(Value::Null),
        session,
        status,
    ))
}

/// The words of the command line for the parts of the platform, as a call of a tool in
/// the plain form (`<tool> [command] name=value …`). Words that are none of these come
/// back as they are: the name of a tool, with its inputs.
fn nouns(args: Vec<String>) -> Vec<String> {
    let first = args.first().cloned().unwrap_or_default();
    let second = args.get(1).cloned().unwrap_or_default();
    let v = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<String>>();
    let rest = |n: usize| args.iter().skip(n).cloned().collect::<Vec<String>>();
    // the word after the command with no `=` is the thing itself: a path, an id, a name
    let thing = |n: usize, key: &str| -> Vec<String> {
        match args.get(n) {
            Some(a) if !a.contains('=') => std::iter::once(format!("{key}={a}"))
                .chain(args.iter().skip(n + 1).cloned())
                .collect(),
            _ => rest(n),
        }
    };
    let join = |a: Vec<String>, b: Vec<String>| a.into_iter().chain(b).collect::<Vec<String>>();
    match (first.as_str(), second.as_str()) {
        ("whoami", _) | ("access", "" | "show") => v(&["agents", "access=true"]),
        ("access", _) => fail("a person sets the access of an agent, on the page of each application of the workspace. `dolton access` shows what you reach."),
        ("log", _) => join(v(&["agents", "record=team"]), rest(1)),
        ("apps", "" | "ls") => v(&["app"]),
        ("apps", "tools") => join(v(&["app"]), thing(2, "tab")),
        ("apps", "call") => {
            let (Some(tab), Some(tool)) = (args.get(2), args.get(3)) else {
                fail("dolton apps call <application> <tool> name=value …   one call of a tool of an application");
            };
            // why, task and the person's yes are words about the call; the rest is its input
            let about = |a: &String| ["why=", "task=", "person_said_yes="].iter().any(|k| a.starts_with(k));
            let mut input = Map::new();
            for a in args.iter().skip(4).filter(|a| !about(a)) {
                match a.split_once('=') {
                    Some((k, val)) if !k.is_empty() => {
                        input.insert(k.to_string(), value_of(val, None));
                    }
                    _ => fail(&format!("{a:?} is no input: write each input of the tool as name=value")),
                }
            }
            join(vec!["app".into(), format!("tab={tab}"), format!("tool={tool}"), format!("arguments={}", Value::Object(input))], args.iter().skip(4).filter(|a| about(a)).cloned().collect())
        }
        ("apps", "connect") => join(v(&["setup"]), thing(2, "connect")),
        ("apps", "new") => join(v(&["setup"]), thing(2, "make")),
        _ => args,
    }
}

/// A new session: its id, and the start text of the workspace.
fn open(p: &Place) -> (String, String) {
    let (v, session, status) = rpc(
        p,
        None,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": p.program, "version": env!("CARGO_PKG_VERSION")}}}),
    );
    let Some(session) = session else {
        fail(&format!(
            "the workspace refused the session ({status}): {}",
            v["error"]["message"]
                .as_str()
                .or(v["error"].as_str())
                .unwrap_or("no reason given")
        ));
    };
    let _ = rpc(
        p,
        Some(&session),
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    );
    let file = session_file(p);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&file, &session);
    (
        session,
        v["result"]["instructions"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    )
}

/// A request in the kept session; a session that ended is opened again, once.
fn ask(p: &Place, method: &str, params: Value) -> Value {
    let body = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
    if let Ok(kept) = std::fs::read_to_string(session_file(p)) {
        let (v, _, status) = rpc(p, Some(kept.trim()), &body);
        if status != 404 && status != 400 {
            return v;
        }
    }
    let (session, _) = open(p);
    rpc(p, Some(&session), &body).0
}

/// A value of the command line: `@file` is the text of a file, JSON is JSON (a number,
/// true, a list, an object), and anything else is text.
fn value_of(raw: &str, kind: Option<&str>) -> Value {
    if let Some(path) = raw.strip_prefix('@') {
        return match std::fs::read_to_string(path) {
            Ok(t) => json!(t),
            Err(e) => fail(&format!("the file {path} cannot be read: {e}")),
        };
    }
    match kind {
        Some("string") => json!(raw),
        _ => serde_json::from_str::<Value>(raw)
            .ok()
            .filter(|v| !v.is_string())
            .unwrap_or_else(|| json!(raw)),
    }
}

fn tool_words(t: &Value, long: bool) -> String {
    let name = t["name"].as_str().unwrap_or("");
    let about = t["description"].as_str().unwrap_or("");
    if !long {
        let first = about.split_inclusive(". ").next().unwrap_or(about).trim();
        return format!("{name:<14} {first}");
    }
    let mut out = format!("{name}\n\n{about}\n\nInputs:\n");
    let need: Vec<&str> = t["inputSchema"]["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for (k, v) in t["inputSchema"]["properties"]
        .as_object()
        .into_iter()
        .flatten()
    {
        let values = v["enum"]
            .as_array()
            .map(|e| {
                format!(
                    " ({})",
                    e.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .unwrap_or_default();
        out.push_str(&format!(
            "  {k}{}: {}{values} {}\n",
            if need.contains(&k.as_str()) {
                " (needed)"
            } else {
                ""
            },
            v["type"].as_str().unwrap_or(""),
            v["description"].as_str().unwrap_or("")
        ));
    }
    out.push_str(&format!(
        "\nA call: dolton {name} {}name=value …\n",
        if t["inputSchema"]["properties"]["command"].is_object() {
            "<command> "
        } else {
            ""
        }
    ));
    out
}

/// `dolton install <GitHub link>` for a workspace on a server (`--url` or `DOLTON_URL`,
/// with the token of the person's agent in `DOLTON_AGENT`). The server has Docker and
/// this computer has the coding agent: this computer studies the repository when Dolton
/// has no recipe for it, and the workspace keeps the install for the yes of an owner on
/// its page. True when the command was this one.
fn install_on_a_server() -> bool {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let url = args
        .iter()
        .position(|a| a == "--url")
        .and_then(|i| args.get(i + 1).cloned())
        .or_else(|| std::env::var("DOLTON_URL").ok())
        .filter(|u| !u.trim().is_empty());
    let link = args
        .iter()
        .find(|a| !a.starts_with("--") && dolton_agent::recipe::source_of(a).is_some());
    let (Some(url), Some(link)) = (url, link) else {
        return false;
    };
    let source = dolton_agent::recipe::source_of(link).unwrap_or_default();
    let place = Place {
        url,
        token: std::env::var("DOLTON_AGENT")
            .ok()
            .filter(|t| !t.trim().is_empty()),
        program: "dolton-cli".into(),
    };
    let setup = |more: Value| -> String {
        let mut arguments = json!({"install": format!("https://{source}")});
        if !more.is_null() {
            arguments["recipe"] = more;
        }
        let v = ask(
            &place,
            "tools/call",
            json!({"name": "setup", "arguments": arguments}),
        );
        if let Some(e) = v["error"]["message"].as_str().or(v["error"].as_str()) {
            fail(e);
        }
        v["result"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut said = setup(Value::Null);
    if said.starts_with(dolton_agent::installs::NO_RECIPE) || said.contains("has no recipe for") {
        println!(
            "The store has no recipe for {source}. Dolton reads the repository on this computer."
        );
        let clone = std::env::temp_dir().join(format!(
            "dolton-study-{}",
            dolton_agent::recipe::name_of(&source)
        ));
        let studied = dolton_agent::containers::fetch(&source, &clone)
            .and_then(|()| dolton_agent::study::write_recipe(&source, &clone));
        let _ = std::fs::remove_dir_all(&clone);
        match studied {
            Ok((recipe, _)) => said = setup(json!(recipe)),
            Err(e) => fail(&format!("{e:#}")),
        }
    }
    println!("{said}");
    true
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("install") && install_on_a_server() {
        return;
    }
    // the commands that run a workspace: `dolton open <folder>`, `dolton run …`
    if std::env::args()
        .nth(1)
        .is_some_and(|w| dolton_agent::server::SERVICE.contains(&w.as_str()))
    {
        if let Err(e) = dolton_agent::server::main_from(std::env::args_os()) {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    if matches!(
        std::env::args().nth(1).as_deref(),
        Some("--help" | "-h") | None
    ) {
        println!("{USAGE}");
        return;
    }
    if matches!(
        std::env::args().nth(1).as_deref(),
        Some("--version" | "-V" | "version")
    ) {
        println!("dolton {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str, env: &str| -> Option<String> {
        let at = args.iter().position(|a| a == name);
        let given = at.map(|i| {
            if i + 1 >= args.len() {
                fail(&format!("{name} needs a value"));
            }
            args.remove(i);
            args.remove(i)
        });
        given.or_else(|| std::env::var(env).ok().filter(|v| !v.trim().is_empty()))
    };
    let url = flag("--url", "DOLTON_URL");
    let workspace = flag("--workspace", "DOLTON_WORKSPACE");
    let agent = flag("--agent", "DOLTON_AGENT_NAME");
    let program = flag("--program", "DOLTON_PROGRAM").unwrap_or_else(|| "dolton-cli".into());
    let mut on = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .map(|i| args.remove(i))
            .is_some()
    };
    let as_json = on("--json");
    // the workspace of the command before is the workspace when nothing else names one
    let named_here = url.is_some() || workspace.is_some();
    let (url, workspace) = match (url, workspace) {
        (None, None) => (kept("url"), None),
        other => other,
    };
    let token = std::env::var("DOLTON_AGENT")
        .ok()
        .filter(|t| !t.trim().is_empty());
    let Some(spoken) = args.first().cloned() else {
        println!("{USAGE}");
        return;
    };
    let place = match (url, workspace) {
        (Some(url), _) => Place {
            url: match &agent {
                Some(a) if token.is_none() && !url.contains("agent=") => format!(
                    "{url}{}agent={a}",
                    if url.contains('?') { '&' } else { '?' }
                ),
                _ => url,
            },
            token,
            program,
        },
        (None, folder) => {
            let dir = PathBuf::from(folder.unwrap_or_else(|| ".".into()));
            let base = std::fs::read_to_string(dir.join(".dolton-agent/service.json"))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v["url"].as_str().map(str::to_string))
                .unwrap_or_else(|| fail("no workspace yet. Name it one time, and the next commands need no more: `dolton --url <address of the workspace>/mcp --agent <your name> start` for a workspace on this computer, or DOLTON_URL with the token of the agent in DOLTON_AGENT for a hosted one"));
            let Some(agent) = agent else {
                fail("give --agent <name> (or DOLTON_AGENT_NAME): the agent that you are in this workspace");
            };
            Place {
                url: format!("{base}/mcp?agent={agent}"),
                token: None,
                program,
            }
        }
    };
    // the words for the parts of the platform, as the call of a tool
    let args = nouns(args);
    let first = args.first().cloned().unwrap_or_default();
    if first == "guide" {
        let base = place.url.split("/mcp").next().unwrap_or("").to_string();
        match ureq::get(&format!("{base}/guide.md"))
            .set("accept", "text/plain")
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
        {
            Some(text) => println!("{text}"),
            None => fail(&format!("{base}/guide.md did not answer")),
        }
        return;
    }
    if first == "start" {
        let text = open(&place).1;
        // from now on this is the workspace of each command that names none
        if named_here && place.token.is_none() {
            keep("url", &place.url);
        }
        println!("{text}");
        return;
    }
    let tools = ask(&place, "tools/list", json!({}));
    if named_here && place.token.is_none() && tools["result"]["tools"].is_array() {
        keep("url", &place.url);
    }
    let Some(tools) = tools["result"]["tools"].as_array().cloned() else {
        fail(&format!(
            "the workspace gave no tools: {}",
            tools["error"]["message"]
                .as_str()
                .unwrap_or("no reason given")
        ));
    };
    let find = |name: &str| tools.iter().find(|t| t["name"] == name).cloned();
    if first == "tools" {
        for t in &tools {
            println!("{}", tool_words(t, false));
        }
        return;
    }
    if first == "help" {
        // a word of the command line that is no tool: its lines of the usage
        let word = args.get(1).cloned().unwrap_or_default();
        let lines: Vec<&str> = USAGE
            .lines()
            .filter(|l| {
                !word.is_empty() && l.trim_start().starts_with(&format!("dolton {word} "))
                    || l.trim_start() == format!("dolton {word}")
            })
            .collect();
        match args.get(1).and_then(|n| find(n)) {
            Some(t) => println!("{}", tool_words(&t, true)),
            None if !lines.is_empty() => println!("{}\n\nThis is a word of the command line: it calls a tool of the workspace. The guide has the whole list (dolton guide).", lines.join("\n")),
            None => fail(&format!("give a tool: {}", tools.iter().filter_map(|t| t["name"].as_str()).collect::<Vec<_>>().join(", "))),
        }
        return;
    }
    let (name, input) = if first == "call" {
        let name = args.get(1).cloned().unwrap_or_default();
        let input = args
            .get(2)
            .map(|j| {
                serde_json::from_str::<Value>(j)
                    .unwrap_or_else(|e| fail(&format!("the input is no JSON: {e}")))
            })
            .unwrap_or_else(|| json!({}));
        (name, input)
    } else {
        let Some(t) = find(&first) else {
            fail(&format!(
                "{first} is no tool of this workspace. Its tools: {}",
                tools
                    .iter()
                    .filter_map(|t| t["name"].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        };
        let props = &t["inputSchema"]["properties"];
        let mut input = Map::new();
        for (n, a) in args.iter().skip(1).enumerate() {
            match a.split_once('=') {
                Some((k, v)) if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                    let kind = props[k]["type"].as_str();
                    // a list as a,b
                    let value = if kind == Some("array") && !v.trim_start().starts_with('[') {
                        json!(v.split(',').map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>())
                    } else {
                        value_of(v, kind)
                    };
                    input.insert(k.to_string(), value);
                }
                _ if n == 0 && props["command"].is_object() => {
                    input.insert("command".into(), json!(a));
                }
                _ if props[a.as_str()].is_object() => fail(&format!("{a:?} needs its value: write it as {a}=<value>, as `dolton {first} {a}=\"…\"`")),
                _ => fail(&format!("{a:?} is no input: write each input as name=value, as `dolton files read path=/drive/notes/MEMORY.md` (dolton help {first} gives the names)")),
            }
        }
        (first, Value::Object(input))
    };
    let v = ask(
        &place,
        "tools/call",
        json!({"name": name, "arguments": input}),
    );
    let r = &v["result"];
    let text = r["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if r.is_null() {
        fail(
            v["error"]["message"]
                .as_str()
                .unwrap_or("the workspace gave no answer"),
        );
    }
    if as_json {
        println!("{}", json!({"ok": r["isError"] != true, "text": text}));
        std::process::exit(if r["isError"] == true { 1 } else { 0 });
    }
    if r["isError"] == true {
        eprintln!("{text}");
        std::process::exit(1);
    }
    println!("{text}");
    if spoken == "whoami" {
        println!("\nThis command line: the workspace is at {}; your program is named {:?}; the address of the workspace is kept in {}.", place.url.split("/mcp").next().unwrap_or(&place.url), place.program, home().display());
    }
}

const USAGE: &str = "dolton: the workspace of your firm at the command line.

  dolton open <folder>                     start a workspace on this computer (made when the folder is none), and print its address
  dolton stop [<folder>]                   stop it
  dolton update [<folder>]                 take the latest release of Dolton; with a folder, its workspace starts again with it

  dolton create <name>                     a new application in the workspace, from the starter; then tell your agent what you want
  dolton install <GitHub link>             any open-source application of a repository, for your team: Dolton runs it, with its sign-in in front and its tools for your agents
                                           (for a workspace on a server: add --url <its address>/mcp, with the token of your agent in DOLTON_AGENT; an owner says yes on the page)
  dolton install [<name>|<folder>]         an application that comes with Dolton (dolton install shows them), or one in a folder
  dolton installed                         the applications that Dolton runs from a repository
  dolton remove <name>                     take one of them out; its data stay (--data removes them)
  dolton export <name> <folder>            an application of the workspace as a folder that another person installs
  dolton run --help                        the other commands that run a workspace: run, team, check, copies, restore, pass

  dolton whoami                            who you are here, and what you reach
  dolton apps ls|tools|call|connect|new …  the applications, through Dolton
  dolton access                            what you reach (a person sets it, on the pages)
  dolton log [task=… agent=… day=…]        what was done in the team, by whom and when
  dolton agents                            the agents of the team

  dolton tools                             each tool of the workspace
  dolton help <tool>                       one tool with its inputs
  dolton <tool> [command] name=value …     a call of a tool
  dolton call <tool> '<json>'              a call with its input as JSON
  dolton start                             the start text of the workspace
  dolton guide                             the guide to work in a workspace

Each command takes --json. The workspace: DOLTON_URL with the token in DOLTON_AGENT; or --workspace <folder> with --agent <name>. An agent joins a workspace with the MCP client of its own program, not with this command.";
