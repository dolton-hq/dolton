//! The HTTP interface of a team's service: what the person's Dolton app reads and writes
//! (the agents and their conversations, the claims, the connected applications, the
//! context, the repositories), what a session of an agent calls behind its tools, and
//! `/mcp` for the agents. Each write of the team edits `workspace.json`. The sessions of
//! the agents that are connected now say so (`POST /api/sessions`, a heartbeat); this is
//! kept in memory only.

use crate::trash::{Trash, Who};
use crate::workspace::{Agent, Tab, Workspace};
use anyhow::{anyhow, bail, Context, Result};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone)]
pub struct Http {
    /// The workspace folder.
    pub dir: PathBuf,
    /// The record of the team and its trash, which holds the lock of the file: one
    /// writer at a time.
    pub trash: Trash,
    /// The inbox of the agents: the conversations that wait for each agent
    /// (`crate::inbox`).
    pub inbox: crate::inbox::Inbox,
    /// The sessions of agents that are connected now, in memory only.
    pub sessions: Sessions,
    /// The sessions of the MCP server over HTTP (`/mcp`).
    pub mcp: crate::mcp_http::Sessions,
    /// The calls of agents that the person's Dolton app runs (the read of a page), and
    /// what the agents did in the applications.
    pub connector: crate::connector::Relay,
    /// The sign-ins to connected products that this machine keeps (`crate::signin`);
    /// none when its folder cannot be made.
    pub signins: Option<crate::signin::Signins>,
    /// The team's key for the passes of its hosted apps, and their doors (`door`).
    pub doors: Option<crate::door::Doors>,
    /// One writer at a time for the cards of the agents (`crate::talk`).
    pub cards: Arc<std::sync::Mutex<()>>,
    /// The drive of the team: its files, with a version and a history for each (`crate::drive`).
    pub drive: crate::drive::Drive,
}

/// How long a connected session stays listed after its last heartbeat.
pub const SESSION_TTL: std::time::Duration = std::time::Duration::from_secs(30);

/// One connected session of an agent's program, as its heartbeat says it.
#[derive(Clone, Debug, Default)]
pub struct Connected {
    /// The agent id of the session: a stable name, or one of its own,
    /// `<program>-<4 characters of the session id>`.
    pub agent: String,
    /// The name people read: "Claude Code".
    pub display: String,
    /// The agent's program, in words: "Claude Code".
    pub program: String,
    /// When the session started (RFC 3339): what it says, else its first heartbeat.
    pub since: String,
    /// What it does now, as it says it: `connected`, `working` or `waiting` (for a
    /// message).
    pub state: String,
    /// The agent is this one session (it has no name of its own): `claude-code-k3x9`.
    pub one_session: bool,
    seen: Option<std::time::Instant>,
}

/// The sessions that are connected to the workspace now: a light presence,
/// written to no file. An MCP session says it is connected once it opened
/// the workspace (`mcp::Session::mark_open`), and again each 10 seconds; a
/// session not heard of for `ttl` is gone.
#[derive(Clone)]
pub struct Sessions {
    inner: Arc<std::sync::Mutex<std::collections::HashMap<String, Connected>>>,
    pub ttl: std::time::Duration,
}

impl Default for Sessions {
    fn default() -> Sessions {
        Sessions::with_ttl(SESSION_TTL)
    }
}

impl Sessions {
    pub fn with_ttl(ttl: std::time::Duration) -> Sessions {
        Sessions {
            inner: Arc::default(),
            ttl,
        }
    }

    /// A heartbeat with the whole presence. A field the beat leaves empty
    /// keeps what an earlier beat said; `since` stays the first one.
    pub fn beat_with(&self, session: &str, c: Connected) {
        let mut m = self.inner.lock().unwrap();
        let now = std::time::Instant::now();
        let e = m.entry(session.to_string()).or_insert_with(|| Connected {
            since: dolton_core::collab::now_rfc3339(),
            ..Default::default()
        });
        e.agent = c.agent;
        e.program = c.program;
        if !c.display.is_empty() {
            e.display = c.display;
        }
        if !c.since.is_empty() && e.seen.is_none() {
            e.since = c.since;
        }
        e.one_session = c.one_session;
        // the state is said again in each beat: a beat with none clears it
        e.state = c.state;
        e.seen = Some(now);
    }

    /// The session ended. True when it was listed.
    pub fn end(&self, session: &str) -> bool {
        self.inner.lock().unwrap().remove(session).is_some()
    }

    /// The sessions heard of in the last `ttl`, the first connected first.
    /// The others are dropped.
    pub fn list(&self) -> Vec<(String, Connected)> {
        let mut m = self.inner.lock().unwrap();
        let ttl = self.ttl;
        m.retain(|_, c| c.seen.is_some_and(|s| s.elapsed() < ttl));
        let mut v: Vec<(String, Connected)> =
            m.iter().map(|(k, c)| (k.clone(), c.clone())).collect();
        v.sort_by(|a, b| a.1.since.cmp(&b.1.since).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Take out the sessions not heard of in the last `ttl` (a program that
    /// stopped with no end): the service ends them as at a normal end.
    pub fn take_expired(&self) -> Vec<(String, Connected)> {
        let mut m = self.inner.lock().unwrap();
        let ttl = self.ttl;
        let gone: Vec<String> = m
            .iter()
            .filter(|(_, c)| !c.seen.is_some_and(|s| s.elapsed() < ttl))
            .map(|(k, _)| k.clone())
            .collect();
        gone.into_iter()
            .filter_map(|k| m.remove(&k).map(|c| (k, c)))
            .collect()
    }
}
impl Http {
    pub fn new(dir: &Path) -> Http {
        Http {
            dir: dir.to_path_buf(),
            trash: Trash::new(dir),
            inbox: crate::inbox::Inbox::new(dir),
            sessions: Sessions::default(),
            mcp: Default::default(),
            connector: crate::connector::Relay::kept(dir),
            drive: crate::drive::Drive::new(dir),
            signins: crate::signin::Signins::open(dir)
                .map_err(|e| tracing::warn!("no sign-ins to connected products: {e:#}"))
                .ok(),
            // a team on a person's computer may reach an app on that computer
            doors: crate::door::Doors::with(dir, crate::hosted::get().is_none())
                .map_err(|e| tracing::warn!("no passes for hosted apps: {e:#}"))
                .ok(),
            cards: Arc::default(),
        }
    }

    pub(crate) fn load(&self) -> Result<Workspace> {
        Workspace::load(&self.dir)
    }

    /// Write the team back, checked, in one move.
    pub(crate) fn save(&self, ws: &Workspace) -> Result<()> {
        ws.save()
    }

    /// Add an application of the team: a product's MCP server (`connector`), or a website
    /// (`web`, with `repo` for the code of an app that the team built). A title that an
    /// application has already gets the first free number: "Customers (2)".
    pub fn add_tab(&self, req: &NewTab) -> Result<Tab> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let has = |c: &str| {
            ws.tabs
                .iter()
                .any(|x| x.title.trim().eq_ignore_ascii_case(c))
        };
        let asked = req.title.trim();
        let mut title = asked.to_string();
        let mut n = 2;
        while has(&title) {
            title = format!("{asked} ({n})");
            n += 1;
        }
        let n = ws
            .tabs
            .iter()
            .filter_map(|t| t.id.strip_prefix('t')?.parse::<u64>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        let given = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|w| !w.is_empty())
                .map(str::to_string)
        };
        let connector = match given(&req.connector) {
            Some(w) => crate::connector::address(&w)?,
            None => String::new(),
        };
        let web = match given(&req.web) {
            Some(_) if !connector.is_empty() => {
                bail!("an application is a connected product or a website, not both")
            }
            Some(w) => crate::connector::web_address(&w)?,
            None => String::new(),
        };
        if req.hosted && !(connector.is_empty() && web.is_empty()) {
            bail!("an application that lives in the workspace has no address of its own");
        }
        if !req.hosted && connector.is_empty() && web.is_empty() {
            bail!("an application has the address of a product's MCP server or of a website");
        }
        // the code of an app that the team built and hosts somewhere else
        let repo = match given(&req.repo) {
            Some(_) if web.is_empty() => {
                bail!("an app with a repository needs the address where it runs (web)")
            }
            Some(r) => crate::connector::repo_address(&r)?,
            None => String::new(),
        };
        let tab = Tab {
            id: format!("t{n}"),
            title,
            folder: String::new(),
            // only a website can be imported as an app by its link
            app: req.app && !web.is_empty(),
            hosted: req.hosted,
            off: Vec::new(),
            read: Vec::new(),
            new_agents: String::new(),
            daily: 0,
            by_agent: String::new(),
            mcp: String::new(),
            mcp_named: String::new(),
            connector,
            web,
            repo,
            rest: Default::default(),
        };
        ws.tabs.push(tab.clone());
        self.save(&ws)?;
        Ok(tab)
    }

    /// One change of one tab of the team file.
    pub fn change_tab(&self, id: &str, change: impl FnOnce(&mut Tab) -> Result<()>) -> Result<Tab> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let tab = ws
            .tabs
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or_else(|| anyhow!("no tab {id:?}"))?;
        change(tab)?;
        let tab = tab.clone();
        self.save(&ws)?;
        Ok(tab)
    }

    pub fn remove_tab(&self, id: &str) -> Result<Tab> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let i = ws
            .tabs
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| anyhow!("no tab {id:?}"))?;
        let tab = ws.tabs.remove(i);
        self.save(&ws)?;
        Ok(tab)
    }

    /// The session of a one-session agent ended: the roster says so, and its
    /// comments go back to any agent.
    pub fn end_session_agent(&self, agent: &str, session: &str) -> Result<bool> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let Some(a) = ws
            .agents
            .iter_mut()
            .find(|a| a.name == agent && a.session.as_deref() == Some(session))
        else {
            return Ok(false);
        };
        if a.ended.is_some() {
            return Ok(false);
        }
        a.ended = Some(dolton_core::collab::now_rfc3339());
        self.save(&ws)?;
        Ok(true)
    }

    /// A session that the service ended for no heartbeat beats again: its
    /// roster entry is not ended any more.
    pub fn revive_session_agent(&self, agent: &str, session: &str) -> Result<bool> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let Some(a) = ws.agents.iter_mut().find(|a| {
            a.name == agent && a.session.as_deref() == Some(session) && a.ended.is_some()
        }) else {
            return Ok(false);
        };
        a.ended = None;
        self.save(&ws)?;
        Ok(true)
    }

    /// The person brings a repository into the team: by its GitHub link, `owner/name`, or
    /// a plain name. The code stays where it is.
    pub fn add_repo(
        &self,
        words: &str,
        project: &str,
        who: &Who,
    ) -> Result<crate::workspace::Repo> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let Some((name, url)) = crate::workspace::repo_of(words) else {
            bail!("Give the repository: its GitHub link, or owner/name.");
        };
        if ws.repos.iter().any(|r| r.name.eq_ignore_ascii_case(&name)) {
            bail!("The repository {name} is in the team already.");
        }
        // a project is a repository: with no project named, the repository starts one, with
        // its own name ("acme/shop" is the project "shop")
        let project = match project.trim() {
            "" => name.rsplit('/').next().unwrap_or(&name).to_string(),
            p => p.to_string(),
        };
        let folder = match ws
            .project_names()
            .into_iter()
            .find(|p| p.eq_ignore_ascii_case(&project))
        {
            Some(p) => p,
            None => {
                let p: String = project.chars().take(40).collect();
                ws.projects.push(p.clone());
                p
            }
        };
        // an id is never used again: the work of a removed repository keeps its name
        let n = ws
            .repos
            .iter()
            .filter_map(|r| r.id.trim_start_matches('r').parse::<usize>().ok())
            .max()
            .unwrap_or(0)
            .max(self.repos_made());
        let repo = crate::workspace::Repo {
            id: format!("r{}", n + 1),
            name,
            url,
            folder,
            added_by: who.actor.clone(),
            at: dolton_core::collab::now_rfc3339(),
        };
        ws.repos.push(repo.clone());
        self.save(&ws)?;
        let _ = self.trash.record(
            json!({"op": "repo_added", "by": who.actor, "by_agent": who.agent, "repo": repo.name}),
        );
        Ok(repo)
    }

    /// How many repositories the team ever had, from the record: the next id is after it.
    fn repos_made(&self) -> usize {
        std::fs::read_to_string(self.dir.join(".dolton-agent/repos-made"))
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0)
    }

    /// The person takes a repository out of the team's list. Its code is not touched.
    pub fn remove_repo(&self, id: &str, who: &Who) -> Result<()> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let Some(at) = ws.repos.iter().position(|r| r.id == id.trim()) else {
            bail!("no repository {id:?} in the team");
        };
        let gone = ws.repos.remove(at);
        let made = gone
            .id
            .trim_start_matches('r')
            .parse::<usize>()
            .unwrap_or(0);
        let path = self.dir.join(".dolton-agent/repos-made");
        if made > self.repos_made() {
            let _ = std::fs::create_dir_all(path.parent().unwrap());
            let _ = std::fs::write(&path, made.to_string());
        }
        self.save(&ws)?;
        let _ = self
            .trash
            .record(json!({"op": "repo_removed", "by": who.actor, "by_agent": who.agent, "repo": gone.name}));
        Ok(())
    }

    /// The person takes a project away. Only a project with no app: an app
    /// is moved to another project, or to the trash, first.
    pub fn remove_project(&self, name: &str) -> Result<Vec<String>> {
        let _guard = self.trash.lock.lock().unwrap();
        let name = name.trim();
        let mut ws = self.load()?;
        if !ws
            .project_names()
            .iter()
            .any(|p| p.eq_ignore_ascii_case(name))
        {
            bail!("There is no project {name:?}.");
        }
        ws.projects.retain(|p| !p.eq_ignore_ascii_case(name));
        // an application of the project stays in the team, with no project
        for t in &mut ws.tabs {
            if t.folder.trim().eq_ignore_ascii_case(name) {
                t.folder.clear();
            }
        }
        // a project is a repository: its repository leaves the team with it (the code is
        // not touched, and the conversations about it stay as they are)
        ws.repos.retain(|r| !r.folder.eq_ignore_ascii_case(name));
        // its agents and the apps that it also showed go with it
        ws.tidy_spaces();
        self.save(&ws)?;
        Ok(ws.project_names())
    }

    /// The program of an agent of the roster is `program`: the door said so. Nothing
    /// changes for an agent that is not in the roster yet (it joins with this program).
    pub fn program_is(&self, name: &str, program: &str) -> Result<()> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        match ws.agents.iter_mut().find(|a| a.name == name) {
            Some(a) if a.program.as_deref() != Some(program) => {
                a.program = Some(program.to_string());
                self.save(&ws)
            }
            _ => Ok(()),
        }
    }

    /// The person that an agent works for, as the gateway said it. The person is noted
    /// as one of the people of the team, so that a question can wait for them.
    pub fn person_is(&self, name: &str, id: &str, display: &str) -> Result<()> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let mut changed = ws.add_member(id, display);
        if let Some(a) = ws.agents.iter_mut().find(|a| a.name == name) {
            let display = Some(display.to_string()).filter(|d| !d.trim().is_empty());
            if a.person.as_deref() != Some(id) || a.person_name != display {
                a.person = Some(id.to_string());
                a.person_name = display;
                changed = true;
            }
        }
        if changed {
            self.save(&ws)?;
        }
        Ok(())
    }

    pub fn add_agent(&self, req: &NewAgent) -> Result<Agent> {
        let _guard = self.trash.lock.lock().unwrap();
        let mut ws = self.load()?;
        let name = req.name.trim();
        // the rule of a session's start: an agent of the roster can connect
        crate::mcp::check_name(name, &ws.person())?;
        let given = |v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(str::to_string)
        };
        if let Some(a) = ws.agents.iter_mut().find(|a| a.name == name) {
            // a named agent whose sessions ended connects again: it is back
            let back = a.ended.is_some()
                && a.session.is_none()
                && given(&req.session).is_none()
                && given(&req.started).is_some();
            // a role that the roster does not say yet: it keeps the role and the name
            let role = req.role.trim();
            let new_role = !role.is_empty() && a.role != role && a.session.is_none();
            if back || new_role {
                if back {
                    a.ended = None;
                    a.started = given(&req.started);
                    a.program = given(&req.program).or(a.program.take());
                }
                if new_role {
                    a.role = role.to_string();
                    a.display_name = given(&req.display_name).or(a.display_name.take());
                }
                let changed = a.clone();
                self.save(&ws)?;
                return Ok(changed);
            }
            bail!("there is an agent {name:?} already");
        }
        let agent = Agent {
            display_name: given(&req.display_name),
            program: given(&req.program),
            started: given(&req.started),
            session: given(&req.session),
            ..Agent::named(name, req.role.trim())
        };
        // a new agent starts in each connected product at the level of a new agent
        for tab in ws
            .tabs
            .iter_mut()
            .filter(|t| crate::applications::kind_of(t) == Some(crate::applications::Kind::Mcp))
        {
            tab.start(&agent.name);
        }
        ws.agents.push(agent.clone());
        self.save(&ws)?;
        Ok(agent)
    }
}

/// A new application of the team.
#[derive(Debug, Default)]
pub struct NewTab {
    pub title: String,
    /// The address of a product's MCP server.
    pub connector: Option<String>,
    /// The address of a website.
    pub web: Option<String>,
    /// With `web`: the repository of an app that the team built and hosts there.
    pub repo: Option<String>,
    /// With `web`: the person imports the page as an app of the team, by its link alone.
    pub app: bool,
    /// An application that lives in the workspace: it has no address of its own.
    pub hosted: bool,
}

/// A new agent of the roster: its name (the actor id), its role, and the
/// name people read. The agent itself connects from outside.
#[derive(Debug, Default, Deserialize)]
pub struct NewAgent {
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default, rename = "displayName")]
    pub display_name: Option<String>,
    /// For a session that connects: its program ("Claude Code"), its
    /// folder, when it started, and for an agent of one session its session id.
    #[serde(default)]
    pub program: Option<String>,
    #[serde(default)]
    pub started: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
}

fn bad(e: anyhow::Error) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error": format!("{e:#}")})),
    )
        .into_response()
}

/// Run `f` off the threads that answer: a write of `workspace.json` waits for the lock
/// of the file, and a call of a product waits for the product. The two threads that
/// answer stay free, for the person's app and for the `GET /api/workspace` by which a
/// session finds the service.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| anyhow!("the request stopped: {e}"))?
}

/// `GET /api/workspace`: the team as its file says it, for the person's Dolton app and
/// for a session that looks for the service of a folder.
/// `POST /api/workspace/name` `{"name"}`: the person at this computer gives the team a new
/// name. A hosted team has its name from its door, so this is for a team on a computer.
async fn post_workspace_name(
    State(h): State<Http>,
    pass: Pass,
    Json(body): Json<Value>,
) -> Response {
    if pass.is_some() || crate::hosted::get().is_some() {
        return bad(anyhow::anyhow!(
            "the name of a hosted team is changed through its gateway: Settings on the page of the workspace"
        ));
    }
    let name = body["name"]
        .as_str()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let run = blocking(move || {
        if name.is_empty() || name.chars().count() > 80 {
            bail!("A workspace's name is 1 to 80 characters.");
        }
        let _guard = h.trash.lock.lock().unwrap();
        let mut ws = h.load()?;
        ws.name = name.clone();
        h.save(&ws)?;
        Ok(json!({"name": name}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// The service proves that it works with its own data: the file of the workspace reads,
/// the history of the drive reads, the newest file comes back from its kept version as
/// it was written, the disk takes a write, and the conversations read. A deploy asks this
/// of each workspace before it goes on to the next one (`scripts/team-machine.sh`).
pub fn check(h: &Http) -> Value {
    let mut steps: Vec<Value> = Vec::new();
    let mut step = |what: &str, said: Result<String>| {
        steps.push(match said {
            Ok(words) => json!({"what": what, "ok": true, "said": words}),
            Err(e) => json!({"what": what, "ok": false, "said": format!("{e:#}")}),
        });
    };
    step(
        "the file of the workspace",
        h.load()
            .map(|ws| format!("{} agents, {} applications", ws.agents.len(), ws.tabs.len())),
    );
    let history = h.drive.history(None);
    step(
        "the history of the drive",
        Ok(format!("{} changes", history.len())),
    );
    // the newest file that is there now: its content comes back from the kept versions
    let mut last: HashMap<&str, &crate::drive::Change> = HashMap::new();
    for c in &history {
        last.insert(c.path.as_str(), c);
    }
    let blobs = h.dir.join(".dolton-agent/drive/blobs");
    step(
        "the kept version of the newest file",
        match last
            .values()
            .filter(|c| !c.hash.is_empty())
            .max_by_key(|c| c.at)
        {
            None => Ok("no file yet".to_string()),
            Some(c) => crate::kept::get(&blobs, &c.hash).and_then(|bytes| {
                if crate::kept::hash_of(&bytes) != c.hash {
                    bail!("{} came back with other bytes than were written", c.path);
                }
                Ok(format!("{} bytes of {}", bytes.len(), c.path))
            }),
        },
    );
    step(
        "a write to the disk",
        (|| {
            let dir = h.dir.join(".dolton-agent/check");
            let bytes = format!("check {}\n", crate::journal::now_ms())
                .repeat(200)
                .into_bytes();
            let hash = crate::kept::hash_of(&bytes);
            crate::kept::put(&dir, &hash, &bytes, None, false)?;
            let back = crate::kept::get(&dir, &hash)?;
            std::fs::remove_dir_all(&dir)?;
            if back != bytes {
                bail!("the bytes that were read are not the bytes that were written");
            }
            Ok("written, read back, removed".to_string())
        })(),
    );
    step(
        "the conversations",
        Ok(format!("{} conversations", h.inbox.asks.threads().len())),
    );
    let ok = steps.iter().all(|s| s["ok"] == true);
    json!({"ok": ok, "version": env!("CARGO_PKG_VERSION"), "steps": steps})
}

/// `GET /api/check`: `check`, with 200 when each step is well and 500 when one is not.
async fn get_check(State(h): State<Http>) -> Response {
    match blocking(move || Ok(check(&h))).await {
        Ok(v) if v["ok"] == true => Json(v).into_response(),
        Ok(v) => (StatusCode::INTERNAL_SERVER_ERROR, Json(v)).into_response(),
        Err(e) => bad(e),
    }
}

/// The messages between agents that are older than the workspace keeps them leave it for
/// good (`Drive::forget_messages`), and the news that carried their words loses the words
/// (`Asks::forget`). The service runs this at its start and each hour.
pub fn forget_old_messages(h: &Http) -> Result<Value> {
    forget_messages_at(h, crate::journal::now_ms())
}

/// `forget_old_messages` as at the time `now` (a test names a later day).
pub fn forget_messages_at(h: &Http, now: i64) -> Result<Value> {
    let days = h.load()?.messages.days;
    let gone = h.drive.forget_messages(days, now)?;
    if !gone.threads.is_empty() {
        h.inbox
            .asks
            .forget(
                &gone.threads,
                &format!("(a message that Dolton removed after {days} days)"),
            )
            .map_err(anyhow::Error::msg)?;
        h.inbox.refresh();
    }
    if gone.messages > 0 {
        crate::record::note(
            &h.dir,
            "Dolton",
            "removed",
            "Messages",
            &format!(
                "removed {} messages that were older than {days} days",
                gone.messages
            ),
            true,
            "",
        );
        tracing::info!(
            messages = gone.messages,
            bytes = gone.freed,
            "old messages removed"
        );
    }
    Ok(json!({"days": days, "removed": gone.messages}))
}

/// `GET /api/workspace/messages?days=7`: how long the workspace keeps the messages between
/// agents (`days`, 0 is for ever), and how many messages a change to the days of the
/// question would remove (`would_remove`).
async fn get_workspace_messages(
    State(h): State<Http>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let run = blocking(move || {
        let days = h.load()?.messages.days;
        let asked = q
            .get("days")
            .and_then(|d| d.parse::<u64>().ok())
            .unwrap_or(days);
        Ok(
            json!({"days": days, "would_remove": h.drive.old_messages(asked, crate::journal::now_ms())}),
        )
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/workspace/messages` `{"days": 30}`: a person sets how long the messages
/// between agents are kept (0: for ever). The older ones are removed at once, for good.
/// In a hosted team only an owner sets it.
async fn post_workspace_messages(
    State(h): State<Http>,
    pass: Pass,
    Json(body): Json<Value>,
) -> Response {
    let run = blocking(move || {
        if pass
            .as_ref()
            .is_some_and(|w| w.0.kind != "person" || w.0.role == "member")
        {
            bail!("Only an owner of the workspace sets how long messages are kept.");
        }
        let Some(days) = body["days"]
            .as_u64()
            .filter(|d| *d <= crate::workspace::MESSAGE_DAYS_MOST)
        else {
            bail!(
                "Give days: 0 (for ever) to {}.",
                crate::workspace::MESSAGE_DAYS_MOST
            );
        };
        {
            let _guard = h.trash.lock.lock().unwrap();
            let mut ws = h.load()?;
            ws.messages.days = days;
            h.save(&ws)?;
        }
        forget_old_messages(&h)
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/workspace/updates` `{"look": false}`: a person sets if the workspace looks
/// for a new version of Dolton (one question a day to GitHub). Only for a workspace on a
/// computer: the person who runs the server of a team takes a new version there.
async fn post_workspace_updates(State(h): State<Http>, Json(body): Json<Value>) -> Response {
    let run = blocking(move || {
        if crate::hosted::get().is_some() {
            bail!("The person who runs the server of this team takes a new version there.");
        }
        let Some(look) = body["look"].as_bool() else {
            bail!("Give look: true or false.");
        };
        {
            let _guard = h.trash.lock.lock().unwrap();
            let mut ws = h.load()?;
            ws.updates.look = look;
            h.save(&ws)?;
        }
        if look {
            crate::update::look(&h.dir);
        }
        Ok(json!({"look": look, "latest": crate::update::found(&h.dir)}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

async fn get_workspace(State(h): State<Http>, who: Pass) -> Response {
    let viewer = person_of(&h, who.as_ref().map(|w| &w.0));
    match h.load() {
        Ok(ws) => {
            let mut v = serde_json::to_value(&ws).unwrap_or(Value::Null);
            // every project, also one that a folder of an application names
            v["projects"] = json!(ws.project_names());
            if let Some(team) = crate::hosted::get() {
                // a team on its own machine: no folder of this machine means anything to
                // the people and agents who come in from their own computers
                v["hosted"] = json!({"team": team.team, "url": team.url, "mcp": if team.url.is_empty() { String::new() } else { format!("{}/mcp", team.url) }});
            } else {
                // a session finds the service of its folder by this (`mcp::service_url`)
                v["dir"] = json!(h.dir.display().to_string());
                // the version of this program, and a newer release when one is out
                v["version"] = json!(crate::update::current());
                v["updates"] =
                    json!({"look": ws.updates.look, "latest": crate::update::found(&h.dir)});
            }
            // the person who reads (a teammate, through the public port), and the owner:
            // whom an agent's question with no addressee goes to
            v["person"] = json!(viewer.id);
            v["personName"] = json!(viewer.display);
            v["owner"] = json!(ws.person());
            Json(v).into_response()
        }
        Err(e) => bad(e),
    }
}

async fn post_agent(State(h): State<Http>, Json(req): Json<NewAgent>) -> Response {
    match blocking(move || h.add_agent(&req)).await {
        Ok(a) => (StatusCode::CREATED, Json(a)).into_response(),
        Err(e) => bad(e),
    }
}

/// A refusal: 404 when the thing named is not there, else 400.
fn refused(e: anyhow::Error) -> Response {
    let text = format!("{e:#}");
    let missing = ["no agent", "no tab", "no application"]
        .iter()
        .any(|w| text.contains(w));
    let code = if missing {
        StatusCode::NOT_FOUND
    } else {
        StatusCode::BAD_REQUEST
    };
    (code, Json(json!({"error": text}))).into_response()
}

/// The person a request acts for: through the public port, the person of the gateway's
/// pass (each teammate under their own id); on this computer's own port, the person of
/// the team.
pub fn person_of(h: &Http, who: Option<&crate::pass::Who>) -> Person {
    match who {
        Some(w) if w.kind == "person" => Person {
            id: w.name.clone(),
            display: w.display.clone(),
        },
        _ => {
            let id = h
                .load()
                .map(|w| w.person())
                .unwrap_or_else(|_| "person".into());
            Person {
                display: crate::workspace::person_name_here().unwrap_or_else(|| id.clone()),
                id,
            }
        }
    }
}

/// A person of the workspace, as a request names them.
#[derive(Clone, Debug)]
pub struct Person {
    pub id: String,
    /// The name people read.
    pub display: String,
}

type Pass = Option<axum::extract::Extension<crate::pass::Who>>;

/// A change of the whole team (an application taken out, its rules, the level of the agents
/// that join later): an owner makes it, and the person of a team on this computer. A
/// member of a hosted team does not.
fn owner_only(pass: &Pass, what: &str) -> Result<()> {
    if pass
        .as_ref()
        .is_some_and(|w| w.0.kind == "person" && w.0.role == "member")
    {
        bail!("Only an owner of the workspace {what}.");
    }
    Ok(())
}

/// `keeps`, for an agent that must be in the roster: a member names no agent that is not
/// there yet, so a level set now cannot wait for another person's agent.
fn keeps_known(h: &Http, pass: &Pass, agent: &str) -> Result<()> {
    if pass
        .as_ref()
        .is_some_and(|w| w.0.kind == "person" && w.0.role == "member")
    {
        h.load()?.agent(agent)?;
    }
    keeps(h, pass, agent)
}

/// A member of a hosted team (the gateway's pass says `member`) changes only an agent of
/// their own. An owner, and the person of a team on this computer, change each agent.
fn keeps(h: &Http, pass: &Pass, agent: &str) -> Result<()> {
    let Some(w) = pass
        .as_ref()
        .map(|w| &w.0)
        .filter(|w| w.kind == "person" && w.role == "member")
    else {
        return Ok(());
    };
    match h.load()?.agents.iter().find(|a| a.name == agent) {
        Some(a) if a.person.as_deref() != Some(w.name.as_str()) => {
            bail!("This agent is of another person of the workspace.")
        }
        _ => Ok(()),
    }
}

fn person(h: &Http, who: &Pass) -> Who {
    Who::person(&person_of(h, who.as_ref().map(|w| &w.0)).id)
}

impl Http {
    /// While the service runs: each connected product whose feed a person
    /// turned on is asked for what is new, every few minutes.
    pub fn follow_feeds(&self) {
        let h = self.clone();
        let _ = std::thread::Builder::new()
            .name("feeds".into())
            .spawn(move || {
                // soon after the start: a team's machine that slept has news to get
                std::thread::sleep(std::time::Duration::from_secs(20));
                loop {
                    h.refresh_feeds(crate::feed::EVERY / 2);
                    std::thread::sleep(crate::feed::EVERY);
                }
            });
    }

    /// Asks the connected products whose feed is on and whose news are older
    /// than `older_than`. Gives how many events came.
    pub fn refresh_feeds(&self, older_than: std::time::Duration) -> usize {
        let (Ok(ws), Some(signins)) = (self.load(), self.signins.clone()) else {
            return 0;
        };
        let tabs: Vec<(String, String)> = ws
            .tabs
            .iter()
            .filter(|t| !t.connector.is_empty())
            .map(|t| (t.id.clone(), t.title.clone()))
            .collect();
        crate::feed::refresh(&signins, &self.dir, &tabs, older_than)
    }
}

async fn delete_agent(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(name): UrlPath<String>,
) -> Response {
    if let Err(e) = keeps(&h, &pass, &name) {
        return refused(e);
    }
    let who = person(&h, &pass);
    match tokio::task::spawn_blocking(move || h.trash.remove_agent(&name, &who)).await {
        Ok(Ok((entry, record))) => Json(json!({"entry": entry, "record": record})).into_response(),
        Ok(Err(e)) => refused(e),
        Err(e) => bad(anyhow!("the removal stopped: {e}")),
    }
}

/// One call of an agent in an application of the team, behind its tools `app_tools`
/// and `app_call`.
async fn post_connector_call(
    State(h): State<Http>,
    pass: Pass,
    Json(body): Json<Value>,
) -> Response {
    // a session of the service asks, on this machine; no pass of the door does
    if pass.is_some() {
        return refused(anyhow!(
            "an agent works in an application through its tool app"
        ));
    }
    // with the list of its tools an agent reads the rules of the application
    let (again, asked, lists) = (
        h.clone(),
        body["tab"].as_str().unwrap_or("").trim().to_string(),
        body["op"]["tools"] == true,
    );
    let with_rules = move |mut v: Value| {
        if lists {
            let tab = again.load().ok().and_then(|ws| {
                ws.tabs
                    .into_iter()
                    .find(|t| t.id == asked || t.title.eq_ignore_ascii_case(&asked))
            });
            if let Some(words) = tab.and_then(|t| crate::app_rules::words(&again, &t)) {
                v["rules"] = json!(words);
            }
        }
        v
    };
    match blocking(move || {
        let ws = h.load()?;
        let name = body["tab"].as_str().unwrap_or("").trim().to_string();
        let tab = ws
            .tabs
            .iter()
            .find(|t| t.id == name || t.title.eq_ignore_ascii_case(&name))
            .filter(|t| crate::applications::kind_of(t).is_some())
            .ok_or_else(|| {
                anyhow!("no application {name:?}: your start text lists the applications")
            })?;
        let agent = body["agent"].as_str().unwrap_or("");
        // the level of the agent here, read at each call: a change of the person holds
        // from the next call on. In a connected product an agent that the team does not
        // list has the level of a new agent
        let in_team = crate::applications::kind_of(tab) != Some(crate::applications::Kind::Mcp)
            || ws.agents.iter().any(|a| a.name == agent);
        let level = tab.level(agent, in_team);
        let reads_only = level == "read";
        // a person turned this agent off for the application: nothing of it runs
        if level == "off" {
            bail!(
                "A person turned \"{}\" off for you: you cannot use it. If your work needs it, ask the person.",
                tab.title
            );
        }
        // a connected product: the agent acts under the sign-in of its own person. With
        // none, nothing of the product is known here, its tools and their kinds too
        let is_product =
            crate::applications::kind_of(tab) == Some(crate::applications::Kind::Mcp);
        // (a product that asks for no sign-in is open to each person: `opens`)
        let person = ws.person_of_agent(agent);
        let signed_in = is_product && h.signins.as_ref().is_some_and(|s| s.get(&tab.id, &person).is_some() || opens(&h, s, &tab.id, &person));
        if is_product && !signed_in {
            return Err(no_sign_in(&ws, agent, &tab.title));
        }
        // a rule of the team against this tool: the call is refused with the reason, for
        // each worker (`crate::rules`)
        if let Some(tool) = body["op"]["call"].as_str() {
            if let Some(why) = crate::rules::against(&h.dir, &tab.title, tool) {
                bail!(
                    "Nothing ran: a rule of the team says never {tool} in \"{}\": {why}. The rule is on the page Rules of the team's notes. Only a person changes it.",
                    tab.title
                );
            }
        }
        // a tool that deletes runs only when the agent says that its person said yes
        // (`crate::consent`): the first call is refused in words, and kept
        if let Some(tool) = body["op"]["call"].as_str() {
            let draft_file = tab.hosted
                && tool == "remove_file"
                && body["op"]["arguments"]["part"] == "draft";
            // a tool that a rule makes wait for the person's own yes needs no word of the agent
            if body["op"]["yes"] != true && !draft_file && !crate::app_rules::waits_for_yes(&h, &tab.id, tool) && tool_deletes(&h, tab, agent, tool) {
                let name = person_words(&ws, &ws.person_of_agent(agent));
                let held: Result<Value> = Err(anyhow!(
                    "held: {tool} deletes, and the agent did not say that its person said yes"
                ));
                h.connector.record(
                    &tab.id,
                    agent,
                    &body["op"],
                    &held,
                    std::time::Duration::ZERO,
                    &Default::default(),
                );
                bail!(
                    "Nothing ran: {tool} deletes a thing in \"{title}\", and what is deleted may not come back. Ask {name} first, and say what you will delete. When {name} says yes, call again with person_said_yes true.",
                    title = tab.title
                );
            }
        }
        // the level that a person set for this agent here, and the limit of one day
        if let Some(tool) = body["op"]["call"].as_str() {
            if tab.daily > 0 {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let made = h.connector.calls_since(&tab.id, agent, now - now % 86_400);
                if made >= tab.daily as usize {
                    bail!(
                        "Nothing ran: you made {made} calls in \"{}\" today, and the person set {} for one day. Go on tomorrow, or ask the person.",
                        tab.title, tab.daily
                    );
                }
            }
            if reads_only && !tool_reads(&h, tab, agent, tool) {
                let name = person_words(&ws, &ws.person_of_agent(agent));
                bail!(
                    "Nothing ran: your level in \"{title}\" is Read, and {tool} changes a thing there. Dolton takes a tool as a change unless the product says that it only reads. Only a person changes your level: {name} sets it on the page of \"{title}\" under Applications, at \"Accessible by\". If the work needs it, ask {name}.",
                    title = tab.title
                );
            }
        }
        // the rules of this application, set by a person: what a call of the tool must be
        // like, and no duplicate (`crate::app_rules`)
        if let Some(tool) = body["op"]["call"].as_str() {
            if let Some(why) = crate::app_rules::check(&h, tab, agent, tool, &body["op"]["arguments"], body["op"]["why"].as_str().unwrap_or("")) {
                bail!(why);
            }
        }
        // an application that lives in the workspace: its records and its files are its tools
        if tab.hosted {
            if body["op"]["tools"] == true {
                let list = crate::inapp::tools_of(&h, &tab);
                return Ok(if reads_only {
                    only_reads(list)
                } else {
                    list
                });
            }
            let began = std::time::Instant::now();
            let answer = crate::inapp::call(
                &h,
                &tab.id,
                agent,
                body["op"]["call"].as_str().unwrap_or(""),
                &body["op"]["arguments"],
            );
            h.connector.record(
                &tab.id,
                agent,
                &body["op"],
                &answer,
                began.elapsed(),
                &Default::default(),
            );
            return answer;
        }
        if body["op"]["tools"] == true && reads_only {
            // an agent that only reads sees which tools are not for it
            let list = if tab.web.is_empty() {
                signed_in_call(&h, &tab.id, &tab.title, &ws.person_of_agent(agent), &body["op"])?
                    .ok_or_else(|| no_sign_in(&ws, agent, &tab.title))
            } else {
                web_call(&h, tab, agent, &body["op"])
            };
            return with_lessons(&h, &tab.id, &body["op"], list.map(only_reads));
        }
        if !tab.web.is_empty() {
            return with_lessons(&h, &tab.id, &body["op"], web_call(&h, tab, agent, &body["op"]));
        }
        // a product that a person signed in to for the team: its tools run from here
        let began = std::time::Instant::now();
        // the agent acts under the sign-in of its own person, and of no other person
        let person = ws.person_of_agent(agent);
        let (tool, answer) = match signed_in_run(&h, &tab.id, &tab.title, &person, &body["op"]) {
            Ok(Some(run)) => run,
            Ok(None) => (None, Err(no_sign_in(&ws, agent, &tab.title))),
            Err(e) => (None, Err(e)),
        };
        // the person sees what the agent did: each call on the page of the application, and
        // each act that changes a thing in the conversation that the agent works on
        let about = crate::connector::About {
            reads: tool.as_ref().map(crate::signin::reads_only),
            act: tool.as_ref().map(crate::connector::act_words).unwrap_or_default(),
            thread: thread_of(&h, agent, body["op"]["task"].as_str().unwrap_or("")),
        };
        h.connector.record(&tab.id, agent, &body["op"], &answer, began.elapsed(), &about);
        with_lessons(&h, &tab.id, &body["op"], answer)
    })
    .await
    {
        Ok(v) => Json(with_rules(v)).into_response(),
        Err(e) => refused(e),
    }
}

/// One look for a rule of an application (`crate::app_rules`): a tool that only reads, of a
/// connected product or of an application that lives in the workspace, at the level of
/// the agent and under the sign-in of its person. It is not kept as a deed: the call that
/// the rule checks is the deed.
pub(crate) fn feed_read(
    h: &Http,
    app: &str,
    agent: &str,
    tool: &str,
    args: &Value,
) -> Result<Value> {
    let ws = h.load()?;
    let tab = ws
        .tabs
        .iter()
        .find(|t| t.id == app)
        .ok_or_else(|| anyhow!("the application of the feed is not in the team any more"))?;
    ws.agent(agent)?;
    if tab.level(agent, true) == "off" {
        bail!("A person turned \"{}\" off for {agent}.", tab.title);
    }
    if !tab.hosted && !tab.web.is_empty() {
        bail!("A rule looks in a connected product or in an application that lives in the workspace. \"{}\" is a website.", tab.title);
    }
    // the limit of one day that a person set holds for a feed too
    if tab.daily > 0 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let made = h.connector.calls_since(&tab.id, agent, now - now % 86_400);
        if made >= tab.daily as usize {
            bail!("{agent} made {made} calls in \"{}\" today, with the looks of its rules, and the person set {} for one day", tab.title, tab.daily);
        }
        h.connector.count_read(&tab.id, agent);
    }
    if !tool_reads(h, tab, agent, tool) {
        bail!("A rule looks with a tool that only reads, and \"{}\" does not say that {tool} only reads. The tool app marks the tools that only read.", tab.title);
    }
    if tab.hosted {
        return crate::inapp::call(h, &tab.id, agent, tool, args);
    }
    let person = ws.person_of_agent(agent);
    signed_in_call(
        h,
        &tab.id,
        &tab.title,
        &person,
        &json!({"call": tool, "arguments": args}),
    )?
    .ok_or_else(|| no_sign_in(&ws, agent, &tab.title))
}

/// The name of a person of the team for an agent's words: the name that the team keeps,
/// else the id. The owner is not in the list of people: their name is on their agents.
fn person_words(ws: &Workspace, person: &str) -> String {
    let listed = ws
        .people
        .iter()
        .find(|m| m.id == person && !m.name.trim().is_empty())
        .map(|m| m.name.trim());
    let on_an_agent = ws
        .agents
        .iter()
        .filter(|a| a.person.as_deref() == Some(person))
        .find_map(|a| {
            a.person_name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty())
        });
    listed.or(on_an_agent).unwrap_or(person).to_string()
}

/// The refusal for an agent whose person has no sign-in to a connected product: it names
/// the person and the product.
fn no_sign_in(ws: &Workspace, agent: &str, title: &str) -> anyhow::Error {
    let name = person_words(ws, &ws.person_of_agent(agent));
    anyhow!("Nothing ran: {name} is not signed in to \"{title}\". You act there under the sign-in of your own person, and never under the sign-in of another person. Ask {name} to open \"{title}\" under Applications in Dolton and to sign in.")
}

/// If this tool of the application only reads, by the list of its tools. A tool that is
/// not in the list does not read: the call is refused before it runs.
fn tool_reads(h: &Http, tab: &crate::workspace::Tab, agent: &str, tool: &str) -> bool {
    let list = if tab.hosted {
        Some(crate::inapp::tools_of(h, tab))
    } else if tab.web.is_empty() {
        let person = h
            .load()
            .map(|ws| ws.person_of_agent(agent))
            .unwrap_or_default();
        signed_in_call(h, &tab.id, &tab.title, &person, &json!({"tools": true}))
            .ok()
            .flatten()
    } else {
        web_call(h, tab, agent, &json!({"tools": true})).ok()
    };
    list.is_some_and(|l| {
        ["view", "server"].iter().any(|k| {
            l[k].as_array()
                .is_some_and(|ts| ts.iter().any(|t| t["name"] == tool && t["reads"] == true))
        })
    })
}

/// If this tool deletes a thing (`crate::consent::deletes`): by its name, or, in a
/// connected product, by what the product says of it.
fn tool_deletes(h: &Http, tab: &crate::workspace::Tab, agent: &str, tool: &str) -> bool {
    if crate::consent::deletes_by_name(tool) {
        return !tool_reads(h, tab, agent, tool);
    }
    if tab.hosted {
        // a tool that the application declares itself, which removes a record
        return crate::inapp::declared(h, &tab.id)
            .iter()
            .any(|t| t["name"] == tool && t["does"] == "remove_record");
    }
    if !tab.web.is_empty() {
        return false;
    }
    let person = h
        .load()
        .map(|ws| ws.person_of_agent(agent))
        .unwrap_or_default();
    h.signins
        .as_ref()
        .and_then(|s| s.tools(&tab.id, &person).ok())
        .is_some_and(|tools| {
            tools
                .iter()
                .any(|t| t["name"] == tool && crate::consent::deletes(t))
        })
}

/// The list of tools for an agent that only reads: each tool that changes a thing is
/// marked as not for it.
fn only_reads(mut list: Value) -> Value {
    for k in ["view", "server"] {
        for t in list[k].as_array_mut().into_iter().flatten() {
            if t["reads"] != true {
                t["rule"] = json!("off");
            }
        }
    }
    list
}

/// What the earlier calls of the application taught goes with the answer (`crate::lessons`):
/// with the list of its tools, and with the refusal of a call that fails in a known way.
/// So an agent learns how to use a tool at the place where it uses it.
fn with_lessons(h: &Http, tab: &str, op: &Value, answer: Result<Value>) -> Result<Value> {
    let lessons = h.connector.lessons(tab);
    if lessons.is_empty() {
        return answer;
    }
    match answer {
        Ok(mut v) if op["tools"] == true => {
            v["lessons"] = json!(lessons);
            Ok(v)
        }
        Err(e) => {
            let mine = crate::lessons::of_tool(&lessons, op["call"].as_str().unwrap_or(""));
            match crate::lessons::words(&mine) {
                Some(words) => Err(anyhow!("{e:#}\n\n{words}")),
                None => Err(e),
            }
        }
        ok => ok,
    }
}

/// One call of an agent in a web app (a website that shows as an app in the person's Dolton
/// app). The list of its tools needs no open app. `read_page` runs in the person's Dolton
/// app: what the page shows there now, with the person's own sign-in. An app of the team
/// that has a door for Dolton (`door`) gives its own tools too: they run from this machine
/// at any time, with a pass that names the agent, and the app decides what the agent may do.
pub fn web_call(h: &Http, tab: &crate::workspace::Tab, agent: &str, op: &Value) -> Result<Value> {
    let door = h.doors.as_ref().filter(|d| d.found(&tab.web).is_some());
    if op["tools"] == true {
        // Dolton reads the page of a website for each agent: with the person's sign-in when
        // a person connected it, and as a visitor sees it when an agent connected it
        let mut tools = crate::connector::web_tools_as(crate::applications::with_sign_in(tab));
        // an app that the team built, with tools: Dolton checks that its part follows
        // the standard, and says each point that does not
        if let (Some(d), false) = (door, tab.repo.is_empty()) {
            let problems = d.problems(&tab.web);
            if !problems.is_empty() {
                tools["note"] = json!(format!(
                    "Dolton checked the Dolton part of \"{}\". It does not follow the standard:\n{}\nCorrect each point in the app's repository.",
                    tab.title,
                    problems
                        .iter()
                        .map(|p| format!("- {p}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ));
            }
        }
        if let Some(d) = door {
            match d.tools(&tab.web, agent) {
                Ok(own) => {
                    let own = own
                        .iter()
                        .filter(|t| t["name"] != crate::connector::READ_PAGE)
                        .map(|t| json!({
                            "name": t["name"], "description": t["description"], "inputSchema": t["inputSchema"],
                            "reads": crate::signin::reads_only(t),
                            "rule": crate::door::rule_of(&h.dir, &tab.id, t).as_str(),
                        }));
                    if let Some(list) = tools["server"].as_array_mut() {
                        list.extend(own);
                    }
                }
                Err(e) => {
                    tools["note"] =
                        json!(format!("The app's own tools could not be read now: {e:#}"));
                }
            }
        }
        // an app that the team built, with no tools of its own yet: how it gets them
        if door.is_none() && !tab.repo.is_empty() {
            if let Some(d) = &h.doors {
                tools["note"] = json!(format!(
                    "\"{}\" gives no tools of its own yet: its code ({}) has no Dolton part (the door kit of Dolton), or its host has no key set. The team's public key for the app's settings (DOLTON_TEAM_KEY): {}",
                    tab.title, tab.repo, d.public()
                ));
            }
        }
        // a tool of the person's own: the tools of its MCP server, or why it has none here
        if door.is_none() {
            crate::own_tool::add_tools(h, tab, agent, &mut tools);
        }
        return Ok(tools);
    }
    let began = std::time::Instant::now();
    let answer = match (op["call"].as_str(), door) {
        (Some(crate::connector::READ_PAGE), _) => {
            // a page that an agent connected is read with no sign-in of the person
            let mut op = op.clone();
            if !crate::applications::with_sign_in(tab) {
                op["visitor"] = json!(true);
            }
            // the answer says when the page was read and from where (`crate::page_read`)
            relay(h, tab, &tab.web, agent, &op)
                .and_then(|v| crate::page_read::answer(h, tab, agent, &v))
        }
        (Some(tool), Some(d)) => match door_rule(h, d, tab, agent, tool) {
            Ok(crate::door::Rule::Allowed) => d.call(&tab.web, agent, tool, &op["arguments"]),
            Ok(crate::door::Rule::Off) => Err(anyhow!(
                "Nothing ran: the person turned {tool} off for agents in \"{}\". If the work needs it, ask the person.",
                tab.title
            )),
            // the person must see this call first, and Dolton keeps no call for a later yes
            Ok(crate::door::Rule::Ask) => Err(anyhow!(
                "Nothing ran: the person must say yes to each call of {tool} in \"{}\", and Dolton keeps no call for a later yes. If the work needs it, ask the person (ask with to person): they do it themselves.",
                tab.title
            )),
            Err(e) => Err(e),
        },
        // a tool of the person's own acts through its MCP server, when it has one
        (Some(_), None) if crate::own_tool::is_own_tool(tab) => {
            crate::own_tool::call(h, tab, agent, op)
        }
        (other, _) => Err(anyhow!(
            "\"{}\" has no tool {:?}: a web app has one tool, read_page",
            tab.title,
            other.unwrap_or("")
        )),
    };
    // the person sees what the agent read, and when
    h.connector.record(
        &tab.id,
        agent,
        op,
        &answer,
        began.elapsed(),
        &Default::default(),
    );
    answer
}

/// One call of an agent that runs in the person's Dolton app: the read of a page.
fn relay(
    h: &Http,
    tab: &crate::workspace::Tab,
    address: &str,
    agent: &str,
    op: &Value,
) -> Result<Value> {
    h.connector
        .call(&tab.id, &tab.title, address, agent, op.clone())
}

/// The person's rule for one tool of an app with a door. A tool that the app does not
/// list has no rule: the app says so itself.
fn door_rule(
    h: &Http,
    d: &crate::door::Doors,
    tab: &crate::workspace::Tab,
    agent: &str,
    tool: &str,
) -> Result<crate::door::Rule> {
    let tools = d.tools(&tab.web, agent)?;
    Ok(tools
        .iter()
        .find(|t| t["name"] == tool)
        .map_or(crate::door::Rule::Allowed, |t| {
            crate::door::rule_of(&h.dir, &tab.id, t)
        }))
}

/// One call in a connected product under the sign-in of one person, which this machine
/// keeps: the list of the product's tools, or one tool. None: this machine has no sign-in
/// of this person for the product.
pub fn signed_in_call(
    h: &Http,
    tab: &str,
    title: &str,
    person: &str,
    op: &Value,
) -> Result<Option<Value>> {
    match signed_in_run(h, tab, title, person, op)? {
        Some((_, answer)) => answer.map(Some),
        None => Ok(None),
    }
}

/// The conversation that an agent works on when it makes a call: the one that the call
/// names (`task`) when the agent is in it, else the one conversation that a session of
/// the agent has taken now. Empty: none.
fn thread_of(h: &Http, agent: &str, task: &str) -> String {
    if let Some(t) = crate::asks::id_of(task).and_then(|id| h.inbox.asks.get(&id)) {
        let of = |k: &str| t[k].as_str().unwrap_or("");
        let any = of("to").is_empty() || of("to") == crate::inbox::ANY_AGENT;
        if of("author") == agent || of("to") == agent || any {
            return of("id").to_string();
        }
    }
    let summary = h.inbox.state().summary();
    let taken: Vec<&str> = summary["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["state"] == "picked" && i["by"] == agent)
        .filter_map(|i| i["thread"].as_str())
        .collect();
    match taken[..] {
        [one] => one.to_string(),
        _ => String::new(),
    }
}

/// A product that asks for no sign-in is open to each person with no step of theirs: at
/// the first call of an agent of a person who has no sign-in there, Dolton asks the
/// product one time. A product that does ask for a sign-in is not asked again for ten
/// minutes.
fn opens(h: &Http, signins: &crate::signin::Signins, tab: &str, person: &str) -> bool {
    static ASKED: std::sync::Mutex<Option<HashMap<String, std::time::Instant>>> =
        std::sync::Mutex::new(None);
    let key = format!("{}|{tab}", h.dir.display());
    if ASKED
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .get(&key)
        .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(600))
    {
        return false;
    }
    let open = crate::own_tool::sign_in_at(h, tab)
        .ok()
        .is_some_and(|(_, server)| signins.open_to(tab, &server, person).unwrap_or(false));
    if !open {
        ASKED
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert(key, std::time::Instant::now());
    }
    open
}

/// As `signed_in_call`, with what the product says of the tool that was called (none for
/// the list of the tools), so that the record knows if the call changed a thing.
#[allow(clippy::type_complexity)]
fn signed_in_run(
    h: &Http,
    tab: &str,
    title: &str,
    person: &str,
    op: &Value,
) -> Result<Option<(Option<Value>, Result<Value>)>> {
    let Some(signins) = h.signins.as_ref() else {
        return Ok(None);
    };
    if signins.get(tab, person).is_none() && !opens(h, signins, tab, person) {
        return Ok(None);
    }
    let tools = signins.tools(tab, person)?;
    if op["tools"] == true {
        let server: Vec<Value> = tools
            .iter()
            .map(|t| json!({
                "name": t["name"], "description": t["description"], "inputSchema": t["inputSchema"],
                "shows": crate::signin::has_view(t), "reads": crate::signin::reads_only(t),
                "deletes": crate::consent::deletes(t),
            }))
            .collect();
        return Ok(Some((None, Ok(json!({"view": [], "server": server})))));
    }
    let name = op["call"].as_str().unwrap_or("");
    let Some(tool) = tools.iter().find(|t| t["name"] == name) else {
        bail!("\"{title}\" has no tool {name:?}: the tool app with tab lists its tools");
    };
    // (16 Nov 2026) A tool that changes data runs at any time too: Dolton is the gateway,
    // nobody keeps it open each day, and each call is kept for the person to see.
    Ok(Some((
        Some(tool.clone()),
        signins.call(tab, person, name, &op["arguments"]),
    )))
}

/// The connected product that a request names, by its id.
fn connector_tab(h: &Http, id: &str) -> Result<crate::workspace::Tab> {
    let ws = h.load()?;
    let tab = ws
        .tabs
        .iter()
        .find(|t| t.id == id)
        .ok_or_else(|| anyhow!("no app {id:?}"))?;
    if tab.connector.is_empty() {
        bail!("\"{}\" is no connected product", tab.title);
    }
    Ok(tab.clone())
}

fn signins_of(h: &Http) -> Result<crate::signin::Signins> {
    h.signins
        .clone()
        .ok_or_else(|| anyhow!("This team's machine cannot keep sign-ins now."))
}

fn person_only(pass: &Pass) -> Result<()> {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        bail!("only a person signs in to a connected product");
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
struct SigninStart {
    /// Where the person's browser comes back to: the Dolton app on their computer.
    redirect_uri: String,
}

/// `POST /api/connectors/<tab>/signin`: a person starts the sign-in to a connected product.
/// The answer is the address of the product's own approval page.
async fn post_connector_signin(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<SigninStart>,
) -> Response {
    let by = person_of(&h, pass.as_ref().map(|w| &w.0));
    match blocking(move || {
        person_only(&pass)?;
        let (tab, server) = crate::own_tool::sign_in_at(&h, &id)?;
        let signins = signins_of(&h)?;
        // a product that asks for no sign-in: the person is in at once
        if signins.open_to(&tab.id, &server, &by.id)? {
            return Ok(json!({"signed_in": true, "open": true}));
        }
        signins.begin(&tab.id, &server, &b.redirect_uri, &by.id)
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

#[derive(Debug, Deserialize)]
struct SigninEnd {
    state: String,
    #[serde(default)]
    code: String,
}

/// `POST /api/connectors/callback`: the code that the person's browser brought back. The
/// machine changes it for the product's token and keeps it sealed.
async fn post_connector_callback(
    State(h): State<Http>,
    pass: Pass,
    Json(b): Json<SigninEnd>,
) -> Response {
    match blocking(move || {
        person_only(&pass)?;
        // the sign-in is kept for the person who started it, and for no other person
        let (tab, kept) = signins_of(&h)?.finish(&b.state, &b.code)?;
        // the question that asked for this sign-in is answered by the sign-in itself
        crate::talk::close_signin_asks(&h);
        let title = h
            .load()?
            .tabs
            .iter()
            .find(|t| t.id == tab)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        let mut v = crate::signin::public(&tab, &kept);
        v["title"] = json!(title);
        Ok(v)
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/connectors/<tab>/signout`: a person ends their own sign-in to a connected
/// product. The sign-in of each other person stays. A feed that read the product under
/// this sign-in stops.
async fn post_connector_signout(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
) -> Response {
    let by = person_of(&h, pass.as_ref().map(|w| &w.0));
    match blocking(move || {
        person_only(&pass)?;
        let tab = connector_tab(&h, &id)?;
        let signins = signins_of(&h)?;
        if crate::feed::is_on(&h.dir, &tab.id)
            && crate::feed::reader(&signins, &h.dir, &tab.id).as_deref() == Some(by.id.as_str())
        {
            crate::feed::turn_off(&h.dir, &tab.id)?;
        }
        let was = signins.remove(&tab.id, &by.id);
        Ok(json!({"tab": tab.id, "signed_in": false, "was": was}))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

#[derive(Debug, Deserialize)]
struct After {
    #[serde(default)]
    after: u64,
}

/// `GET /api/connectors/activity?after=<seq>`: what the agents did in the connected
/// products since `after`, for the person's Dolton app.
async fn get_connector_activity(
    State(h): State<Http>,
    pass: Pass,
    Query(q): Query<After>,
) -> Response {
    match person_only(&pass) {
        Ok(()) => Json(json!({"activity": h.connector.did(q.after)})).into_response(),
        Err(e) => bad(e),
    }
}

/// `GET /api/connectors/<tab>/feed`: whether Dolton reads the product, and what the
/// product listed the last time (its issues with their states, its meetings): facts for
/// the person who opens the application, no content.
async fn get_connector_feed(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
) -> Response {
    match blocking(move || {
        person_only(&pass)?;
        let tab = connector_tab(&h, &id)?;
        Ok(json!({
            "on": crate::feed::is_on(&h.dir, &tab.id),
            "items": crate::feed::items(&h.dir, &tab.id),
        }))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

#[derive(Debug, Deserialize)]
struct FeedSwitch {
    on: bool,
}

/// `POST /api/connectors/<tab>/feed {on}`: a person turns the feed of a connected
/// product on or off: its new meetings or issues become events of the team's
/// context (`crate::feed`). Off by default.
async fn post_connector_feed(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<FeedSwitch>,
) -> Response {
    let by = person_of(&h, pass.as_ref().map(|w| &w.0));
    match blocking(move || {
        person_only(&pass)?;
        let tab = connector_tab(&h, &id)?;
        if !b.on {
            crate::feed::turn_off(&h.dir, &tab.id)?;
            return Ok(json!({"tab": tab.id, "feed": false}));
        }
        let signins = signins_of(&h)?;
        if signins.get(&tab.id, &by.id).is_none() {
            bail!("You are not signed in to \"{}\": sign in first", tab.title);
        }
        let product = crate::feed::turn_on(&signins, &h.dir, &tab.id, &by.id, &tab.title)?;
        Ok(json!({"tab": tab.id, "feed": true, "feeds": product.word()}))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

/// The words of `brief.md` for a person: no title line and no comment of
/// the template.
fn brief_words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("<!--") {
        out.push_str(&rest[..at]);
        rest = match rest[at..].find("-->") {
            Some(end) => &rest[at + end + 3..],
            None => "",
        };
    }
    out.push_str(rest);
    out.lines()
        .filter(|l| l.trim() != "# Brief")
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

#[derive(Debug, Deserialize)]
pub struct ProjectBody {
    #[serde(default)]
    pub name: String,
}

/// `POST /api/projects/remove {name}`: the person disconnects a project from the team.
/// Its repository leaves the team with it; its applications stay, with no project.
async fn post_project_remove(
    State(h): State<Http>,
    pass: Pass,
    Json(body): Json<ProjectBody>,
) -> Response {
    match blocking(move || {
        person_only(&pass)?;
        Ok(json!({"projects": h.remove_project(&body.name)?}))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// The pages of one folder of notes, by name, without its front page.
fn pages_of(folder: &Path, but: &[&str]) -> Vec<Value> {
    let mut pages: Vec<Value> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".md")?.to_string();
            if but.contains(&stem.as_str()) || !e.path().is_file() {
                return None;
            }
            let text = std::fs::read_to_string(e.path()).ok()?;
            Some(json!({"name": stem, "text": text.trim()}))
        })
        .collect();
    pages.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    pages
}

/// `GET /api/context`: what the agents of the team read before they act, for the person
/// to see. The brief (`brief.md`, which each agent gets when it connects), the notes
/// that the agents keep for each other (`memory/MEMORY.md` and its pages), and the
/// folders of notes that they keep for a project or a line of work.
async fn get_context(State(h): State<Http>) -> Response {
    match blocking(move || {
        let notes = h.dir.join("memory");
        let brief = std::fs::read_to_string(h.dir.join(crate::journal::BRIEF)).unwrap_or_default();
        let memory = std::fs::read_to_string(notes.join("MEMORY.md")).unwrap_or_default();
        // (the claims have their own part of the Context screen)
        let pages = pages_of(&notes, &["MEMORY", "CLAIMS", "brief"]);
        let mut folders: Vec<Value> = std::fs::read_dir(&notes)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                if !e.path().is_dir() || name.starts_with('.') || name == "archive" {
                    return None;
                }
                let pages = pages_of(&e.path(), &["MEMORY"]);
                let front = std::fs::read_to_string(e.path().join("MEMORY.md")).unwrap_or_default();
                (!front.trim().is_empty() || !pages.is_empty())
                    .then(|| json!({"name": name, "front": front.trim(), "pages": pages}))
            })
            .collect();
        folders.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
        Ok(json!({
            "brief": brief_words(&brief),
            "memory": memory.trim(),
            "pages": pages,
            "folders": folders,
        }))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

#[derive(Debug, Deserialize)]
struct ConnectorWait {
    #[serde(default)]
    wait: Option<u64>,
}

/// The Dolton app of the person asks for the next call that it runs: the read of a page.
async fn get_connector_next(
    State(h): State<Http>,
    pass: Pass,
    Query(q): Query<ConnectorWait>,
) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!(
            "only the Dolton app of a person reads a page for an agent"
        ));
    }
    let wait = std::time::Duration::from_secs(q.wait.unwrap_or(20).min(25));
    match tokio::task::spawn_blocking(move || h.connector.next(wait)).await {
        Ok(Some(c)) => Json(json!({"call": c})).into_response(),
        _ => Json(json!({"call": null})).into_response(),
    }
}

/// The Dolton app gives the answer of a call.
async fn post_connector_done(
    State(h): State<Http>,
    pass: Pass,
    Json(body): Json<Value>,
) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!(
            "only the Dolton app of a person reads a page for an agent"
        ));
    }
    match body["id"].as_u64() {
        Some(id) => {
            h.connector.done(id, body["result"].clone());
            Json(json!({"ok": true})).into_response()
        }
        None => refused(anyhow!("give id, the id of the call")),
    }
}

// ------------------------------------------------------------- the inbox

/// `GET /api/inbox`: each conversation that waits for an agent, and the counts.
async fn get_inbox(State(h): State<Http>) -> Response {
    Json(h.inbox.state().summary()).into_response()
}

/// The longest message of a person, in characters.
const TEXT_MOST: usize = 20_000;

/// A person's message to an agent: its words.
#[derive(Debug, Deserialize)]
struct NewMessage {
    #[serde(default)]
    text: String,
}

/// `POST /api/agents/<name>/messages`: a person's message to an agent. It continues the
/// agent's open conversation with a person, or opens a new one, so that the agent's
/// inbox gives it to its session.
async fn post_agent_message(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(name): UrlPath<String>,
    Json(m): Json<NewMessage>,
) -> Response {
    let by = person_of(&h, pass.as_ref().map(|w| &w.0));
    let run = blocking(move || {
        let ws = h.load()?;
        match ws.agents.iter().find(|a| a.name == name) {
            Some(a) if a.is_gone() => bail!(
                "{} has left {}: its thread is closed.",
                a.name_for_people(),
                ws.name
            ),
            Some(_) => {}
            None => bail!("There is no agent named “{name}” in {}.", ws.name),
        }
        let text = m.text.trim();
        if text.is_empty() {
            bail!("Write the message first.");
        }
        if text.chars().count() > TEXT_MOST {
            bail!("The message is too long: keep it under {TEXT_MOST} characters.");
        }
        let more = json!({"text": text});
        // the agent's open conversation with a person: the newest one that a person
        // opened and that is not closed
        let open = h
            .inbox
            .asks
            .threads()
            .iter()
            .rev()
            .find(|t| {
                t["to"] == name.as_str()
                    && ws.agent(t["author"].as_str().unwrap_or("")).is_err()
                    && t["status"] == "open"
            })
            .and_then(|t| t["id"].as_str().map(str::to_string));
        let t = match open {
            Some(id) => h.inbox.asks.reply(&id, &by.id, text, false, &more),
            None => h.inbox.asks.open(&by.id, text, &name, &more),
        }
        .map_err(|e| anyhow!(e))?;
        // the agent's inbox reads it now, not at its next round
        h.inbox.refresh();
        Ok(json!({"thread": t["id"], "agent": name}))
    });
    match run.await {
        Ok(v) => (StatusCode::CREATED, Json(v)).into_response(),
        Err(e) => bad(e),
    }
}

/// `GET /api/agents/<name>/access`: each application that the agents use through Dolton,
/// with the level of this agent (`crate::consent`).
async fn get_agent_access(State(h): State<Http>, UrlPath(name): UrlPath<String>) -> Response {
    match blocking(move || crate::consent::state(&h, &name)).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

/// `POST /api/agents/<name>/access` `{"levels": {"<application>": "off" | "read" | "write"}}`:
/// a person sets what the agent reaches, in one step.
async fn post_agent_access(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(name): UrlPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let run = blocking(move || {
        person_only(&pass)?;
        keeps(&h, &pass, &name)?;
        let by = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
        let levels = body["levels"].as_object().cloned().unwrap_or_default();
        crate::consent::set(&h, &name, &levels, &by)
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

#[derive(Debug, Deserialize)]
pub struct WaitReq {
    pub agent: String,
    pub session: String,
    #[serde(default)]
    pub max_items: Option<usize>,
    #[serde(default)]
    pub timeout_s: Option<u64>,
}

/// `wait_for_work` of a session: the work at once, or when it comes, or
/// nothing at the end of the time. The items are the session's for a while.
async fn post_inbox_wait(State(h): State<Http>, Json(req): Json<WaitReq>) -> Response {
    if req.agent.trim().is_empty() || req.session.trim().is_empty() {
        return bad(anyhow!("give the agent and the session"));
    }
    let timeout = std::time::Duration::from_secs(
        req.timeout_s
            .unwrap_or(crate::inbox::DEFAULT_WAIT_S)
            .min(crate::inbox::MAX_WAIT_S),
    );
    let inbox = h.inbox.clone();
    let (got, left) = tokio::task::spawn_blocking(move || {
        let (got, left) = inbox.wait(
            &req.agent,
            &req.session,
            req.max_items.unwrap_or(3),
            timeout,
        );
        // a message for any agent is the agent's that took it
        inbox.address(&req.agent, &got);
        // the answer to a message of the agent reached it: the conversation is done
        inbox.close_answers(&req.agent, &got);
        (got, left)
    })
    .await
    .unwrap_or_default();
    let items: Vec<Value> = got
        .iter()
        .map(|(i, again)| {
            let mut v = i.json();
            v["again"] = json!(again);
            v
        })
        .collect();
    let text = crate::inbox::work_text(&got, left);
    Json(json!({"items": items, "remaining": left, "empty": got.is_empty(), "text": text}))
        .into_response()
}

#[derive(Debug, Deserialize)]
pub struct NewsReq {
    pub session: String,
    #[serde(default)]
    pub agent: String,
}

/// The news of a session after a tool call: what was written on the items it holds
/// since it was told (its leases go on), and the messages of the agent's inbox that
/// came since it was told. Each is told once.
async fn post_inbox_news(State(h): State<Http>, Json(req): Json<NewsReq>) -> Response {
    let news = h
        .inbox
        .state()
        .news(&req.session, &req.agent, std::time::Instant::now());
    let text = crate::inbox::news_words(&news);
    Json(json!({"text": text, "new": news.fresh.len(), "queued": news.queued})).into_response()
}

#[derive(Debug, Deserialize)]
pub struct ReleaseReq {
    pub session: String,
    /// The agent of the session, when the agent is that one session.
    #[serde(default)]
    pub agent: Option<String>,
}

/// The end of a session: its items go back to the queue, its open wait ends, and an
/// agent of that one session is gone.
async fn post_inbox_release(State(h): State<Http>, Json(req): Json<ReleaseReq>) -> Response {
    let n = h.inbox.state().end_session(&req.session);
    if let Some(a) = req.agent {
        let (h2, s) = (h.clone(), req.session.clone());
        if let Err(e) = blocking(move || h2.end_session_agent(&a, &s)).await {
            tracing::warn!("the end of the session could not be written in the roster: {e:#}");
        }
    }
    if n > 0 {
        tracing::info!(released = n, "items are back in the queue");
    }
    h.inbox.wake_waiters();
    Json(json!({"released": n})).into_response()
}

// ------------------------------------------------------- connected sessions

#[derive(Debug, Deserialize)]
pub struct SessionBeat {
    pub session: String,
    pub agent: String,
    #[serde(default)]
    pub program: String,
    /// The name people read: "Claude Code".
    #[serde(default)]
    pub display: String,
    /// When the session started (RFC 3339).
    #[serde(default, alias = "started")]
    pub since: String,
    /// `connected`, `working` or `waiting`.
    #[serde(default)]
    pub state: String,
    /// The agent is this one session (it has no name of its own).
    #[serde(default, rename = "oneSession")]
    pub one_session: bool,
}

/// A heartbeat of a connected session: it is listed for `ttl` more.
async fn post_session(State(h): State<Http>, Json(req): Json<SessionBeat>) -> Response {
    let (session, agent) = (req.session.trim(), req.agent.trim());
    if session.is_empty() || agent.is_empty() || session.len() > 80 || agent.len() > 40 {
        return bad(anyhow!("give the session and the agent"));
    }
    let program = req.program.trim();
    let program = if program.is_empty() {
        "An agent program"
    } else {
        program
    };
    let short = |s: &str, n: usize| s.trim().chars().take(n).collect::<String>();
    let state = match req.state.trim() {
        s @ ("connected" | "working" | "waiting") => s.to_string(),
        _ => String::new(),
    };
    h.sessions.beat_with(
        session,
        Connected {
            agent: agent.into(),
            program: short(program, 60),
            display: short(&req.display, 80),
            since: short(&req.since, 40),
            state,
            one_session: req.one_session,
            ..Default::default()
        },
    );
    // a session that the service ended for no heartbeat (the computer slept) is back
    let back = h.inbox.state().ended.remove(session);
    if back {
        let (h2, a, s) = (h.clone(), agent.to_string(), session.to_string());
        if let Err(e) = blocking(move || h2.revive_session_agent(&a, &s)).await {
            tracing::warn!("the roster could not take the session back: {e:#}");
        }
    }
    Json(json!({"ok": true})).into_response()
}

// ------------------------------------------------------- the person's answer

/// `POST /api/messages {thread, body}`: a person's answer on a conversation of the team.
#[derive(Debug, Deserialize)]
pub struct Message {
    pub thread: String,
    pub body: String,
}

impl Http {
    /// A session that stopped with no end (no heartbeat for `ttl`) ends as
    /// at a normal end: its items go back to the queue, and an agent of
    /// that one session gets `ended` in the roster, so that its comments go
    /// to any agent. In a thread of its own, while the service runs.
    fn follow_presence(&self) {
        let h = self.clone();
        let _ = std::thread::Builder::new()
            .name("presence".into())
            .spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                if !h.dir.join("workspace.json").is_file() {
                    return;
                }
                for (session, c) in h.sessions.take_expired() {
                    h.end_stopped(&session, &c.agent);
                }
            });
    }

    /// The end of a session that stopped with no end.
    pub fn end_stopped(&self, session: &str, agent: &str) {
        let n = self.inbox.state().end_session(session);
        match self.end_session_agent(agent, session) {
            Ok(true) => tracing::info!(
                session,
                agent,
                "a session stopped with no end: its roster entry is ended"
            ),
            Ok(false) => {}
            Err(e) => {
                tracing::warn!("the end of the session could not be written in the roster: {e:#}")
            }
        }
        if n > 0 {
            tracing::info!(released = n, "items are back in the queue");
        }
        self.inbox.wake_waiters();
    }
}

async fn post_message(State(h): State<Http>, pass: Pass, Json(req): Json<Message>) -> Response {
    let by = person_of(&h, pass.as_ref().map(|w| &w.0));
    match blocking(move || {
        if req.body.trim().is_empty() {
            bail!("write the message first");
        }
        h.inbox
            .asks
            .reply(&req.thread, &by.id, &req.body, false, &Value::Null)
            .map_err(|e| anyhow!(e))
    })
    .await
    {
        Ok(c) => (StatusCode::CREATED, Json(c)).into_response(),
        Err(e) => bad(e),
    }
}

// ------------------------------------------------------- the talk of the agents

/// The agents of the team with their cards. With `for`: in words for that agent (the
/// tool `agents`); else as the person's screen reads them.
async fn get_talk_agents(
    State(h): State<Http>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let run = blocking(move || {
        // the record of one agent: what it did in the applications and what it said
        if let Some(of) = q.get("record").filter(|r| !r.trim().is_empty()) {
            return Ok(json!({"text": crate::talk::record_words(&h, of.trim())?}));
        }
        // what one agent reaches, for that agent
        if let Some(of) = q.get("access").filter(|a| !a.trim().is_empty()) {
            return Ok(json!({"text": crate::access::words(&h, of.trim())?}));
        }
        let list = crate::talk::agents(&h)?;
        Ok(match q.get("for") {
            Some(me) => json!({"text": crate::talk::agents_words(&list, me, None)}),
            None => json!({"agents": list}),
        })
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// The card of an agent is set: `{"agent", "card"}`. The agent sets its own card, and a
/// person of the team corrects any card. An agent does not write the card of another one.
async fn post_talk_card(State(h): State<Http>, pass: Pass, Json(req): Json<Value>) -> Response {
    let word = |k: &str| req[k].as_str().unwrap_or("").to_string();
    let (agent, card) = (word("agent"), word("card"));
    if pass
        .as_ref()
        .is_some_and(|w| w.0.kind != "person" && w.0.name != agent)
    {
        return refused(anyhow!("an agent sets its own card only"));
    }
    if let Err(e) = keeps(&h, &pass, &agent) {
        return refused(e);
    }
    let can: Option<Vec<String>> = req["can"].as_array().map(|l| {
        l.iter()
            .filter_map(|c| c.as_str().map(str::to_string))
            .collect()
    });
    // groups that do not read are an error for the agent, not a card with no groups
    let groups: Option<Vec<crate::talk::Group>> = match &req["groups"] {
        Value::Null => None,
        given => match serde_json::from_value(given.clone()) {
            Ok(groups) => Some(groups),
            Err(_) => {
                return refused(anyhow!(
                    "give groups as a list: [{{\"name\": \"Mail\", \"has\": [\"Gmail\", \"AgentMail\"]}}]"
                ))
            }
        },
    };
    let run = blocking(move || {
        crate::talk::set_card(&h, &agent, &card, can, groups)?;
        Ok(json!({"text": "Your card is set."}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

/// `{"agent", "thread", "text", "waits"}` says more on one.
/// The body names the agent that speaks, so only an agent's own session may call it (on
/// the team's own port). A person who comes through the public port is not an agent.
async fn post_talk_say(State(h): State<Http>, who: Pass, Json(req): Json<Value>) -> Response {
    if who.as_ref().is_some_and(|w| w.kind == "person") {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "a person does not write as an agent: write to the agent with a message"})),
        )
            .into_response();
    }
    let run = blocking(move || {
        let word = |k: &str| req[k].as_str().unwrap_or("").trim().to_string();
        let text = if word("thread").is_empty() {
            crate::talk::say_or_tell(
                &h,
                &word("agent"),
                &word("to"),
                &word("text"),
                &word("project"),
                req["tell"] == true,
            )?
        } else {
            crate::talk::say_more(
                &h,
                &word("agent"),
                &word("thread"),
                &word("text"),
                req["waits"] == true,
            )?
        };
        Ok(json!({"text": text}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

/// What changed in the connected products that a person lets Dolton read (`crate::feed`):
/// a new meeting, a new issue, an issue that moved. The newest last; facts only, no content.
/// The name of a caller that named no agent and showed no key of the person: no agent
/// of the team has it, so each handler refuses it as an agent that the team does not have.
const NOBODY: &str = "a caller with no name";

/// A request that did not show the person's key (`crate::guard::Unproven`).
type Unproven = Option<axum::extract::Extension<crate::guard::Unproven>>;

/// Who a request to the drive acts for: the person of a pass, else the agent that a
/// session of this machine names, else the person at this computer.
fn drive_who(h: &Http, pass: &Pass, unproven: bool, agent: &str) -> crate::drive::Who {
    // the workspace has a key of the person's app, and this request did not show it: it
    // is no person's. With no agent named it acts as nobody of the team
    if unproven && pass.is_none() && agent.trim().is_empty() {
        return crate::drive::Who::Agent(NOBODY.into());
    }
    match pass.as_ref().map(|w| &w.0) {
        Some(w) if w.kind == "person" => crate::drive::Who::Person(w.name.clone()),
        Some(w) => crate::drive::Who::Agent(w.name.clone()),
        None if !agent.trim().is_empty() => crate::drive::Who::Agent(agent.trim().to_string()),
        None => crate::drive::Who::Person(person_of(h, None).id),
    }
}

/// `POST /api/drive/upload?path=/drive/team/…&why=…`: a person drops a file of any kind
/// into the drive. The body is the file, as it is.
async fn post_drive_upload(
    State(h): State<Http>,
    pass: Pass,
    unproven: Unproven,
    Query(q): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let run = blocking(move || {
        let who = drive_who(&h, &pass, unproven.is_some(), "");
        let ws = h.load()?;
        let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
        let said = h.drive.upload(&ws, &who, get("path"), &body, get("why"));
        crate::notice::drive_changed(&h);
        Ok(match said {
            Ok(text) => json!({"text": text}),
            Err(why) => json!({"error": why}),
        })
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/drive` `{"agent", "command", "path", …}`: one command of the drive
/// (`crate::drive`), for a session of an agent (the tool `files`) and for a person.
async fn post_drive(
    State(h): State<Http>,
    pass: Pass,
    unproven: Unproven,
    Json(body): Json<Value>,
) -> Response {
    let run = blocking(move || {
        let who = drive_who(
            &h,
            &pass,
            unproven.is_some(),
            body["agent"].as_str().unwrap_or(""),
        );
        let ws = h.load()?;
        if let crate::drive::Who::Agent(a) = &who {
            ws.agent(a)?;
        }
        let said = h.drive.run(&ws, &who, &body);
        crate::notice::drive_changed(&h);
        Ok(match said {
            Ok(text) => json!({"text": text}),
            Err(why) => json!({"error": why}),
        })
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/talk/messages` `{"agent", "to", "text", "answers"}`: an agent sends a message to
/// another agent (the tool `message`). A person sends none: a person speaks through
/// their own agent.
async fn post_messages(
    State(h): State<Http>,
    pass: Pass,
    unproven: Unproven,
    Json(body): Json<Value>,
) -> Response {
    let run = blocking(move || {
        let who = drive_who(
            &h,
            &pass,
            unproven.is_some(),
            body["agent"].as_str().unwrap_or(""),
        );
        let ws = h.load()?;
        if let crate::drive::Who::Agent(a) = &who {
            ws.agent(a)?;
        }
        let s = |k: &str| body[k].as_str().unwrap_or("");
        let said = h.drive.send(&ws, &who, s("to"), s("text"), s("answers"));
        crate::notice::drive_changed(&h);
        Ok(match said {
            Ok(text) => json!({"text": text}),
            Err(why) => json!({"error": why}),
        })
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `GET /api/talk/messages?agent=<a>&with=<b>`: the messages that one agent sent or got, the
/// oldest first, each with its state: read when a session of the agent that got it took
/// it. A person reads the messages of each agent; an agent (`for`) reads its own, in words.
async fn get_messages(
    State(h): State<Http>,
    pass: Pass,
    unproven: Unproven,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let run = blocking(move || {
        let g = |k: &str| {
            q.get(k)
                .map(String::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let who = drive_who(&h, &pass, unproven.is_some(), &g("for"));
        let agent = match &who {
            crate::drive::Who::Agent(a) => a.clone(),
            crate::drive::Who::Person(_) => g("agent"),
        };
        if agent.is_empty() {
            bail!("Give agent: the agent whose messages to read.");
        }
        let mut list = h.drive.messages_of(&agent, &g("with"));
        for m in &mut list {
            // read: a session of the agent took the news of the message from its queue.
            // A message of before this state was kept has none.
            let read = m["thread"]
                .as_str()
                .and_then(|t| h.inbox.asks.get(t))
                .map(|t| t["status"] != "open");
            m["read"] = json!(read);
            if let Some(o) = m.as_object_mut() {
                o.remove("thread");
            }
        }
        if matches!(who, crate::drive::Who::Person(_)) {
            return Ok(json!({"messages": list}));
        }
        // for an agent: its conversation in words, the newest 20, the oldest first
        let with = g("with");
        let from = list.len().saturating_sub(20);
        let mut text = if list.is_empty() {
            format!("You and {with} sent each other no message yet.")
        } else {
            format!(
                "Your conversation with {with}, the oldest first ({}{}):\n",
                crate::journal::count(list.len(), "message"),
                if from > 0 { ", the newest 20 here" } else { "" }
            )
        };
        for m in &list[from..] {
            let s = |k: &str| m[k].as_str().unwrap_or("");
            let mine = s("by") == agent;
            text.push_str(&format!(
                "\n{} {} message {}{}{}:\n{}\n",
                crate::journal::local_text(m["at"].as_i64().unwrap_or(0)),
                if mine {
                    format!("you to {},", s("to"))
                } else {
                    format!("{} to you,", s("by"))
                },
                s("id"),
                if s("answers").is_empty() {
                    String::new()
                } else {
                    format!(" (answers {})", s("answers"))
                },
                match (mine, m["read"].as_bool()) {
                    (true, Some(true)) => format!(", read by {}", s("to")),
                    (true, Some(false)) => format!(", not read by {} yet", s("to")),
                    _ => String::new(),
                },
                s("text")
                    .trim()
                    .lines()
                    .map(|l| format!("message> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        Ok(json!({"text": text}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/runner/tick`: do what is due now. The gateway's runner asks this of a
/// hosted team; since 1 Dec 2026 a team has no feeds, so nothing is due at a set time,
/// and the answer says so (`due` 0). The notice of a late wake still runs here.
async fn post_runner_tick(State(h): State<Http>) -> Response {
    let run = blocking(move || {
        crate::late::tick(&h, crate::journal::now_ms());
        Ok(json!({"sent": 0, "due": 0}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// The address that the pages for an agent name, and whether the workspace is behind a
/// gateway (then the address is the gateway's).
fn page_origin(headers: &axum::http::HeaderMap) -> (String, bool) {
    let hosted = crate::hosted::get()
        .map(|h| h.url.clone())
        .filter(|u| !u.is_empty());
    match hosted {
        Some(door) => (door, true),
        None => (
            format!(
                "http://{}",
                headers
                    .get("host")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("127.0.0.1:7790")
            ),
            false,
        ),
    }
}

/// `GET /prompt.md`: the page that an agent reads to connect by itself
/// (`dolton_core::guide`). A hosted team's page is at its gateway; this one is of a
/// workspace on a computer.
async fn get_prompt(headers: axum::http::HeaderMap) -> Response {
    let (origin, hosted) = page_origin(&headers);
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/markdown; charset=utf-8",
        )],
        dolton_core::guide::prompt(&origin, hosted),
    )
        .into_response()
}

/// `GET /guide.md`: the guide to work, for an agent that is connected.
async fn get_guide(headers: axum::http::HeaderMap) -> Response {
    let (origin, _) = page_origin(&headers);
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/markdown; charset=utf-8",
        )],
        dolton_core::guide::work(&origin),
    )
        .into_response()
}

/// `GET /prompt/version`: the version of the guide, as a number.
async fn get_prompt_version() -> Response {
    Json(json!({"version": dolton_core::guide::VERSION, "date": dolton_core::guide::DATE}))
        .into_response()
}

/// `GET /api/applications/<id>/rules`: the rules of one application (`crate::app_rules`).
async fn get_application_rules(State(h): State<Http>, UrlPath(id): UrlPath<String>) -> Response {
    Json(json!({"rules": crate::app_rules::of(&h, &id)})).into_response()
}

/// `GET /api/applications/<id>/tools`: what the agents can do in a connected product: its
/// tools, each with what it does and if it only reads, read with the sign-in of the person
/// who asks. With no sign-in: no tools, and why.
async fn get_application_tools(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!("only a person opens the page of an application"));
    }
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        let ws = h.load()?;
        let tab = ws
            .tabs
            .iter()
            .find(|t| t.id == id)
            .ok_or_else(|| anyhow!("no application {id:?}"))?;
        Ok(
            match signed_in_run(&h, &tab.id, &tab.title, &me, &json!({"tools": true})) {
                Ok(Some((_, Ok(v)))) => json!({"tools": v["server"]}),
                Ok(Some((_, Err(e)))) | Err(e) => json!({"tools": [], "why": format!("{e:#}")}),
                Ok(None) => json!({"tools": [], "why": "You are not signed in to it."}),
            },
        )
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/applications/<id>/rules` `{"rules": [...]}`: a person sets the rules of one
/// application, the whole list. No agent sets a rule.
async fn post_application_rules(
    State(h): State<Http>,
    pass: Pass,
    unproven: Unproven,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let run = blocking(move || {
        let by = match drive_who(
            &h,
            &pass,
            unproven.is_some(),
            body["agent"].as_str().unwrap_or(""),
        ) {
            crate::drive::Who::Person(p) => p,
            crate::drive::Who::Agent(_) => bail!("Only a person sets the rules of an application."),
        };
        owner_only(&pass, "sets the rules of an application")?;
        let ws = h.load()?;
        let tab = ws
            .tabs
            .iter()
            .find(|t| t.id == id || t.title.eq_ignore_ascii_case(&id))
            .ok_or_else(|| anyhow!("no application {id:?}"))?;
        Ok(json!({"rules": crate::app_rules::set(&h, tab, &body["rules"], &by)?}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/calls/<id>` `{"yes": true, "why": ""}`: a person says yes or no to a call
/// that a rule of an application made wait (`crate::app_rules`). No agent says it.
async fn post_call_yes(
    State(h): State<Http>,
    pass: Pass,
    unproven: Unproven,
    UrlPath(id): UrlPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let run = blocking(move || {
        let by = match drive_who(
            &h,
            &pass,
            unproven.is_some(),
            body["agent"].as_str().unwrap_or(""),
        ) {
            crate::drive::Who::Person(p) => p,
            crate::drive::Who::Agent(_) => bail!("Only a person says yes to a call that waits."),
        };
        let Some(yes) = body["yes"].as_bool() else {
            bail!("Give yes: true or false.");
        };
        // a member answers for an agent of their own only: the call runs under the sign-in
        // of the agent's person
        if pass
            .as_ref()
            .is_some_and(|w| w.0.kind == "person" && w.0.role == "member")
        {
            let agent = crate::app_rules::agent_of_call(&h, &id)
                .ok_or_else(|| anyhow!("No call {id:?} waits."))?;
            if h.load()?.person_of_agent(&agent) != by {
                bail!("This call is of {agent}, an agent of another person: only its person or an owner answers it.");
            }
        }
        Ok(
            json!({"call": crate::app_rules::decide(&h, &id, yes, &by, body["why"].as_str().unwrap_or("").trim())?}),
        )
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `GET /api/attention`: what a person must see and no agent will say: a wake that did
/// not land, a call that waits for a yes.
async fn get_attention(State(h): State<Http>) -> Response {
    let run = blocking(move || {
        Ok(json!({
            "late_wakes": crate::late::late(&h),
            "calls": crate::app_rules::waiting(&h),
        }))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `GET /api/record/call?id=`: one call in an application, with its input and what came
/// back, for the person's screen.
async fn get_record_call(
    State(h): State<Http>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let run =
        blocking(move || crate::record::call(&h, q.get("id").map(String::as_str).unwrap_or("")));
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `GET /api/record?agent=&system=&person=&day=&for=`: the one record of the team
/// (`crate::record`). With `for` (a session of an agent asks) the answer is words;
/// else it is data for the person's screen.
async fn get_record(
    State(h): State<Http>,
    pass: Pass,
    unproven: Unproven,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let run = blocking(move || {
        let f = crate::record::Filter::of(&json!(q));
        let asks = q.get("for").map(String::as_str).unwrap_or("");
        let who = drive_who(&h, &pass, unproven.is_some(), asks);
        if matches!(who, crate::drive::Who::Agent(_)) {
            Ok(json!({"text": crate::record::words(&h, &who, &f)?}))
        } else {
            crate::record::json_of(&h, &who, &f)
        }
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `GET /api/drive?path=`: a folder or a file of the drive as data, for a person.
async fn get_drive(
    State(h): State<Http>,
    pass: Pass,
    unproven: Unproven,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let run = blocking(move || {
        let who = drive_who(&h, &pass, unproven.is_some(), "");
        let path = q.get("path").map(String::as_str).unwrap_or("");
        h.drive
            .entries(&h.load()?, &who, path)
            .map_err(anyhow::Error::msg)
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `GET /admin`: the pages of the workspace, as one page that reads the routes of the
/// service. The page holds no data of the team: each of its requests is checked as any
/// other request.
async fn get_admin() -> Response {
    (
        [
            (axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
            (
                axum::http::header::CONTENT_SECURITY_POLICY,
                "default-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'",
            ),
        ],
        include_str!("admin.html"),
    )
        .into_response()
}

/// `GET /api/drive/access`: the access rules of the drive.
async fn get_drive_access(State(h): State<Http>) -> Response {
    Json(json!({"rules": h.drive.rules()})).into_response()
}

/// `POST /api/drive/access` `{"path", "read": [...], "write": [...]}`: a person sets the
/// rule of one path; two empty lists take it away. No agent sets a rule.
async fn post_drive_access(State(h): State<Http>, pass: Pass, Json(body): Json<Value>) -> Response {
    let run = blocking(move || {
        if pass.as_ref().is_some_and(|w| w.0.kind != "person") || !body["agent"].is_null() {
            bail!("Only a person sets an access rule of the drive.");
        }
        let list = |k: &str| -> Vec<String> {
            body[k]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        };
        let by = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
        let rules = h.drive.set_rule(
            &h.load()?,
            &by,
            body["path"].as_str().unwrap_or(""),
            &list("read"),
            &list("write"),
        )?;
        Ok(json!({"rules": rules}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

async fn get_changes(State(h): State<Http>) -> Response {
    match blocking(move || {
        Ok(crate::feed::newest(&h.dir, 300)
            .iter()
            .map(|e| {
                json!({
                    "at": e.at, "app": e.source, "kind": e.kind,
                    "title": e.title, "detail": e.detail, "url": e.url,
                })
            })
            .collect::<Vec<Value>>())
    })
    .await
    {
        Ok(list) => Json(json!({"changes": list})).into_response(),
        Err(e) => bad(e),
    }
}

/// The applications of the team (`crate::applications`), for the person's screen.
async fn get_applications(State(h): State<Http>, pass: Pass) -> Response {
    let reader = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || crate::applications::list_for(&h, &reader)).await {
        Ok(list) => Json(json!({"applications": list})).into_response(),
        Err(e) => bad(e),
    }
}

/// A person connects an application by its link (`{"link", "title", "code"}`), takes one out of
/// the team (`{"remove": "<id>"}`), or turns an agent on or off for one
/// (`{"access": {"id", "agent", "on"}}`). The application itself is not touched.
async fn post_applications(State(h): State<Http>, pass: Pass, Json(body): Json<Value>) -> Response {
    let person = match &pass {
        Some(w) => w.0.kind == "person",
        None => crate::hosted::get().is_none(),
    };
    if !person {
        return refused(anyhow!(
            "only a person connects an application or takes one out"
        ));
    }
    match blocking(move || {
        if let Some(id) = body["remove"].as_str() {
            owner_only(&pass, "takes an application out")?;
            let ws = h.load()?;
            let known = ws
                .tabs
                .iter()
                .any(|t| t.id == id && crate::applications::kind_of(t).is_some());
            if !known {
                bail!("no application {id:?} in the team");
            }
            h.remove_tab(id)?;
            // an application that lived in the workspace: its folder is set aside, not
            // removed, and a later application with the same id starts empty
            crate::inapp::set_aside(&h, id);
            // its sign-in and its feed go with it: a later application may get the same id
            if let Some(signins) = &h.signins {
                signins.remove_all(id);
            }
            crate::feed::turn_off(&h.dir, id)?;
            crate::page_read::forget(&h, id);
            return Ok(json!({"removed": id}));
        }
        // a person installs an application: one that comes with Dolton (its name), one of
        // a repository on GitHub (its address), or the files of a folder that the command
        // line read (`{"from", "files": [{"path", "base64"}]}`). `allow`: the person says
        // yes to the page of an application from outside at the install.
        if !body["install"].is_null() {
            let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
            let bundle = match &body["install"] {
                Value::String(source) => crate::kit::named(source)?,
                v => {
                    let files: Vec<(String, Vec<u8>)> = v["files"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|f| {
                            Some((
                                f["path"].as_str()?.to_string(),
                                base64::Engine::decode(
                                    &base64::engine::general_purpose::STANDARD,
                                    f["base64"].as_str()?,
                                )
                                .ok()?,
                            ))
                        })
                        .collect();
                    crate::kit::from_files(&files, v["from"].as_str().unwrap_or("a folder"))?
                }
            };
            let outside = !bundle.from.is_empty();
            let from = bundle.from.clone();
            let allowed = (outside && body["allow"] == true).then_some(me.as_str());
            let tab = crate::kit::install(&h, bundle, body["title"].as_str().unwrap_or(""), "", allowed)?;
            return Ok(json!({
                "id": tab.id, "title": tab.title, "kind": "hosted", "from": from,
                "waits": outside && allowed.is_none(),
            }));
        }
        // a person makes an application that lives in the workspace: it starts from the
        // starter of the kit
        if let Some(title) = body["make"].as_str() {
            let start = crate::kit::built_in(crate::kit::STARTER).ok_or_else(|| anyhow!("the starter is not there"))?;
            if title.trim().is_empty() {
                bail!("Give the name of the application.");
            }
            let tab = crate::kit::install(&h, start, title, "", None)?;
            return Ok(json!({
                "id": tab.id, "title": tab.title, "kind": "hosted",
                "application": {
                    "id": tab.id, "title": tab.title, "kind": "hosted", "address": "",
                    "signed_in": null, "reads": null, "gateway": true,
                    "off": [], "read": [], "daily": 0, "by_agent": "",
                },
            }));
        }
        // a person turns their own sign-in on for a page that an agent connected
        if let Some(id) = body["sign_in"].as_str() {
            let tab = crate::applications::use_sign_in(&h, id)?;
            return Ok(json!({"id": tab.id, "by_agent": tab.by_agent}));
        }
        // a person opens the page of a tool of their own (Dolton looks again for its MCP
        // server), or confirms the server that its site names at another site
        if let Some(id) = body["mcp"]["id"].as_str() {
            let tab = if body["mcp"]["confirm"] == true {
                crate::own_tool::confirm(&h, id)?
            } else {
                crate::own_tool::look_for(&h, id)?
            };
            return Ok(json!({"id": tab.id, "mcp": tab.mcp, "mcp_named": tab.mcp_named}));
        }
        // a person sets the level of one agent, or the limit of one day, for one application
        if let (Some(id), Some(level)) = (body["access"]["id"].as_str(), body["access"]["level"].as_str()) {
            keeps_known(&h, &pass, body["access"]["agent"].as_str().unwrap_or(""))?;
            let tab = crate::applications::set_level(
                &h,
                id,
                body["access"]["agent"].as_str().unwrap_or(""),
                level,
            )?;
            return Ok(json!({"id": tab.id, "off": tab.off, "read": tab.read}));
        }
        // a person chooses the level of the agents that join later
        if let (Some(id), Some(level)) = (
            body["access"]["id"].as_str(),
            body["access"]["new_agents"].as_str(),
        ) {
            owner_only(&pass, "sets the level of the agents that join later")?;
            let tab = crate::applications::set_new_level(&h, id, level)?;
            return Ok(json!({"id": tab.id, "new_agents": tab.level_of_new()}));
        }
        if let (Some(id), Some(daily)) = (body["access"]["id"].as_str(), body["access"]["daily"].as_u64()) {
            owner_only(&pass, "sets the limit of one day of an application")?;
            let tab = crate::applications::set_daily(&h, id, daily.min(100_000) as u32)?;
            return Ok(json!({"id": tab.id, "daily": tab.daily}));
        }
        // a person turns one agent on or off for one application
        if let Some(id) = body["access"]["id"].as_str() {
            keeps_known(&h, &pass, body["access"]["agent"].as_str().unwrap_or(""))?;
            let tab = crate::applications::set_access(
                &h,
                id,
                body["access"]["agent"].as_str().unwrap_or(""),
                body["access"]["on"] == true,
            )?;
            return Ok(json!({"id": tab.id, "off": tab.off}));
        }
        let tab = crate::applications::connect(
            &h,
            body["link"].as_str().unwrap_or(""),
            body["title"].as_str().unwrap_or(""),
            body["code"].as_str().unwrap_or(""),
        )?;
        // a product that asks for no sign-in is open to the person who connected it at once
        if let (Some(signins), Ok((_, server))) = (&h.signins, crate::own_tool::sign_in_at(&h, &tab.id)) {
            let by = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
            let _ = signins.open_to(&tab.id, &server, &by);
        }
        Ok(json!({
            "application": {
                "id": tab.id, "title": tab.title,
                "kind": crate::applications::kind_of(&tab).map(|k| k.as_str()),
                "address": crate::applications::address_of(&tab),
                "gateway": crate::applications::through_dolton(&h, &tab), "off": tab.off, "read": tab.read, "daily": tab.daily,
                "by_agent": tab.by_agent,
                "mcp": crate::own_tool::is_own_tool(&tab).then_some(&tab.mcp), "mcp_named": tab.mcp_named,
            }
        }))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// `POST /api/setup`: an agent sets up the workspace on the word of its person (the tool
/// `setup`): it connects an application (`connect`: a link, or the name of a product of
/// the list; `title`; `code`: the repository of an app's code), or brings a repository in
/// as a project (`project`). Only the team's own service calls it, for an agent. A
/// sign-in to a product stays with the person: the agent's request to sign in goes to the
/// person's Needs you. The act is kept as a claim of the agent.
async fn post_setup(State(h): State<Http>, pass: Pass, Json(body): Json<Value>) -> Response {
    let agent = body["agent"].as_str().unwrap_or("").trim().to_string();
    if pass.is_some() || agent.is_empty() {
        return refused(anyhow!(
            "an agent sets up the workspace with its tool setup"
        ));
    }
    let run = blocking(move || {
        h.load()?.agent(&agent)?;
        let word = |k: &str| body[k].as_str().unwrap_or("").trim().to_string();
        if !word("project").is_empty() {
            let repo = h.add_repo(&word("project"), "", &Who::agent(&agent))?;
            let _ = crate::claims::state(
                &h,
                crate::claims::By::Agent(&agent),
                &crate::claims::New {
                    about: format!("project {}", repo.folder),
                    says: format!(
                        "The repository {} is a project of the workspace: {agent} brought it in on the word of its person.",
                        repo.name
                    ),
                    source: "the tool setup".into(),
                    ..Default::default()
                },
            );
            return Ok(json!({"text": format!(
                "The repository {} is the project \"{}\" of the workspace now. Give project \"{}\" with ask and claim when your words are about it.",
                repo.name, repo.folder, repo.folder
            )}));
        }
        if !word("make").is_empty() {
            let start = crate::kit::built_in(crate::kit::STARTER)
                .ok_or_else(|| anyhow!("the starter is not there"))?;
            let tab = crate::kit::install(&h, start, &word("make"), &agent, None)?;
            return Ok(json!({"text": format!(
                "\"{}\" is an application of the workspace now, and it lives here: the workspace is its host. It starts as a list with the kit of Dolton (the collection items): change its page into what your person asked for. Its tools are ready: app (tab: \"{}\") says how to write its page and its records, and the guide of the kit says how the page is built (read_file with part kit and path guide.md). The people of the team see it under Applications.",
                tab.title, tab.title
            )}));
        }
        if !word("install").is_empty() {
            let bundle = crate::kit::named(&word("install"))?;
            let outside = !bundle.from.is_empty();
            let tab = crate::kit::install(&h, bundle, &word("title"), &agent, None)?;
            return Ok(json!({"text": format!(
                "\"{}\" is installed: it is an application of the workspace now, with its page and no records. Its tools are ready: app (tab: \"{}\").{} The people of the team see it under Applications.",
                tab.title, tab.title,
                if outside { " It came from outside the workspace, so its page reads and writes nothing of the team yet: tell your person to open it under Applications and to allow its page." } else { "" }
            )}));
        }
        let given = word("connect");
        if given.is_empty() {
            bail!("Give connect (the link of an application, or the name of a product such as Linear) or project (a GitHub repository, owner/name).");
        }
        let (link, title) = match crate::applications::integration(&given) {
            Some((name, address)) => (address.to_string(), name.to_string()),
            None => (given.clone(), word("title")),
        };
        let had: Vec<String> = h.load()?.tabs.iter().map(|t| t.id.clone()).collect();
        let tab = crate::applications::connect(&h, &link, &title, &word("code")).map_err(|e| {
            anyhow!(
                "{e:#} The products that connect by name: {}.",
                crate::applications::INTEGRATIONS
                    .iter()
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })?;
        let kind = crate::applications::kind_of(&tab);
        if had.contains(&tab.id) {
            return Ok(json!({"text": format!("\"{}\" is in the workspace already.", tab.title)}));
        }
        let tab = h.change_tab(&tab.id, |t| {
            t.by_agent = agent.clone();
            Ok(())
        })?;
        let _ = crate::claims::state(
            &h,
            crate::claims::By::Agent(&agent),
            &crate::claims::New {
                about: format!("application {}", tab.title),
                says: format!(
                    "{} is connected to the workspace: {agent} connected it on the word of its person.",
                    tab.title
                ),
                source: format!("the tool setup, {}", crate::applications::address_of(&tab)),
                ..Default::default()
            },
        );
        let text = if kind == Some(crate::applications::Kind::Mcp) {
            // the sign-in is the person's: the request shows in their Needs you, with a
            // link to the page of the application
            let asked = crate::talk::say(
                &h,
                &agent,
                "person",
                &format!(
                    "{} open {} under Applications and press Sign in. I connected it for the work that you asked for. After your sign-in your agents can use it. Each other person of the workspace signs in for themself.",
                    crate::talk::signin_ask(&tab.title), tab.title
                ),
                "",
            );
            format!(
                "\"{}\" is connected. Each person signs in to it for their own agents: {}. After the sign-in of your person, you use it with the tool app.",
                tab.title,
                if asked.is_ok() {
                    "the request to sign in is in the person's Needs you"
                } else {
                    "ask your person to open it under Applications and to sign in"
                }
            )
        } else if kind == Some(crate::applications::Kind::Web) {
            format!(
                "\"{}\" is connected. Each agent reads it through Dolton now: app with tool read_page. Dolton reads it as a visitor sees it, with no sign-in of your person, because an agent connected it. When the page needs the person's sign-in, the person turns it on on the page of \"{}\" under Applications.",
                tab.title, tab.title
            )
        } else {
            format!(
                "\"{}\" is connected. Agents work in it with their own tools.",
                tab.title
            )
        };
        Ok(json!({"text": text}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

/// The claims of the team (`crate::claims`): the things with their current claim, and
/// what is to check. With `project`: of one project.
/// With `for`: in words for an agent (the tool `claim`).
async fn get_claims(State(h): State<Http>, Query(q): Query<HashMap<String, String>>) -> Response {
    let run = blocking(move || {
        let project = q
            .get("project")
            .map(String::as_str)
            .filter(|p| !p.trim().is_empty());
        if q.contains_key("for") {
            return Ok(json!({"text": crate::claims::words(&h.dir, project, 20)}));
        }
        let all = crate::claims::all(&h.dir);
        Ok(json!({"things": crate::claims::things(&all, project)}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// Someone states a claim: `{"about", "says", "source", …}` (`crate::claims::New`). An
/// agent states its own (`"agent"`: said, or shown when it read the evidence). A person
/// of the team confirms. The person's app states what a check with no model found
/// (`"sensor": true`: the state of a pull request).
async fn post_claims(State(h): State<Http>, pass: Pass, Json(body): Json<Value>) -> Response {
    let agent = body["agent"].as_str().unwrap_or("").trim().to_string();
    let sensor = body["sensor"] == true;
    let person = match &pass {
        Some(w) if w.0.kind == "person" => true,
        Some(w) if w.0.name == agent => false,
        Some(_) => return refused(anyhow!("an agent states its own claims only")),
        // no pass: the team's own service speaks for an agent; on this computer, the person
        None if !agent.is_empty() => false,
        None if crate::hosted::get().is_none() => true,
        None => {
            return refused(anyhow!(
                "only an agent or a person of the team states a claim"
            ))
        }
    };
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    let run = blocking(move || {
        let new: crate::claims::New =
            serde_json::from_value(body).map_err(|e| anyhow!("the claim is not readable: {e}"))?;
        let by = match (person, sensor) {
            (true, true) => crate::claims::By::Dolton,
            (true, false) => crate::claims::By::Person(&me),
            (false, _) => crate::claims::By::Agent(&agent),
        };
        let claim = crate::claims::state(&h, by, &new)?;
        let text = format!(
            "Claim {} is kept: {}: {} ({} by {}; source: {}). Every agent of the team reads it at its start, and the person sees it in Context.",
            claim.id, claim.about, claim.says, claim.kind, claim.by, claim.source
        );
        Ok(json!({"claim": claim, "text": text}))
    });
    match run.await {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

/// The address of the page of an application that lives in the workspace, for the person
/// who asks: it works for `crate::inapp::TOKEN_HOURS`, for that application only.
async fn get_application_page(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!("only a person opens the page of an application"));
    }
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        Ok(json!({
            "url": crate::inapp::open(&h, &id, &me)?,
            "version": crate::inapp::page_version(&h, &id),
            // an agent has a change of this application in work
            "draft": crate::inapp::draft(&h, &id),
            // a copy from another workspace, and if its page may read the team
            "copied": crate::inapp::copy_origin(&h, &id),
        }))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

#[derive(Deserialize)]
struct AllowReq {
    on: bool,
}

/// `POST /api/applications/{id}/allow` `{on}`: a person lets the page of a copy from
/// another workspace read the team and write to agents, or takes that back.
async fn post_application_allow(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<AllowReq>,
) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!("only a person allows the page of a copy"));
    }
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        crate::inapp::allow_copy(&h, &id, req.on, &me)?;
        Ok(json!({"copied": crate::inapp::copy_origin(&h, &id)}))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

#[derive(Deserialize)]
struct ShareReq {
    /// `view`, `change` or `off`.
    #[serde(default)]
    level: Option<String>,
    /// The readers of the link may take a copy of the application.
    #[serde(default)]
    copy: Option<bool>,
    /// The readers of the link may leave a comment for the person.
    #[serde(default)]
    comments: Option<bool>,
}

/// The link for everybody of an application that lives in the workspace: `GET` says if it
/// is on, `POST {level}` turns it on (`view`, `change`) or off (`off`). Only a person.
async fn get_application_share(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
) -> Response {
    application_share(h, pass, id, None).await
}

async fn post_application_share(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<ShareReq>,
) -> Response {
    application_share(h, pass, id, Some(req)).await
}

async fn application_share(h: Http, pass: Pass, id: String, req: Option<ShareReq>) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!("only a person shares an application with a link"));
    }
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        crate::inapp::tab(&h, &id)?;
        if let Some(req) = req {
            if let Some(level) = req.level {
                crate::inapp::set_share(&h, &id, &level, &me)?;
            }
            if let Some(copy) = req.copy {
                crate::inapp::set_copy(&h, &id, copy)?;
            }
            if let Some(comments) = req.comments {
                crate::inapp::set_comments(&h, &id, comments)?;
            }
        }
        let now = crate::inapp::share(&h, &id);
        Ok(json!({
            "url": crate::inapp::share_address(&h, &id)?,
            "level": now.as_ref().map(|n| n["level"].clone()),
            "copy": now.as_ref().is_some_and(|n| n["copy"] == true),
            "comments": now.as_ref().is_some_and(|n| n["comments"] != false),
        }))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

#[derive(Deserialize)]
struct LaterReq {
    /// Take the later version of the original as a draft.
    #[serde(default)]
    take: bool,
    /// The draft of the later version becomes the person's page.
    #[serde(default)]
    r#use: bool,
    /// The person says yes: their own changes of the page go.
    #[serde(default)]
    replace: bool,
    /// Put the draft of the later version away.
    #[serde(default)]
    drop: bool,
}

/// A later version of the original of a copy: `GET` says if one is ready, `POST {take}`
/// makes it a draft, `POST {use}` makes the draft the person's page, and `POST {drop}`
/// puts the draft away. Only a person.
async fn get_application_later(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
) -> Response {
    application_later(h, pass, id, None).await
}

async fn post_application_later(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<LaterReq>,
) -> Response {
    application_later(h, pass, id, Some(req)).await
}

async fn application_later(h: Http, pass: Pass, id: String, req: Option<LaterReq>) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!(
            "only a person takes a later version of an application"
        ));
    }
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        if let Some(req) = req {
            if req.take {
                crate::inapp::later_take(&h, &id, &me)?;
            }
            if req.r#use {
                crate::inapp::later_use(&h, &id, req.replace)?;
            }
            if req.drop {
                crate::inapp::later_drop(&h, &id)?;
            }
        }
        let mut now = crate::inapp::later(&h, &id)?;
        if now["draft"] == true {
            // where the person looks at the draft before it replaces their page
            now["look"] = json!(crate::inapp::draft_address(&h, &id, &me)?);
        }
        Ok(now)
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

#[derive(Deserialize)]
struct ExportQuery {
    /// The records and the files that were put in go with the export.
    #[serde(default)]
    records: Option<String>,
}

/// The files of an application that lives in the workspace, as one folder that opens in
/// a browser with no Dolton. `?records=1`: with its records and the files that were put
/// in. Only a person.
async fn get_application_export(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<ExportQuery>,
) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!("only a person exports an application"));
    }
    match blocking(move || crate::inapp::export(&h, &id, q.records.as_deref() == Some("1"))).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

#[derive(Deserialize)]
struct GuestCommentReq {
    app: String,
    id: String,
    /// The agent that gets the comment, in a message of the person. None: the comment
    /// is put away.
    #[serde(default)]
    send: Option<String>,
    /// What the person asks the agent to do with it.
    #[serde(default)]
    note: String,
}

/// The comments that guests of a link for everybody left for the person: `GET` lists
/// the ones that wait, `POST {app, id, send, note}` sends one on to an agent, and
/// `POST {app, id}` puts one away. Only a person: no agent reads them here.
async fn get_guest_comments(State(h): State<Http>, pass: Pass) -> Response {
    guest_comments(h, pass, None).await
}

async fn post_guest_comments(
    State(h): State<Http>,
    pass: Pass,
    Json(req): Json<GuestCommentReq>,
) -> Response {
    guest_comments(h, pass, Some(req)).await
}

async fn guest_comments(h: Http, pass: Pass, req: Option<GuestCommentReq>) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!("only a person reads the comments of guests"));
    }
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        if let Some(req) = req {
            if !crate::inapp::guest_comments(&h, &me)?
                .iter()
                .any(|c| c["app"] == req.app.as_str() && c["id"] == req.id.as_str())
            {
                bail!("this comment does not wait for you: it was sent on or put away");
            }
            crate::inapp::guest_comment_done(
                &h,
                &req.app,
                &req.id,
                &me,
                req.send.as_deref(),
                &req.note,
            )?;
        }
        Ok(json!({"comments": crate::inapp::guest_comments(&h, &me)?}))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

#[derive(Deserialize)]
struct DevicesReq {
    /// Make a link for another device.
    #[serde(default)]
    link: bool,
    /// End the browser of this id.
    #[serde(default)]
    end: Option<String>,
}

/// The browsers that are the person for an application that lives in the workspace:
/// `GET` lists them, `POST {link: true}` makes a link for another device (one time), and
/// `POST {end}` ends one. Only a person. A workspace on the person's computer answers
/// its own computer only: it says so (`here`) and makes no link.
async fn get_application_devices(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
) -> Response {
    application_devices(h, pass, id, None).await
}

async fn post_application_devices(
    State(h): State<Http>,
    pass: Pass,
    UrlPath(id): UrlPath<String>,
    Json(req): Json<DevicesReq>,
) -> Response {
    application_devices(h, pass, id, Some(req)).await
}

async fn application_devices(h: Http, pass: Pass, id: String, req: Option<DevicesReq>) -> Response {
    if pass.as_ref().is_some_and(|w| w.0.kind != "person") {
        return refused(anyhow!(
            "only a person opens an application on another device"
        ));
    }
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        crate::inapp::tab(&h, &id)?;
        let here = crate::hosted::get().is_none();
        let mut link = None;
        if let Some(req) = req {
            if let Some(end) = req.end {
                crate::inapp::device_end(&h, &id, &me, &end)?;
            }
            if req.link {
                if here {
                    bail!("this workspace is on your computer and answers this computer only: another device cannot reach it");
                }
                link = Some(crate::inapp::device_link(&h, &id, &me)?);
            }
        }
        Ok(json!({
            "here": here,
            "link": link,
            "minutes": crate::inapp::DEVICE_LINK_MINUTES,
            "days": crate::inapp::DEVICE_DAYS,
            "devices": crate::inapp::devices(&h, &id, &me),
        }))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => refused(e),
    }
}

/// The conversations of the team, the newest first, for the person's screen.
async fn get_talk_conversations(State(h): State<Http>, pass: Pass) -> Response {
    let me = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        // the acts of an agent that worked on no conversation: its own page shows them
        let loose: Vec<Value> = crate::talk::act_lines(&h)?
            .into_iter()
            .filter(|l| l["thread"].as_str().is_none_or(str::is_empty))
            .collect();
        // the news of the service to an agent is no conversation: the list does not
        // hold it. The news that still waits is given apart, for the wake of a team on
        // this computer
        let (news, list): (Vec<Value>, Vec<Value>) = crate::talk::threads(&h)?
            .into_iter()
            .partition(|c| c["news"] == true);
        let news: Vec<Value> = news.into_iter().filter(|c| c["done"] != true).collect();
        Ok((list, news, loose))
    })
    .await
    {
        Ok((mut list, news, loose)) => {
            // a question waits for its own person: for the other people of the team it
            // is work that waits for that person, and not a thing in their Needs you
            for c in &mut list {
                let theirs = c["person"].as_str().is_some_and(|p| p != me);
                if c["state"] == "needs_you" && theirs {
                    c["state"] = json!("waiting");
                    c["turn"] = c["person"].clone();
                    c["turn_name"] = c["person_name"].clone();
                }
            }
            Json(json!({"conversations": list, "news": news, "acts": loose, "me": me}))
                .into_response()
        }
        Err(e) => bad(e),
    }
}

/// The repositories of the team, each with its app (when an app of the team has the same
/// code).
async fn get_repos(State(h): State<Http>) -> Response {
    match blocking(move || {
        let ws = h.load()?;
        let repos: Vec<Value> = ws
            .repos
            .iter()
            .map(|r| {
                let app = ws.tabs.iter().find(|t| {
                    crate::workspace::repo_of(&t.repo)
                        .is_some_and(|(name, _)| name.eq_ignore_ascii_case(&r.name))
                });
                json!({
                    "id": r.id, "name": r.name, "url": r.url, "folder": r.folder, "at": r.at,
                    "app": app.map(|t| json!({"id": t.id, "title": t.title})),
                })
            })
            .collect();
        Ok(json!({"repos": repos}))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

/// The person brings a repository into the team (`{"repo", "project"}`), or takes one
/// out of the list (`{"remove": "<id>"}`).
async fn post_repos(State(h): State<Http>, pass: Pass, Json(body): Json<Value>) -> Response {
    let person = match &pass {
        Some(w) => w.0.kind == "person",
        None => crate::hosted::get().is_none(),
    };
    if !person {
        return refused(anyhow!(
            "only a person changes the repositories of the team"
        ));
    }
    let by = person_of(&h, pass.as_ref().map(|w| &w.0)).id;
    match blocking(move || {
        if let Some(id) = body["remove"].as_str() {
            h.remove_repo(id, &Who::person(&by))?;
            return Ok(json!({"removed": id}));
        }
        let repo = h.add_repo(
            body["repo"].as_str().unwrap_or(""),
            body["project"].as_str().unwrap_or(""),
            &Who::person(&by),
        )?;
        Ok(json!({"repo": repo}))
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(e) => bad(e),
    }
}

async fn delete_session(State(h): State<Http>, UrlPath(session): UrlPath<String>) -> Response {
    let was = h.sessions.end(&session);
    Json(json!({"ended": was})).into_response()
}

/// What the service answers at an address that it has none for: the pages of a team are
/// in the Dolton app.
/// `GET /_frame/team`: the gateway of a hosted workspace answers this address with the
/// team of the person, before the request comes here. A workspace with no gateway in
/// front has no team, and this answer says so: the page asks one time.
async fn get_no_team() -> Json<Value> {
    Json(json!({}))
}

async fn no_page() -> Response {
    (
        StatusCode::NOT_FOUND,
        "Dolton has no page at this address. The page of the workspace is at /home.",
    )
        .into_response()
}

/// The interface of the service: what the person's Dolton app reads and writes, what a
/// session of an agent calls behind its tools, and `/mcp` for the agents.
pub fn router(h: Http) -> Router {
    Router::new()
        .route("/api/workspace", get(get_workspace))
        .route("/api/workspace/name", post(post_workspace_name))
        .route("/api/check", get(get_check))
        .route(
            "/api/workspace/messages",
            get(get_workspace_messages).post(post_workspace_messages),
        )
        .route("/api/workspace/updates", post(post_workspace_updates))
        // the agents of the team
        .route("/api/agents", post(post_agent))
        .route("/api/agents/{name}", delete(delete_agent))
        // the keys of the bots in a cloud that the person let into a team on this computer
        .route("/api/agents/{name}/messages", post(post_agent_message))
        // what one agent reaches: the page on which a person picks it
        .route(
            "/api/agents/{name}/access",
            get(get_agent_access).post(post_agent_access),
        )
        .route("/api/messages", post(post_message))
        .route("/api/sessions", post(post_session))
        .route("/api/sessions/{session}", delete(delete_session))
        // the mailbox of each agent
        .route("/api/inbox", get(get_inbox))
        .route("/api/inbox/wait", post(post_inbox_wait))
        .route("/api/inbox/news", post(post_inbox_news))
        .route("/api/inbox/release", post(post_inbox_release))
        // the talk between the agents, and their cards
        .route("/api/applications/{id}/page", get(get_application_page))
        .route(
            "/api/applications/{id}/share",
            get(get_application_share).post(post_application_share),
        )
        .route("/api/applications/{id}/allow", post(post_application_allow))
        // the rules of one application: what a call of one of its tools must be like
        .route(
            "/api/applications/{id}/rules",
            get(get_application_rules).post(post_application_rules),
        )
        .route("/api/applications/{id}/tools", get(get_application_tools))
        .route("/api/calls/{id}", post(post_call_yes))
        .route(
            "/api/applications/{id}/later",
            get(get_application_later).post(post_application_later),
        )
        .route("/api/applications/{id}/export", get(get_application_export))
        .route(
            "/api/guest-comments",
            get(get_guest_comments).post(post_guest_comments),
        )
        .route(
            "/api/applications/{id}/devices",
            get(get_application_devices).post(post_application_devices),
        )
        .route("/api/talk/agents", get(get_talk_agents))
        .route("/api/talk/card", post(post_talk_card))
        .route("/api/talk/say", post(post_talk_say))
        .route("/api/talk/conversations", get(get_talk_conversations))
        .route("/api/claims", get(get_claims).post(post_claims))
        // the boards: where the people and the agents lay work out and decide on it
        // the applications that the team connected
        .route(
            "/api/applications",
            get(get_applications).post(post_applications),
        )
        .route("/api/setup", post(post_setup))
        .route("/api/connector/call", post(post_connector_call))
        .route("/api/connectors/activity", get(get_connector_activity))
        .route(
            "/api/connectors/{id}/feed",
            post(post_connector_feed).get(get_connector_feed),
        )
        .route("/api/connectors/{id}/signin", post(post_connector_signin))
        .route("/api/connectors/{id}/signout", post(post_connector_signout))
        .route("/api/connectors/callback", post(post_connector_callback))
        .route("/api/connector/next", get(get_connector_next))
        .route("/api/connector/done", post(post_connector_done))
        .route("/api/changes", get(get_changes))
        // the drive of the team: its files, their history and their access rules
        .route("/api/record", get(get_record))
        .route("/api/record/call", get(get_record_call))
        .route("/api/drive", get(get_drive).post(post_drive))
        .route("/api/talk/messages", get(get_messages).post(post_messages))
        .route(
            "/api/drive/upload",
            post(post_drive_upload).layer(axum::extract::DefaultBodyLimit::max(
                crate::extract::DOCUMENT_MOST as usize + 1024,
            )),
        )
        // what the person must see: a feed that stopped, a wake that did not land
        .route("/api/attention", get(get_attention))
        // the public page that an agent reads to join by itself, with its version
        .route("/prompt", get(get_prompt))
        .route("/prompt.md", get(get_prompt))
        .route("/guide", get(get_guide))
        .route("/guide.md", get(get_guide))
        .route("/prompt/version", get(get_prompt_version))
        .route("/api/runner/tick", post(post_runner_tick))
        // the pages of the workspace, for a person in a browser (`admin.html`)
        .route("/admin", get(get_admin))
        .route("/home", get(get_admin))
        // (the address that `dolton open` prints, with no path, leads to the page)
        .route("/", get(|| async { axum::response::Redirect::to("/home") }))
        .route(
            "/api/drive/access",
            get(get_drive_access).post(post_drive_access),
        )
        // the context, the projects and the repositories
        .route("/api/context", get(get_context))
        .route("/api/projects/remove", post(post_project_remove))
        .route("/api/repos", get(get_repos).post(post_repos))
        // the MCP server over Streamable HTTP, for the agents of the team
        .route(
            "/mcp",
            post(crate::mcp_http::post)
                .delete(crate::mcp_http::delete)
                .get(crate::mcp_http::get),
        )
        // the page asks for the team of a hosted workspace: here there is none
        .route("/_frame/team", get(get_no_team))
        // the picture in the tab of the browser, for each page of the service
        .route(
            "/favicon.ico",
            get(|| async {
                (
                    [
                        (axum::http::header::CONTENT_TYPE, "image/svg+xml"),
                        (axum::http::header::CACHE_CONTROL, "public, max-age=86400"),
                    ],
                    dolton_core::MARK_SVG,
                )
            }),
        )
        .fallback(no_page)
        .with_state(h)
}

/// The address of the service's own port: this computer only.
const BIND: &str = "127.0.0.1";

/// Serve on this computer's port `port` from a thread of its own with its own runtime.
/// Returns the address once it is bound.
pub fn serve(port: u16, h: Http) -> Result<String> {
    let addr = format!("{BIND}:{port}");
    crate::talk::repair_person_word(&h);
    crate::notice::feeds_left(&h);
    crate::notice::catch_up(&h);
    // the inbox reads the conversations of the team while the service runs
    h.inbox.follow();
    h.follow_presence();
    // what changes in a connected product is read for the products that a person turned
    // on: it is the list of changes of an application
    h.follow_feeds();
    h.follow_late();
    // the claims of before show as a page of the shared notes from the start
    crate::claims::write_page(&h.dir);
    let (tx, rx) = std::sync::mpsc::channel::<Result<String>>();
    std::thread::Builder::new()
        .name("http".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(Err(e.into()));
                    return;
                }
            };
            rt.block_on(async move {
                let listener = match tokio::net::TcpListener::bind((BIND, port)).await {
                    Ok(l) => l,
                    Err(e) => {
                        let _ = tx.send(Err(anyhow!("binding {addr}: {e}")));
                        return;
                    }
                };
                let bound = format!("http://{}", listener.local_addr().unwrap());
                let _ = tx.send(Ok(bound));
                // a request names this computer, and a page of another website is refused
                // the page of an application that lives in the workspace has no origin: its
                // routes go by the token in the address, and by the host name only
                let pages = crate::guard::host_only_check(crate::inapp::router(h.clone()));
                // an address of the person asks for the key of the person's app, when an
                // app gave this workspace one
                let person = crate::guard::person_hash(&h.dir);
                let app = crate::guard::local_for(router(h), person)
                    .merge(pages)
                    .into_make_service_with_connect_info::<std::net::SocketAddr>();
                if let Err(e) = axum::serve(listener, app).await {
                    tracing::warn!("the http interface ended: {e}");
                }
            });
        })?;
    rx.recv()
        .context("the http thread ended before it was bound")?
}

/// Through the public port, after the pass: a person of the team is not an agent of the
/// roster (a pass of a person never acts as an agent), and a teammate that the team has
/// not seen is one of its people from now on.
async fn teammate(
    State(h): State<Http>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    // the team's name as the gateway's frame keeps it: this team keeps a copy. The name
    // comes with the pass of an agent too, so a team that only agents use has the
    // name that its people read at the door
    if req.extensions().get::<crate::pass::Who>().is_some() {
        let team_name = req
            .headers()
            .get("x-dolton-team-name")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| {
                base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, v).ok()
            })
            .and_then(|b| String::from_utf8(b).ok())
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());
        if let Some(n) = team_name {
            // the name that this service wrote last for this workspace: no read of the
            // workspace for a name that did not change
            static KEPT: std::sync::Mutex<Option<HashMap<std::path::PathBuf, String>>> =
                std::sync::Mutex::new(None);
            let changed = KEPT.lock().unwrap().as_ref().and_then(|k| k.get(&h.dir)) != Some(&n);
            if changed {
                let h2 = h.clone();
                let name = n.clone();
                let run = blocking(move || -> Result<()> {
                    if h2.load()?.name != name {
                        let _guard = h2.trash.lock.lock().unwrap();
                        let mut fresh = h2.load()?;
                        fresh.name = name;
                        h2.save(&fresh)?;
                    }
                    Ok(())
                });
                if run.await.is_ok() {
                    KEPT.lock()
                        .unwrap()
                        .get_or_insert_with(HashMap::new)
                        .insert(h.dir.clone(), n);
                }
            }
        }
    }
    let who = req
        .extensions()
        .get::<crate::pass::Who>()
        .filter(|w| w.kind == "person")
        .cloned();
    // the gateway's runner is no person of the team: its pass opens one address, and
    // it is not put on the list of the people
    if who
        .as_ref()
        .is_some_and(|w| w.name == dolton_core::pass::RUNNER)
    {
        if req.uri().path() == "/api/runner/tick" && req.method() == axum::http::Method::POST {
            return next.run(req).await;
        }
        let no = (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "The pass of the runner opens /api/runner/tick only.", "code": "runner_only"})),
        )
            .into_response();
        return crate::guard::after_body(req, no).await;
    }
    if let Some(w) = who {
        let p = Person {
            id: w.name.clone(),
            display: w.display.clone(),
        };
        let h2 = h.clone();
        let run = blocking(move || -> Result<Option<String>> {
            let ws = h2.load()?;
            if ws.agent(&p.id).is_ok() {
                return Ok(Some(format!("{:?} is an agent of this team: a pass of a person names a person, never an agent", p.id)));
            }
            if p.id == ws.person() {
                return Ok(None);
            }
            if !ws.people.iter().any(|m| m.id == p.id) {
                let _guard = h2.trash.lock.lock().unwrap();
                let mut fresh = h2.load()?;
                if fresh.add_member(&p.id, &p.display) {
                    h2.save(&fresh)?;
                }
            }
            Ok(None)
        });
        match run.await {
            Ok(Some(why)) => {
                let no = (
                    StatusCode::FORBIDDEN,
                    Json(json!({"error": why, "code": "agent_name"})),
                )
                    .into_response();
                return crate::guard::after_body(req, no).await;
            }
            Ok(None) => {}
            Err(e) => return crate::guard::after_body(req, bad(e)).await,
        }
    }
    next.run(req).await
}

/// The public port of a hosted team: the same interface, with the check of the door's
/// pass in front of every request (`crate::pass`). The door checks the origin of a write
/// of a person's app; the service's own port stays for this machine (its sessions).
/// Returns the address once bound.
pub fn serve_public(addr: &str, h: Http, gate: crate::pass::Gate) -> Result<String> {
    let addr = addr.to_string();
    let (tx, rx) = std::sync::mpsc::channel::<Result<String>>();
    std::thread::Builder::new()
        .name("http-public".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(Err(e.into()));
                    return;
                }
            };
            rt.block_on(async move {
                let listener = match tokio::net::TcpListener::bind(addr.as_str()).await {
                    Ok(l) => l,
                    Err(e) => {
                        let _ = tx.send(Err(anyhow!("binding {addr}: {e}")));
                        return;
                    }
                };
                let _ = tx.send(Ok(format!("http://{}", listener.local_addr().unwrap())));
                let team = axum::middleware::from_fn_with_state(h.clone(), teammate);
                // /health answers with no pass: the checks of the host (Fly) reach the machine directly
                let health = Router::new().route("/health", get(|| async { "ok" }));
                // the pages of the applications that live in the workspace: the token in
                // their address lets them in, with no pass of the door
                let app = health
                    .merge(crate::inapp::router(h.clone()))
                    .merge(crate::pass::layer(router(h).layer(team), gate))
                    .into_make_service_with_connect_info::<std::net::SocketAddr>();
                if let Err(e) = axum::serve(listener, app).await {
                    tracing::warn!("the public port ended: {e}");
                }
            });
        })?;
    rx.recv()
        .context("the public port ended before it was bound")?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team(file: &str) -> (tempfile::TempDir, Http) {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("workspace.json"), file).unwrap();
        let h = Http::new(tmp.path());
        (tmp, h)
    }

    #[test]
    fn a_website_is_an_application_that_an_agent_reads_through_the_persons_open_app() {
        let (tmp, h) = team(r#"{"name": "x", "person": "pat", "agents": [], "tabs": []}"#);
        let new = |web: &str, connector: Option<&str>| NewTab {
            connector: connector.map(str::to_string),
            web: Some(web.to_string()),
            title: "Instantly".into(),
            ..NewTab::default()
        };
        // no address of a website, or both kinds at once: no application
        assert!(h.add_tab(&new("http://app.instantly.ai", None)).is_err());
        assert!(h
            .add_tab(&new(
                "https://app.instantly.ai",
                Some("https://mcp.linear.app/mcp")
            ))
            .is_err());
        assert!(h
            .add_tab(&NewTab {
                title: "Notes".into(),
                ..NewTab::default()
            })
            .is_err());
        let tab = h
            .add_tab(&new("https://app.instantly.ai/app", None))
            .unwrap();
        assert_eq!(
            (tab.id.as_str(), tab.web.as_str(), tab.connector.as_str()),
            ("t1", "https://app.instantly.ai/app", "")
        );
        let kept = std::fs::read_to_string(tmp.path().join("workspace.json")).unwrap();
        assert!(
            kept.contains(r#""web": "https://app.instantly.ai/app""#),
            "{kept}"
        );
        // a website is no app of the team; the file does not name the mark
        assert!(!tab.app && !kept.contains(r#""app""#), "{kept}");

        // a page that the person imports as an app by its link alone (no repository): it
        // is marked as an app of the team, and the file keeps the mark
        let page = h
            .add_tab(&NewTab {
                app: true,
                title: "Quote board".into(),
                ..new("https://claude.ai/public/artifacts/abc", None)
            })
            .unwrap();
        assert!(page.app && page.repo.is_empty());
        let kept = std::fs::read_to_string(tmp.path().join("workspace.json")).unwrap();
        assert!(kept.contains(r#""app": true"#), "{kept}");
        // a title that an application has gets a number
        let again = h
            .add_tab(&NewTab {
                title: "quote BOARD".into(),
                ..new("https://claude.ai/public/artifacts/def", None)
            })
            .unwrap();
        assert_eq!(
            (again.id.as_str(), again.title.as_str()),
            ("t3", "quote BOARD (2)")
        );

        // an app that the team built: the website with the address of its code
        let made = h
            .add_tab(&NewTab {
                repo: Some("https://github.com/acme/desk.git/".into()),
                title: "The desk".into(),
                ..new("https://desk.acme.example/", None)
            })
            .unwrap();
        assert_eq!(
            (made.web.as_str(), made.repo.as_str()),
            ("https://desk.acme.example/", "https://github.com/acme/desk")
        );
        // a repository alone runs nowhere, and its address is a whole https address
        let e = h
            .add_tab(&NewTab {
                connector: Some("https://mcp.linear.app/mcp".into()),
                repo: Some("https://github.com/acme/desk".into()),
                title: "x".into(),
                ..NewTab::default()
            })
            .unwrap_err()
            .to_string();
        assert!(e.contains("needs the address where it runs"), "{e}");
        let e = h
            .add_tab(&NewTab {
                repo: Some("git@github.com:acme/desk.git".into()),
                ..new("https://desk.acme.example/", None)
            })
            .unwrap_err()
            .to_string();
        assert!(e.contains("no address of a repository"), "{e}");

        // its tools are known with no app open; a read needs the open app
        let tools = web_call(&h, &tab, "sales", &json!({"tools": true})).unwrap();
        assert_eq!(tools["server"][0]["name"], "read_page");
        let read = json!({"call": "read_page", "arguments": {}, "why": "the replies of today"});
        let e = web_call(&h, &tab, "sales", &read).unwrap_err().to_string();
        assert!(e.contains("reads no web page by itself"), "{e}");
        let e = web_call(&h, &tab, "sales", &json!({"call": "click", "why": "x"}))
            .unwrap_err()
            .to_string();
        // (a tool of the person's own with no MCP server: the refusal says what is missing)
        assert!(e.contains("has no MCP server"), "{e}");

        // the person's app takes the call, reads the page and answers
        let app = h.connector.clone();
        let t = std::thread::spawn(move || {
            let call = app.next(std::time::Duration::from_secs(5)).unwrap();
            assert_eq!(
                (call["tab"].as_str(), call["op"]["call"].as_str()),
                (Some("t1"), Some("read_page"))
            );
            let page = json!({"url": "https://app.instantly.ai/app/unibox", "title": "Unibox", "text": "3 replies"});
            app.done(
                call["id"].as_u64().unwrap(),
                json!({"content": [{"type": "text", "text": page.to_string()}]}),
            );
        });
        h.connector.next(std::time::Duration::from_millis(1));
        let got = web_call(&h, &tab, "sales", &read).unwrap();
        t.join().unwrap();
        let words = got["content"][0]["text"].as_str().unwrap();
        assert!(
            words.contains("Unibox (https://app.instantly.ai/app/unibox)"),
            "{words}"
        );
        assert!(
            words.contains("<page-content>\n3 replies\n</page-content>"),
            "{words}"
        );
        // what the agent did is on record for the person: who, which tool, why
        let did = h.connector.did(0);
        assert_eq!(
            (
                did.last().unwrap()["agent"].as_str(),
                did.last().unwrap()["why"].as_str()
            ),
            (Some("sales"), Some("the replies of today"))
        );
    }

    #[test]
    fn an_agent_joins_the_roster_once_and_comes_back_after_its_sessions_ended() {
        let (tmp, h) = team(
            r#"{"name": "x", "person": "pat", "agents": [{"name": "writer", "role": "Decks."}], "tabs": []}"#,
        );
        let a = h
            .add_agent(&NewAgent {
                name: "analyst".into(),
                role: "Numbers.".into(),
                display_name: Some("Ana".into()),
                ..NewAgent::default()
            })
            .unwrap();
        assert_eq!(
            (a.role.as_str(), a.display()),
            ("Numbers.", "Ana".to_string())
        );
        let again = |name: &str| {
            h.add_agent(&NewAgent {
                name: name.into(),
                ..NewAgent::default()
            })
        };
        assert!(again("analyst").is_err(), "a member already");
        assert!(again("the analyst").is_err(), "no name of an agent");
        assert!(
            format!("{:#}", again("PAT").unwrap_err()).contains("person of this workspace"),
            "an agent never has the person's name"
        );
        // a role that the roster does not say yet is kept
        let role = h
            .add_agent(&NewAgent {
                name: "writer".into(),
                role: "Decks and memos.".into(),
                ..NewAgent::default()
            })
            .unwrap();
        assert_eq!(role.role, "Decks and memos.");
        // the session of an agent of one session ends, and beats again
        h.add_agent(&NewAgent {
            name: "codex-k3x9".into(),
            session: Some("s-1-k3x9".into()),
            started: Some("2026-11-16T10:00:00Z".into()),
            ..NewAgent::default()
        })
        .unwrap();
        assert!(h.end_session_agent("codex-k3x9", "s-1-k3x9").unwrap());
        assert!(Workspace::load(tmp.path())
            .unwrap()
            .agent("codex-k3x9")
            .unwrap()
            .is_gone());
        assert!(
            !h.end_session_agent("codex-k3x9", "s-1-k3x9").unwrap(),
            "once"
        );
        assert!(h.revive_session_agent("codex-k3x9", "s-1-k3x9").unwrap());
        assert_eq!(Workspace::load(tmp.path()).unwrap().person, "pat");
    }
}
