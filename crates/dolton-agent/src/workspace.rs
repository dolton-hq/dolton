//! A team on disk: `workspace.json` names the agents, the people, the applications
//! (`tabs`), the projects and the repositories.
//!
//! ```json
//! {"name": "Acme", "person": "pat",
//!  "agents": [{"name": "claude-code", "program": "Claude Code"}],
//!  "tabs": [{"id": "t1", "title": "Linear", "connector": "https://mcp.linear.app/mcp"}]}
//! ```
//!
//! An agent is an outside program that connects to the team under its name. Its own
//! notes are under `agents/<name>/memory/` next to the file, and the notes that the
//! agents share under `memory/`.
//!
//! What the file holds beyond the fields that this program knows stays in the file as
//! it is, and is not read: a tab of an app that was made in Dolton before (its kind,
//! its folder, the address of its daemon), and the settings of parts that are gone.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const FILE: &str = "workspace.json";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Agent {
    /// The id of the agent (`check_agent_name`).
    pub name: String,
    /// One job and how it should work. May be empty.
    #[serde(default)]
    pub role: String,
    /// The name people read. Unset: the name as it is.
    #[serde(
        default,
        rename = "displayName",
        skip_serializing_if = "Option::is_none"
    )]
    pub display_name: Option<String>,
    /// How the agent is woken when a message comes into its inbox and no session
    /// of it waits: a webhook or a command (`crate::inbox`). None: never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<crate::inbox::Wake>,
    /// The agent program of the session, in the words of its MCP clientInfo
    /// ("Claude Code").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// The person that the agent works for, in a team of several people: the id, and
    /// the name people read. None: the person of the team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    #[serde(
        default,
        rename = "personName",
        skip_serializing_if = "Option::is_none"
    )]
    pub person_name: Option<String>,
    /// When the session started (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
    /// The session id, for an agent of one session (a session with no
    /// agent name gets the id `<program>-<4 characters of its session id>`).
    /// None: a named agent, which many sessions can be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// When the session of a one-session agent ended (RFC 3339). Its
    /// comments then go back to any agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// What the file holds for the agent beyond these fields: kept as it is, and not read.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, Value>,
}

impl Agent {
    /// A named agent with nothing else set.
    pub fn named(name: &str, role: &str) -> Agent {
        Agent {
            name: name.into(),
            role: role.into(),
            display_name: None,
            wake: None,
            program: None,
            person: None,
            person_name: None,
            started: None,
            session: None,
            ended: None,
            rest: Default::default(),
        }
    }

    /// The name people read: `displayName`, else the name as it is (never
    /// an id with a capital letter).
    pub fn display(&self) -> String {
        if let Some(n) = self
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            return n.to_string();
        }
        self.name.clone()
    }

    /// The name of the agent in a sentence for a person: `displayName` when it is
    /// more than the id, else the id with a capital ("Builder").
    pub fn name_for_people(&self) -> String {
        let shown = self.display();
        if shown != self.name {
            return shown;
        }
        let mut c = self.name.chars();
        match c.next() {
            Some(f) => f.to_uppercase().chain(c).collect(),
            None => String::new(),
        }
    }

    /// An agent whose sessions ended: an agent of one session after its end. Its work
    /// goes back to any agent; it stays on the record.
    pub fn is_gone(&self) -> bool {
        self.ended.is_some()
    }
}

/// An application of the team (`crate::applications`).
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Tab {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The project of the team that the application belongs to; empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// A connected product: the address of its MCP server.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connector: String,
    /// A website: its address. Dolton reads its page for the agents.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub web: String,
    /// An app that the team built itself and hosts somewhere else: the address of its
    /// code (its repository). With it, a website is an app of the team: the team owns
    /// its code, so an agent can change it there, and it can take the team's pass and
    /// give its own tools (`door`). Empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// A website that the person imported as an app of the team, by its link alone (a
    /// page that another tool made, with no repository).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub app: bool,
    /// An application that lives in the workspace (`crate::inapp`): its page, its records
    /// and its files are in the team's folder, and the workspace serves them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hosted: bool,
    /// The agents that a person turned off for this application: they do not get its
    /// tools through Dolton. Empty: each agent of the team can use it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
    /// The agents that a person set to Read for this application: they get the tools that
    /// only read, and no tool that changes a thing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read: Vec<String>,
    /// The level of an agent that joins the team later, for a connected product: off, read
    /// or write. Empty: the person made no choice, and it is read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub new_agents: String,
    /// The most calls that one agent makes here in one day; 0: no limit.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub daily: u32,
    /// The agent that connected this application with the tool `setup`; empty: a person
    /// connected it. Dolton reads a page with the person's own sign-in only for an
    /// application that a person connected: else an agent could connect any address and
    /// read it as the person.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by_agent: String,
    /// A website of the person's own that has an MCP server: the address of the server
    /// (`crate::own_tool`). With it, the agents act in the tool through Dolton. Empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mcp: String,
    /// An MCP server that the site of the tool names at another site. Dolton sends nothing
    /// there, and uses it only after a person confirms it. Empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mcp_named: String,
    /// What the file holds for the tab beyond these fields: kept as it is, and not read.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, Value>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Tab {
    /// If this agent can use the application through Dolton.
    pub fn open_to(&self, agent: &str) -> bool {
        !self.off.iter().any(|a| a.eq_ignore_ascii_case(agent))
    }

    /// If a person set this agent to Read here: it only reads.
    pub fn reads_only(&self, agent: &str) -> bool {
        self.read.iter().any(|a| a.eq_ignore_ascii_case(agent))
    }

    /// The level of an agent that joins the team later: what the person chose for new
    /// agents, and never above read without a choice.
    pub fn level_of_new(&self) -> &'static str {
        match self.new_agents.as_str() {
            "off" => "off",
            "write" => "write",
            _ => "read",
        }
    }

    /// The level of this agent here: off, read or write. `in_team`: the agent is in the
    /// list of the team; an agent that is not gets the level of a new agent.
    pub fn level(&self, agent: &str, in_team: bool) -> &'static str {
        if !self.open_to(agent) {
            "off"
        } else if self.reads_only(agent) {
            "read"
        } else if in_team {
            "write"
        } else {
            self.level_of_new()
        }
    }

    /// An agent joins the team: it starts here at the level of a new agent.
    pub fn start(&mut self, agent: &str) {
        self.off.retain(|a| !a.eq_ignore_ascii_case(agent));
        self.read.retain(|a| !a.eq_ignore_ascii_case(agent));
        match self.level_of_new() {
            "off" => self.off.push(agent.to_string()),
            "read" => self.read.push(agent.to_string()),
            _ => {}
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Workspace {
    #[serde(default)]
    pub name: String,
    /// The id of the person of the team (its owner). Default: the user of this machine.
    #[serde(default)]
    pub person: String,
    #[serde(default)]
    pub agents: Vec<Agent>,
    /// The teammates of a team besides its person (the owner), as the passes of the
    /// gateway named them the first time each came in. The person and these are the
    /// people: a conversation waits for an agent when one of them wrote last. Written to
    /// the file only when not empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Member>,
    #[serde(default)]
    pub tabs: Vec<Tab>,
    /// The projects of the team, in the person's order: a project is a repository, and
    /// an application can belong to one (the `folder` of a tab names its project).
    /// Written to the file only when not empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    /// The repositories of the team: the code that its agents work on. A repository is
    /// only named here: the code stays where it is (GitHub, a folder of a computer), and
    /// a coding agent works on it in its own program. Written only when not empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<Repo>,
    /// What a project of the team holds besides the applications that belong to it: the
    /// agents that work in it and the applications of the team that it also shows. Only
    /// a project that has one of these is here; `projects` holds the names. Written only
    /// when not empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spaces: Vec<Space>,
    /// How long the trash keeps an agent that a person removed. Written to the file only
    /// when it is not the default.
    #[serde(default, skip_serializing_if = "TrashSettings::is_default")]
    pub trash: TrashSettings,
    /// How long the messages between agents are kept. Written to the file only when it
    /// is not the default.
    #[serde(default, skip_serializing_if = "MessagesSettings::is_default")]
    pub messages: MessagesSettings,
    /// If the service looks for a new version of Dolton. Written to the file only when
    /// it is not the default.
    #[serde(default, skip_serializing_if = "UpdateSettings::is_default")]
    pub updates: UpdateSettings,
    /// The inbox of the agents: how long a session holds the items it took
    /// (`crate::inbox`). Written to the file only when it is not the default.
    #[serde(
        default,
        skip_serializing_if = "crate::inbox::InboxSettings::is_default"
    )]
    pub inbox: crate::inbox::InboxSettings,
    /// What the file holds beyond these fields: kept as it is, and not read.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, Value>,
    #[serde(skip)]
    pub dir: PathBuf,
}

/// A repository of the team.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Repo {
    /// `r1`, `r2`: never used again after a removal.
    pub id: String,
    /// Its name as people say it: `owner/name` at GitHub, or the name of its folder.
    pub name: String,
    /// Its address on the web; empty: it is on a computer only.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The project of the team that it belongs to; empty: none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    #[serde(default)]
    pub added_by: String,
    #[serde(default)]
    pub at: String,
}

/// The name and the web address of a repository from what a person or an agent gave: a
/// GitHub link (`https://github.com/acme/shop`, with or without `.git`), the address of
/// a clone (`git@github.com:acme/shop.git`), `acme/shop`, or a plain name. None for
/// words that name no repository.
pub fn repo_of(words: &str) -> Option<(String, String)> {
    let w = words.trim().trim_end_matches('/');
    let w = w.strip_suffix(".git").unwrap_or(w);
    let path = w
        .strip_prefix("https://github.com/")
        .or_else(|| w.strip_prefix("http://github.com/"))
        .or_else(|| w.strip_prefix("github.com/"))
        .or_else(|| w.strip_prefix("git@github.com:"));
    // a part of a name starts with a letter or a digit: `..` is no owner
    let ok = |part: &str| {
        part.len() <= 100
            && part
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let parts: Vec<&str> = path.unwrap_or(w).split('/').collect();
    match (path.is_some(), parts.as_slice()) {
        // `owner/name`, written whole or inside a GitHub address (more parts of an
        // address, such as /tree/main, are not part of the name)
        (true, [owner, name, ..]) | (false, [owner, name]) if ok(owner) && ok(name) => Some((
            format!("{owner}/{name}"),
            format!("https://github.com/{owner}/{name}"),
        )),
        (false, [name]) if ok(name) => Some((name.to_string(), String::new())),
        _ => None,
    }
}

/// What a project of the team holds besides its own applications. An agent of the team
/// is connected one time and works in each project that it is in.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Space {
    pub name: String,
    /// The agents that work in the project. None: every agent of the team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents: Option<Vec<String>>,
    /// Ids of applications of the team that the project also shows: one that belongs to
    /// the whole team or to another project.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
}

impl Space {
    fn is_plain(&self) -> bool {
        self.agents.is_none() && self.apps.is_empty()
    }
}

/// The trash of the team: `{"days": 30}`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct TrashSettings {
    /// Days an agent stays in the trash before it is deleted for good.
    #[serde(default = "default_trash_days")]
    pub days: u64,
}

fn default_trash_days() -> u64 {
    30
}

impl Default for TrashSettings {
    fn default() -> TrashSettings {
        TrashSettings {
            days: default_trash_days(),
        }
    }
}

impl TrashSettings {
    pub fn is_default(&self) -> bool {
        *self == TrashSettings::default()
    }
}

/// A new version of Dolton: `{"look": true}`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct UpdateSettings {
    /// The service of a workspace on a computer asks GitHub one time a day which release
    /// is the latest, and an agent tells its person of a newer one (`update`).
    #[serde(default = "default_true")]
    pub look: bool,
}

fn default_true() -> bool {
    true
}

impl Default for UpdateSettings {
    fn default() -> UpdateSettings {
        UpdateSettings { look: true }
    }
}

impl UpdateSettings {
    pub fn is_default(&self) -> bool {
        *self == UpdateSettings::default()
    }
}

/// The messages between agents: `{"days": 30}`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct MessagesSettings {
    /// Days that the text of a message is kept after it was sent. 0: for ever.
    #[serde(default = "default_message_days")]
    pub days: u64,
}

/// The most days that the setting takes (ten years).
pub const MESSAGE_DAYS_MOST: u64 = 3650;

fn default_message_days() -> u64 {
    30
}

impl Default for MessagesSettings {
    fn default() -> MessagesSettings {
        MessagesSettings {
            days: default_message_days(),
        }
    }
}

impl MessagesSettings {
    pub fn is_default(&self) -> bool {
        *self == MessagesSettings::default()
    }
}

impl Workspace {
    /// `<dir>/workspace.json`, read and checked.
    pub fn load(dir: &Path) -> Result<Workspace> {
        let path = dir.join(FILE);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Workspace::parse(&text, dir).with_context(|| format!("in {}", path.display()))
    }

    pub fn parse(text: &str, dir: &Path) -> Result<Workspace> {
        let mut ws: Workspace = serde_json::from_str(text).context("not the workspace format")?;
        ws.dir = dir.to_path_buf();
        ws.check()?;
        Ok(ws)
    }

    fn check(&self) -> Result<()> {
        let mut names = HashSet::new();
        for a in &self.agents {
            check_agent_name(&a.name)?;
            if !names.insert(a.name.as_str()) {
                bail!("agent {:?} is listed twice", a.name);
            }
        }
        let mut ids = HashSet::new();
        for t in &self.tabs {
            if t.id.trim().is_empty() {
                bail!("a tab has no id");
            }
            if !ids.insert(t.id.as_str()) {
                bail!("tab {:?} is listed twice", t.id);
            }
        }
        Ok(())
    }

    /// Write the team back to `<dir>/workspace.json`, checked, in one move (a temporary
    /// file, then a rename).
    pub fn save(&self) -> Result<()> {
        let text = serde_json::to_string_pretty(self)?;
        Workspace::parse(&text, &self.dir)?;
        let tmp = temp_beside(&self.dir.join(FILE));
        std::fs::write(&tmp, format!("{text}\n"))?;
        std::fs::rename(&tmp, self.dir.join(FILE))?;
        Ok(())
    }

    /// The repository of the team that the words name (its id, its name or its address).
    pub fn repo(&self, words: &str) -> Option<&Repo> {
        let at = self.repo_at(words)?;
        self.repos.get(at)
    }

    /// Where the repository is in the list: by its id, its name or address, or the last
    /// part of its name ("shop" for "acme/shop") when only one has it.
    fn repo_at(&self, words: &str) -> Option<usize> {
        let w = words.trim();
        let named = repo_of(w).map(|(name, _)| name);
        let exact = self.repos.iter().position(|r| {
            r.id == w
                || named
                    .as_deref()
                    .is_some_and(|n| r.name.eq_ignore_ascii_case(n))
        });
        if exact.is_some() {
            return exact;
        }
        let short: Vec<usize> = self
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                r.name
                    .rsplit('/')
                    .next()
                    .is_some_and(|last| last.eq_ignore_ascii_case(w))
            })
            .map(|(at, _)| at)
            .collect();
        match short.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    }

    pub fn agent(&self, name: &str) -> Result<&Agent> {
        self.agents
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| anyhow!("no agent {name:?} in the team"))
    }

    /// The people of the team: its person and the teammates.
    pub fn people(&self) -> People {
        People {
            owner: self.person(),
            others: self.people.iter().map(|m| m.id.clone()).collect(),
        }
    }

    /// Note a teammate that came in through the gateway, once. True when the
    /// teammate is new to the file.
    pub fn add_member(&mut self, id: &str, name: &str) -> bool {
        if id == self.person() || self.people.iter().any(|m| m.id == id) {
            return false;
        }
        self.people.push(Member {
            id: id.to_string(),
            name: name.to_string(),
        });
        true
    }

    /// What a project holds besides its own applications, if it has such facts.
    pub fn space(&self, name: &str) -> Option<&Space> {
        let name = name.trim();
        self.spaces
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Drops the facts of a project that is gone, and an entry that says nothing.
    pub fn tidy_spaces(&mut self) {
        let names = self.project_names();
        let tabs: Vec<String> = self.tabs.iter().map(|t| t.id.clone()).collect();
        for s in &mut self.spaces {
            s.apps.retain(|id| tabs.contains(id));
        }
        self.spaces
            .retain(|s| !s.is_plain() && names.iter().any(|n| n.eq_ignore_ascii_case(&s.name)));
    }

    /// True when the agent works in the project: every agent does, until the file names
    /// the agents of the project.
    pub fn agent_in(&self, space: &str, agent: &str) -> bool {
        match self.space(space).and_then(|s| s.agents.as_ref()) {
            Some(list) => list.iter().any(|a| a == agent),
            None => true,
        }
    }

    /// The projects that show an application: its own, and each that also shows it.
    pub fn spaces_of(&self, tab: &Tab) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let home = tab.folder.trim();
        if !home.is_empty() {
            out.push(home.to_string());
        }
        for s in &self.spaces {
            if s.apps.contains(&tab.id) && !out.iter().any(|o| o.eq_ignore_ascii_case(&s.name)) {
                out.push(s.name.clone());
            }
        }
        out
    }

    /// True when the agent may use the application. One that belongs to the whole team
    /// is for every agent. One that belongs to a project is for the agents of that
    /// project, and of each project that also shows it.
    pub fn agent_may_use(&self, agent: &str, tab: &Tab) -> bool {
        tab.folder.trim().is_empty() || self.spaces_of(tab).iter().any(|s| self.agent_in(s, agent))
    }

    /// The team as one agent may see it: without the applications and the repositories
    /// of the projects that it does not work in. Never written back to the file.
    pub fn for_agent(mut self, agent: &str) -> Workspace {
        let keep: Vec<bool> = self
            .tabs
            .iter()
            .map(|t| self.agent_may_use(agent, t))
            .collect();
        let mut at = 0;
        self.tabs.retain(|_| {
            at += 1;
            keep[at - 1]
        });
        let repos: Vec<bool> = self
            .repos
            .iter()
            .map(|r| r.folder.trim().is_empty() || self.agent_in(&r.folder, agent))
            .collect();
        let mut at = 0;
        self.repos.retain(|_| {
            at += 1;
            repos[at - 1]
        });
        self
    }

    /// The names of the projects: the ones of the file, then each project of an
    /// application that is not among them, in the order of the applications.
    pub fn project_names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let names = self
            .projects
            .iter()
            .map(String::as_str)
            .chain(self.tabs.iter().map(|t| t.folder.as_str()));
        for name in names {
            let name = name.trim();
            if !name.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
                out.push(name.to_string());
            }
        }
        out
    }

    /// The person that an agent works for: its own person in a team of several people,
    /// else the person of the team.
    pub fn person_of_agent(&self, agent: &str) -> String {
        self.agents
            .iter()
            .find(|a| a.name == agent)
            .and_then(|a| a.person.clone())
            .filter(|p| !p.trim().is_empty())
            .unwrap_or_else(|| self.person())
    }

    /// The id of the person: the one in the file, else the user of this machine.
    pub fn person(&self) -> String {
        let p = self.person.trim();
        if !p.is_empty() {
            return p.to_string();
        }
        std::env::var("USER")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| "person".to_string())
    }

    /// The folder of an agent: its own notes.
    pub fn agent_dir(&self, name: &str) -> PathBuf {
        self.dir.join("agents").join(name)
    }

    /// The folder of the notes that every agent of the team shares.
    pub fn memory_dir(&self) -> PathBuf {
        self.dir.join("memory")
    }
}

/// A name as the id of a person: ASCII letters and digits in lower
/// case; each run of other characters becomes one `-`; no `-` at the ends;
/// at most 40 characters. "Yara Tan" is "yara-tan". None when no
/// letter or digit is left.
pub fn person_id(name: &str) -> Option<String> {
    let mut s = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            s.push(ch.to_ascii_lowercase());
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    let mut s: String = s.trim_end_matches('-').chars().take(40).collect();
    while s.ends_with('-') {
        s.pop();
    }
    (!s.is_empty()).then_some(s)
}

/// The person of a new team: the name in `git config user.name`, else
/// the login name, else "you", as an id (`person_id`).
pub fn default_person() -> String {
    let git = std::process::Command::new("git")
        .args(["config", "--get", "user.name"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    git.as_deref()
        .and_then(person_id)
        .or_else(|| std::env::var("USER").ok().as_deref().and_then(person_id))
        .unwrap_or_else(|| "you".to_string())
}

/// The name of the person of this computer as people read it: the name that Git has, else
/// the full name of the account (macOS), else none. It is read one time.
pub fn person_name_here() -> Option<String> {
    static NAME: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let said = |program: &str, args: &[&str]| {
            std::process::Command::new(program)
                .args(args)
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|n| !n.is_empty() && n.chars().count() <= 80)
        };
        said("git", &["config", "--get", "user.name"]).or_else(|| said("id", &["-F"]))
    })
    .clone()
}

/// Write the person into a team whose file has none: the person that the team uses
/// already (`Workspace::person`), so that the author of the messages made before stays
/// the person. True when it wrote.
pub fn fill_person(dir: &Path) -> Result<bool> {
    let mut ws = Workspace::load(dir)?;
    if !ws.person.trim().is_empty() {
        return Ok(false);
    }
    ws.person = ws.person();
    ws.save()?;
    Ok(true)
}

/// The one rule for the name of an agent, in `workspace.json` and at the start of a
/// session: 1 to 40 of letters, digits, '-', '_' and '.', the first a letter or a digit.
/// It is a folder name under `agents/`, and it is one word of an address.
pub fn check_agent_name(name: &str) -> Result<()> {
    let ok = (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric());
    if !ok {
        bail!("the agent name {name:?} must be 1 to 40 of letters, digits, '-', '_' and '.', and start with a letter or a digit");
    }
    if name == crate::inbox::ANY_AGENT {
        bail!("the agent name {name:?} is kept for a message to any connected agent");
    }
    Ok(())
}

/// A teammate of a team: the person id of the gateway's pass,
/// and the name people read.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Member {
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// The people of a team: the person (its owner), and the teammates who came in through
/// the gateway.
#[derive(Clone, Debug, Default)]
pub struct People {
    pub owner: String,
    pub others: Vec<String>,
}

/// Who is a person of the team, for the rules of whose turn a conversation is: one id
/// (the person), or all the people of a team.
pub trait Persons {
    fn is_person(&self, id: &str) -> bool;
}

impl Persons for str {
    fn is_person(&self, id: &str) -> bool {
        self == id
    }
}

impl Persons for String {
    fn is_person(&self, id: &str) -> bool {
        self == id
    }
}

impl Persons for People {
    fn is_person(&self, id: &str) -> bool {
        id == self.owner || self.others.iter().any(|o| o == id)
    }
}

/// The id of a person of a team, as a pass of the gateway names it: the same characters
/// as an agent's name.
pub fn check_person_id(id: &str) -> Result<()> {
    let ok = (1..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric());
    if !ok {
        bail!("the person id {id:?} must be 1 to 40 of letters, digits, '-', '_' and '.', and start with a letter or a digit");
    }
    Ok(())
}

/// A temporary file beside `path`, for a write in one move (a write, then a
/// rename). Each write has its own: two writes at the same time, of this
/// process or of another one, never write into the same file.
pub fn temp_beside(path: &Path) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    path.with_file_name(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_is_named_by_its_link_or_by_owner_and_name() {
        let both = Some((
            "acme/shop".to_string(),
            "https://github.com/acme/shop".to_string(),
        ));
        assert_eq!(repo_of("acme/shop"), both);
        assert_eq!(repo_of(" https://github.com/acme/shop.git "), both);
        assert_eq!(repo_of("https://github.com/acme/shop/tree/main"), both);
        assert_eq!(repo_of("git@github.com:acme/shop.git"), both);
        assert_eq!(repo_of("shop"), Some(("shop".to_string(), String::new())));
        for no in [
            "",
            "a b",
            "https://example.com/acme/shop",
            "acme/shop/more",
            "../etc",
        ] {
            assert_eq!(repo_of(no), None, "{no}");
        }
    }

    const EXAMPLE: &str = r#"{"name": "Lakeside", "person": "pat",
      "agents": [{"name": "claude-code", "program": "Claude Code"}, {"name": "ann", "displayName": "Ann Lee"}],
      "tabs": [{"id": "t1", "title": "Linear", "connector": "https://mcp.linear.app/mcp"},
               {"id": "t2", "title": "Customers", "web": "https://app.acme-crm.com", "folder": "Shop"}]}"#;

    #[test]
    fn the_example_parses_with_its_defaults() {
        let ws = Workspace::parse(EXAMPLE, Path::new("/ws")).unwrap();
        assert_eq!((ws.name.as_str(), ws.tabs.len()), ("Lakeside", 2));
        assert_eq!(ws.tabs[1].web, "https://app.acme-crm.com");
        assert_eq!(ws.project_names(), ["Shop"]);
        assert_eq!(
            ws.agent_dir("claude-code"),
            PathBuf::from("/ws/agents/claude-code")
        );
        assert_eq!(ws.memory_dir(), PathBuf::from("/ws/memory"));
        assert!(ws.agent("nobody").is_err());
        let own = ws.agent("claude-code").unwrap();
        assert_eq!(
            (own.display(), own.name_for_people()),
            ("claude-code".to_string(), "Claude-code".to_string()),
            "no displayName: the name as it is, and with a capital in a sentence"
        );
        assert_eq!(ws.agents[1].name_for_people(), "Ann Lee");
        assert!(serde_json::to_string(&ws)
            .unwrap()
            .contains(r#""displayName":"Ann Lee""#));
        assert_eq!(ws.trash.days, 30);
        let text = serde_json::to_string(&ws).unwrap();
        assert!(
            !text.contains("\"trash\"") && !text.contains("\"inbox\""),
            "a default is not written to the file: {text}"
        );
    }

    #[test]
    fn what_the_file_holds_from_before_stays_in_it_and_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        // an app that was made in Dolton before, a setting of a part that is gone, and
        // fields of an agent from before
        let text = r#"{"name": "w", "person": "pat", "chrome": "off", "chief": {"agent": "builder"},
          "agents": [{"name": "builder", "role": "", "folder": "/Users/pat/work", "joins": [{"program": "X", "folder": "/y"}]}],
          "tabs": [{"id": "t1", "agent": "builder", "kind": "site", "artifact": "crm.site", "title": "CRM", "url": "http://127.0.0.1:7788"},
                   {"id": "t2", "kind": "sheets", "artifact": "model.sheet", "url": "http://x"},
                   {"id": "t3", "title": "Linear", "connector": "https://mcp.linear.app/mcp"}]}"#;
        std::fs::write(dir.path().join(FILE), text).unwrap();
        let ws = Workspace::load(dir.path()).unwrap();
        assert_eq!(ws.tabs.len(), 3, "each tab of the file, also the old ones");
        assert_eq!(ws.tabs[0].rest["artifact"], "crm.site");
        ws.save().unwrap();
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(FILE)).unwrap()).unwrap();
        let before: serde_json::Value = serde_json::from_str(text).unwrap();
        assert_eq!(file["tabs"], before["tabs"], "the tabs are as they were");
        assert_eq!(file["chrome"], "off");
        assert_eq!(file["chief"]["agent"], "builder");
        assert_eq!(file["agents"][0]["joins"], before["agents"][0]["joins"]);
        assert_eq!(file["agents"][0]["folder"], "/Users/pat/work");
    }

    #[test]
    fn the_person_is_an_id_and_never_empty() {
        assert_eq!(person_id("Yara Tan").as_deref(), Some("yara-tan"));
        assert_eq!(
            person_id("  --Ana  B. Lee!! ").as_deref(),
            Some("ana-b-lee")
        );
        assert_eq!(person_id("yaratan42").as_deref(), Some("yaratan42"));
        assert_eq!(person_id("Ünal").as_deref(), Some("nal"));
        assert_eq!(person_id("???"), None);
        assert_eq!(person_id(&"ab ".repeat(30)).unwrap().len(), 40);
        assert!(!person_id(&"ab ".repeat(30)).unwrap().ends_with('-'));
        let p = default_person();
        assert!(
            !p.is_empty() && check_agent_name(&p).is_ok(),
            "{p:?} is a valid id"
        );
    }

    #[test]
    fn mistakes_are_named() {
        let bad = |text: &str| {
            Workspace::parse(text, Path::new("/ws"))
                .unwrap_err()
                .to_string()
        };
        assert!(bad(
            r#"{"agents": [], "tabs": [{"id": "t1", "title": "A"}, {"id": "t1", "title": "B"}]}"#
        )
        .contains("listed twice"));
        assert!(bad(r#"{"agents": [], "tabs": [{"id": " "}]}"#).contains("has no id"));
        assert!(
            bad(r#"{"agents": [{"name": "writer"}, {"name": "writer"}]}"#).contains("listed twice")
        );
        assert!(bad(r#"{"agents": [{"name": "the writer"}]}"#).contains("agent name"));
        assert!(bad(r#"{"agents": [{"name": ".."}]}"#).contains("start with a letter or a digit"));
        assert!(Workspace::parse(r#"{"agents": [{"name": "Ana_B.2"}]}"#, Path::new("/ws")).is_ok());
        assert_ne!(
            temp_beside(Path::new("/ws/workspace.json")),
            temp_beside(Path::new("/ws/workspace.json")),
            "each write has its own temporary file"
        );
        assert!(bad("not json").contains("not the workspace format"));
        let short = Workspace::parse(r#"{"trash": {"days": 7}}"#, Path::new("/ws")).unwrap();
        assert_eq!(short.trash.days, 7);
        assert!(serde_json::to_string(&short)
            .unwrap()
            .contains("\"trash\":{\"days\":7}"));
    }

    #[test]
    fn an_application_of_a_project_is_for_the_agents_of_that_project() {
        let ws = Workspace::parse(
            r#"{"agents": [{"name": "builder"}, {"name": "writer"}],
                "tabs": [{"id": "t1", "title": "Linear", "connector": "https://mcp.linear.app/mcp", "folder": "Shop"},
                         {"id": "t2", "title": "Notes", "web": "https://notes.example.com"}],
                "repos": [{"id": "r1", "name": "acme/shop", "folder": "Shop"}],
                "spaces": [{"name": "Shop", "agents": ["builder"]}]}"#,
            Path::new("/ws"),
        )
        .unwrap();
        assert!(ws.agent_may_use("builder", &ws.tabs[0]));
        assert!(!ws.agent_may_use("writer", &ws.tabs[0]));
        assert!(ws.agent_may_use("writer", &ws.tabs[1]), "of the whole team");
        let seen = ws.clone().for_agent("writer");
        assert_eq!((seen.tabs.len(), seen.repos.len()), (1, 0));
    }
}
