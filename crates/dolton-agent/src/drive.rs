//! The drive of a team (24 Nov 2026): one tree of files for its people and its agents.
//!
//! An agent of any program sees one directory, `/drive`, with five folders:
//!
//! - `/drive/team/`: the files of the team (`<workspace>/drive/`). What the team knows
//!   and how it works is here, as plain files.
//! - `/drive/notes/`: the shared notes of the team (`<workspace>/memory/`).
//! - `/drive/apps/<id>/`: the page, the records and the files of each application that
//!   lives in the workspace. Read only here: an application is changed with its tools.
//! - `/drive/me/`: the agent's own notes (`agents/<name>/memory/`).
//! - `/drive/inbox/<agent>/`: the messages for one agent (`<workspace>/inbox/`). A message
//!   is a file. See "A message is a file" below.
//!
//! **Each change has a version and a line of history.** The line says who made it, when,
//! why, and where the fact comes from (`source`). The content of each version is kept, so
//! an earlier version can be read and put back. A file that was changed with no word to
//! the drive (a person's editor, the notes tool) gets a line for that when it is next
//! read: the history never says less than the truth.
//!
//! **No write is lost.** A write of a file that exists names the version that the writer
//! read (`if_version`). When another writer was first, the write is refused, and the
//! writer reads again. `edit` and `append` change a part of the file in one step, so
//! they need no version.
//!
//! **A path has an access rule.** A person sets, for a folder or a file, which agents
//! read and which agents write. The rule of the longest path holds. With no rule each
//! agent of the team reads and writes. No agent changes a rule.
//!
//! **A message is a file (1 Dec 2026).** An agent talks to another agent with a new file
//! in the inbox of that agent. An inbox is add only: an agent makes a file there, and no
//! one changes, moves or deletes a file, also not its writer. Dolton gives the file its
//! name, with the time and the true writer in it, so no text and no name says that it
//! comes from another. A message has a most size, and one writer sends a most number in
//! an hour to one inbox. A person writes no message: a person speaks through their own
//! agent. A person sets who writes to an inbox, as for each other folder.
//!
//! **A file of any kind, and its text (1 Dec 2026).** A person drops a file of any kind
//! into the drive (`upload`). For a PDF, a Word, an Excel and a PowerPoint file the drive
//! reads the text inside (`crate::extract`), and an agent reads and finds that text. An
//! agent writes text files only: it does not change such a document.
//!
//! **Find.** `find` gives the files that have each word, anywhere in the file or in its
//! path, the best match first (`crate::search`): an index says which files can have the
//! words, so a search does not read each file.
//!
//! The state of the drive is in `.dolton-agent/drive/`: `history.jsonl`, `access.json`
//! and `blobs/` (the content of each version, by its hash, kept small: `crate::kept`).

use crate::journal::now_ms;
use crate::workspace::Workspace;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The folder of the team's files, in the workspace folder.
pub const DIR: &str = "drive";
/// The folder of the inboxes of the agents, in the workspace folder.
pub const INBOX_DIR: &str = "inbox";
/// The author of a change that was made with no tool of Dolton: a person or a program
/// wrote the file itself.
pub const UNKNOWN: &str = "a writer that Dolton does not know";
/// What an agent reads as the root of the drive.
pub const ROOT: &str = "/drive";
const STATE: &str = ".dolton-agent/drive";
/// The most characters of one file.
pub const FILE_MOST: usize = 1 << 20;
/// Who acts on the drive.
#[derive(Clone, Debug, PartialEq)]
pub enum Who {
    Agent(String),
    Person(String),
}

impl Who {
    pub fn name(&self) -> &str {
        match self {
            Who::Agent(n) | Who::Person(n) => n,
        }
    }
    pub fn kind(&self) -> &'static str {
        match self {
            Who::Agent(_) => "agent",
            Who::Person(_) => "person",
        }
    }
}

/// The access rule of one path: the agents that read it and the agents that write it.
/// `*` is each agent of the team.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Rule {
    pub path: String,
    pub read: Vec<String>,
    pub write: Vec<String>,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub at: i64,
}

/// One line of the history.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Change {
    pub at: i64,
    pub by: String,
    /// `agent`, `person`, `outside` (a change with no word to the drive) or `dolton`
    /// (Dolton removed an old message).
    pub kind: String,
    pub path: String,
    /// `write`, `edit`, `append`, `move`, `delete`, `restore` or `outside`.
    pub op: String,
    pub version: u64,
    /// The hash of the content after the change; empty after a delete.
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// For a move: where the file was.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// For an object: what changed, as `stage: Found -> Pursuing`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub what: String,
    /// The task that the change was made for (k3), when the writer named one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task: String,
}

/// The piece of work that a write names: the id of an object (Task/weekly-brief) or a
/// conversation (ws#5). Short, and no free text.
fn task_of(args: &Value) -> String {
    args["task"]
        .as_str()
        .unwrap_or("")
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '-' | '/' | '_'))
        .take(80)
        .collect()
}

#[derive(Default)]
pub(crate) struct Index {
    loaded: bool,
    /// The newest change of each path.
    pub(crate) last: HashMap<String, Change>,
    /// The changes that the agents were not told of yet (`take_fresh`).
    fresh: Vec<Change>,
    /// The number of lines of the history.
    lines: usize,
    /// For each folder, the number of changes of its own files: the map of the records
    /// of a folder (`folder_records`) is read again when it grew.
    revs: HashMap<String, u64>,
}

/// The drive of the team in one workspace folder. One writer at a time.
#[derive(Clone)]
pub struct Drive {
    pub(crate) dir: PathBuf,
    pub(crate) index: Arc<Mutex<Index>>,
    /// The lines of the history that were read from the disk (`scan`).
    hist: Arc<Mutex<Hist>>,
    /// The records of a folder, kept while the folder did not change (`folder_records`).
    #[allow(clippy::type_complexity)]
    records: Arc<
        Mutex<
            HashMap<
                String,
                (
                    u64,
                    Option<std::time::SystemTime>,
                    serde_json::Map<String, Value>,
                    usize,
                ),
            >,
        >,
    >,
}

/// The history as the service read it: the file is read one time, and after that only
/// the lines that were added. A look at the history does not read the whole file again,
/// so its cost does not grow with the age of the workspace.
#[derive(Default)]
struct Hist {
    /// How many bytes of the file were read.
    read_to: u64,
    all: Vec<Change>,
}

/// Where a path of the drive is on the disk.
pub(crate) struct Place {
    pub(crate) mount: &'static str,
    /// The path as the agents read it, with no `/` at its end.
    pub(crate) shown: String,
    /// The path that the history keeps. It is `shown`, but for an agent's own folder:
    /// each agent reads its own folder as /drive/me, so the history names the agent
    /// (/drive/me@<agent>/…), and no agent reads a version of another agent's own note.
    pub(crate) key: String,
    pub(crate) real: PathBuf,
    /// The folder of the mount itself.
    is_mount: bool,
}

/// A time as `20261202T101530Z`: the start of the name of a message.
/// The folder of the data of the applications that live in the workspace, in the files of
/// the team: `/drive/team/data/<application>/<collection>/<key>.json`. The data are the
/// team's: they stay when the application goes, and each agent that the application is
/// open to reads them as it reads each other file.
pub const DATA: &str = "data";

/// The folder of the data of one application, as a path of the drive.
pub fn data_path(app: &str) -> String {
    format!("{ROOT}/team/{DATA}/{app}")
}

fn hash_of(bytes: &[u8]) -> String {
    crate::kept::hash_of(bytes)
}

fn human(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / 1048576.0)
    }
}

pub fn covers(rule: &str, path: &str) -> bool {
    path == rule || path.starts_with(&format!("{rule}/"))
}

impl Drive {
    pub fn new(dir: &Path) -> Drive {
        Drive {
            dir: dir.to_path_buf(),
            index: Arc::default(),
            hist: Arc::default(),
            records: Arc::default(),
        }
    }

    pub(crate) fn state(&self) -> PathBuf {
        self.dir.join(STATE)
    }

    // ------------------------------------------------------------ the paths

    pub(crate) fn place(
        &self,
        ws: &Workspace,
        who: &Who,
        path: &str,
    ) -> Result<Option<Place>, String> {
        let given = path.trim().trim_end_matches('/');
        let given = if given.is_empty() { ROOT } else { given };
        let rest = given
            .strip_prefix(ROOT)
            .filter(|r| r.is_empty() || r.starts_with('/'))
            .ok_or_else(|| format!("The path {given} is outside {ROOT}. A path starts with {ROOT}/team/, {ROOT}/notes/, {ROOT}/apps/, {ROOT}/inbox/ or {ROOT}/me/."))?;
        let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        for p in &parts {
            if p.starts_with('.') || p.contains('\\') || p.contains('%') || p.contains('\0') {
                return Err(format!(
                    "The path {given} is not allowed: use plain names, with no dot at the start of a name."
                ));
            }
        }
        let Some((first, tail)) = parts.split_first() else {
            return Ok(None);
        };
        let (mount, base): (&'static str, PathBuf) = match *first {
            "team" => ("team", self.dir.join(DIR)),
            "notes" => ("notes", ws.memory_dir()),
            "apps" => ("apps", self.dir.join(crate::inapp::DIR)),
            "me" => match who {
                Who::Agent(a) => ("me", ws.agent_dir(a).join(crate::memory::MEMORY_DIR)),
                Who::Person(_) => return Err(format!("{ROOT}/me is the own folder of an agent.")),
            },
            "inbox" => ("inbox", self.dir.join(INBOX_DIR)),
            _ => {
                return Err(format!(
                    "{ROOT} has the folders team, notes, apps, inbox and me, and no folder {first}."
                ))
            }
        };
        if mount == "inbox" {
            // one folder for each agent of the workspace, and only files in it
            if let Some(agent) = tail.first() {
                if !ws.agents.iter().any(|a| a.name == *agent && !a.is_gone()) {
                    return Err(format!("The workspace has no agent {agent}: the tool agents lists them. An inbox is {ROOT}/inbox/<the name of an agent>."));
                }
            }
            if tail.len() > 2 {
                return Err(format!(
                    "An inbox has no folders: a message is a file in {ROOT}/inbox/{}/.",
                    tail[0]
                ));
            }
        }
        if mount == "apps" {
            if let Some(app) = tail.first() {
                let open = ws.tabs.iter().any(|t| {
                    t.hosted
                        && t.id == *app
                        && match who {
                            Who::Agent(a) => t.open_to(a),
                            Who::Person(_) => true,
                        }
                });
                if !open {
                    return Err(format!(
                        "{ROOT}/apps has no application {app} for you. List {ROOT}/apps."
                    ));
                }
                // only what an application shows: its page, its records and its files
                if let Some(part) = tail.get(1) {
                    if !["page", "records", "files"].contains(part) {
                        return Err(format!(
                            "An application has the folders page, records and files, and no folder {part}."
                        ));
                    }
                }
            }
        }
        let rel: PathBuf = tail.iter().collect();
        let shown = format!("{ROOT}/{}", parts.join("/"));
        let key = match (mount, who) {
            ("me", Who::Agent(a)) => format!(
                "{ROOT}/me@{a}{}",
                shown.strip_prefix(&format!("{ROOT}/me")).unwrap_or("")
            ),
            _ => shown.clone(),
        };
        Ok(Some(Place {
            mount,
            shown,
            key,
            real: base.join(rel),
            is_mount: tail.is_empty(),
        }))
    }

    // ------------------------------------------------------------ the rules

    /// The access rules, the longest path first.
    pub fn rules(&self) -> Vec<Rule> {
        let mut rules: Vec<Rule> = std::fs::read_to_string(self.state().join("access.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        rules.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
        rules
    }

    /// The rules that hold in this workspace: the rules that a person set for a path, and
    /// for the data of each application that lives in the workspace the level of each agent
    /// in that application (off: no access; read; write). So the level that a person sets
    /// for an agent in an application holds for its data too, and there is one place to
    /// set it. When the application has rules on its tools, an agent changes its data with
    /// those tools only: a write of the file would go past the rules.
    pub fn rules_for(&self, ws: &Workspace) -> Vec<Rule> {
        let mut rules = self.rules();
        let with_tool_rules: std::collections::BTreeMap<String, Vec<Value>> =
            std::fs::read_to_string(self.dir.join(".dolton-agent/app-rules.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default();
        let agents: Vec<&str> = ws
            .agents
            .iter()
            .filter(|a| !a.is_gone())
            .map(|a| a.name.as_str())
            .collect();
        for t in ws.tabs.iter().filter(|t| t.hosted) {
            let level = |a: &str| t.level(a, true);
            let by_tools = with_tool_rules.get(&t.id).is_some_and(|r| !r.is_empty());
            rules.push(Rule {
                path: data_path(&t.id),
                read: agents
                    .iter()
                    .filter(|a| level(a) != "off")
                    .map(|a| a.to_string())
                    .collect(),
                write: if by_tools {
                    vec![]
                } else {
                    agents
                        .iter()
                        .filter(|a| level(a) == "write")
                        .map(|a| a.to_string())
                        .collect()
                },
                by: format!("the levels of the application \"{}\"", t.title),
                at: 0,
            });
        }
        // the rule of the longest path holds; of two rules of one path, the one that a person set
        rules.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
        rules
    }

    /// The application layer writes one file of the drive for `who`: a record, or a file
    /// of a page. The tools of the application checked the level and its rules before.
    /// The file gets a version and a line of history, as each other file of the drive.
    pub(crate) fn put_for_app(
        &self,
        ws: &Workspace,
        who: &Who,
        path: &str,
        bytes: &[u8],
        why: &str,
    ) -> Result<Change> {
        let p = self
            .place(ws, &Who::Person(String::new()), path)
            .map_err(anyhow::Error::msg)?
            .filter(|p| !p.is_mount)
            .context("the drive has no such path")?;
        if bytes.len() > FILE_MOST {
            anyhow::bail!("a file holds {} at most", human(FILE_MOST as u64));
        }
        let mut ix = self.index.lock().unwrap();
        self.load(&mut ix);
        // a file of before the drive kept its versions (a page of an application of before):
        // what it holds now becomes a version first, so that nothing of it is lost
        if !ix.last.contains_key(&p.key) && p.real.is_file() {
            self.current(&mut ix, &p)?;
        }
        let before = ix.last.get(&p.key).map_or(0, |c| c.version);
        if let Some(parent) = p.real.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_whole(&p.real, bytes)?;
        let c = Change {
            at: now_ms(),
            by: who.name().to_string(),
            kind: who.kind().into(),
            path: p.key.clone(),
            op: "write".into(),
            version: before + 1,
            hash: hash_of(bytes),
            bytes: bytes.len() as u64,
            why: why.chars().take(300).collect(),
            source: String::new(),
            from: String::new(),
            what: String::new(),
            task: String::new(),
        };
        self.add(&mut ix, c.clone(), Some(bytes))?;
        self.kept_record(&ix, &p, Some(bytes));
        Ok(c)
    }

    /// One file of a folder changed through the drive: the kept map of that folder (if
    /// one is kept) gets the change, so the next read of the folder reads no file.
    fn kept_record(&self, ix: &Index, p: &Place, now: Option<&[u8]>) {
        let (Some((folder, name)), Some(parent)) = (p.shown.rsplit_once('/'), p.real.parent())
        else {
            return;
        };
        let Some(key) = name.strip_suffix(".json") else {
            return;
        };
        let mut kept = self.records.lock().unwrap();
        let Some(e) = kept.get_mut(folder) else {
            return;
        };
        let size = |v: &Value| serde_json::to_vec(v).map_or(0, |b| b.len());
        let was = e.2.remove(key).map_or(0, |v| size(&v));
        e.3 = e.3.saturating_sub(was);
        match now.map(serde_json::from_slice::<Value>) {
            Some(Ok(v)) => {
                e.3 += now.map_or(0, <[u8]>::len);
                e.2.insert(key.to_string(), v);
            }
            Some(Err(_)) | None => {}
        }
        e.0 = ix.revs.get(folder).copied().unwrap_or(0);
        e.1 = std::fs::metadata(parent).and_then(|m| m.modified()).ok();
    }

    /// One file of the drive as it is on the disk now, for the application layer.
    pub(crate) fn read_for_app(&self, ws: &Workspace, path: &str) -> Option<Vec<u8>> {
        let p = self
            .place(ws, &Who::Person(String::new()), path)
            .ok()
            .flatten()?;
        std::fs::read(&p.real).ok()
    }

    /// The application layer removes one file of the drive for `who`. True when it was there.
    pub(crate) fn remove_for_app(&self, ws: &Workspace, who: &Who, path: &str) -> Result<bool> {
        let p = self
            .place(ws, &Who::Person(String::new()), path)
            .map_err(anyhow::Error::msg)?
            .filter(|p| !p.is_mount)
            .context("the drive has no such path")?;
        if !p.real.is_file() {
            return Ok(false);
        }
        let mut ix = self.index.lock().unwrap();
        self.load(&mut ix);
        if !ix.last.contains_key(&p.key) {
            self.current(&mut ix, &p)?;
        }
        let before = ix.last.get(&p.key).map_or(0, |c| c.version);
        std::fs::remove_file(&p.real)?;
        let c = Change {
            at: now_ms(),
            by: who.name().to_string(),
            kind: who.kind().into(),
            path: p.key.clone(),
            op: "delete".into(),
            version: before + 1,
            hash: String::new(),
            bytes: 0,
            why: String::new(),
            source: String::new(),
            from: String::new(),
            what: String::new(),
            task: String::new(),
        };
        self.add(&mut ix, c, None)?;
        self.kept_record(&ix, &p, None);
        Ok(true)
    }

    /// A file that the application layer changed on the disk in one move (a draft that
    /// became the page): the drive takes it as a change of `who`, when its content is not
    /// the one of its newest version. A file of the index that is gone gets its line too.
    pub(crate) fn adopt_for_app(&self, ws: &Workspace, who: &Who, folder: &str) -> Result<usize> {
        let base = self
            .place(ws, &Who::Person(String::new()), folder)
            .map_err(anyhow::Error::msg)?
            .context("the drive has no such path")?;
        let mut on_disk: Vec<(String, PathBuf)> = Vec::new();
        walk(&base.shown, &base.real, &mut on_disk);
        let mut ix = self.index.lock().unwrap();
        self.load(&mut ix);
        let mut changed = 0;
        for (shown, real) in &on_disk {
            let Ok(bytes) = std::fs::read(real) else {
                continue;
            };
            let hash = hash_of(&bytes);
            let last = ix.last.get(shown).cloned();
            if last
                .as_ref()
                .is_some_and(|c| c.hash == hash && c.op != "delete")
            {
                continue;
            }
            let c = Change {
                at: now_ms(),
                by: who.name().to_string(),
                kind: who.kind().into(),
                path: shown.clone(),
                op: "write".into(),
                version: last.map_or(0, |c| c.version) + 1,
                hash,
                bytes: bytes.len() as u64,
                why: String::new(),
                source: String::new(),
                from: String::new(),
                what: String::new(),
                task: String::new(),
            };
            self.add(&mut ix, c, Some(&bytes))?;
            changed += 1;
        }
        let gone: Vec<Change> = ix
            .last
            .values()
            .filter(|c| {
                c.op != "delete"
                    && covers(&base.shown, &c.path)
                    && !on_disk.iter().any(|(s, _)| *s == c.path)
            })
            .cloned()
            .collect();
        for c in gone {
            let line = Change {
                at: now_ms(),
                by: who.name().to_string(),
                kind: who.kind().into(),
                op: "delete".into(),
                version: c.version + 1,
                hash: String::new(),
                bytes: 0,
                why: String::new(),
                source: String::new(),
                from: String::new(),
                what: String::new(),
                task: String::new(),
                path: c.path,
            };
            self.add(&mut ix, line, None)?;
            changed += 1;
        }
        Ok(changed)
    }

    /// The `.json` files of one folder as one map: the name of each file with no ending,
    /// to its content. The map is kept in memory while no file of the folder changed (each
    /// change through the drive, and each file that came or went on the disk), so a page
    /// that asks for all records of a collection again and again reads no file again.
    /// With the map: the bytes of its files.
    pub(crate) fn folder_records(
        &self,
        ws: &Workspace,
        folder: &str,
    ) -> Result<(serde_json::Map<String, Value>, usize)> {
        self.with_folder(ws, folder, |map, bytes| (map.clone(), bytes))
    }

    /// The bytes of the `.json` files of one folder. No file is read when the map of the
    /// folder is kept, and the map is not copied: a write of one record asks this.
    pub(crate) fn folder_bytes(&self, ws: &Workspace, folder: &str) -> Result<usize> {
        self.with_folder(ws, folder, |_, bytes| bytes)
    }

    /// A look at the kept map of a folder and the bytes of its files. The map is read
    /// from the disk when it is not kept, or when the folder changed since.
    fn with_folder<T>(
        &self,
        ws: &Workspace,
        folder: &str,
        look: impl FnOnce(&serde_json::Map<String, Value>, usize) -> T,
    ) -> Result<T> {
        let Some(p) = self
            .place(ws, &Who::Person(String::new()), folder)
            .map_err(anyhow::Error::msg)?
        else {
            return Ok(look(&serde_json::Map::new(), 0));
        };
        let rev = {
            let mut ix = self.index.lock().unwrap();
            self.load(&mut ix);
            ix.revs.get(&p.shown).copied().unwrap_or(0)
        };
        let on_disk = std::fs::metadata(&p.real).and_then(|m| m.modified()).ok();
        let mut kept = self.records.lock().unwrap();
        if let Some((r, m, map, bytes)) = kept.get(&p.shown) {
            if *r == rev && *m == on_disk {
                return Ok(look(map, *bytes));
            }
        }
        let (mut map, mut bytes) = (serde_json::Map::new(), 0);
        for e in std::fs::read_dir(&p.real).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(key) = name
                .strip_suffix(".json")
                .filter(|k| !k.is_empty() && !k.starts_with('.'))
            else {
                continue;
            };
            let Ok(text) = std::fs::read(e.path()) else {
                continue;
            };
            if let Ok(v) = serde_json::from_slice::<Value>(&text) {
                bytes += text.len();
                map.insert(key.to_string(), v);
            }
        }
        let out = look(&map, bytes);
        kept.insert(p.shown.clone(), (rev, on_disk, map, bytes));
        Ok(out)
    }

    /// If `who` may read (or write) the path, by the rule of the longest path. A writer
    /// also reads.
    pub(crate) fn may(&self, rules: &[Rule], who: &Who, place: &Place, write: bool) -> bool {
        let Who::Agent(agent) = who else {
            return place.mount != "apps"
                || !write
                || place.shown.split('/').nth(4) == Some("page");
        };
        match place.mount {
            "apps" => !write,
            "me" => true,
            _ => match rules.iter().find(|r| covers(&r.path, &place.shown)) {
                None => true,
                Some(r) => {
                    let has = |l: &[String]| l.iter().any(|a| a == "*" || a == agent);
                    has(&r.write) || (!write && has(&r.read))
                }
            },
        }
    }

    // ------------------------------------------------------------ the history

    fn load(&self, ix: &mut Index) {
        if ix.loaded {
            return;
        }
        ix.loaded = true;
        for c in self.read_history() {
            ix.lines += 1;
            ix.last.insert(c.path.clone(), c);
        }
    }

    /// A look at the lines of the history, the oldest first. Only the lines that the file
    /// got since the last look are read from the disk: another program of the team can
    /// add lines too (the command `onboard`), so the length of the file is the truth.
    /// `look` must not ask for the index of the drive.
    fn scan<T>(&self, look: impl FnOnce(&[Change]) -> T) -> T {
        use std::io::{Read, Seek, SeekFrom};
        let mut h = self.hist.lock().unwrap();
        let file = self.state().join("history.jsonl");
        let len = std::fs::metadata(&file).map_or(0, |m| m.len());
        if len < h.read_to {
            // the file was made again (a restore of the workspace): read it from its start
            h.read_to = 0;
            h.all.clear();
        }
        if len > h.read_to {
            if let Ok(mut f) = std::fs::File::open(&file) {
                let mut bytes = Vec::new();
                if f.seek(SeekFrom::Start(h.read_to)).is_ok() && f.read_to_end(&mut bytes).is_ok() {
                    // whole lines only: a line that is being written is read at the next look
                    let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
                    let text = String::from_utf8_lossy(&bytes[..whole]);
                    h.all.extend(
                        text.lines()
                            .filter_map(|l| serde_json::from_str::<Change>(l).ok()),
                    );
                    h.read_to += whole as u64;
                }
            }
        }
        look(&h.all)
    }

    fn read_history(&self) -> Vec<Change> {
        self.scan(|all| all.to_vec())
    }

    /// The changes of the drive, the oldest first: of one path, or all of them.
    pub fn history(&self, path: Option<&str>) -> Vec<Change> {
        self.scan(|all| match path {
            Some(p) => all.iter().filter(|c| covers(p, &c.path)).cloned().collect(),
            None => all.to_vec(),
        })
    }

    /// The changes that `who` may read, the oldest first: no own folder of an agent, and
    /// no path that a rule closes to it.
    pub fn changes_for(&self, ws: &Workspace, who: &Who) -> Vec<Change> {
        let rules = self.rules_for(ws);
        self.scan(|all| {
            all.iter()
                .filter(|c| {
                    self.place(ws, who, &c.path)
                        .ok()
                        .flatten()
                        .is_some_and(|p| p.mount != "me" && self.may(&rules, who, &p, false))
                })
                .cloned()
                .collect()
        })
    }

    fn add(&self, ix: &mut Index, c: Change, content: Option<&[u8]>) -> Result<()> {
        use std::io::Write;
        // the lines of before are counted first, then this one
        self.load(ix);
        let state = self.state();
        if let Some(bytes) = content {
            // the version before this one becomes its difference from this one
            let before = ix.last.get(&c.path).filter(|l| !l.hash.is_empty());
            let whole = before.is_some_and(|l| l.version % crate::kept::WHOLE_EVERY == 0);
            crate::kept::put(
                &state.join("blobs"),
                &c.hash,
                bytes,
                before.map(|l| l.hash.as_str()),
                whole,
            )?;
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(state.join("history.jsonl"))?;
        writeln!(f, "{}", serde_json::to_string(&c)?)?;
        ix.lines += 1;
        ix.fresh.push(c.clone());
        for path in [c.path.as_str(), c.from.as_str()] {
            if let Some((folder, _)) = path.rsplit_once('/') {
                *ix.revs.entry(folder.to_string()).or_default() += 1;
            }
        }
        ix.last.insert(c.path.clone(), c);
        Ok(())
    }

    /// The newest change of a file as the disk has it now. A file that was changed with
    /// no word to the drive gets its line first.
    pub(crate) fn current(&self, ix: &mut Index, place: &Place) -> Result<Option<Change>> {
        self.load(ix);
        let last = ix.last.get(&place.key).cloned();
        let on_disk = std::fs::read(&place.real).ok();
        let (version, known) = match &last {
            Some(c) => (c.version, c.hash.as_str()),
            None => (0, ""),
        };
        match on_disk {
            None if known.is_empty() => Ok(last),
            None => {
                let c = Change {
                    at: now_ms(),
                    by: UNKNOWN.into(),
                    kind: "outside".into(),
                    path: place.key.clone(),
                    op: "delete".into(),
                    version: version + 1,
                    hash: String::new(),
                    bytes: 0,
                    why: String::new(),
                    source: String::new(),
                    from: String::new(),
                    what: String::new(),
                    task: String::new(),
                };
                self.add(ix, c.clone(), None)?;
                Ok(Some(c))
            }
            Some(bytes) => {
                let hash = hash_of(&bytes);
                if hash == known {
                    return Ok(last);
                }
                // another program of the team wrote through the drive (the command
                // `onboard`): its line is in the history, and not yet in this index
                if let Some(c) =
                    self.scan(|all| all.iter().rev().find(|c| c.path == place.key).cloned())
                {
                    if c.hash == hash {
                        ix.last.insert(c.path.clone(), c.clone());
                        return Ok(Some(c));
                    }
                }
                let version = ix
                    .last
                    .get(&place.key)
                    .map_or(version, |c| c.version.max(version));
                let c = Change {
                    at: std::fs::metadata(&place.real)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or_else(now_ms, |d| d.as_millis() as i64),
                    by: UNKNOWN.into(),
                    kind: "outside".into(),
                    path: place.key.clone(),
                    op: "outside".into(),
                    version: version + 1,
                    hash,
                    bytes: bytes.len() as u64,
                    why: String::new(),
                    source: String::new(),
                    from: String::new(),
                    what: String::new(),
                    task: String::new(),
                };
                self.add(ix, c.clone(), Some(&bytes))?;
                Ok(Some(c))
            }
        }
    }

    // ------------------------------------------------------------ the text of a file

    // ------------------------------------------------------------ the commands

    /// The one command that a person gives the store, on the page of an application:
    /// `restore` puts an earlier version of a file back. Its answer in words, or the
    /// refusal.
    pub fn run(&self, ws: &Workspace, who: &Who, args: &Value) -> Result<String, String> {
        let s = |k: &str| args[k].as_str().unwrap_or("");
        if s("command") != "restore" {
            return Err("The store of the workspace has one command: restore.".into());
        }
        let Some(p) = self.place(ws, who, s("path"))?.filter(|p| !p.is_mount) else {
            return Err(format!("Give path: a file under {ROOT}."));
        };
        let mut ix = self.index.lock().unwrap();
        self.restore(&mut ix, who, &p, args)
    }

    pub(crate) fn put(
        &self,
        ix: &mut Index,
        who: &Who,
        p: &Place,
        op: &str,
        text: &str,
        args: &Value,
        from: &str,
    ) -> Result<Change, String> {
        if text.len() > FILE_MOST {
            return Err(format!(
                "The file would have {} and the most is {}. Nothing was written. Split it into files of one subject each.",
                human(text.len() as u64),
                human(FILE_MOST as u64)
            ));
        }
        let fail = |e: anyhow::Error| format!("The drive could not write it: {e:#}");
        let before = ix.last.get(&p.key).map_or(0, |c| c.version);
        if let Some(parent) = p.real.parent() {
            std::fs::create_dir_all(parent).map_err(|e| fail(e.into()))?;
        }
        if p.real.is_dir() {
            return Err(format!("{} is a folder. Give the path of a file.", p.shown));
        }
        write_whole(&p.real, text.as_bytes()).map_err(fail)?;
        let s = |k: &str| {
            args[k]
                .as_str()
                .unwrap_or("")
                .trim()
                .chars()
                .take(300)
                .collect::<String>()
        };
        let c = Change {
            at: now_ms(),
            by: who.name().to_string(),
            kind: who.kind().into(),
            path: p.key.clone(),
            op: op.into(),
            version: before + 1,
            hash: hash_of(text.as_bytes()),
            bytes: text.len() as u64,
            why: s("why"),
            source: s("source"),
            from: from.into(),
            what: args["what"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(600)
                .collect(),
            task: task_of(args),
        };
        self.add(ix, c.clone(), Some(text.as_bytes()))
            .map_err(fail)?;
        Ok(c)
    }

    fn restore(
        &self,
        ix: &mut Index,
        who: &Who,
        p: &Place,
        args: &Value,
    ) -> Result<String, String> {
        let Some(v) = args["version"].as_u64() else {
            return Err("Give version: the version to put back, as the history lists it.".into());
        };
        let fail = |e: anyhow::Error| format!("The drive could not read it: {e:#}");
        self.current(ix, p).map_err(fail)?;
        let old = self
            .history(Some(&p.key))
            .into_iter()
            .find(|c| c.path == p.key && c.version == v && !c.hash.is_empty())
            .ok_or_else(|| {
                format!(
                    "{} has no content at version {v}. Its history lists the versions.",
                    p.shown
                )
            })?;
        let text = crate::kept::get(&self.state().join("blobs"), &old.hash)
            .map_err(anyhow::Error::from)
            .and_then(|b| String::from_utf8(b).map_err(anyhow::Error::from))
            .map_err(|_| format!("The content of version {v} of {} is not kept.", p.shown))?;
        let mut args = args.clone();
        if args["why"].as_str().unwrap_or("").trim().is_empty() {
            args["why"] = json!(format!("version {v} put back"));
        }
        args["source"] = json!(old.source);
        let c = self.put(ix, who, p, "restore", &text, &args, "")?;
        Ok(format!(
            "Put version {v} of {} back, as version {}.",
            p.shown, c.version
        ))
    }

    /// The versions of one file, for the page of an application: its path and its history.
    pub fn entries(&self, ws: &Workspace, who: &Who, path: &str) -> Result<Value, String> {
        let fail = |e: anyhow::Error| format!("The store could not read it: {e:#}");
        let Some(p) = self.place(ws, who, path)?.filter(|p| p.real.is_file()) else {
            return Err(format!("Give path: a file under {ROOT}."));
        };
        let mut ix = self.index.lock().unwrap();
        self.current(&mut ix, &p).map_err(fail)?;
        drop(ix);
        Ok(json!({"path": p.shown, "folder": false, "history": self.history(Some(&p.key))}))
    }
}

/// Write a file whole: to a file beside it first, then one move.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = crate::workspace::temp_beside(path);
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}
fn walk(shown: &str, real: &Path, out: &mut Vec<(String, PathBuf)>) {
    for e in std::fs::read_dir(real).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let (s, r) = (format!("{shown}/{name}"), e.path());
        if r.is_dir() {
            walk(&s, &r, out)
        } else {
            out.push((s, r))
        }
    }
}
