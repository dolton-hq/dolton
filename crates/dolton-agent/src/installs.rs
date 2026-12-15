//! The applications that a workspace installs from a repository (14 Dec 2026): what the
//! workspace keeps of each one before and while it runs.
//!
//! An install has four steps, and each step has one owner:
//!
//! 1. **The ask.** A person (the command line, the page) or an agent (the tool `setup`)
//!    gives the link of a repository. The recipe comes with the ask, or from the store, or
//!    from the repository (`crate::recipe`). The install waits.
//! 2. **The yes.** A person reads what will run, sets the keys, and says yes. No agent
//!    says yes, and on a team only an owner does.
//! 3. **The start.** The runner (`crate::containers`) takes the plan and starts the
//!    containers. The service starts none.
//! 4. **The check.** The service waits until the application answers. Then the workspace
//!    holds it as an application: its door for people opens and its tools go to the agents.
//!
//! A key of an application is written here and goes to its container. No route and no
//! tool gives the value of a key back.

use crate::containers::{Built, One, Plan};
use crate::http::Http;
use crate::recipe::Recipe;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Where a workspace keeps its installs: one folder for each, by its name.
pub const DIR: &str = ".dolton-agent/installed";

/// Where the repositories are that an install fetched: the folder of the runner of a
/// person's computer. It is no part of the daily copy of the workspace.
pub const FETCHED: &str = ".dolton-agent/runner";

/// The states of an install, in the order of a good run.
const WAITS: &str = "waits";
const WANTED: &str = "wanted";
const STARTING: &str = "starting";
const ON: &str = "on";
const FAILED: &str = "failed";
const LEAVING: &str = "leaving";

/// What stays of an install on the disk, beside its recipe.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    source: String,
    #[serde(default)]
    title: String,
    /// One of the states above. Empty: the application left and its data stay.
    #[serde(default)]
    state: String,
    /// With `failed`: why, in words for the person.
    #[serde(default)]
    why: String,
    /// Who asked for it (a person or an agent), when, and the person who said yes.
    #[serde(default)]
    by: String,
    #[serde(default)]
    at: u64,
    #[serde(default)]
    yes_by: String,
    /// Where the recipe came from, in words.
    #[serde(default)]
    from: String,
    /// On a person's computer: the port of this computer that leads to the application.
    #[serde(default)]
    port: u16,
    /// The values that Dolton made for the application (`{secret:<word>}`).
    #[serde(default)]
    secrets: BTreeMap<String, String>,
    /// The keys that a person gave.
    #[serde(default)]
    keys: BTreeMap<String, String>,
    /// A folder of this computer that holds the repository already.
    #[serde(default)]
    clone: String,
    /// With `leaving`: the data go too.
    #[serde(default)]
    data_too: bool,
    /// The service asks the runner for the last lines of the log of the application, and
    /// what the runner gave.
    /// When a person said yes, when the runner had the containers up, and when the
    /// application answered (milliseconds since 1970): the time that Dolton took, and
    /// the time of the application's own start.
    #[serde(default)]
    t_yes: u64,
    #[serde(default)]
    t_ran: u64,
    #[serde(default)]
    t_on: u64,
    /// Why the agents did not get the HTTP API of the application. Empty: they got it,
    /// or the recipe names none.
    #[serde(default)]
    api_why: String,
    #[serde(default)]
    log_wanted: bool,
    #[serde(default)]
    log: String,
}

/// One writer at a time for the files of the installs.
fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn folder(h: &Http, name: &str) -> PathBuf {
    h.dir.join(DIR).join(name)
}

fn read(h: &Http, name: &str) -> Option<(Kept, Recipe)> {
    let dir = folder(h, name);
    let kept = serde_json::from_str(&std::fs::read_to_string(dir.join("kept.json")).ok()?).ok()?;
    let recipe = Recipe::read(&std::fs::read_to_string(dir.join("recipe.json")).ok()?).ok()?;
    Some((kept, recipe))
}

fn write(h: &Http, name: &str, kept: &Kept) -> Result<()> {
    crate::containers::write_private(
        &folder(h, name).join("kept.json"),
        &serde_json::to_string_pretty(kept)?,
    )
}

/// The names of the installs that the workspace keeps, in the order of the alphabet.
fn names(h: &Http) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(h.dir.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| crate::recipe::is_name(n))
        .collect();
    out.sort();
    out
}

/// The key that the runner of a server gives: set on the service of a team that has a
/// runner, and in a test that plays the runner.
fn runner_key() -> Option<String> {
    std::env::var(crate::containers::KEY_VAR)
        .ok()
        .filter(|k| k.len() >= 32)
}

/// A runner takes the work of this workspace: the thread of a person's computer, or the
/// runner of the server.
fn has_runner() -> bool {
    crate::hosted::get().is_none() || runner_key().is_some()
}

/// The address of this workspace for people.
fn base(h: &Http) -> String {
    match crate::hosted::get() {
        Some(t) if !t.url.is_empty() => t.url.trim_end_matches('/').to_string(),
        _ => crate::mcp::service_url(&h.dir).unwrap_or_default(),
    }
}

/// What the bridge needs of an installed application to send a request to its HTTP API
/// (`crate::bridge`).
pub struct Api {
    pub title: String,
    pub about: String,
    /// Where the container answers, and the host name of the application for people.
    pub address: String,
    pub host: String,
    pub proto: String,
    /// The header in which the application takes the person. Empty: none.
    pub person_header: String,
    /// The headers of the recipe, with the `Authorization` that the recipe gives. A
    /// header that needs a token which no owner has set yet is left out.
    pub headers: BTreeMap<String, String>,
    /// The token of the application's own page that the recipe names and that no owner
    /// has set yet: its name, and where a person makes it.
    pub missing: Option<(String, String)>,
}

/// The HTTP API of the installed application `name`, as its recipe gives it.
pub fn api_of(h: &Http, name: &str) -> Result<Api> {
    let (mut kept, r) = read(h, name)
        .filter(|(k, _)| k.state == ON || k.state == STARTING)
        .ok_or_else(|| anyhow!("the application {name:?} does not run"))?;
    let api = r
        .api
        .as_ref()
        .ok_or_else(|| anyhow!("{} has no HTTP API in its recipe", r.title))?;
    let public = crate::door::address_for(&base(h), name);
    let (proto, host) = public.split_once("://").unwrap_or(("http", &public));
    // a token of the API that a person made in the page of the application. With no
    // token yet, the header that needs it is left out: many applications answer the
    // person of the trusted header with no token
    let mut missing = None;
    let mut with_keys = |text: &str| -> Option<String> {
        let mut out = text.to_string();
        while let Some(at) = out.find("{key:") {
            let end = out[at..].find('}')?;
            let name = out[at + 5..at + end].to_string();
            match kept.keys.get(&name) {
                Some(value) => out.replace_range(at..at + end + 1, value),
                None => {
                    let what = r
                        .keys
                        .iter()
                        .find(|k| k.name == name)
                        .map_or("", |k| k.what.as_str());
                    missing = Some((name, what.to_string()));
                    return None;
                }
            }
        }
        Some(out)
    };
    let mut headers = BTreeMap::new();
    for (k, v) in &api.headers {
        if let Some(v) = with_keys(v) {
            headers.insert(k.clone(), v);
        }
    }
    let auth = if api.auth.is_empty() {
        None
    } else {
        with_keys(&api.auth)
    };
    if let Some(auth) = auth {
        // a secret of the recipe was made at the start of the application: none is made here
        headers.insert(
            "Authorization".into(),
            basic(&filled(&auth, host, &public, &mut kept)),
        );
    }
    Ok(Api {
        title: kept.title.clone(),
        about: api.about.clone(),
        address: inside(name, &kept, &r),
        host: host.to_string(),
        proto: proto.to_string(),
        person_header: r.person_header.clone(),
        headers,
        missing,
    })
}

/// The first words of the cause when the API of an application waits for a token that a
/// person makes in the page of the application.
const NEEDS_KEY: &str = "The agents get its HTTP API when an owner sets the key";

/// `Basic <user>:<password>` in the form that a server reads: the part after `Basic ` in
/// base64. Another value stays as it is.
fn basic(value: &str) -> String {
    use base64::Engine;
    match value.strip_prefix("Basic ") {
        Some(pair) if pair.contains(':') => format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(pair.as_bytes())
        ),
        _ => value.to_string(),
    }
}

/// The host name at which people open an application, with its port.
pub fn host_for(h: &Http, name: &str) -> String {
    let address = crate::door::address_for(&base(h), name);
    address
        .split_once("://")
        .map_or(address.clone(), |(_, a)| a.to_string())
}

/// Where the container of the application answers, for the service.
fn inside(name: &str, kept: &Kept, r: &Recipe) -> String {
    if crate::hosted::get().is_some() {
        format!("http://{}:{}", crate::containers::container(name), r.port)
    } else {
        format!("http://127.0.0.1:{}", kept.port)
    }
}

/// How long an application with other containers may stop and start again before that
/// is a failed start: its database needs this time on its first run.
const SETTLE_MS: u64 = 60_000;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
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

/// The plan of an application for the runner, from its recipe and what the workspace
/// keeps. It makes the secrets and the port that are missing.
fn plan(h: &Http, name: &str, kept: &mut Kept, r: &Recipe) -> Result<Plan> {
    let hosted = crate::hosted::get().is_some();
    if !hosted && kept.port == 0 {
        kept.port = std::net::TcpListener::bind(("127.0.0.1", 0))?
            .local_addr()?
            .port();
    }
    let address = crate::door::address_for(&base(h), name);
    let host = address
        .split_once("://")
        .map(|(_, a)| a.split(':').next().unwrap_or(a))
        .unwrap_or("")
        .to_string();
    let main = crate::containers::container(name);
    let mut containers = Vec::new();
    for w in &r.with {
        let mut env = BTreeMap::new();
        for (k, v) in &w.settings {
            env.insert(k.clone(), filled(v, &host, &address, kept));
        }
        containers.push(One {
            cname: format!("{main}-{}", w.name),
            alias: w.name.clone(),
            image: w.image.clone(),
            env,
            data: w.data.clone(),
            command: w.command.clone(),
            publish: None,
        });
    }
    let mut env = BTreeMap::new();
    for (k, v) in &r.settings {
        env.insert(k.clone(), filled(v, &host, &address, kept));
    }
    // (a key for the API of the application is no setting of its container)
    for k in r.keys.iter().filter(|k| !k.api) {
        if let Some(v) = kept.keys.get(&k.name) {
            env.insert(k.name.clone(), v.clone());
        }
    }
    containers.push(One {
        cname: main,
        alias: "app".into(),
        image: if r.build.is_some() {
            String::new()
        } else {
            r.image.clone()
        },
        env,
        data: r.data.clone(),
        command: r.command.clone(),
        publish: (!hosted).then_some((kept.port, r.port)),
    });
    let mut plan = Plan {
        name: name.to_string(),
        source: r.source.clone(),
        mark: String::new(),
        // the name of this machine in Docker is the name of its own container
        join: if hosted {
            std::env::var("HOSTNAME").unwrap_or_default()
        } else {
            String::new()
        },
        build: r.build.as_ref().map(|b| Built {
            source: r.source.clone(),
            dockerfile: b.dockerfile.clone(),
            context: b.context.clone(),
            text: b.text.clone(),
            dir: if hosted {
                String::new()
            } else {
                kept.clone.clone()
            },
        }),
        containers,
    };
    plan.mark = blake3::hash(serde_json::to_string(&plan)?.as_bytes()).to_hex()[..16].to_string();
    Ok(plan)
}

/// The recipe that the repository holds itself, when it holds one: one small file of
/// GitHub is asked, and not the whole repository.
fn from_repository(source: &str) -> Option<Recipe> {
    let path = source.strip_prefix("github.com/")?;
    let text = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .build()
        .get(&format!(
            "https://raw.githubusercontent.com/{path}/HEAD/{}",
            crate::recipe::FILE
        ))
        .call()
        .ok()?
        .into_string()
        .ok()?;
    Recipe::read(&text).ok().filter(|r| r.source == source)
}

/// What a person or an agent reads of one install. It holds no value of a key.
fn shown(h: &Http, name: &str, kept: &Kept, r: &Recipe) -> Value {
    let mut runs = vec![match &r.build {
        Some(b) => format!(
            "Dolton builds its image from the repository ({}) and runs it in a container.",
            b.dockerfile
        ),
        None => format!("Dolton runs the image {} in a container.", r.image),
    }];
    for w in &r.with {
        runs.push(format!(
            "With a second container: {} ({}).",
            w.name, w.image
        ));
    }
    if !r.data.is_empty() {
        runs.push(format!(
            "Its data stay in volumes of Docker: {}.",
            r.data.join(", ")
        ));
    }
    let keys: Vec<Value> = r
        .keys
        .iter()
        .map(|k| {
            json!({"name": k.name, "what": k.what, "needed": k.needed,
                   "set": kept.keys.contains_key(&k.name)})
        })
        .collect();
    let tab = h.load().ok().and_then(|ws| {
        ws.tabs
            .iter()
            .find(|t| t.installed.as_ref().is_some_and(|i| i.name == name))
            .map(|t| t.id.clone())
    });
    json!({
        "name": name, "source": kept.source, "title": kept.title, "about": r.about,
        "licence": r.licence, "state": kept.state, "why": kept.why, "by": kept.by,
        "from": kept.from, "runs": runs, "keys": keys, "people": r.people,
        "tools": !r.tools.is_empty() || (r.api.is_some() && kept.api_why.is_empty()),
        "tools_why": kept.api_why, "api": r.api.is_some(), "health": r.health,
        // an API that takes a key of its own knows one user, whoever asks: the agents of
        // each person act in the application as that user
        "agents_as_one": r.api.as_ref().is_some_and(|a| !a.auth.is_empty()),
        "address": crate::door::address_for(&base(h), name),
        "id": tab,
        // the seconds from the yes to the containers (Dolton and the image), and from
        // there to the first answer (the application's own start)
        "seconds": (kept.t_yes > 0 && kept.t_ran >= kept.t_yes && kept.t_on >= kept.t_ran).then(|| json!({
            "dolton": (kept.t_ran - kept.t_yes) as f64 / 1000.0,
            "application": (kept.t_on - kept.t_ran) as f64 / 1000.0,
        })),
    })
}

/// The installs of the workspace that did not leave.
pub fn list(h: &Http) -> Value {
    let all: Vec<Value> = names(h)
        .iter()
        .filter_map(|n| read(h, n).map(|(k, r)| (n, k, r)))
        .filter(|(_, k, _)| !k.state.is_empty())
        .map(|(n, k, r)| shown(h, n, &k, &r))
        .collect();
    json!({"installs": all, "runner": has_runner()})
}

/// One install, by its name.
pub fn one(h: &Http, name: &str) -> Result<Value> {
    read(h, name)
        .filter(|(k, _)| !k.state.is_empty())
        .map(|(k, r)| shown(h, name, &k, &r))
        .ok_or_else(|| anyhow!("the workspace has no install with the name {name:?}"))
}

/// The answer to an ask for which Dolton has no recipe.
pub const NO_RECIPE: &str = "Dolton has no recipe for this repository";

/// The ask: the application of the repository at `link` shall run for the workspace.
/// `recipe`: the recipe, when the asker brings it, and `wrote`: who wrote it, in words.
/// `clone`: a folder of this computer
/// that holds the repository (the command line of a person's computer). The install
/// waits for the yes of a person.
pub fn ask(
    h: &Http,
    link: &str,
    recipe: Option<&Value>,
    title: &str,
    by: &str,
    clone: &str,
    wrote: &str,
) -> Result<Value> {
    let source = crate::recipe::source_of(link).ok_or_else(|| {
        anyhow!("{link:?} is no link of a repository on GitHub (https://github.com/<owner>/<name>)")
    })?;
    let name = crate::recipe::name_of(&source);
    let (r, from) = match recipe {
        Some(v) => {
            let r = Recipe::read(&v.to_string())?;
            if r.source != source {
                bail!("the recipe is the recipe of {}, not of {source}", r.source);
            }
            let from = match wrote.trim() {
                "" => format!("{by} wrote it from the repository"),
                w => w.chars().take(200).collect(),
            };
            (r, from)
        }
        None => match crate::recipe::from_store(&source) {
            Some(r) => (
                r,
                "the store of Dolton, where it passed the check".to_string(),
            ),
            None => match from_repository(&source) {
                Some(r) => (
                    r,
                    format!("the file {} of the repository", crate::recipe::FILE),
                ),
                None => bail!("{NO_RECIPE}: {source}"),
            },
        },
    };
    let _guard = lock();
    let mut kept = match read(h, &name) {
        Some((k, _)) if !k.source.is_empty() && k.source != source => {
            bail!(
                "the workspace has another application with the name {name:?}, from {}",
                k.source
            )
        }
        Some((k, _)) => k,
        // an install of before this module kept its secrets, its keys and its port alone
        None => std::fs::read_to_string(folder(h, &name).join("kept.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default(),
    };
    if matches!(kept.state.as_str(), STARTING | WANTED | LEAVING) {
        bail!("{} starts or leaves now: wait until it is done", kept.title);
    }
    kept.source = source;
    kept.title = match title.trim() {
        "" => r.title.clone(),
        t => t.chars().take(60).collect(),
    };
    kept.state = WAITS.into();
    kept.why.clear();
    kept.by = by.to_string();
    kept.at = crate::pass::now_s();
    kept.from = from;
    kept.yes_by.clear();
    kept.clone = if crate::hosted::get().is_none() {
        clone.to_string()
    } else {
        String::new()
    };
    crate::containers::write_private(
        &folder(h, &name).join("recipe.json"),
        &serde_json::to_string_pretty(&r)?,
    )?;
    write(h, &name, &kept)?;
    Ok(shown(h, &name, &kept, &r))
}

/// An agent asks for the application of a repository with its tool `setup`: what the
/// agent reads. With no recipe for the repository, it reads how to write one.
pub fn asked_by_agent(
    h: &Http,
    link: &str,
    recipe: Option<&Value>,
    title: &str,
    agent: &str,
) -> Result<String> {
    let asked = match ask(h, link, recipe, title, agent, "", "") {
        Ok(v) => v,
        Err(e) if format!("{e:#}").starts_with(NO_RECIPE) => {
            let source = crate::recipe::source_of(link).unwrap_or_default();
            return Ok(format!(
                "Dolton has no recipe for {source} yet, so you write it. Fetch the repository (git clone --depth 1 https://{source}) and study it by the guide below. Do not run it. Then call setup again with install (the same link) and recipe (the recipe as a JSON object, in place of the file that the guide names). When you write a Dockerfile, put its text in build.text. Dolton checks the recipe, and nothing runs before a person says yes.\n\n{}",
                crate::study::GUIDE
            ));
        }
        Err(e) => return Err(e),
    };
    let word = |k: &str| asked[k].as_str().unwrap_or("");
    let keys: Vec<&str> = asked["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|k| k["set"] != true)
        .filter_map(|k| k["name"].as_str())
        .collect();
    Ok(format!(
        "\"{}\" waits for the yes of {}. Nothing runs before it. Tell your person to open {}/home#applications, to read what will run, and to press Run.{} After the yes Dolton starts it, puts its sign-in in front, and brings its tools here: app with tab \"{}\". You cannot say the yes, and you get no key.",
        word("title"),
        if crate::hosted::get().is_some() { "an owner of the workspace" } else { "your person" },
        base(h),
        if keys.is_empty() { String::new() } else { format!(" The page takes its keys too ({}).", keys.join(", ")) },
        word("title"),
    ))
}

/// A person gives keys of the application: `keys` holds the name of a key of the recipe
/// and its value, and an empty value takes the key away. An application that runs starts
/// again with the new keys.
pub fn set_keys(h: &Http, name: &str, keys: &Map<String, Value>) -> Result<Value> {
    let _guard = lock();
    let (mut kept, r) = read(h, name)
        .filter(|(k, _)| !k.state.is_empty())
        .ok_or_else(|| anyhow!("the workspace has no install with the name {name:?}"))?;
    for (k, v) in keys {
        if !r.keys.iter().any(|x| &x.name == k) {
            bail!("{k:?} is no key of {}", kept.title);
        }
        let v = v.as_str().unwrap_or("").trim();
        if v.contains(['\n', '\r']) || v.len() > 4096 {
            bail!("the value of {k} is no key: one line, at most 4096 characters");
        }
        if v.is_empty() {
            kept.keys.remove(k);
        } else {
            kept.keys.insert(k.clone(), v.to_string());
        }
    }
    if matches!(kept.state.as_str(), ON | FAILED) {
        kept.state = WANTED.into();
        kept.why.clear();
    }
    write(h, name, &kept)?;
    Ok(shown(h, name, &kept, &r))
}

/// The yes of a person: the runner starts the application.
pub fn yes(h: &Http, name: &str, by: &str) -> Result<Value> {
    let _guard = lock();
    let (mut kept, r) = read(h, name)
        .filter(|(k, _)| !k.state.is_empty())
        .ok_or_else(|| anyhow!("the workspace has no install with the name {name:?}"))?;
    if !matches!(kept.state.as_str(), WAITS | FAILED | ON) {
        bail!("{} starts or leaves now", kept.title);
    }
    if let Some(k) = r
        .keys
        .iter()
        .find(|k| k.needed && !kept.keys.contains_key(&k.name))
    {
        bail!(
            "{} does not start without the key {}: {}",
            kept.title,
            k.name,
            k.what
        );
    }
    if !has_runner() {
        bail!("This server has no runner, so it starts no application. Start the team again with scripts/self-host.sh up: it brings the runner.");
    }
    kept.state = WANTED.into();
    kept.why.clear();
    kept.yes_by = by.to_string();
    (kept.t_yes, kept.t_ran, kept.t_on) = (now_ms(), 0, 0);
    write(h, name, &kept)?;
    Ok(shown(h, name, &kept, &r))
}

/// The application leaves: the runner stops its containers. Its data stay in their
/// volumes, unless `data` says that they go too.
pub fn leave(h: &Http, name: &str, data: bool) -> Result<()> {
    let _guard = lock();
    let (mut kept, _) = read(h, name)
        .ok_or_else(|| anyhow!("the workspace has no install with the name {name:?}"))?;
    kept.state = LEAVING.into();
    kept.data_too = data;
    write(h, name, &kept)
}

/// The work for the runner: the plans to start (`run`), the applications that leave
/// (`remove`), the applications whose start it watches (`watch`), and the applications
/// whose last log lines the service asks for (`logs`). A plan that is given is in the
/// state `starting`.
pub fn work(h: &Http) -> Value {
    let _guard = lock();
    let (mut run, mut remove, mut watch, mut logs) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for name in names(h) {
        let Some((mut kept, r)) = read(h, &name) else {
            continue;
        };
        match kept.state.as_str() {
            WANTED => match plan(h, &name, &mut kept, &r) {
                Ok(p) => {
                    kept.state = STARTING.into();
                    kept.at = crate::pass::now_s();
                    if write(h, &name, &kept).is_ok() {
                        run.push(json!(p));
                    }
                }
                Err(e) => {
                    kept.state = FAILED.into();
                    kept.why = format!("{e:#}");
                    let _ = write(h, &name, &kept);
                }
            },
            STARTING if kept.log_wanted => {
                kept.log_wanted = false;
                let _ = write(h, &name, &kept);
                logs.push(json!(name));
            }
            STARTING => watch.push(json!(name)),
            LEAVING => remove.push(json!({
                "name": name, "data": kept.data_too,
                "join": if crate::hosted::get().is_some() { std::env::var("HOSTNAME").unwrap_or_default() } else { String::new() },
            })),
            _ => {}
        }
    }
    json!({"run": run, "remove": remove, "watch": watch, "logs": logs})
}

/// The installs whose answer the service waits for now, by folder and name.
fn waiting() -> &'static Mutex<HashSet<(PathBuf, String)>> {
    static W: OnceLock<Mutex<HashSet<(PathBuf, String)>>> = OnceLock::new();
    W.get_or_init(Default::default)
}

/// One result of the runner: a plan that runs (`ok`), with `why` when it does not, or an
/// application that left (`removed`).
pub fn result(h: &Http, result: &Value) {
    let name = result["name"].as_str().unwrap_or("").to_string();
    if !crate::recipe::is_name(&name) {
        return;
    }
    let guard = lock();
    let Some((mut kept, recipe)) = read(h, &name) else {
        return;
    };
    if let Some(removed) = result["removed"].as_bool() {
        if kept.state != LEAVING {
            return;
        }
        if removed && kept.data_too {
            // the data went: the secrets that opened them have no use any more
            let _ = std::fs::remove_dir_all(folder(h, &name));
            let _ = std::fs::remove_dir_all(h.dir.join(FETCHED).join(&name));
        } else if removed {
            // the data stay: so do the secrets, for the same install later
            kept.state.clear();
            let _ = write(h, &name, &kept);
        } else {
            kept.state = FAILED.into();
            kept.why = result["why"].as_str().unwrap_or("").to_string();
            let _ = write(h, &name, &kept);
        }
        return;
    }
    if kept.state != STARTING {
        return;
    }
    if let Some(log) = result["log"].as_str() {
        kept.log = match log.trim() {
            "" => "(the log is empty)".to_string(),
            l => l
                .chars()
                .rev()
                .take(3000)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
        };
        let _ = write(h, &name, &kept);
        return;
    }
    if result["ok"] != true {
        // An application that waits for its database stops and starts again in its first
        // minute: that is its start, and no failure. After the minute it is one.
        let settles = result["watch"] == true
            && !recipe.with.is_empty()
            && now_ms().saturating_sub(kept.t_ran) < SETTLE_MS;
        if settles {
            return;
        }
        kept.state = FAILED.into();
        kept.why = result["why"]
            .as_str()
            .unwrap_or("the runner could not start it")
            .chars()
            .take(2000)
            .collect();
        let _ = write(h, &name, &kept);
        return;
    }
    if kept.t_ran == 0 {
        kept.t_ran = now_ms();
        let _ = write(h, &name, &kept);
    }
    drop(guard);
    // the containers run: the service waits for the answer of the application
    if waiting()
        .lock()
        .unwrap()
        .insert((h.dir.clone(), name.clone()))
    {
        let h = h.clone();
        std::thread::spawn(move || {
            let done = wait_for_answer(&h, &name);
            waiting()
                .lock()
                .unwrap()
                .remove(&(h.dir.clone(), name.clone()));
            let _guard = lock();
            if let Some((mut kept, _)) = read(&h, &name) {
                if kept.state == STARTING {
                    match done {
                        Ok(()) => {
                            kept.state = ON.into();
                            kept.t_on = now_ms();
                        }
                        Err(e) => {
                            kept.state = FAILED.into();
                            kept.why = format!("{e:#}");
                        }
                    }
                    let _ = write(&h, &name, &kept);
                }
            }
        });
    }
}

/// The last lines of the log of an application that starts: the service asks the runner,
/// which holds Docker, and waits some seconds for them.
fn last_log(h: &Http, name: &str) -> String {
    {
        let _guard = lock();
        let Some((mut kept, _)) = read(h, name) else {
            return String::new();
        };
        kept.log.clear();
        kept.log_wanted = true;
        let _ = write(h, name, &kept);
    }
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(500));
        if let Some((kept, _)) = read(h, name) {
            if !kept.log.is_empty() {
                return kept.log;
            }
        }
    }
    "(the runner gave no log)".into()
}

/// The application answers, and the workspace holds it as an application.
fn wait_for_answer(h: &Http, name: &str) -> Result<()> {
    let (kept, r) = read(h, name).ok_or_else(|| anyhow!("the install is gone"))?;
    let address = inside(name, &kept, &r);
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(5))
        .redirects(0)
        .build();
    let start = Instant::now();
    let most = Duration::from_secs(r.start() as u64);
    loop {
        let up = match agent.get(&format!("{address}{}", r.health)).call() {
            Ok(_) => true,
            Err(ureq::Error::Status(code, _)) => code < 500,
            Err(_) => false,
        };
        if up {
            break;
        }
        // the runner saw that it stopped, or a person took it out
        if read(h, name).is_none_or(|(k, _)| k.state != STARTING) {
            return Ok(());
        }
        if start.elapsed() > most {
            bail!(
                "The application did not answer in {} seconds. Its containers still run. The last lines of its log:\n{}",
                most.as_secs(),
                last_log(h, name)
            );
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let by = if kept.yes_by.is_empty() {
        kept.by.clone()
    } else {
        kept.yes_by.clone()
    };
    // an application with an HTTP API and no MCP server: Dolton tries the API one time as
    // the person who said yes, and gives it to the agents when it answers
    let mut api_why = String::new();
    let bridge = match &r.api {
        None => String::new(),
        Some(api) => {
            let found = api_of(h, name);
            let missing = found.as_ref().ok().and_then(|a| a.missing.clone());
            let tried = found.and_then(|a| {
                crate::bridge::request(&a, &by, "GET", &api.try_path, &Value::Null, &Value::Null)
            });
            match (tried, missing) {
                (Ok((status, _, _)), _) if status < 400 => crate::bridge::address(
                    &crate::mcp::service_url(&h.dir).unwrap_or_default(),
                    name,
                ),
                // the API asks for the token that the recipe names, and no owner has set it
                (Ok(_), Some((key, what))) => {
                    api_why = format!("{NEEDS_KEY} {key}. {what}");
                    String::new()
                }
                (Ok((status, _, body)), None) => {
                    api_why = format!(
                        "its API answered {status} at {}: {}",
                        api.try_path,
                        body.chars().take(200).collect::<String>()
                    );
                    String::new()
                }
                (Err(e), _) => {
                    api_why = format!("its API did not answer at {}: {e:#}", api.try_path);
                    String::new()
                }
            }
        }
    };
    crate::applications::keep_installed(
        h,
        &json!({
            "name": name, "source": kept.source, "title": kept.title,
            "address": address, "tools": r.tools, "bridge": bridge,
            "people": r.people, "person_header": r.person_header,
        }),
        &by,
    )?;
    let _guard = lock();
    if let Some((mut kept, _)) = read(h, name) {
        kept.api_why = api_why;
        let _ = write(h, name, &kept);
    }
    Ok(())
}

/// At the start of the service: each application that ran before is given to the runner
/// again. Containers that still run the same plan are left as they are, and the service
/// of a team joins their networks again.
pub fn resume(h: &Http) {
    let _guard = lock();
    let held: HashSet<String> = h
        .load()
        .map(|ws| {
            ws.tabs
                .iter()
                .filter_map(|t| t.installed.as_ref().map(|i| i.name.clone()))
                .collect()
        })
        .unwrap_or_default();
    for name in names(h) {
        // an install of before this module has no state: the workspace holds it, so it ran
        let Some(mut kept) = std::fs::read_to_string(folder(h, &name).join("kept.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Kept>(&t).ok())
        else {
            continue;
        };
        let ran = matches!(kept.state.as_str(), ON | STARTING | WANTED)
            || (kept.state.is_empty() && kept.source.is_empty() && held.contains(&name));
        if !ran {
            continue;
        }
        if kept.source.is_empty() {
            let Some((_, r)) = read(h, &name) else {
                continue;
            };
            kept.source = r.source.clone();
            kept.title = r.title.clone();
        }
        kept.state = WANTED.into();
        let _ = write(h, &name, &kept);
    }
}

/// The routes of the runner of a server: `GET /_runner/work` and `POST /_runner/result`,
/// with the key of the runner. With no key on this machine they are not there.
pub fn runner_routes(h: Http) -> axum::Router {
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    fn allowed(headers: &HeaderMap) -> bool {
        let given = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or("");
        // the sums are compared in the same time for each value: the time of the answer
        // says nothing about the key
        runner_key().is_some_and(|k| blake3::hash(k.as_bytes()) == blake3::hash(given.as_bytes()))
    }
    async fn get_work(State(h): State<Http>, headers: HeaderMap) -> axum::response::Response {
        use axum::response::IntoResponse;
        if !allowed(&headers) {
            return StatusCode::NOT_FOUND.into_response();
        }
        match tokio::task::spawn_blocking(move || work(&h)).await {
            Ok(v) => axum::Json(v).into_response(),
            Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
    async fn post_result(
        State(h): State<Http>,
        headers: HeaderMap,
        axum::Json(body): axum::Json<Value>,
    ) -> StatusCode {
        if !allowed(&headers) {
            return StatusCode::NOT_FOUND;
        }
        let _ = tokio::task::spawn_blocking(move || result(&h, &body)).await;
        StatusCode::NO_CONTENT
    }
    axum::Router::new()
        .route("/_runner/work", get(get_work))
        .route("/_runner/result", post(post_result))
        .with_state(h)
}

/// The runner of this workspace starts: the thread of a person's computer. On a machine
/// with a key, a runner outside the service takes the work.
pub fn start_runner(h: &Http) {
    resume(h);
    if crate::hosted::get().is_none() && runner_key().is_none() {
        crate::containers::on_this_computer(h.clone());
    }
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
}
