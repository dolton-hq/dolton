//! `dolton install <link of a repository on GitHub>` (13 Dec 2026): the application of
//! the repository runs for the team, with the sign-in of Dolton in front and its tools
//! for each agent of the team.
//!
//! This is the command line of a person's computer. It does the part that needs the
//! person and the person's own coding agent, and the workspace does the rest
//! (`crate::installs`):
//!
//! 1. The recipe (`crate::recipe`): from the store, else from the repository, else the
//!    coding agent of this computer studies the repository and writes it (`crate::study`).
//! 2. The person sees what will run and says yes. Nothing of the repository runs before.
//! 3. The keys that the application needs: from the environment of the command, else the
//!    person types them. They go to the workspace, and from there to the container. No
//!    tool of Dolton gives a key to an agent.
//! 4. The workspace starts the application with its runner (`crate::containers`), opens
//!    its door for people (`crate::door`) and gives its tools to the agents.
//! 5. The check: what works is measured, and the person reads it.

use crate::recipe::Recipe;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Map, Value};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Read one line that the terminal does not show.
fn read_hidden(question: &str) -> Result<String> {
    eprint!("{question}");
    let fd = 0;
    let mut term = std::mem::MaybeUninit::<libc::termios>::uninit();
    // SAFETY: `term` is written by tcgetattr before it is read, and fd 0 is the terminal.
    let had = unsafe { libc::tcgetattr(fd, term.as_mut_ptr()) } == 0;
    let before = had.then(|| unsafe { term.assume_init() });
    if let Some(mut t) = before {
        t.c_lflag &= !libc::ECHO;
        // SAFETY: `t` is a valid termios of this terminal.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) };
    }
    let mut line = String::new();
    let read = std::io::stdin().read_line(&mut line);
    if let Some(t) = before {
        // SAFETY: the settings that the terminal had before.
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) };
        eprintln!();
    }
    read?;
    Ok(line.trim().to_string())
}

fn yes_at_terminal(question: &str) -> bool {
    if !std::io::stdin().is_terminal() {
        return false;
    }
    eprint!("{question} [y/N] ");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok()
        && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

/// The keys of the install that the workspace does not have yet: the environment of the
/// command first, then the person at the terminal. A key that is not needed can stay empty.
fn keys(asked: &Value) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    let mut said = false;
    for k in asked["keys"].as_array().into_iter().flatten() {
        let (name, what) = (
            k["name"].as_str().unwrap_or(""),
            k["what"].as_str().unwrap_or(""),
        );
        if let Some(v) = std::env::var(name).ok().filter(|v| !v.trim().is_empty()) {
            out.insert(name.to_string(), json!(v.trim()));
            continue;
        }
        if k["set"] == true {
            continue;
        }
        let needed = k["needed"] == true;
        if std::io::stdin().is_terminal() {
            if !said {
                println!("The keys of the application:");
                said = true;
            }
            let must = if needed {
                "needed"
            } else {
                "press Enter for none"
            };
            let v = read_hidden(&format!("  {name} ({must}). {what}\n  > "))?;
            if !v.is_empty() {
                out.insert(name.to_string(), json!(v));
                continue;
            }
        }
        if needed {
            bail!(
                "The application needs the key {name}: {what} Give it in the environment of the command ({name}=...) or type it when the command asks."
            );
        }
    }
    Ok(out)
}

/// What the person reads before anything of the repository runs.
fn shown(asked: &Value) {
    let word = |k: &str| asked[k].as_str().unwrap_or("");
    println!("{} ({})", word("title"), word("source"));
    if !word("about").is_empty() {
        println!("  {}", word("about"));
    }
    println!("  The recipe: {}.", word("from"));
    for line in asked["runs"].as_array().into_iter().flatten() {
        println!("  {}", line.as_str().unwrap_or(""));
    }
    if !word("licence").is_empty() {
        println!("  Licence: {}.", word("licence"));
    }
}

/// One request to the workspace on this computer.
fn api(method: &str, url: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let req = ureq::request(method, &format!("{url}{path}"));
    let done = match body {
        Some(b) => req.send_json(b),
        None => req.call(),
    };
    match done {
        Ok(r) => Ok(r.into_json().unwrap_or(Value::Null)),
        Err(ureq::Error::Status(_, r)) => {
            let v: Value = r.into_json().unwrap_or_default();
            bail!(
                "{}",
                v["error"].as_str().unwrap_or("the workspace refused it")
            )
        }
        Err(e) => bail!("the workspace did not answer: {e}"),
    }
}

/// What the check found.
#[derive(Debug, Default)]
pub struct Checked {
    /// The door for people answers.
    pub door: bool,
    /// The count of the tools that the agents of the team get.
    pub tools: usize,
    pub why_no_tools: String,
}

/// The check of an installed application, through the workspace and not past it: the door
/// for people answers at the host of the application, and the workspace lists its tools.
pub fn check(url: &str, name: &str, id: &str, health: &str, has_tools: bool) -> Checked {
    let host = crate::door::address_for(url, name);
    let host = host
        .split_once("://")
        .map(|(_, h)| h)
        .unwrap_or(&host)
        .to_string();
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .redirects(0)
        .build();
    let door = match agent
        .get(&format!("{url}{health}"))
        .set("Host", &host)
        .call()
    {
        Ok(_) => true,
        Err(ureq::Error::Status(code, _)) => code < 500 && code != 404 && code != 403,
        Err(_) => false,
    };
    let mut out = Checked {
        door,
        ..Checked::default()
    };
    if has_tools {
        match agent
            .get(&format!("{url}/api/applications/{id}/tools"))
            .call()
            .ok()
            .and_then(|a| a.into_json::<Value>().ok())
        {
            Some(v) => {
                out.tools = v["tools"].as_array().map_or(0, Vec::len);
                out.why_no_tools = v["why"].as_str().unwrap_or("").to_string();
            }
            None => out.why_no_tools = "the workspace did not list them".into(),
        }
    }
    out
}

/// Where the recipe of a repository comes from, with the recipe. `clone` is the folder
/// that holds the repository, when Dolton fetched it.
struct Found {
    /// None: the workspace has the recipe (the store).
    recipe: Option<Recipe>,
    clone: Option<PathBuf>,
    /// Where the recipe comes from, in words.
    from: String,
}

/// The recipe of a repository that the store does not hold: the file of the repository,
/// else the coding agent of this computer writes it.
fn find(source: &str, dir: &Path, name: &str) -> Result<Found> {
    if crate::recipe::from_store(source).is_some() {
        return Ok(Found {
            recipe: None,
            clone: None,
            from: String::new(),
        });
    }
    println!("The store has no recipe for {source}. Dolton reads the repository.");
    // (beside the work of the runner, and not in the daily copy of the workspace)
    let to = dir.join(crate::installs::FETCHED).join(name).join("repo");
    crate::containers::fetch(source, &to)?;
    let own = to.join(crate::recipe::FILE);
    if own.is_file() {
        let recipe = Recipe::read(&std::fs::read_to_string(&own)?)
            .with_context(|| format!("the {} of the repository", crate::recipe::FILE))?;
        if recipe.source != source {
            bail!(
                "the {} of the repository is the recipe of {}, not of {source}",
                crate::recipe::FILE,
                recipe.source
            );
        }
        return Ok(Found {
            recipe: Some(recipe),
            clone: Some(to),
            from: format!("the file {} of the repository", crate::recipe::FILE),
        });
    }
    let started = Instant::now();
    let (recipe, agent) = crate::study::write_recipe(source, &to)?;
    Ok(Found {
        recipe: Some(recipe),
        clone: Some(to),
        from: format!(
            "your coding agent ({agent}) wrote it from the repository in {} seconds",
            started.elapsed().as_secs()
        ),
    })
}

/// True when the link names an application in Dolton's own form (a page and records,
/// `dolton-app.json`): the workspace itself holds such an application. The link can name
/// a folder of the repository (`.../tree/<branch>/<folder>`). One small file of GitHub is
/// asked, and not the whole repository.
pub fn is_own_form(link: &str) -> bool {
    let Some((owner, repo, at, folder)) = crate::kit::github(link) else {
        return false;
    };
    // another place for the download (a test): the download itself says it
    if std::env::var("DOLTON_GITHUB").is_ok_and(|v| !v.trim().is_empty()) {
        return crate::kit::from_github(link).is_ok();
    }
    let at = if at.is_empty() { "HEAD" } else { &at };
    let folder = folder.trim_matches('/');
    let path = if folder.is_empty() {
        "dolton-app.json".to_string()
    } else {
        format!("{folder}/dolton-app.json")
    };
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(5))
        .build()
        .get(&format!(
            "https://raw.githubusercontent.com/{owner}/{repo}/{at}/{path}"
        ))
        .call()
        .is_ok()
}

/// The install runs: the workspace says its state until the application is on.
fn wait_on(url: &str, name: &str, title: &str) -> Result<Value> {
    eprint!("Dolton starts {title}");
    let start = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let v = api("GET", url, &format!("/api/installs/{name}"), None)?;
        match v["state"].as_str().unwrap_or("") {
            "on" => {
                eprintln!();
                return Ok(v);
            }
            "failed" => {
                eprintln!();
                bail!("{title} did not start. {}", v["why"].as_str().unwrap_or(""));
            }
            _ => {}
        }
        if start.elapsed() > Duration::from_secs(3600) {
            eprintln!();
            bail!("{title} did not start in one hour. `dolton installed` says its state.");
        }
        if start.elapsed().as_secs() % 2 == 0 {
            eprint!(".");
        }
    }
}

/// `dolton install <link>` for a repository on GitHub.
pub fn by_link(
    source: &str,
    title: Option<String>,
    dir: &Path,
    url: &str,
    yes: bool,
) -> Result<()> {
    let began = Instant::now();
    crate::containers::ready()?;
    let name = crate::recipe::name_of(source);
    let found = find(source, dir, &name)?;
    let studied = found.from.starts_with("your coding agent");
    let clone = found.clone.clone();
    let asked = api(
        "POST",
        url,
        "/api/installs",
        Some(json!({
            "link": format!("https://{source}"),
            "recipe": found.recipe,
            "title": title.unwrap_or_default(),
            "clone": found.clone.map(|c| c.display().to_string()).unwrap_or_default(),
            "from": found.from,
        })),
    )?;
    shown(&asked);
    if !(yes || yes_at_terminal("Run it for your team?")) {
        let _ = api("DELETE", url, &format!("/api/installs/{name}"), None);
        bail!("Nothing ran. Say yes at the question, or give --yes.");
    }
    let keys = keys(&asked)?;
    let title = asked["title"].as_str().unwrap_or(&name).to_string();
    api(
        "POST",
        url,
        &format!("/api/installs/{name}"),
        Some(json!({"keys": keys.clone(), "yes": true})),
    )?;
    let on = match wait_on(url, &name, &title) {
        Ok(on) => on,
        // the coding agent wrote the recipe, and the application did not start: the agent
        // reads the cause and the log, and corrects the recipe one time
        Err(e) if studied => {
            let clone = clone.as_deref().unwrap_or(dir);
            eprint!("{e:#}\n\nYour coding agent corrects the recipe");
            let recipe = crate::study::correct_recipe(source, clone, &format!("{e:#}"))?;
            api(
                "POST",
                url,
                "/api/installs",
                Some(json!({
                    "link": format!("https://{source}"), "recipe": recipe, "title": title,
                    "clone": clone.display().to_string(),
                    "from": "your coding agent wrote it, and corrected it after a first start that failed",
                    "keys": keys, "yes": true,
                })),
            )?;
            wait_on(url, &name, &title)?
        }
        Err(e) => return Err(e),
    };
    let id = on["id"].as_str().unwrap_or("").to_string();
    let health = on["health"].as_str().unwrap_or("/").to_string();
    let c = check(url, &name, &id, &health, on["tools"] == true);
    report(&on, url, &c, began.elapsed());
    if !c.door {
        bail!(
            "The door of Dolton does not reach the application. It runs in the container {}: `docker logs {}`.",
            crate::containers::container(&name),
            crate::containers::container(&name)
        );
    }
    Ok(())
}

fn report(on: &Value, url: &str, c: &Checked, took: Duration) {
    let word = |k: &str| on[k].as_str().unwrap_or("");
    println!();
    let parts = match (
        on["seconds"]["dolton"].as_f64(),
        on["seconds"]["application"].as_f64(),
    ) {
        (Some(d), Some(a)) => format!(
            " Its own first start took {} of them, and Dolton with the image {}.",
            a.round(),
            d.round()
        ),
        _ => String::new(),
    };
    println!(
        "{} is in your workspace, after {} seconds.{parts}",
        word("title"),
        took.as_secs()
    );
    println!("  For people:  {}", word("address"));
    match word("people") {
        "header" => println!("               Each person is themself in it: Dolton tells the application who asks."),
        "own" => println!("               It has its own sign-in: a person signs in to it again."),
        _ => println!("               It has no accounts of its own: each person of the team works in it as one user."),
    }
    if c.tools > 0 && on["api"] == true {
        println!("  For agents:  {} tools (read, change and delete through its HTTP API), for each agent that is connected to Dolton. No agent connects again.", c.tools);
        if on["agents_as_one"] == true {
            println!("               Its API knows one user: the agents of each person act in it as that user.");
        }
    } else if c.tools > 0 {
        println!("  For agents:  {} tools, for each agent that is connected to Dolton. No agent connects again.", c.tools);
    } else if !word("tools_why").is_empty() {
        println!("  For agents:  no tools: {}", word("tools_why"));
    } else if on["tools"] != true {
        println!("  For agents:  no tools. The application has no MCP server and no HTTP API that answers behind Dolton.");
    } else {
        println!("  For agents:  no tools yet: {}", c.why_no_tools);
    }
    println!("  Permissions: {url}/home#applications/{}", word("id"));
}

/// `dolton installed`: the installed applications of the workspace, each with its state.
pub fn list(dir: &Path, url: &str) -> Result<()> {
    let v = api("GET", url, "/api/installs", None)?;
    let all = v["installs"].as_array().cloned().unwrap_or_default();
    for a in &all {
        let word = |k: &str| a[k].as_str().unwrap_or("");
        let state = match word("state") {
            "on" => "runs",
            "waits" => "waits for a yes",
            "failed" => "failed",
            "leaving" => "leaves",
            _ => "starts",
        };
        println!(
            "{:<20} {:<16} {}  ({})",
            word("title"),
            state,
            word("address"),
            word("source")
        );
        if word("state") == "failed" {
            println!("    {}", word("why").lines().next().unwrap_or(""));
        }
    }
    if all.is_empty() {
        println!("No installed application in {}. Install one: dolton install https://github.com/<owner>/<name>", dir.display());
    }
    Ok(())
}

/// `dolton remove <name>`: the containers stop and go, and the workspace forgets the
/// application. Its data stay in their volumes, unless `data` says to remove them too.
pub fn remove(want: &str, url: &str, data: bool) -> Result<()> {
    let v = api("GET", url, "/api/installs", None)?;
    let app = v["installs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| {
            a["name"] == want
                || a["title"]
                    .as_str()
                    .is_some_and(|t| t.eq_ignore_ascii_case(want))
        })
        .ok_or_else(|| {
            anyhow!(
                "the workspace has no installed application {want:?}: `dolton installed` lists them"
            )
        })?;
    let name = app["name"].as_str().unwrap_or("");
    api(
        "DELETE",
        url,
        &format!("/api/installs/{name}{}", if data { "?data=1" } else { "" }),
        None,
    )?;
    // the runner stops the containers: wait until they went
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(120) {
        let left = api("GET", url, "/api/installs", None)?["installs"]
            .as_array()
            .is_some_and(|l| l.iter().any(|a| a["name"] == name));
        if !left {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    println!(
        "{} is out of the workspace. {}",
        app["title"].as_str().unwrap_or(name),
        if data {
            "Its data are removed."
        } else {
            "Its data stay in the volumes of Docker: the same install finds them again."
        }
    );
    Ok(())
}
