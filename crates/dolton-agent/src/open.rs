//! `dolton-agent open <folder>`: the start of a team on a person's computer. It makes the
//! folder a team when it is not one, starts its service or finds the one that runs
//! (`.dolton-agent/service.json`), and prints the address of the service. The Dolton app
//! starts a team with it. `dolton-agent stop [folder]` stops the service.
//!
//! A folder is a team only when its `workspace.json` is Dolton's (`is_workspace`).

use crate::workspace::{self, Workspace};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// The port that a new service takes when it is free (else a free one).
pub const PORT_VAR: &str = "DALTON_PORT";
/// The port of a new service when `DALTON_PORT` is not set and the port is free.
pub const DEFAULT_PORT: u16 = 7790;

/// True when `dir` is a Dalton workspace: its `workspace.json` is a JSON
/// object with `tabs` or `agents`, or the folder has `.dolton-agent/`. A
/// `workspace.json` of another program (Nx, for one) is not.
pub fn is_workspace(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join(workspace::FILE)) else {
        return false;
    };
    let Ok(serde_json::Value::Object(o)) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    o.contains_key("tabs") || o.contains_key("agents") || dir.join(".dolton-agent").is_dir()
}

/// Make `dir` a workspace when it is not one: an empty `workspace.json`
/// (named after the folder, with the person of this computer,
/// `workspace::default_person`) and `brief.md` from its template. True when it
/// was made now. A `workspace.json` of another program is refused, and
/// nothing is changed.
pub fn ensure_workspace(dir: &Path) -> Result<bool> {
    let made = if dir.join(workspace::FILE).exists() {
        if !is_workspace(dir) {
            bail!("{} has a workspace.json that is not a Dalton workspace (it has no tabs and no agents). Dalton does not change it: use another folder", dir.display());
        }
        false
    } else {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        // the first workspace of a person is in the folder `team`: that is no name for people
        let name = if name == "team" {
            "My workspace".to_string()
        } else {
            name
        };
        // from the file form: the fields that the format adds later take their defaults
        let ws = Workspace::parse(&serde_json::json!({"name": name, "person": workspace::default_person(), "agents": [], "tabs": []}).to_string(), dir)?;
        ws.save()?;
        true
    };
    crate::journal::ensure_brief(dir)?;
    Ok(made)
}

/// Where a workspace keeps the port of its page, so that the address of the
/// page stays the same across restarts.
const PORT_FILE: &str = ".dolton-agent/page-port";

/// The port for a new service of the workspace `dir`: the port it had last
/// time when that is free, else `DALTON_PORT` or 7790 when free, else 0 (a
/// free port).
pub fn service_port(dir: &Path) -> u16 {
    let free = |p: u16| p != 0 && std::net::TcpListener::bind(("127.0.0.1", p)).is_ok();
    let kept = std::fs::read_to_string(dir.join(PORT_FILE))
        .ok()
        .and_then(|t| t.trim().parse::<u16>().ok());
    if let Some(p) = kept.filter(|p| free(*p)) {
        return p;
    }
    let want = std::env::var(PORT_VAR)
        .ok()
        .and_then(|p| p.trim().parse::<u16>().ok())
        .unwrap_or(DEFAULT_PORT);
    if free(want) {
        want
    } else {
        0
    }
}

/// Keep the port of the running service (`bound` is its address), for
/// `service_port`.
pub fn remember_port(dir: &Path, bound: &str) {
    let Some(port) = bound
        .trim_end_matches('/')
        .rsplit(':')
        .next()
        .and_then(|p| p.parse::<u16>().ok())
    else {
        return;
    };
    let path = dir.join(PORT_FILE);
    if std::fs::read_to_string(&path)
        .ok()
        .is_some_and(|t| t.trim() == port.to_string())
    {
        return;
    }
    let _ = std::fs::write(path, port.to_string());
}

/// What `open` did.
#[derive(Debug)]
pub struct Opened {
    pub dir: PathBuf,
    pub name: String,
    /// The folder became a workspace now.
    pub made: bool,
    /// The address of the service, with no `/` at the end.
    pub url: String,
    /// The service was started now (else one ran).
    pub started: bool,
}

/// Make `dir` a workspace when it is not one, and start its service or find
/// the one that runs. A workspace whose file has no person gets the person
/// it uses already (`workspace::fill_person`): no workspace has an empty person.
pub fn open(dir: &Path) -> Result<Opened> {
    let dir = std::path::absolute(dir)?;
    // A workspace that lost its file (a fault, a deleted folder) comes back from its last
    // copy before anything else: else the next line would make an empty workspace in its
    // place, and the person would see their work gone.
    if crate::mcp::service_url(&dir).is_none() {
        if let Some(store) = crate::copies::store(&dir) {
            match crate::copies::restore_if_lost(&dir, &store, &now_text()) {
                Ok(Some(day)) => eprintln!(
                    "Dolton: the workspace in {} was damaged or gone. It is back from its copy of {day}.",
                    dir.display()
                ),
                Ok(None) => {}
                // no new workspace is made in the place of one that has a copy: an empty
                // workspace there would look as if the work was gone
                Err(e) => {
                    return Err(e.context(format!(
                        "the workspace in {} is damaged or gone, and its copy could not be put back; nothing was changed. Try again in a minute",
                        dir.display()
                    )))
                }
            }
        }
    }
    let made = ensure_workspace(&dir)?;
    if let Err(e) = workspace::fill_person(&dir) {
        tracing::warn!("the person could not be written into the workspace: {e:#}");
    }
    let name = Workspace::load(&dir)?.name;
    // The person's app gives the hash of its key. A service that runs with another hash,
    // or with none, is stopped: the new one asks for the key of this app. So is a service
    // that another build of this program started: a new version of the app does not go on
    // with the service of the old one.
    let want = crate::guard::wanted_person_hash();
    if let Some(want) = &want {
        if crate::guard::person_hash(&dir).as_deref() != Some(want.as_str()) {
            crate::guard::keep_person_hash(&dir, want)
                .with_context(|| format!("writing {}", crate::guard::PERSON_FILE))?;
        }
    }
    if crate::mcp::service_url(&dir).is_some() {
        let runs = running(&dir);
        let other_key = want.is_some() && runs["person"].as_str() != want.as_deref();
        let other_build = runs["build"].as_str() != crate::service::build().as_deref();
        if other_key || other_build {
            let file = dir.join(crate::service::SERVICE_FILE);
            stop_process(&file, || crate::mcp::service_url(&dir).is_some())?;
            if crate::mcp::service_url(&dir).is_some() {
                bail!("the service of {} is of another version of Dolton and did not stop: quit the programs that use it, then open Dolton again", dir.display());
            }
            let _ = std::fs::remove_file(&file);
        }
    }
    let (url, started) = match crate::mcp::service_url(&dir) {
        Some(u) => (u, false),
        None => match crate::mcp::start_service(&dir) {
            Some(u) => (u, true),
            None => bail!(
                "the workspace service did not answer; see {}",
                dir.join(".dolton-agent/service.log").display()
            ),
        },
    };
    Ok(Opened {
        dir,
        name,
        made,
        url,
        started,
    })
}

/// `dolton-agent open <folder>`: the team in the folder (made when the folder is not one),
/// with its service started or found. The line with the address is what the Dolton app
/// reads.
pub fn run(folder: &Path) -> Result<()> {
    let o = open(folder)?;
    // the next command with no folder means this workspace (`create`)
    crate::create::remember(&o.dir);
    let what = if o.made { "a new team" } else { "the team" };
    let svc = if o.started {
        "started its service"
    } else {
        "its service runs"
    };
    println!(
        "Dolton: {what} \"{}\" in {} ({svc}).",
        o.name,
        o.dir.display()
    );
    println!("The service: {}", o.url);
    // (the line for a person: the address that a browser opens)
    println!("The page: {}/home", o.url);
    if let Some(line) = crate::update::line_for_open(&o.dir) {
        println!("{line}");
    }
    Ok(())
}

/// What the running service of `dir` says of itself (`service::SERVICE_FILE`).
fn running(dir: &Path) -> serde_json::Value {
    std::fs::read_to_string(dir.join(crate::service::SERVICE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// SIGTERM to the process in `file`, then wait until `answers` is false.
fn stop_process(file: &Path, answers: impl Fn() -> bool) -> Result<i64> {
    let text = std::fs::read_to_string(file)?;
    let pid = serde_json::from_str::<serde_json::Value>(&text)?["pid"]
        .as_i64()
        .filter(|p| *p > 1)
        .context("the file has no process id")?;
    // SIGTERM: the service ends its loop
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } != 0 {
        bail!("process {pid} could not be stopped");
    }
    let start = std::time::Instant::now();
    while answers() && start.elapsed() < std::time::Duration::from_secs(15) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    Ok(pid)
}

/// The time now, for the name of what a restore replaced.
fn now_text() -> String {
    let ms = crate::journal::now_ms();
    format!(
        "{}-{:03}",
        crate::journal::local_text(ms),
        ms.rem_euclid(1000)
    )
}

/// `dolton-agent copies <folder>`: the days that the workspace has a copy of.
pub fn copies(folder: &Path) -> Result<()> {
    let dir = std::path::absolute(folder)?;
    let store = crate::copies::store(&dir).context("this computer names no home folder")?;
    let days = crate::copies::days(&store);
    if days.is_empty() {
        println!(
            "{} has no copy yet. Dolton makes one each day that the workspace runs.",
            dir.display()
        );
    } else {
        println!(
            "The copies of {} are of: {}.",
            dir.display(),
            days.join(", ")
        );
        println!(
            "To go back to one: dolton-agent restore \"{}\" --day <day>",
            dir.display()
        );
    }
    Ok(())
}

/// `dolton-agent restore <folder> [--day <day>]`: the workspace as it was on that day (the
/// last copy when no day is given). The service is stopped first. What the restore
/// replaces is kept beside the copies.
pub fn restore(folder: &Path, day: Option<&str>) -> Result<()> {
    let dir = std::path::absolute(folder)?;
    let store = crate::copies::store(&dir).context("this computer names no home folder")?;
    if crate::mcp::service_url(&dir).is_some() {
        stop(Some(dir.clone()))?;
        if crate::mcp::service_url(&dir).is_some() {
            bail!(
                "the service of {} did not stop: quit Dolton, then try again",
                dir.display()
            );
        }
    }
    let day = crate::copies::restore(&dir, &store, day, &now_text())?;
    println!("{} is as it was on {day}.", dir.display());
    println!("What was there before is kept in {}.", store.display());
    println!("Open Dolton again to go on.");
    Ok(())
}

/// `dolton-agent stop [folder]`: stop the service of the team. True when one ran.
pub fn stop(folder: Option<PathBuf>) -> Result<bool> {
    let dir = match folder {
        Some(f) => f,
        None => std::env::current_dir()?,
    };
    let dir = std::path::absolute(dir)?;
    if crate::mcp::service_url(&dir).is_none() {
        println!("No service runs for {}.", dir.display());
        return Ok(false);
    }
    let pid = stop_process(&dir.join(crate::service::SERVICE_FILE), || {
        crate::mcp::service_url(&dir).is_some()
    })?;
    println!("Stopped the service of {} (process {pid}).", dir.display());
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_keeps_its_page_port_while_it_is_free() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".dolton-agent")).unwrap();
        // other tests take free ports at the same time: the port may be taken again between the steps
        let mut kept = false;
        for _ in 0..10 {
            let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = held.local_addr().unwrap().port();
            remember_port(tmp.path(), &format!("http://127.0.0.1:{port}"));
            assert_ne!(service_port(tmp.path()), port, "taken: another port");
            drop(held);
            if service_port(tmp.path()) == port {
                kept = true;
                break;
            }
        }
        assert!(kept, "free again: the same port");
    }

    #[test]
    fn a_folder_is_a_workspace_only_with_a_dalton_workspace_json() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        assert!(!is_workspace(d));
        std::fs::write(
            d.join("workspace.json"),
            r#"{"version": 2, "projects": {}}"#,
        )
        .unwrap();
        assert!(!is_workspace(d), "the workspace.json of Nx is not ours");
        let e = ensure_workspace(d).unwrap_err().to_string();
        assert!(e.contains("not a Dalton workspace"), "{e}");
        assert_eq!(
            std::fs::read_to_string(d.join("workspace.json")).unwrap(),
            r#"{"version": 2, "projects": {}}"#,
            "nothing changed"
        );
        std::fs::write(d.join("workspace.json"), r#"{"name": "x", "tabs": []}"#).unwrap();
        assert!(is_workspace(d));
        let fresh = d.join("new folder");
        assert!(
            ensure_workspace(&fresh).unwrap()
                && is_workspace(&fresh)
                && fresh.join("brief.md").is_file()
        );
        assert_eq!(Workspace::load(&fresh).unwrap().name, "new folder");
        let person = Workspace::load(&fresh).unwrap().person;
        assert!(
            !person.is_empty() && person == workspace::default_person(),
            "a new workspace has the person of this computer: {person:?}"
        );
        assert!(!ensure_workspace(&fresh).unwrap(), "made once");
        // a workspace from before with no person gets the person it used, once
        let old = d.join("old");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            old.join("workspace.json"),
            r#"{"name": "old", "person": "", "agents": [], "tabs": []}"#,
        )
        .unwrap();
        let used = Workspace::load(&old).unwrap().person();
        assert!(workspace::fill_person(&old).unwrap());
        assert_eq!(Workspace::load(&old).unwrap().person, used);
        assert!(
            !workspace::fill_person(&old).unwrap(),
            "a person in the file stays"
        );
    }
}
