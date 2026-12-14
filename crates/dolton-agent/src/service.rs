//! The service of one team, beside its HTTP interface (`crate::http`): the file by which
//! a session finds the service, the roster at the start, and the trash. Ctrl-C or
//! SIGTERM ends it. The agents connect from outside: the service runs no agent.

use crate::trash::Trash;
use crate::workspace::Workspace;
use anyhow::Result;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How often the service deletes the old entries of the trash.
pub const PURGE_EVERY: Duration = Duration::from_secs(3600);

/// Run the service of the team at `dir` until `stop` is set. At the start, an agent that
/// never connected leaves the roster. Each hour, the agents that a person removed more
/// than `trash.days` ago leave the trash, and a workspace on a person's computer gets the
/// copy of the day when it has none (`crate::copies`): outside its folder, out of sight.
pub fn run(dir: &Path, trash: &Trash, stop: &AtomicBool) {
    {
        let _guard = trash.lock.lock().unwrap();
        match forget_never_connected(dir) {
            Ok(gone) if !gone.is_empty() => {
                tracing::info!(agents = ?gone, "agents that never connected left the roster")
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("the roster could not be checked: {e:#}"),
        }
    }
    tracing::info!(team = %dir.display(), "service started");
    let mut purged: Option<Instant> = None;
    let mut copied: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        if purged.is_none_or(|at| at.elapsed() >= PURGE_EVERY) {
            purged = Some(Instant::now());
            let days = Workspace::load(dir).map(|ws| ws.trash.days);
            match days.and_then(|days| trash.purge(days, crate::journal::now_ms())) {
                Ok(0) => {}
                Ok(gone) => tracing::info!(entries = gone, "the trash deleted its old entries"),
                Err(e) => tracing::warn!("the trash could not be purged: {e:#}"),
            }
        }
        // a workspace on a person's computer keeps a copy of each of its last days; a
        // hosted team has the copies of its host
        if crate::hosted::get().is_none()
            && copied.is_none_or(|at: Instant| at.elapsed() >= PURGE_EVERY)
        {
            copied = Some(Instant::now());
            let day = crate::journal::local_text(crate::journal::now_ms())[..10].to_string();
            let _guard = trash.lock.lock().unwrap();
            match crate::copies::store(dir) {
                Some(store) => {
                    if let Err(e) = crate::copies::keep(dir, &store, &day) {
                        tracing::warn!("the copy of the day could not be made: {e:#}");
                    }
                }
                None => tracing::warn!("no copy of the day: this computer names no home folder"),
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    tracing::info!("stopping");
}

/// The roster holds the agents that connected. A member that no session ever started
/// for (no entry of it in `log.md`), and that is not the record of a session (an agent of
/// one session, which joined at its start) never ran. It leaves the roster. An ended
/// session stays: the record names it. The names that left, in the order of the roster.
pub fn forget_never_connected(dir: &Path) -> Result<Vec<String>> {
    let mut ws = Workspace::load(dir)?;
    let log = crate::journal::read_log(dir);
    let gone: Vec<String> = ws
        .agents
        .iter()
        .filter(|a| {
            a.session.is_none() && a.started.is_none() && !log.iter().any(|e| e.agent == a.name)
        })
        .map(|a| a.name.clone())
        .collect();
    if gone.is_empty() {
        return Ok(gone);
    }
    ws.agents.retain(|a| !gone.contains(&a.name));
    ws.save()?;
    Ok(gone)
}

/// The file where the service says its address and its process, so that a session and
/// `open` find it: `{"url": "http://127.0.0.1:7790", "pid": 123, "person": "<hash>"}`.
/// `person` is the hash of the key that this service asks of the person's app
/// (`crate::guard`); it is not there when the service asks for none. `build` says which
/// build of the program runs (`build`).
pub const SERVICE_FILE: &str = ".dolton-agent/service.json";

/// Which build of the program this is: the size of its file and the time of its last
/// change. `open` stops a service that another build started, so that a new version of
/// the app does not go on with the service of the old one.
pub fn build() -> Option<String> {
    build_of(&std::env::current_exe().ok()?)
}

/// The same for the program in the file `exe`.
pub fn build_of(exe: &Path) -> Option<String> {
    let meta = std::fs::metadata(exe).ok()?;
    let changed = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(format!("{}-{changed}", meta.len()))
}

/// Write `SERVICE_FILE` for the service at `url`.
pub fn write_service_file(dir: &Path, url: &str) -> Result<()> {
    let path = dir.join(SERVICE_FILE);
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(
        path,
        serde_json::json!({"url": url, "pid": std::process::id(), "person": crate::guard::person_hash(dir), "build": build()}).to_string(),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_that_never_connected_leaves_the_roster() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(
            d.join("workspace.json"),
            r#"{"name": "w", "person": "pat", "agents": [{"name": "analyst"}, {"name": "claude-code"}, {"name": "bot", "wake": {"command": "true"}}, {"name": "claude-code-k3x9", "session": "s-1-k3x9", "started": "2026-10-25T10:00:00Z", "ended": "2026-10-25T10:20:00Z"}], "tabs": []}"#,
        )
        .unwrap();
        crate::journal::append_log(
            d,
            crate::journal::now_ms(),
            "start",
            "claude-code",
            "s-1",
            "",
        )
        .unwrap();
        // (a wake of an agent is a thing of an older version: the file still loads)
        assert_eq!(
            forget_never_connected(d).unwrap(),
            vec!["analyst".to_string(), "bot".to_string()]
        );
        let ws = Workspace::load(d).unwrap();
        assert_eq!(
            ws.agents
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>(),
            ["claude-code", "claude-code-k3x9"],
            "a session started for claude-code; an ended session stays on the record"
        );
        assert!(forget_never_connected(d).unwrap().is_empty(), "once");
    }
}
