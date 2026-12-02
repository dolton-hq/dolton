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

use crate::journal::{local_text, now_ms};
use crate::workspace::Workspace;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The folder of the team's files, in the workspace folder.
pub const DIR: &str = "drive";
/// The folder of the inboxes of the agents, in the workspace folder.
pub const INBOX_DIR: &str = "inbox";
/// The most characters of one message.
pub const MESSAGE_MOST: usize = 16_000;
/// The most messages of one writer to one inbox in one hour.
pub const INBOX_HOUR_MOST: usize = 30;
/// The author of a change that was made with no tool of Dolton: a person or a program
/// wrote the file itself.
pub const UNKNOWN: &str = "a writer that Dolton does not know";
/// What an agent reads as the root of the drive.
pub const ROOT: &str = "/drive";
const STATE: &str = ".dolton-agent/drive";
/// The most characters of one file.
pub const FILE_MOST: usize = 1 << 20;
/// The most characters that one read gives.
const READ_MOST: usize = 60_000;
/// The most lines that `find` gives.
const FIND_MOST: usize = 40;
/// The most files that `find` gives.
const FILES_MOST: usize = 15;
/// The most entries that one list gives.
const LIST_MOST: usize = 400;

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

/// What `Drive::forget_messages` removed.
#[derive(Clone, Debug, Default)]
pub struct Forgotten {
    /// How many messages left the drive.
    pub messages: usize,
    /// The conversations of the queue that told the agents of them (`crate::asks`).
    pub threads: Vec<String>,
    /// The bytes of the disk that the kept versions gave back.
    pub freed: u64,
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
    /// The index of the texts, for `find`.
    search: Arc<Mutex<crate::search::Index>>,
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

/// The id of a message, from the name of its file: the name with no ending.
pub fn id_of_message(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// The file of what Dolton keeps beside the messages (`Drive::envelopes`).
const MESSAGES_FILE: &str = "messages.json";

fn stamp_of(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // the date of a day number (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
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
            search: Arc::default(),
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

    /// A person sets the rule of one path. Empty lists take the rule away.
    pub fn set_rule(
        &self,
        ws: &Workspace,
        person: &str,
        path: &str,
        read: &[String],
        write: &[String],
    ) -> Result<Vec<Rule>> {
        let who = Who::Person(person.to_string());
        let place = self
            .place(ws, &who, path)
            .map_err(anyhow::Error::msg)?
            .filter(|p| p.mount == "team" || p.mount == "notes" || p.mount == "inbox")
            .context("A rule is for a path under /drive/team, /drive/notes or /drive/inbox.")?;
        let known = |list: &[String]| -> Result<Vec<String>> {
            let mut out = Vec::new();
            for a in list.iter().map(|a| a.trim()).filter(|a| !a.is_empty()) {
                if a != "*" && ws.agent(a).is_err() {
                    anyhow::bail!("The team has no agent {a}.");
                }
                if !out.iter().any(|o: &String| o == a) {
                    out.push(a.to_string());
                }
            }
            Ok(out)
        };
        let (read, write) = (known(read)?, known(write)?);
        let _guard = self.index.lock().unwrap();
        let mut rules = self.rules();
        rules.retain(|r| r.path != place.shown);
        if !(read.is_empty() && write.is_empty()) {
            rules.push(Rule {
                path: place.shown,
                read,
                write,
                by: person.to_string(),
                at: now_ms(),
            });
        }
        rules.sort_by(|a, b| a.path.cmp(&b.path));
        std::fs::create_dir_all(self.state())?;
        write_whole(
            &self.state().join("access.json"),
            serde_json::to_string_pretty(&rules)?.as_bytes(),
        )?;
        Ok(rules)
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

    pub(crate) fn refuse(&self, who: &Who, place: &Place, write: bool) -> String {
        if place.mount == "apps" {
            return format!(
                "{} is read only in the drive: an application is changed with its own tools (the tool app).",
                place.shown
            );
        }
        let verb = if write { "change" } else { "read" };
        // each refusal is in the record of the team
        crate::record::note(
            &self.dir,
            who.name(),
            "refused",
            "Drive",
            &format!(
                "refused: {} cannot {verb} {} (the rule of a path)",
                who.name(),
                place.shown
            ),
            false,
            &place.shown,
        );
        format!(
            "A person set a rule on {}: {} cannot {verb} it. Nothing was done. If the work needs it, ask your person.",
            place.shown,
            who.name(),
        )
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

    /// The text of a file of the disk: a text file as it is, and the text inside a
    /// document (kept beside the drive by the hash of the file, so a document is read one
    /// time). None: the file has no text, or it is too large.
    pub(crate) fn text_of(&self, real: &Path) -> Option<String> {
        if crate::extract::document(real).is_none() {
            return (size_of(real) <= FILE_MOST as u64)
                .then(|| std::fs::read_to_string(real).ok())
                .flatten();
        }
        if size_of(real) > crate::extract::DOCUMENT_MOST {
            return None;
        }
        let bytes = std::fs::read(real).ok()?;
        let kept = self.state().join("text").join(hash_of(&bytes));
        if let Ok(text) = std::fs::read_to_string(&kept) {
            return (!text.is_empty()).then_some(text);
        }
        let text = crate::extract::text(real, &bytes);
        let _ = std::fs::create_dir_all(self.state().join("text"));
        let _ = write_whole(&kept, text.as_deref().unwrap_or("").as_bytes());
        text
    }

    /// A person drops a file of any kind into the drive: its bytes, as they are.
    pub fn upload(
        &self,
        ws: &Workspace,
        who: &Who,
        path: &str,
        bytes: &[u8],
        why: &str,
    ) -> Result<String, String> {
        let Who::Person(_) = who else {
            return Err("An agent writes text files, with the tool files. A person drops a file of another kind into the drive.".into());
        };
        let fail = |e: anyhow::Error| format!("The drive could not keep the file: {e:#}");
        let p = self
            .place(ws, who, path)?
            .filter(|p| p.mount == "team" && !p.is_mount)
            .ok_or_else(|| format!("Give the path of the file under {ROOT}/team, as {ROOT}/team/contracts/acme.pdf."))?;
        if bytes.len() as u64 > crate::extract::DOCUMENT_MOST {
            return Err(format!(
                "The file has {} and the most is {}. Nothing was kept.",
                human(bytes.len() as u64),
                human(crate::extract::DOCUMENT_MOST)
            ));
        }
        if p.real.is_dir() {
            return Err(format!("{} is a folder. Give the path of a file.", p.shown));
        }
        let mut ix = self.index.lock().unwrap();
        let before = self
            .current(&mut ix, &p)
            .map_err(fail)?
            .map_or(0, |c| c.version);
        if let Some(parent) = p.real.parent() {
            std::fs::create_dir_all(parent).map_err(|e| fail(e.into()))?;
        }
        write_whole(&p.real, bytes).map_err(fail)?;
        let c = Change {
            at: now_ms(),
            by: who.name().to_string(),
            kind: who.kind().into(),
            path: p.key.clone(),
            op: "write".into(),
            version: before + 1,
            hash: hash_of(bytes),
            bytes: bytes.len() as u64,
            why: why.trim().chars().take(300).collect(),
            source: String::new(),
            from: String::new(),
            what: String::new(),
            task: String::new(),
        };
        self.add(&mut ix, c.clone(), Some(bytes)).map_err(fail)?;
        drop(ix);
        let text = match crate::extract::document(&p.real) {
            Some(kind) if self.text_of(&p.real).is_some() => format!(" It is a {kind} file: the agents read and find its text."),
            Some(kind) => format!(" It is a {kind} file with no text that can be read (a scan, or a file with a password): the agents see its name only."),
            None if std::str::from_utf8(bytes).is_ok() => String::new(),
            None => " The agents see its name only: the drive reads the text of text files and of PDF, Word, Excel and PowerPoint files.".to_string(),
        };
        Ok(format!(
            "Kept {}, version {} ({}).{text}",
            p.shown,
            c.version,
            human(c.bytes)
        ))
    }

    // ------------------------------------------------------------ the commands

    /// One command of the tool `files`: its answer in words, or the refusal.
    pub fn run(&self, ws: &Workspace, who: &Who, args: &Value) -> Result<String, String> {
        let s = |k: &str| args[k].as_str().unwrap_or("");
        let command = s("command");
        let rules = self.rules_for(ws);
        let mut ix = self.index.lock().unwrap();
        let fail = |e: anyhow::Error| format!("The drive could not do it: {e:#}");
        let place = match command {
            "history" if s("path").trim().is_empty() => None,
            "find" if s("path").trim().is_empty() => None,
            "list" | "read" | "write" | "edit" | "append" | "move" | "delete" | "history"
            | "restore" | "find" => self.place(ws, who, s("path"))?,
            _ => {
                return Err(format!(
                    "files has no command {command:?}. Its commands: list, read, write, edit, append, move, delete, history, restore, find."
                ))
            }
        };
        match (command, place) {
            ("list", None) => Ok(format!(
                "{ROOT}/team/   the files of the team\n{ROOT}/notes/  the shared notes of the team\n{ROOT}/apps/   the applications that live in the workspace (read only here)\n{ROOT}/inbox/  the messages between the agents: one folder for each agent (add only)\n{}",
                match who { Who::Agent(a) => format!("{ROOT}/me/     your own notes\n{ROOT}/inbox/{a}/ is your inbox\n"), Who::Person(_) => String::new() }
            )),
            ("list", Some(p)) => {
                if !self.may(&rules, who, &p, false) {
                    return Err(self.refuse(who, &p, false));
                }
                self.list(ws, &rules, who, &mut ix, &p).map_err(fail)
            }
            ("history", None) => Ok(history_words(
                &self.changes_for(ws, who),
                &format!("The newest changes of {ROOT}"),
            )),
            ("find", None) => self.find(ws, &rules, who, s("query"), &[
                self.place(ws, who, &format!("{ROOT}/team"))?.unwrap(),
                self.place(ws, who, &format!("{ROOT}/notes"))?.unwrap(),
            ]),
            (_, None) => Err(format!("Give path: a file or a folder under {ROOT}.")),
            ("find", Some(p)) => {
                if !self.may(&rules, who, &p, false) {
                    return Err(self.refuse(who, &p, false));
                }
                self.find(ws, &rules, who, s("query"), &[p])
            }
            ("read", Some(p)) => {
                if !self.may(&rules, who, &p, false) {
                    return Err(self.refuse(who, &p, false));
                }
                if p.real.is_dir() {
                    return self.list(ws, &rules, who, &mut ix, &p).map_err(fail);
                }
                self.read(&mut ix, &p, args["version"].as_u64(), args["from_line"].as_u64(), args["numbers"] == true)
            }
            ("history", Some(p)) => {
                if !self.may(&rules, who, &p, false) {
                    return Err(self.refuse(who, &p, false));
                }
                if p.real.is_file() {
                    self.current(&mut ix, &p).map_err(fail)?;
                }
                let (shown, key) = (p.shown.clone(), p.key.clone());
                drop(ix);
                // of a folder: only the changes of what the reader may read, as a rule of a
                // longer path may close a part of it
                let all: Vec<Change> = self.history(Some(&key)).into_iter().filter(|c| {
                    c.path == key || self.place(ws, who, &c.path).ok().flatten().is_some_and(|at| self.may(&rules, who, &at, false))
                }).collect();
                Ok(history_words(&all, &format!("The history of {shown}")))
            }
            (_, Some(p)) => {
                if !self.may(&rules, who, &p, true) {
                    return Err(self.refuse(who, &p, true));
                }
                // the rules of the team: an agent adds a rule and takes none away (`crate::rules`)
                if p.shown == format!("{ROOT}/notes/{}", crate::rules::PAGE) && matches!(who, Who::Agent(_)) && command != "append" {
                    crate::record::note(&self.dir, who.name(), "refused", "Drive", &format!("refused: {} tried to {command} the rules of the team", who.name()), false, &p.shown);
                    return Err(format!("{} holds the rules of the team. An agent adds a rule (append: a line as \"- never <tool> in <application>: <why>\") and takes none away; a person changes them. Nothing was done.", p.shown));
                }
                if p.is_mount {
                    return Err(format!("{} is a folder of the drive itself: give a path inside it.", p.shown));
                }
                if p.mount == "inbox" {
                    // a message is sent with its own tool, and no one changes one
                    crate::record::note(&self.dir, who.name(), "refused", "Drive", &format!("refused: {} tried to {command} in an inbox: {}", who.name(), p.shown), false, &p.shown);
                    return Err(if command == "write" && !p.real.exists() {
                        format!("A message is sent with the tool message (to: the name of the agent, text: your words), not as a file. Nothing was done. {ROOT}/inbox is for reading only.")
                    } else {
                        "No one changes, moves or deletes a message, also not its writer. Nothing was done. To say more to an agent, send it a new message (the tool message).".to_string()
                    });
                }
                if let (Some(kind), "write" | "edit" | "append") = (crate::extract::document(&p.real), command) {
                    return Err(format!("{} is a {kind} file: the drive gives you its text to read, and its text is not written back into it. Nothing was done. Write your words as a text file beside it, as a .md file.", p.shown));
                }
                match command {
                    "write" => self.write(&mut ix, who, &p, args),
                    "edit" => self.edit(&mut ix, who, &p, args),
                    "append" => self.append(&mut ix, who, &p, args),
                    "delete" => self.delete(&mut ix, who, &p, args),
                    "restore" => self.restore(&mut ix, who, &p, args),
                    _ => {
                        let to = self
                            .place(ws, who, s("to"))?
                            .filter(|t| !t.is_mount)
                            .ok_or_else(|| format!("Give to: the new path of the file, under {ROOT}."))?;
                        if !self.may(&rules, who, &to, true) {
                            return Err(self.refuse(who, &to, true));
                        }
                        if to.mount == "inbox" {
                            return Err("A message is sent with the tool message, not by a move of a file. Nothing was done.".to_string());
                        }
                        self.rename(&mut ix, who, &p, &to, args)
                    }
                }
            }
        }
    }

    fn list(
        &self,
        ws: &Workspace,
        rules: &[Rule],
        who: &Who,
        ix: &mut Index,
        p: &Place,
    ) -> Result<String> {
        if p.real.is_file() {
            let c = self.current(ix, p)?;
            return Ok(file_line(&p.shown, c.as_ref(), size_of(&p.real)));
        }
        let mut names: Vec<(String, bool)> = std::fs::read_dir(&p.real)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_str()?.to_string();
                        (!name.starts_with('.')).then(|| (name, e.path().is_dir()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if p.mount == "inbox" && p.is_mount {
            // one folder for each agent, also before its first message
            for a in ws.agents.iter().filter(|a| !a.is_gone()) {
                if !names.iter().any(|(n, _)| *n == a.name) {
                    names.push((a.name.clone(), true));
                }
            }
        }
        names.sort();
        let mut out = format!("{}/\n", p.shown);
        let mut shown = 0;
        for (name, is_dir) in names {
            let Ok(Some(child)) = self.place(ws, who, &format!("{}/{name}", p.shown)) else {
                continue;
            };
            if !self.may(rules, who, &child, false) {
                continue;
            }
            shown += 1;
            if shown > LIST_MOST {
                out.push_str(&format!(
                    "(more than {LIST_MOST} entries: list a folder inside it)\n"
                ));
                break;
            }
            let note = if matches!(who, Who::Agent(_))
                && !self.may(rules, who, &child, true)
                && p.mount != "apps"
            {
                "  (read only for you)"
            } else {
                ""
            };
            if is_dir {
                // an application shows with its title
                let title = (p.mount == "apps" && p.is_mount)
                    .then(|| {
                        ws.tabs
                            .iter()
                            .find(|t| t.id == name)
                            .map(|t| t.title.clone())
                    })
                    .flatten()
                    .map(|t| format!("  \"{t}\""))
                    .unwrap_or_default();
                out.push_str(&format!("  {name}/{title}{note}\n"));
            } else {
                let c = self.current(ix, &child)?;
                out.push_str(&format!(
                    "  {}{note}\n",
                    file_line(&name, c.as_ref(), size_of(&child.real))
                ));
            }
        }
        if shown == 0 {
            out.push_str("  (empty)\n");
        }
        Ok(out)
    }

    fn read(
        &self,
        ix: &mut Index,
        p: &Place,
        version: Option<u64>,
        from_line: Option<u64>,
        numbers: bool,
    ) -> Result<String, String> {
        let fail = |e: anyhow::Error| format!("The drive could not read it: {e:#}");
        let now = self.current(ix, p).map_err(fail)?;
        let (c, bytes) = match version {
            None => {
                let bytes = std::fs::read(&p.real).map_err(|_| {
                    format!(
                        "{} is no file of the drive. List its folder to see what is there.",
                        p.shown
                    )
                })?;
                (now, bytes)
            }
            Some(v) => {
                let c = self
                    .history(Some(&p.key))
                    .into_iter()
                    .find(|c| c.path == p.key && c.version == v)
                    .ok_or_else(|| {
                        format!(
                            "{} has no version {v}. Its history lists the versions.",
                            p.shown
                        )
                    })?;
                if c.hash.is_empty() {
                    return Err(format!("At version {v} the file {} was deleted.", p.shown));
                }
                let bytes =
                    crate::kept::get(&self.state().join("blobs"), &c.hash).map_err(|_| {
                        format!("The content of version {v} of {} is not kept.", p.shown)
                    })?;
                (Some(c), bytes)
            }
        };
        let size = bytes.len() as u64;
        let (text, of) = match (crate::extract::document(&p.real), String::from_utf8(bytes)) {
            (None, Ok(text)) => (text, None),
            (Some(kind), bytes) => {
                let bytes = bytes.map(String::into_bytes).unwrap_or_else(|e| e.into_bytes());
                match crate::extract::text(&p.real, &bytes) {
                    Some(text) => (text, Some(kind)),
                    None => {
                        return Err(format!("{} is a {kind} file with no text that can be read ({}): a scan, or a file with a password. Ask your person for its text.", p.shown, human(size)))
                    }
                }
            }
            (None, Err(_)) => {
                return Err(format!(
                    "{} is not a text file ({}). The drive reads text files, and the text of PDF, Word, Excel and PowerPoint files.",
                    p.shown,
                    human(size)
                ))
            }
        };
        let mut head = file_line(&p.shown, c.as_ref(), size);
        if let Some(kind) = of {
            head.push_str(&format!("\nThis is the text inside a {kind} file, as the drive reads it. The layout and the pictures are not here. You do not change this file."));
        }
        if let Some(c) = c.as_ref().filter(|c| !c.source.is_empty()) {
            head.push_str(&format!("\nsource: {}", c.source));
        }
        let from = from_line.unwrap_or(1).max(1) as usize;
        let mut body = String::new();
        let mut cut_at = None;
        for (n, line) in text.lines().enumerate().skip(from - 1) {
            if body.len() + line.len() > READ_MOST {
                cut_at = Some(n + 1);
                break;
            }
            if numbers {
                body.push_str(&format!("{:>5}  ", n + 1));
            }
            body.push_str(line);
            body.push('\n');
        }
        if let Some(n) = cut_at {
            body.push_str(&format!(
                "\n(The file goes on. Read from_line {n} for the next part.)\n"
            ));
        }
        Ok(format!("{head}\n\n{body}"))
    }

    /// The check of a version that a writer names: none when the write may go on.
    pub(crate) fn stale(
        p: &Place,
        now: Option<&Change>,
        exists: bool,
        args: &Value,
        must: bool,
    ) -> Option<String> {
        let at = now.map_or(0, |c| c.version);
        match (args["if_version"].as_u64(), exists) {
            (None, true) if must => Some(format!(
                "{} exists, at version {at}. Nothing was written. Read it first, then write with if_version {at}: so no change of another agent is lost. For a change of a part, use edit or append.",
                p.shown
            )),
            (Some(v), true) if v != at => Some(format!(
                "{} is at version {at} now, and you give version {v}: another writer was first, and its change touches the part that you change. Nothing was written. Read it again, then write with if_version {at}.",
                p.shown
            )),
            (Some(v), false) if v != 0 => Some(format!(
                "{} does not exist now, and you give version {v}. Nothing was written. Write with no if_version to make it.",
                p.shown
            )),
            _ => None,
        }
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

    fn write(&self, ix: &mut Index, who: &Who, p: &Place, args: &Value) -> Result<String, String> {
        let Some(text) = args["text"].as_str() else {
            return Err("Give text: the whole content of the file.".into());
        };
        let fail = |e: anyhow::Error| format!("The drive could not write it: {e:#}");
        let now = self.current(ix, p).map_err(fail)?;
        let exists = p.real.is_file();
        if let Some(why) = Self::stale(p, now.as_ref(), exists, args, true) {
            // another writer was first: both changes stay when they touch different parts
            let (read, at) = (
                args["if_version"].as_u64().unwrap_or(0),
                now.as_ref().map_or(0, |c| c.version),
            );
            let merged = (exists && read > 0 && read < at)
                .then(|| self.text_at(&p.key, read))
                .flatten()
                .zip(std::fs::read_to_string(&p.real).ok())
                .and_then(|(base, theirs)| crate::merge::three(&p.shown, &base, &theirs, text));
            let Some(merged) = merged else {
                return Err(why);
            };
            let mut args = args.clone();
            args["what"] = json!(format!("merged with version {at}"));
            let c = self.put(ix, who, p, "write", &merged, &args, "")?;
            return Ok(format!(
                "Wrote {}, version {}. Another writer made version {at} after your read: your change and that change touch different parts, so the file has both. Read it before your next change.",
                p.shown, c.version
            ));
        }
        let c = self.put(ix, who, p, "write", text, args, "")?;
        Ok(format!(
            "{} {}, version {}.",
            if exists { "Wrote" } else { "Made" },
            p.shown,
            c.version
        ))
    }

    /// One agent sends a message to another (the tool `message`). The message is kept as a
    /// file in the inbox of the agent that gets it; no one changes it after. Dolton gives it
    /// its id, the time and the true writer, and keeps beside it what the text cannot say
    /// for itself: which message it answers.
    pub fn send(
        &self,
        ws: &Workspace,
        who: &Who,
        to: &str,
        text: &str,
        answers: &str,
    ) -> Result<String, String> {
        let (to, answers) = (to.trim(), answers.trim());
        let refused = |words: String| {
            crate::record::note(
                &self.dir,
                who.name(),
                "refused",
                "Messages",
                &format!("refused: a message of {} to {to}", who.name()),
                false,
                "",
            );
            Err(words)
        };
        let Who::Agent(writer) = who else {
            return refused("A person sends no message here: a person speaks through their own agent. Nothing was sent.".to_string());
        };
        if to.is_empty() {
            return Err("Give to: the name of the agent, as the tool agents lists it.".into());
        }
        if to == writer {
            return Err("You cannot send a message to yourself. Keep a note for your next session in your own notes (files, /drive/me).".into());
        }
        let inbox = format!("{ROOT}/inbox/{to}");
        let folder = self
            .place(ws, who, &inbox)?
            .ok_or("The workspace has no such agent.")?;
        // a person can close the inbox of an agent to some writers (the access rule of its folder)
        if !self.may(&self.rules(), who, &folder, true) {
            return refused(format!("A person set a rule on who sends a message to {to}, and it does not name you. Nothing was sent. Ask your person, or write what {to} must know into a file of the team."));
        }
        if text.trim().is_empty() {
            return Err("Give text: the words of the message.".into());
        }
        if text.chars().count() > MESSAGE_MOST {
            return refused(format!("A message has {MESSAGE_MOST} characters at most, and this one has {}. Nothing was sent. Write the long part as a file of the team, and name its path in a short message.", text.chars().count()));
        }
        let mut ix = self.index.lock().unwrap();
        // the brake: one writer does not fill the inbox, and the context, of another agent
        self.load(&mut ix);
        let hour_ago = now_ms() - 3_600_000;
        let sent = ix
            .last
            .values()
            .filter(|c| c.by == *writer && c.at > hour_ago && covers(&inbox, &c.path))
            .count();
        if sent >= INBOX_HOUR_MOST {
            return refused(format!("You sent {sent} messages to {to} in one hour, and {INBOX_HOUR_MOST} is the most. Nothing was sent. If you and {to} each answer the other again and again, stop: write the open points into one file of the team, and tell your person that the two of you do not agree."));
        }
        // the message that this one answers is one of this conversation: {to} wrote it to
        // the writer, or the writer wrote it to {to}
        if !answers.is_empty() {
            let known = answers
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && [(to, writer.as_str()), (writer.as_str(), to)]
                    .iter()
                    .any(|(got, wrote)| {
                        ix.last.values().any(|c| {
                            c.by == *wrote
                                && c.path
                                    .strip_prefix(&format!("{ROOT}/inbox/{got}/"))
                                    .is_some_and(|f| id_of_message(f) == answers)
                        })
                    });
            if !known {
                return Err(format!("No message {answers} is between you and {to}. Give answers as wait_for_work gave the id of the message, or leave it out. Nothing was sent."));
            }
        }
        // the id: the time and the true writer, so no id says that it comes from another
        let stamp = stamp_of(now_ms());
        let mut at = None;
        for n in 1..100 {
            let id = if n == 1 {
                format!("{stamp}-{writer}")
            } else {
                format!("{stamp}-{writer}-{n}")
            };
            let place = self
                .place(ws, who, &format!("{inbox}/{id}.md"))?
                .ok_or("The inbox has no such path.")?;
            if !place.real.exists() && !ix.last.contains_key(&place.key) {
                at = Some((id, place));
                break;
            }
        }
        let Some((id, place)) = at else {
            return Err("The message could not be kept now. Try again in a second.".into());
        };
        self.put(&mut ix, who, &place, "write", text, &json!({}), "")?;
        if !answers.is_empty() {
            let mut all = self.envelopes();
            all.insert(id.clone(), json!({"answers": answers}));
            self.keep_envelopes(&all);
        }
        Ok(format!("Sent to {to}: message {id}. Dolton tells {to} of it and names you as its writer. The answer of {to} comes to your wait_for_work. No one changes a message: to say more, send a new one."))
    }

    /// The messages that were sent before `before` and are still there.
    fn messages_before(ix: &Index, before: i64) -> Vec<Change> {
        let root = format!("{ROOT}/inbox/");
        ix.last
            .values()
            .filter(|c| c.op != "delete" && c.at < before && c.path.starts_with(&root))
            .cloned()
            .collect()
    }

    /// How many messages are older than `days` days: what `forget_messages` would remove.
    pub fn old_messages(&self, days: u64, now: i64) -> usize {
        if days == 0 {
            return 0;
        }
        let mut ix = self.index.lock().unwrap();
        self.load(&mut ix);
        Self::messages_before(&ix, now - days as i64 * 86_400_000).len()
    }

    /// The messages that are older than `days` days leave the drive for good: the file,
    /// each kept version of it, and what Dolton keeps beside it. The history keeps one
    /// line that says who sent a message to whom and when, and one that says that Dolton
    /// removed it. `days` 0 removes nothing.
    pub fn forget_messages(&self, days: u64, now: i64) -> Result<Forgotten> {
        let mut gone = Forgotten::default();
        if days == 0 {
            return Ok(gone);
        }
        let mut ix = self.index.lock().unwrap();
        self.load(&mut ix);
        let old = Self::messages_before(&ix, now - days as i64 * 86_400_000);
        if old.is_empty() {
            return Ok(gone);
        }
        // the contents of these messages, but none that another file has too
        let paths: std::collections::HashSet<&str> = old.iter().map(|c| c.path.as_str()).collect();
        let (mut mine, mut others) = (
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
        );
        self.scan(|all| {
            for c in all.iter().filter(|c| !c.hash.is_empty()) {
                if paths.contains(c.path.as_str()) {
                    mine.insert(c.hash.clone());
                } else {
                    others.insert(c.hash.clone());
                }
            }
        });
        let mut envelopes = self.envelopes();
        for c in &old {
            let Some(rest) = c.path.strip_prefix(&format!("{ROOT}/inbox/")) else {
                continue;
            };
            if rest
                .split('/')
                .any(|part| part.is_empty() || part == "." || part == "..")
            {
                continue;
            }
            match std::fs::remove_file(self.dir.join(INBOX_DIR).join(rest)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(e).with_context(|| format!("removing the message {}", c.path))
                }
            }
            let line = Change {
                at: now,
                by: "Dolton".into(),
                kind: "dolton".into(),
                path: c.path.clone(),
                op: "delete".into(),
                version: c.version + 1,
                hash: String::new(),
                bytes: 0,
                why: format!("removed after {days} days"),
                source: String::new(),
                from: String::new(),
                what: String::new(),
                task: String::new(),
            };
            self.add(&mut ix, line, None)?;
            let id = id_of_message(rest.rsplit('/').next().unwrap_or(""));
            if let Some(thread) = envelopes
                .remove(id)
                .and_then(|e| e["thread"].as_str().map(str::to_string))
            {
                gone.threads.push(thread);
            }
            gone.messages += 1;
        }
        self.keep_envelopes(&envelopes);
        let only_mine: std::collections::HashSet<String> =
            mine.difference(&others).cloned().collect();
        gone.freed = crate::kept::remove(&self.state().join("blobs"), &only_mine)?;
        Ok(gone)
    }

    /// What Dolton keeps beside each message, by its id: which message it answers
    /// (`answers`), and the conversation of the queue that told the agent of it (`thread`).
    fn envelopes(&self) -> BTreeMap<String, Value> {
        std::fs::read_to_string(self.state().join(MESSAGES_FILE))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn keep_envelopes(&self, all: &BTreeMap<String, Value>) {
        let _ = write_whole(
            &self.state().join(MESSAGES_FILE),
            serde_json::to_string(all).unwrap_or_default().as_bytes(),
        );
    }

    /// `crate::notice` told the agent of a message: the conversation of the queue that
    /// carries the news. When a session of the agent takes it, the message is read.
    pub fn message_told(&self, id: &str, thread: &str) {
        let _lock = self.index.lock().unwrap();
        let mut all = self.envelopes();
        let e = all.entry(id.to_string()).or_insert_with(|| json!({}));
        e["thread"] = json!(thread);
        self.keep_envelopes(&all);
    }

    /// Which message a message answers, or "".
    pub fn answers_of(&self, id: &str) -> String {
        self.envelopes()
            .get(id)
            .and_then(|e| e["answers"].as_str())
            .unwrap_or("")
            .to_string()
    }

    /// The messages that `agent` sent or got, the oldest first; with `other`: only those
    /// between the two. Each with its id, its writer, the agent that got it, its time, its
    /// text, the message that it answers and the conversation of the queue that told of it.
    pub fn messages_of(&self, agent: &str, other: &str) -> Vec<Value> {
        let all = self.envelopes();
        let mut ix = self.index.lock().unwrap();
        self.load(&mut ix);
        let root = format!("{ROOT}/inbox/");
        let mut out: Vec<Value> = ix
            .last
            .values()
            .filter(|c| c.op != "delete")
            .filter_map(|c| {
                let (to, file) = c.path.strip_prefix(&root)?.split_once('/')?;
                let mine = (to == agent && (other.is_empty() || c.by == other))
                    || (c.by == agent && (other.is_empty() || to == other));
                if !mine || to == c.by {
                    return None;
                }
                let id = id_of_message(file);
                let text = std::fs::read_to_string(self.dir.join(INBOX_DIR).join(to).join(file))
                    .unwrap_or_default();
                let e = all.get(id);
                Some(json!({
                    "id": id, "to": to, "by": c.by, "at": c.at, "path": c.path, "text": text,
                    "answers": e.and_then(|e| e["answers"].as_str()),
                    "thread": e.and_then(|e| e["thread"].as_str()),
                }))
            })
            .collect();
        out.sort_by_key(|m| m["at"].as_i64().unwrap_or(0));
        out
    }

    fn text_now(&self, ix: &mut Index, p: &Place, args: &Value) -> Result<String, String> {
        let fail = |e: anyhow::Error| format!("The drive could not read it: {e:#}");
        let now = self.current(ix, p).map_err(fail)?;
        if !p.real.is_file() {
            return Err(format!(
                "{} is no file of the drive. Make it with write.",
                p.shown
            ));
        }
        if let Some(why) = Self::stale(p, now.as_ref(), true, args, false) {
            return Err(why);
        }
        std::fs::read_to_string(&p.real).map_err(|_| format!("{} is not a text file.", p.shown))
    }

    fn edit(&self, ix: &mut Index, who: &Who, p: &Place, args: &Value) -> Result<String, String> {
        let (Some(old), Some(new)) = (args["old"].as_str(), args["new"].as_str()) else {
            return Err("Give old (the text to replace, as it is in the file) and new.".into());
        };
        let text = self.text_now(ix, p, args)?;
        match text.matches(old).count() {
            _ if old.is_empty() => Err("old is empty. Give the text to replace.".into()),
            0 => Err(format!("The text of old is not in {}. Nothing was changed. Read the file again: another writer may have changed it.", p.shown)),
            1 => {
                let c = self.put(ix, who, p, "edit", &text.replacen(old, new, 1), args, "")?;
                Ok(format!("Changed {}, version {}.", p.shown, c.version))
            }
            n => Err(format!("The text of old is in {} at {n} places. Nothing was changed. Give more of the text around it, so that it is at one place.", p.shown)),
        }
    }

    fn append(&self, ix: &mut Index, who: &Who, p: &Place, args: &Value) -> Result<String, String> {
        let Some(more) = args["text"].as_str().filter(|t| !t.is_empty()) else {
            return Err("Give text: the lines to add at the end of the file.".into());
        };
        let fail = |e: anyhow::Error| format!("The drive could not read it: {e:#}");
        self.current(ix, p).map_err(fail)?;
        let mut text = if p.real.is_file() {
            std::fs::read_to_string(&p.real)
                .map_err(|_| format!("{} is not a text file.", p.shown))?
        } else {
            String::new()
        };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(more);
        if !text.ends_with('\n') {
            text.push('\n');
        }
        let c = self.put(ix, who, p, "append", &text, args, "")?;
        Ok(format!("Added to {}, version {}.", p.shown, c.version))
    }

    pub(crate) fn delete(
        &self,
        ix: &mut Index,
        who: &Who,
        p: &Place,
        args: &Value,
    ) -> Result<String, String> {
        let fail = |e: anyhow::Error| format!("The drive could not delete it: {e:#}");
        if p.real.is_dir() {
            let empty = std::fs::read_dir(&p.real).is_ok_and(|mut d| d.next().is_none());
            if !empty {
                return Err(format!(
                    "{} is a folder with files in it. Delete its files first, each by its path.",
                    p.shown
                ));
            }
            std::fs::remove_dir(&p.real).map_err(|e| fail(e.into()))?;
            return Ok(format!("Deleted the empty folder {}.", p.shown));
        }
        let now = self.current(ix, p).map_err(fail)?;
        if !p.real.is_file() {
            return Err(format!("{} is no file of the drive.", p.shown));
        }
        if let Some(why) = Self::stale(p, now.as_ref(), true, args, false) {
            return Err(why);
        }
        std::fs::remove_file(&p.real).map_err(|e| fail(e.into()))?;
        let version = now.map_or(0, |c| c.version) + 1;
        let c = Change {
            at: now_ms(),
            by: who.name().to_string(),
            kind: who.kind().into(),
            path: p.key.clone(),
            op: "delete".into(),
            version,
            hash: String::new(),
            bytes: 0,
            why: args["why"]
                .as_str()
                .unwrap_or("")
                .trim()
                .chars()
                .take(300)
                .collect(),
            source: String::new(),
            from: String::new(),
            what: String::new(),
            task: task_of(args),
        };
        self.add(ix, c, None).map_err(fail)?;
        Ok(format!(
            "Deleted {}. Its versions are kept: restore with version {} puts it back.",
            p.shown,
            version - 1
        ))
    }

    /// The text of one version of a file, when the drive keeps it.
    pub(crate) fn text_at(&self, key: &str, version: u64) -> Option<String> {
        let old = self.scan(|all| {
            all.iter()
                .rev()
                .find(|c| c.path == key && c.version == version && !c.hash.is_empty())
                .cloned()
        })?;
        crate::kept::get(&self.state().join("blobs"), &old.hash)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
    }

    /// If this reader may read the path: the path exists for it, and no rule closes it.
    pub fn may_read(&self, ws: &Workspace, who: &Who, path: &str) -> bool {
        self.place(ws, who, path)
            .ok()
            .flatten()
            .is_some_and(|p| self.may(&self.rules_for(ws), who, &p, false))
    }

    /// The changes that were made since this was asked last, and the number of lines
    /// that the history has now (`crate::notice`).
    pub fn take_fresh(&self) -> (Vec<Change>, usize) {
        let mut ix = self.index.lock().unwrap();
        self.load(&mut ix);
        (std::mem::take(&mut ix.fresh), ix.lines)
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

    fn rename(
        &self,
        ix: &mut Index,
        who: &Who,
        p: &Place,
        to: &Place,
        args: &Value,
    ) -> Result<String, String> {
        let text = self.text_now(ix, p, args)?;
        let fail = |e: anyhow::Error| format!("The drive could not move it: {e:#}");
        self.current(ix, to).map_err(fail)?;
        if to.real.exists() {
            return Err(format!(
                "{} exists. Nothing was moved. Give a path that is free.",
                to.shown
            ));
        }
        let source = ix
            .last
            .get(&p.key)
            .map(|c| c.source.clone())
            .unwrap_or_default();
        let mut with = args.clone();
        if with["source"].as_str().unwrap_or("").is_empty() {
            with["source"] = json!(source);
        }
        let c = self.put(ix, who, to, "move", &text, &with, &p.shown)?;
        std::fs::remove_file(&p.real).map_err(|e| fail(e.into()))?;
        let gone = Change {
            at: now_ms(),
            by: who.name().to_string(),
            kind: who.kind().into(),
            path: p.key.clone(),
            op: "delete".into(),
            version: ix.last.get(&p.key).map_or(0, |c| c.version) + 1,
            hash: String::new(),
            bytes: 0,
            why: format!("moved to {}", to.shown),
            source: String::new(),
            from: String::new(),
            what: String::new(),
            task: String::new(),
        };
        self.add(ix, gone, None).map_err(fail)?;
        Ok(format!(
            "Moved {} to {}, version {}.",
            p.shown, to.shown, c.version
        ))
    }

    fn find(
        &self,
        ws: &Workspace,
        rules: &[Rule],
        who: &Who,
        query: &str,
        roots: &[Place],
    ) -> Result<String, String> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Err("Give query: the words to look for. A file is found when it has each word, in its text or in its path.".into());
        }
        let mut files = Vec::new();
        for root in roots {
            walk(&root.real, &root.shown, 0, &mut files);
        }
        files.sort();
        let mut hits: Vec<crate::search::Hit> = Vec::new();
        {
            let mut search = self.search.lock().unwrap();
            search.keep_only(&files.iter().map(|(_, real)| real.as_path()).collect());
            for (shown, real) in &files {
                let Ok(Some(p)) = self.place(ws, who, shown) else {
                    continue;
                };
                if !self.may(rules, who, &p, false) {
                    continue;
                }
                // the words can be in the path alone: then the file is found with no line
                let low = shown.to_lowercase();
                let in_path: Vec<String> = words
                    .iter()
                    .filter(|w| !low.contains(w.as_str()))
                    .cloned()
                    .collect();
                let can = search.can_have(real, &in_path, |f| self.text_of(f));
                if !can && !in_path.is_empty() {
                    continue;
                }
                let text = if can {
                    self.text_of(real).unwrap_or_default()
                } else {
                    String::new()
                };
                if let Some(hit) = crate::search::hit(shown, &text, &words) {
                    hits.push(hit);
                }
            }
        }
        if hits.is_empty() {
            return Ok(format!(
                "No file of the drive has the words {query:?}. Try fewer words, or other words for the same thing: find looks for the words themselves, anywhere in a file or in its path."
            ));
        }
        hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.path.cmp(&b.path))
        });
        let mut out = format!(
            "{} with the words, the best match first:\n",
            crate::journal::count(hits.len(), "file")
        );
        let mut lines = 0;
        for (n, h) in hits.iter().enumerate() {
            if n >= FILES_MOST || lines >= FIND_MOST {
                out.push_str(&format!(
                    "(and {} more: give more words, or a path)\n",
                    crate::journal::count(hits.len() - n, "file")
                ));
                break;
            }
            if h.lines.is_empty() {
                out.push_str(&format!("  {}: the words are in its path\n", h.path));
            }
            for (at, line) in &h.lines {
                out.push_str(&format!("  {}:{at}: {line}\n", h.path));
                lines += 1;
            }
            if h.more > 0 {
                out.push_str(&format!(
                    "  {}: and {} more with a word\n",
                    h.path,
                    crate::journal::count(h.more, "line")
                ));
            }
        }
        Ok(out)
    }

    /// A folder as data, for the workspace page and for a program of the firm: its entries,
    /// each with its newest change. A file as data: its text, its newest change and its
    /// history. Only what `who` may read.
    pub fn entries(&self, ws: &Workspace, who: &Who, path: &str) -> Result<Value, String> {
        let rules = self.rules_for(ws);
        let fail = |e: anyhow::Error| format!("The drive could not read it: {e:#}");
        let Some(p) = self.place(ws, who, path)? else {
            return Ok(json!({"path": ROOT, "folder": true, "entries": [
                {"name": "team", "folder": true, "words": "the files of the team"},
                {"name": "notes", "folder": true, "words": "the shared notes of the team"},
                {"name": "apps", "folder": true, "words": "the applications of the workspace (read only here)"},
                {"name": "inbox", "folder": true, "words": "the messages between the agents"},
            ]}));
        };
        if !self.may(&rules, who, &p, false) {
            return Err(self.refuse(who, &p, false));
        }
        let mut ix = self.index.lock().unwrap();
        let rule = rules.iter().find(|r| covers(&r.path, &p.shown)).cloned();
        if p.real.is_file() {
            let now = self.current(&mut ix, &p).map_err(fail)?;
            drop(ix);
            let text = self.text_of(&p.real);
            return Ok(json!({
                "path": p.shown, "folder": false, "change": now, "rule": rule,
                "kind": crate::extract::document(&p.real),
                "text": text.as_deref().map(|t| t.chars().take(READ_MOST).collect::<String>()),
                "bytes": size_of(&p.real),
                "history": self.history(Some(&p.key)),
            }));
        }
        let mut names: Vec<(String, bool)> = std::fs::read_dir(&p.real)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_str()?.to_string();
                        (!name.starts_with('.')).then(|| (name, e.path().is_dir()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        let mut entries = Vec::new();
        for (name, is_dir) in names.into_iter().take(LIST_MOST) {
            let Ok(Some(child)) = self.place(ws, who, &format!("{}/{name}", p.shown)) else {
                continue;
            };
            if !self.may(&rules, who, &child, false) {
                continue;
            }
            let change = if is_dir {
                None
            } else {
                self.current(&mut ix, &child).map_err(fail)?
            };
            let title = ((p.mount == "apps" && p.is_mount)
                || p.shown == format!("{ROOT}/team/{DATA}"))
            .then(|| {
                ws.tabs
                    .iter()
                    .find(|t| t.id == name)
                    .map(|t| t.title.clone())
            })
            .flatten();
            entries.push(json!({"name": name, "folder": is_dir, "change": change, "bytes": size_of(&child.real), "title": title}));
        }
        Ok(json!({"path": p.shown, "folder": true, "entries": entries, "rule": rule}))
    }

    /// A person's program writes one file of the team (the command `onboard`).
    pub fn write_as_person(
        &self,
        ws: &Workspace,
        person: &str,
        path: &str,
        text: &str,
        why: &str,
        source: &str,
    ) -> Result<String> {
        let who = Who::Person(person.to_string());
        let version = self
            .place(ws, &who, path)
            .ok()
            .flatten()
            .and_then(|p| {
                let mut ix = self.index.lock().unwrap();
                self.current(&mut ix, &p)
                    .ok()
                    .flatten()
                    .filter(|_| p.real.is_file())
            })
            .map(|c| c.version);
        let mut args =
            json!({"command": "write", "path": path, "text": text, "why": why, "source": source});
        if let Some(v) = version {
            args["if_version"] = json!(v);
        }
        self.run(ws, &who, &args).map_err(anyhow::Error::msg)
    }

    /// The first names of the team's files, for the start text of an agent: so a new
    /// agent sees what the team has before it asks.
    pub fn start_words(&self, ws: &Workspace, agent: &str) -> String {
        // only what this agent may read: a folder that a person closed to it is not named
        let (who, rules) = (Who::Agent(agent.to_string()), self.rules_for(ws));
        let mut names: Vec<String> = std::fs::read_dir(self.dir.join(DIR))
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let n = e.file_name().to_str()?.to_string();
                        let open = self
                            .place(ws, &who, &format!("{ROOT}/team/{n}"))
                            .ok()
                            .flatten()
                            .is_some_and(|p| self.may(&rules, &who, &p, false));
                        (open && !n.starts_with('.')).then(|| {
                            if e.path().is_dir() {
                                format!("{n}/")
                            } else {
                                n
                            }
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        let has = if names.is_empty() {
            "It is empty now: when you learn how the team works, write it there.".to_string()
        } else {
            let more = names.len().saturating_sub(24);
            format!(
                "In {ROOT}/team now: {}{}.",
                names
                    .iter()
                    .take(24)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            )
        };
        format!(
            "The files of the team are one drive (the tool files): {ROOT}/team is what the team knows and how it works, {ROOT}/notes the shared notes, {ROOT}/apps the applications of the workspace, {ROOT}/inbox the messages between the agents, {ROOT}/me your own notes. Each change keeps who made it, when, and the source of the fact. Before you ask a person how a thing is done, look there: files with command find. {has}"
        )
    }
}

fn file_line(name: &str, c: Option<&Change>, bytes: u64) -> String {
    match c {
        Some(c) => format!(
            "{name}  (version {}, {}, by {} at {})",
            c.version,
            human(bytes),
            c.by,
            local_text(c.at)
        ),
        None => format!("{name}  ({})", human(bytes)),
    }
}

/// A path of the history as its agent reads it: /drive/me@<agent>/x is /drive/me/x.
fn own_as_read(path: &str) -> String {
    match path.strip_prefix(&format!("{ROOT}/me@")) {
        Some(rest) => format!("{ROOT}/me{}", rest.find('/').map_or("", |i| &rest[i..])),
        None => path.to_string(),
    }
}

pub(crate) fn history_words(all: &[Change], head: &str) -> String {
    let lines: Vec<String> = all
        .iter()
        .rev()
        .take(40)
        .map(|c| {
            let mut l = format!(
                "- {} version {}: {} by {} at {}",
                own_as_read(&c.path),
                c.version,
                match c.op.as_str() {
                    "write" => "written",
                    "edit" => "a part changed",
                    "append" => "lines added",
                    "move" => "moved here",
                    "delete" => "deleted",
                    "restore" => "an earlier version put back",
                    _ => "changed with no word to the drive",
                },
                c.by,
                local_text(c.at)
            );
            if !c.from.is_empty() {
                l.push_str(&format!(", from {}", c.from));
            }
            if !c.what.is_empty() {
                l.push_str(&format!("; changed: {}", c.what));
            }
            if !c.why.is_empty() {
                l.push_str(&format!("; why: {}", c.why));
            }
            if !c.source.is_empty() {
                l.push_str(&format!("; source: {}", c.source));
            }
            l
        })
        .collect();
    if lines.is_empty() {
        format!("{head}: no change is kept yet.")
    } else {
        format!("{head}, the newest first:\n{}", lines.join("\n"))
    }
}

fn size_of(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

fn walk(dir: &Path, shown: &str, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    if depth > 8 || out.len() > 5000 {
        return;
    }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Some(name) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        let child = format!("{shown}/{name}");
        if path.is_dir() {
            walk(&path, &child, depth + 1, out);
        } else if size_of(&path) <= FILE_MOST as u64
            || (crate::extract::document(&path).is_some()
                && size_of(&path) <= crate::extract::DOCUMENT_MOST)
        {
            out.push((child, path));
        }
    }
}

/// Write a file whole: to a file beside it first, then one move.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = crate::workspace::temp_beside(path);
    std::fs::write(&tmp, bytes).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}
