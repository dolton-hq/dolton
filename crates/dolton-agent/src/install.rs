//! `dolton install <link of a repository on GitHub>` (13 Dec 2026): the application of
//! the repository runs for the team, with the sign-in of Dolton in front and its tools
//! for each agent of the team.
//!
//! The steps, on the computer that runs the workspace:
//!
//! 1. The recipe (`crate::recipe`): from the store, else from the repository, else the
//!    coding agent of this computer studies the repository and writes it (`crate::study`).
//! 2. The person sees what will run and says yes. Nothing of the repository runs before.
//! 3. The keys that the application needs: from the environment of the command, else the
//!    person types them. They go to a file that only this user reads, and from there to
//!    the container. No tool of Dolton gives a key to an agent.
//! 4. The containers start with Docker: one network for each application, a volume for
//!    each data folder, and one port on this computer only.
//! 5. The workspace keeps the application (`crate::applications::install`): its door for
//!    people opens (`crate::door`) and its tools go to the agents.
//! 6. The check: what works is measured, and the person reads the level.
//!
//! The command line runs Docker, and the service does not: the service of a team never
//! holds the right to start a container.

use crate::recipe::{Recipe, With};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Where a workspace keeps what it needs to run its installed applications.
pub const DIR: &str = ".dolton-agent/installed";
/// The label of each container, network and volume of an installed application.
const LABEL: &str = "dolton.app";

/// What stays of an install on the disk: the recipe, the values that Dolton made, and
/// the port of this computer.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Kept {
    port: u16,
    #[serde(default)]
    secrets: BTreeMap<String, String>,
    #[serde(default)]
    keys: BTreeMap<String, String>,
}

fn folder(dir: &Path, name: &str) -> PathBuf {
    dir.join(DIR).join(name)
}

/// A file that only this user reads.
fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("writing {}", path.display()))?;
    // a file that was there with wider rights gets the narrow ones
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    f.write_all(text.as_bytes())?;
    Ok(())
}

/// One run of Docker: its output, or its error in the words of Docker.
fn docker(args: &[&str]) -> Result<String> {
    let out = Command::new("docker")
        .args(args)
        .output()
        .map_err(|_| anyhow!("Docker is not on this computer. An installed application runs in a container: install Docker, then run the command again."))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last: Vec<&str> = err.lines().rev().take(6).collect();
        bail!(
            "docker {} failed: {}",
            args.first().copied().unwrap_or(""),
            last.into_iter().rev().collect::<Vec<_>>().join(" | ")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn docker_runs() -> Result<()> {
    docker(&["version", "--format", "{{.Server.Version}}"])
        .map(|_| ())
        .map_err(|e| anyhow!("{e:#}. If Docker is installed, start it."))
}

/// A free port of this computer.
fn free_port() -> Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port())
}

fn random(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).expect("random bytes");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The value of a setting with its places filled: `{host}`, `{address}`, and
/// `{secret:<word>}` (made one time, then kept).
fn filled(value: &str, host: &str, address: &str, kept: &mut Kept) -> String {
    let mut out = value.replace("{host}", host).replace("{address}", address);
    while let Some(at) = out.find("{secret:") {
        let Some(end) = out[at..].find('}') else {
            break;
        };
        let word = out[at + 8..at + end].to_string();
        let secret = kept
            .secrets
            .entry(word)
            .or_insert_with(|| random(24))
            .clone();
        out.replace_range(at..at + end + 1, &secret);
    }
    out
}

/// The file of settings that Docker reads for one container: one `NAME=value` a line.
fn env_file(path: &Path, settings: &BTreeMap<String, String>) -> Result<()> {
    let mut text = String::new();
    for (k, v) in settings {
        text.push_str(&format!("{k}={v}\n"));
    }
    write_private(path, &text)
}

fn container(name: &str) -> String {
    format!("dolton-{name}")
}

/// The volume of one data folder of an application: its name comes from the application
/// and the folder, so each container of the application that names the folder gets it.
fn volume_of(name: &str, folder: &str) -> String {
    let mut slug = String::new();
    for c in folder.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(60).collect();
    // two folders can give one slug ("/a.b" and "/a/b"): a short sum of the path keeps them apart
    let sum = blake3::hash(folder.as_bytes()).to_hex();
    format!("dolton-{name}-{slug}-{}", &sum[..6])
}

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

/// The keys of the recipe: the environment of the command first, then what an earlier
/// install kept, then the person at the terminal. A key that is not needed can stay empty.
fn keys(r: &Recipe, kept: &mut Kept) -> Result<()> {
    for k in &r.keys {
        if let Some(v) = std::env::var(&k.name).ok().filter(|v| !v.trim().is_empty()) {
            kept.keys.insert(k.name.clone(), v.trim().to_string());
            continue;
        }
        if kept.keys.contains_key(&k.name) {
            continue;
        }
        if std::io::stdin().is_terminal() {
            let must = if k.needed {
                "needed"
            } else {
                "press Enter for none"
            };
            let v = read_hidden(&format!("  {} ({must}). {}\n  > ", k.name, k.what))?;
            if !v.is_empty() {
                kept.keys.insert(k.name.clone(), v);
                continue;
            }
        }
        if k.needed {
            bail!(
                "The application needs the key {}: {} Give it in the environment of the command ({}=...) or type it when the command asks.",
                k.name, k.what, k.name
            );
        }
    }
    Ok(())
}

/// What the person reads before anything of the repository runs.
fn shown(r: &Recipe, from: &str) {
    println!("{} ({})", r.title, r.source);
    if !r.about.is_empty() {
        println!("  {}", r.about);
    }
    println!("  The recipe: {from}.");
    match &r.build {
        Some(b) => println!(
            "  Dolton builds its image from the repository ({}), and runs it in a container.",
            b.dockerfile
        ),
        None => println!("  Dolton runs the image {} in a container.", r.image),
    }
    for w in &r.with {
        println!("  With a second container: {} ({}).", w.name, w.image);
    }
    if !r.data.is_empty() {
        println!(
            "  Its data stay in volumes of Docker: {}.",
            r.data.join(", ")
        );
    }
    if !r.licence.is_empty() {
        println!("  Licence: {}.", r.licence);
    }
}

fn run_one(
    name: &str,
    cname: &str,
    alias: &str,
    image: &str,
    env: &Path,
    data: &[String],
    command: &[String],
    publish: Option<(u16, u16)>,
    source: &str,
) -> Result<()> {
    let _ = docker(&["rm", "-f", cname]);
    let net = container(name);
    let label = format!("{LABEL}={name}");
    let src = format!("dolton.source={source}");
    let envf = env.display().to_string();
    let mut args: Vec<String> = [
        "run",
        "-d",
        "--name",
        cname,
        "--network",
        &net,
        "--network-alias",
        alias,
        "--restart",
        "unless-stopped",
        "--label",
        &label,
        "--label",
        &src,
        "--security-opt",
        "no-new-privileges",
        "--env-file",
        &envf,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some((host, inside)) = publish {
        args.push("-p".into());
        args.push(format!("127.0.0.1:{host}:{inside}"));
    }
    for d in data {
        // the same folder in two containers of one application is one volume (an
        // application and its worker share their files)
        let volume = volume_of(name, d);
        if docker(&["volume", "inspect", &volume]).is_err() {
            docker(&["volume", "create", "--label", &label, &volume])?;
        }
        args.push("-v".into());
        args.push(format!("{volume}:{d}"));
    }
    args.push(image.to_string());
    args.extend(command.iter().cloned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    docker(&refs).map(|_| ())
}

/// True while the container runs.
fn runs(cname: &str) -> bool {
    docker(&["inspect", "-f", "{{.State.Running}}", cname]).is_ok_and(|s| s == "true")
}

fn logs_of(cname: &str) -> String {
    Command::new("docker")
        .args(["logs", "--tail", "15", cname])
        .output()
        .map(|o| {
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        })
        .unwrap_or_default()
}

/// Wait until the application answers at `url`: any answer that is no error of the server.
fn wait_up(cname: &str, url: &str, most: Duration) -> Result<Duration> {
    let start = Instant::now();
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(5))
        .redirects(0)
        .build();
    let mut dots = 0;
    loop {
        let up = match agent.get(url).call() {
            Ok(_) => true,
            Err(ureq::Error::Status(code, _)) => code < 500,
            Err(_) => false,
        };
        if up {
            if dots > 0 {
                eprintln!();
            }
            return Ok(start.elapsed());
        }
        if !runs(cname) {
            bail!(
                "The application stopped at its start. The last lines of its log:\n{}",
                logs_of(cname)
            );
        }
        if start.elapsed() > most {
            bail!(
                "The application did not answer in {} seconds. It still runs: `docker logs {cname}` shows what it does. The last lines:\n{}",
                most.as_secs(),
                logs_of(cname)
            );
        }
        eprint!(".");
        dots += 1;
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn service_post(url: &str, body: Value) -> Result<Value> {
    match ureq::post(&format!("{url}/api/applications")).send_json(body) {
        Ok(r) => Ok(r.into_json()?),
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

fn applications(url: &str) -> Result<Vec<Value>> {
    let v: Value = ureq::get(&format!("{url}/api/applications"))
        .call()
        .map_err(|e| anyhow!("the workspace did not answer: {e}"))?
        .into_json()?;
    Ok(v["applications"].as_array().cloned().unwrap_or_default())
}

/// What the check found.
#[derive(Debug, Default)]
pub struct Checked {
    /// The door for people answers.
    pub door: bool,
    /// Each person is themself in the application (the recipe says so).
    pub person: bool,
    /// The count of the tools that the agents of the team get.
    pub tools: usize,
    pub why_no_tools: String,
}

/// The check of an installed application, through the workspace and not past it: the door
/// for people answers at the host of the application, and the workspace lists its tools.
pub fn check(url: &str, name: &str, id: &str, r: &Recipe) -> Checked {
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
        .get(&format!("{url}{}", r.health))
        .set("Host", &host)
        .call()
    {
        Ok(_) => true,
        Err(ureq::Error::Status(code, _)) => code < 500 && code != 404 && code != 403,
        Err(_) => false,
    };
    let mut out = Checked {
        door,
        person: r.people == "header",
        ..Checked::default()
    };
    if !r.tools.is_empty() {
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
    recipe: Recipe,
    from: String,
    clone: Option<PathBuf>,
}

/// The repository in a folder of the workspace, as GitHub has it now.
fn fetch(source: &str, to: &Path) -> Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    let url = format!("https://{source}.git");
    let out = Command::new("git")
        .args(["clone", "--depth", "1", "--quiet", &url])
        .arg(to)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|_| {
            anyhow!("git is not on this computer: Dolton needs it to read a repository")
        })?;
    if !out.status.success() {
        bail!(
            "GitHub did not give the repository https://{source}: {}",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .last()
                .unwrap_or("")
        );
    }
    Ok(())
}

fn find(source: &str, dir: &Path, name: &str) -> Result<Found> {
    let started = Instant::now();
    if let Some(recipe) = crate::recipe::from_store(source) {
        let clone = match recipe.build {
            Some(_) => {
                let to = folder(dir, name).join("repo");
                fetch(source, &to)?;
                Some(to)
            }
            None => None,
        };
        return Ok(Found {
            recipe,
            from: "the store of Dolton, where it passed the check".into(),
            clone,
        });
    }
    println!("The store has no recipe for {source}. Dolton reads the repository.");
    let to = folder(dir, name).join("repo");
    fetch(source, &to)?;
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
            recipe,
            from: format!("the file {} of the repository", crate::recipe::FILE),
            clone: Some(to),
        });
    }
    let (recipe, agent) = crate::study::write_recipe(source, &to)?;
    Ok(Found {
        recipe,
        from: format!(
            "your coding agent ({agent}) wrote it from the repository in {} seconds",
            started.elapsed().as_secs()
        ),
        clone: Some(to),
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

/// `dolton install <link>` for a repository on GitHub.
pub fn by_link(
    source: &str,
    title: Option<String>,
    dir: &Path,
    url: &str,
    yes: bool,
) -> Result<()> {
    let began = Instant::now();
    docker_runs()?;
    let name = crate::recipe::name_of(source);
    let found = find(source, dir, &name)?;
    let r = &found.recipe;
    shown(r, &found.from);
    if !(yes || yes_at_terminal("Run it for your team?")) {
        bail!("Nothing ran. Say yes at the question, or give --yes.");
    }
    let home = folder(dir, &name);
    let kept_file = home.join("kept.json");
    let mut kept: Kept = std::fs::read_to_string(&kept_file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if !r.keys.is_empty() {
        println!("The keys of the application:");
        keys(r, &mut kept)?;
    }
    if kept.port == 0 {
        kept.port = free_port()?;
    }
    let address = crate::door::address_for(url, &name);
    let host = address
        .split_once("://")
        .map(|(_, h)| h.split(':').next().unwrap_or(h))
        .unwrap_or("")
        .to_string();

    // the image
    let image = match (&r.build, &found.clone) {
        (Some(b), Some(clone)) => {
            let tag = format!("dolton-{name}:local");
            println!("Building the image from the repository. This takes the time that the application needs.");
            let t = Instant::now();
            let file = clone.join(&b.dockerfile).display().to_string();
            let ctx = clone.join(&b.context).display().to_string();
            docker(&["build", "-q", "-t", &tag, "-f", &file, &ctx])?;
            println!("  Built in {} seconds.", t.elapsed().as_secs());
            tag
        }
        (Some(_), None) => {
            bail!("the recipe builds from the repository, and the repository is not here")
        }
        (None, _) => {
            if docker(&["image", "inspect", "-f", "{{.Id}}", &r.image]).is_err() {
                println!("Downloading the image {}.", r.image);
                let t = Instant::now();
                docker(&["pull", "-q", &r.image])?;
                println!("  Downloaded in {} seconds.", t.elapsed().as_secs());
            }
            r.image.clone()
        }
    };

    // the network and the containers
    let net = container(&name);
    if docker(&["network", "inspect", &net]).is_err() {
        docker(&[
            "network",
            "create",
            "--label",
            &format!("{LABEL}={name}"),
            &net,
        ])?;
    }
    for w in &r.with {
        let With {
            name: wname,
            image: wimage,
            settings,
            data,
            command,
        } = w;
        let mut env = BTreeMap::new();
        for (k, v) in settings {
            env.insert(k.clone(), filled(v, &host, &address, &mut kept));
        }
        let envf = home.join(format!("{wname}.env"));
        env_file(&envf, &env)?;
        let cname = format!("{}-{wname}", container(&name));
        run_one(
            &name, &cname, wname, wimage, &envf, data, command, None, source,
        )?;
    }
    let mut env = BTreeMap::new();
    for (k, v) in &r.settings {
        env.insert(k.clone(), filled(v, &host, &address, &mut kept));
    }
    for (k, v) in &kept.keys {
        if r.keys.iter().any(|x| &x.name == k) {
            env.insert(k.clone(), v.clone());
        }
    }
    let envf = home.join("app.env");
    env_file(&envf, &env)?;
    write_private(&kept_file, &serde_json::to_string_pretty(&kept)?)?;
    write_private(&home.join("recipe.json"), &serde_json::to_string_pretty(r)?)?;
    let cname = container(&name);
    run_one(
        &name,
        &cname,
        "app",
        &image,
        &envf,
        &r.data,
        &r.command,
        Some((kept.port, r.port)),
        source,
    )?;

    // it is up when it answers
    let inside = format!("http://127.0.0.1:{}", kept.port);
    eprint!("Starting {}", r.title);
    let took = wait_up(
        &cname,
        &format!("{inside}{}", r.health),
        Duration::from_secs(r.start() as u64),
    )?;
    println!("  It answers after {} seconds.", took.as_secs());

    // the workspace keeps it
    let v = service_post(
        url,
        json!({"installed": {
            "name": name, "source": source,
            "title": title.unwrap_or_else(|| r.title.clone()),
            "address": inside, "tools": r.tools,
            "people": r.people, "person_header": r.person_header,
        }}),
    )?;
    let id = v["id"].as_str().unwrap_or("").to_string();
    let c = check(url, &name, &id, r);
    report(r, &name, url, &id, &c, began.elapsed());
    if !c.door {
        bail!("The door of Dolton does not reach the application. It runs in the container {cname}: `docker logs {cname}`.");
    }
    Ok(())
}

fn report(r: &Recipe, name: &str, url: &str, id: &str, c: &Checked, took: Duration) {
    println!();
    println!(
        "{} is in your workspace, after {} seconds.",
        r.title,
        took.as_secs()
    );
    println!("  For people:  {}", crate::door::address_for(url, name));
    match r.people.as_str() {
        "header" => println!("               Each person is themself in it: Dolton tells the application who asks."),
        "own" => println!("               It has its own sign-in: a person signs in to it again."),
        _ => println!("               It has no accounts of its own: each person of the team works in it as one user."),
    }
    if c.tools > 0 {
        println!("  For agents:  {} tools, for each agent that is connected to Dolton. No agent connects again.", c.tools);
    } else if r.tools.is_empty() {
        println!("  For agents:  no tools. The application has no MCP server of its own.");
    } else {
        println!("  For agents:  no tools yet: {}", c.why_no_tools);
    }
    println!("  Permissions: {url}/home#applications/{id}");
}

/// `dolton installed`: the installed applications of the workspace and if their containers run.
pub fn list(dir: &Path, url: &str) -> Result<()> {
    let apps = applications(url)?;
    let mut n = 0;
    for a in apps.iter().filter(|a| !a["installed"].is_null()) {
        let name = a["installed"]["name"].as_str().unwrap_or("");
        let state = if runs(&container(name)) {
            "runs"
        } else {
            "stopped"
        };
        println!(
            "{:<20} {:<8} {}  ({})",
            a["title"].as_str().unwrap_or(""),
            state,
            crate::door::address_for(url, name),
            a["installed"]["source"].as_str().unwrap_or("")
        );
        n += 1;
    }
    // a person took an application out on the page of the workspace: the service starts
    // and stops no container, so its containers still run
    for name in left_behind(&apps) {
        println!(
            "{name:<20} {:<8} out of the workspace, its containers still run: dolton remove {name}",
            "left"
        );
        n += 1;
    }
    if n == 0 {
        println!("No installed application in {}. Install one: dolton install https://github.com/<owner>/<name>", dir.display());
    }
    Ok(())
}

/// The names of the applications that have containers on this computer and that the
/// workspace does not hold (any more).
fn left_behind(apps: &[Value]) -> Vec<String> {
    let held: Vec<&str> = apps
        .iter()
        .filter_map(|a| a["installed"]["name"].as_str())
        .collect();
    let mut names: Vec<String> = docker(&[
        "ps",
        "-a",
        "--filter",
        &format!("label={LABEL}"),
        "--format",
        &format!("{{{{.Label \"{LABEL}\"}}}}"),
    ])
    .unwrap_or_default()
    .lines()
    .map(|l| l.trim().to_string())
    .filter(|n| crate::recipe::is_name(n) && !held.contains(&n.as_str()))
    .collect();
    names.sort();
    names.dedup();
    names
}

/// `dolton remove <name>`: the containers stop and go, and the workspace forgets the
/// application. Its data stay in their volumes, unless `data` says to remove them too.
pub fn remove(want: &str, dir: &Path, url: &str, data: bool) -> Result<()> {
    let apps = applications(url)?;
    let app = apps
        .iter()
        .find(|a| {
            a["installed"]["name"] == want
                || a["title"]
                    .as_str()
                    .is_some_and(|t| t.eq_ignore_ascii_case(want))
        })
        .filter(|a| !a["installed"].is_null());
    let name = match app {
        Some(a) => a["installed"]["name"].as_str().unwrap_or("").to_string(),
        // out of the workspace already (a person took it out on the page): its containers
        None if left_behind(&apps).iter().any(|n| n == want) => want.to_string(),
        None => bail!(
            "the workspace has no installed application {want:?}: `dolton installed` lists them"
        ),
    };
    let label = format!("label={LABEL}={name}");
    let ids = docker(&["ps", "-aq", "--filter", &label])?;
    for id in ids.split_whitespace() {
        docker(&["rm", "-f", id])?;
    }
    let _ = docker(&["network", "rm", &container(&name)]);
    if data {
        // by the label: a name is matched in part, and "notes" is a part of "notes-2"
        let vols = docker(&["volume", "ls", "-q", "--filter", &label])?;
        for v in vols.split_whitespace() {
            let _ = docker(&["volume", "rm", v]);
        }
        let _ = std::fs::remove_dir_all(folder(dir, &name));
    }
    if let Some(a) = app {
        service_post(url, json!({"remove": a["id"]}))?;
    }
    println!(
        "{} is out of the workspace. {}",
        app.and_then(|a| a["title"].as_str()).unwrap_or(&name),
        if data {
            "Its data are removed."
        } else {
            "Its data stay in the volumes of Docker: the same install finds them again."
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_places_of_a_setting_are_filled_and_a_secret_is_made_one_time() {
        let mut kept = Kept::default();
        let a = filled(
            "{host}|{address}|{secret:db}|{secret:db}|{secret:jwt}",
            "crm.localhost",
            "http://crm.localhost:4100",
            &mut kept,
        );
        let parts: Vec<&str> = a.split('|').collect();
        assert_eq!(
            (parts[0], parts[1]),
            ("crm.localhost", "http://crm.localhost:4100")
        );
        assert_eq!(parts[2], parts[3]);
        assert_ne!(parts[2], parts[4]);
        assert_eq!(parts[2].len(), 48);
        // the next install gets the same value
        let again = filled("{secret:db}", "", "", &mut kept);
        assert_eq!(again, parts[2]);
        assert_eq!(filled("{secret:open", "", "", &mut kept), "{secret:open");
    }

    #[test]
    fn one_folder_of_an_application_is_one_volume_in_each_of_its_containers() {
        let a = volume_of("twenty", "/app/packages/twenty-server/.local-storage");
        assert!(
            a.starts_with("dolton-twenty-app-packages-twenty-server-local-storage-"),
            "{a}"
        );
        assert_eq!(
            a,
            volume_of("twenty", "/app/packages/twenty-server/.local-storage")
        );
        assert_ne!(volume_of("x", "/a.b"), volume_of("x", "/a/b"));
        assert_ne!(volume_of("x", "/data"), volume_of("y", "/data"));
    }

    #[test]
    fn a_file_with_keys_is_for_this_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("a/app.env");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "old").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        env_file(&f, &BTreeMap::from([("A".to_string(), "1".to_string())])).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "A=1\n");
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
