//! A team on its own machine (a Fly Machine): one machine for each team.
//! `dolton-agent team` starts it: the folder of the team in `<data>/<team>` (made on
//! the first start), and the public port that answers the passes of the gateway only.
//!
//! What changes for the people and the agents of a hosted team is said
//! here once: the address people open, and that an agent works from its own
//! computer (no workspace folder of this machine, no browser here, no
//! program of the agent that runs here). The texts and the tools that the
//! agents read ask `get()`.

use anyhow::{bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The team of this machine.
#[derive(Clone, Debug)]
pub struct Hosted {
    /// The team's id: the workspace id in the passes of the gateway.
    pub team: String,
    /// The address people open, with no slash at the end
    /// (`https://dolton.example.com`). Empty: not known to this machine.
    pub url: String,
    /// Where this machine tells the gateway that work waits for an agent,
    /// so that the gateway can wake it; none: it does not tell.
    pub work: Option<WorkDoor>,
}

/// The gateway's address for reports of work (`DOLTON_GATEWAY_URL`) and the
/// team's work secret (`DOLTON_WORK_SECRET`, of `dolton-gateway team secret`).
#[derive(Clone)]
pub struct WorkDoor {
    pub url: String,
    pub secret: String,
}

impl std::fmt::Debug for WorkDoor {
    // never the secret
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkDoor")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// How often work that still waits is told to the gateway again.
pub const REPORT_AGAIN: std::time::Duration = std::time::Duration::from_secs(60);

fn last_reports() -> &'static std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>
{
    static LAST: OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> =
        OnceLock::new();
    LAST.get_or_init(Default::default)
}

/// Whether the work that waits for `agent` is due to be told again.
pub fn again_due(agent: &str) -> bool {
    last_reports()
        .lock()
        .unwrap()
        .get(agent)
        .is_none_or(|at| at.elapsed() >= REPORT_AGAIN)
}

/// The work of `agent` was told now.
pub fn reported(agent: &str) {
    last_reports()
        .lock()
        .unwrap()
        .insert(agent.to_string(), std::time::Instant::now());
}

/// Tell the gateway that new work waits for these agents
/// (`[{name, count, waiting}]`): a push, in a thread of its own, not waited
/// for. The gateway decides whether it wakes one; a failed push is logged
/// with no secret.
pub fn report_work(agents: Vec<serde_json::Value>) {
    let Some(h) = get() else { return };
    let Some(door) = h.work.clone() else { return };
    if agents.is_empty() {
        return;
    }
    let team = h.team.clone();
    std::thread::spawn(move || {
        let names: Vec<String> = agents
            .iter()
            .filter_map(|a| a["name"].as_str().map(str::to_string))
            .collect();
        let r = ureq::post(&format!("{}/_frame/work", door.url))
            .timeout(std::time::Duration::from_secs(10))
            .set("Authorization", &format!("Bearer {}", door.secret))
            .send_json(json!({"team": team, "agents": agents}));
        match r {
            Ok(_) => tracing::info!(agents = ?names, "told the gateway that work waits"),
            Err(ureq::Error::Status(code, _)) => {
                tracing::warn!(agents = ?names, "the gateway refused the report of work ({code})")
            }
            Err(e) => {
                tracing::warn!(agents = ?names, "the report of work did not reach the gateway: {}", e.kind())
            }
        }
    });
}

static HOSTED: OnceLock<Hosted> = OnceLock::new();

/// This process serves a hosted team: set once, at the start of `team`.
pub fn set(h: Hosted) {
    let _ = HOSTED.set(h);
}

/// The team of this machine, when this process serves one.
pub fn get() -> Option<&'static Hosted> {
    HOSTED.get()
}

/// The team id: the characters of an actor id, as the passes name it.
pub fn check_team(team: &str) -> Result<()> {
    let ok = (1..=40).contains(&team.len())
        && team
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !team.starts_with('-');
    if !ok {
        bail!("the team id {team:?} must be 1 to 40 of a-z, 0-9 and '-', and not start with '-'");
    }
    Ok(())
}

/// The workspace folder of `team` under `data`, with its `workspace.json`:
/// made on the first start with the team's name and its owner (the person
/// whom an agent's question with no addressee goes to). A workspace that
/// exists stays as it is.
pub fn prepare(data: &Path, team: &str, owner: &str, name: &str) -> Result<PathBuf> {
    check_team(team)?;
    let dir = data.join(team);
    let file = dir.join("workspace.json");
    if file.exists() {
        return Ok(dir);
    }
    crate::workspace::check_person_id(owner)
        .context("the owner of a new team (--owner, DOLTON_OWNER)")?;
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let name = if name.trim().is_empty() {
        team
    } else {
        name.trim()
    };
    let body = json!({"name": name, "person": owner, "agents": [], "tabs": []});
    std::fs::write(&file, serde_json::to_string_pretty(&body)? + "\n")
        .with_context(|| format!("writing {}", file.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_team_gets_its_workspace_once_and_a_bad_id_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = prepare(tmp.path(), "acme", "yara", "Acme Inc").unwrap();
        let ws: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("workspace.json")).unwrap()).unwrap();
        assert_eq!(
            (ws["name"].as_str(), ws["person"].as_str()),
            (Some("Acme Inc"), Some("yara"))
        );
        // a second start keeps the workspace as the team left it
        std::fs::write(
            dir.join("workspace.json"),
            r#"{"name": "Acme", "person": "yara", "agents": [], "tabs": []}"#,
        )
        .unwrap();
        prepare(tmp.path(), "acme", "someone-else", "").unwrap();
        assert!(std::fs::read_to_string(dir.join("workspace.json"))
            .unwrap()
            .contains("\"Acme\""));
        assert!(prepare(tmp.path(), "Acme", "yara", "").is_err());
        assert!(prepare(tmp.path(), "../etc", "yara", "").is_err());
        assert!(
            prepare(tmp.path(), "globex", "no one", "").is_err(),
            "a new team needs an owner id"
        );
    }
}
