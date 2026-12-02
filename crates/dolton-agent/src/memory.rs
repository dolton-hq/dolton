//! The agent's memory on disk, per agent, not per tab. Two folders of files:
//!
//! - `agents/<name>/memory/`: the agent's own notes, which it reads and
//!   edits itself. `MEMORY.md` is the front page.
//! - `<workspace>/memory/`: what every agent of the workspace shares.
//!
//! All of it survives a restart and moves with the folder. The person can
//! open and edit the files.
//!
//! The agent writes its notes with the commands of the Claude API's memory
//! tool (`memory_20250818`). It sees one directory, `/memories`, with
//! `agent/` and `workspace/` under it, and sends the commands `view`,
//! `create`, `str_replace`, `insert`, `delete` and `rename`. `Memory::run`
//! runs them on the two folders, keeps every path inside them, and answers
//! with the texts of the reference implementation, so that the model's
//! training applies.

use anyhow::{Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The agent's memory folder, under its own folder.
pub const MEMORY_DIR: &str = "memory";
/// The front page of the memory.
pub const MEMORY_FILE: &str = "MEMORY.md";
/// The directory as the model sees it.
pub const ROOT: &str = "/memories";
/// The two folders under it.
pub const AGENT_ROOT: &str = "agent";
pub const WORKSPACE_ROOT: &str = "workspace";
/// The most characters one `view` of a file shows.
const VIEW_LIMIT: usize = 16_000;

/// The writes of this process to the memory files take turns.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug)]
pub struct Memory {
    /// The agent's folder: `agents/<name>/`.
    dir: PathBuf,
    /// The workspace's shared folder: `<workspace>/memory/`.
    shared: PathBuf,
}

/// Where a path of the model points.
enum Place {
    /// `/memories` itself.
    Root,
    /// Inside one of the two folders. `rel` is empty for the folder itself.
    In {
        root: &'static str,
        dir: PathBuf,
        rel: PathBuf,
    },
}

impl Memory {
    /// The memory of the agent whose folder is `dir`, with the workspace's
    /// shared folder `shared`.
    pub fn new(dir: &Path, shared: &Path) -> Memory {
        Memory {
            dir: dir.to_path_buf(),
            shared: shared.to_path_buf(),
        }
    }

    /// True when the agent's folder is gone because the agent left the
    /// workspace: the folder is `<workspace>/agents/<name>/`, and
    /// `workspace.json` there names no agent `<name>`. A session that was
    /// running when the person removed the agent may write after its folder
    /// went to the trash; its last writes must not make the folder again, or
    /// a restore of the agent would find its name taken.
    fn agent_gone(&self) -> bool {
        if self.dir.exists() {
            return false;
        }
        let (Some(name), Some(agents)) = (
            self.dir.file_name().and_then(|n| n.to_str()),
            self.dir.parent(),
        ) else {
            return false;
        };
        if agents.file_name().and_then(|n| n.to_str()) != Some("agents") {
            return false;
        }
        let Some(ws) = agents.parent() else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(ws.join("workspace.json")) else {
            return false;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            return false;
        };
        !v["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|a| a["name"].as_str() == Some(name))
    }

    fn check_not_gone(&self) -> Result<()> {
        if self.agent_gone() {
            anyhow::bail!(
                "the agent of {} left the workspace: its memory is in the trash",
                self.dir.display()
            );
        }
        Ok(())
    }

    /// The agent's memory folder.
    pub fn memory_dir(&self) -> PathBuf {
        self.dir.join(MEMORY_DIR)
    }

    fn front_path(&self) -> PathBuf {
        self.memory_dir().join(MEMORY_FILE)
    }

    /// Make the folders, and move a `MEMORY.md` from before the memory
    /// folder existed into it, once.
    pub fn prepare(&self) -> Result<()> {
        self.check_not_gone()?;
        let mem = self.memory_dir();
        std::fs::create_dir_all(&mem).with_context(|| format!("making {}", mem.display()))?;
        std::fs::create_dir_all(&self.shared)
            .with_context(|| format!("making {}", self.shared.display()))?;
        let old = self.dir.join(MEMORY_FILE);
        let new = self.front_path();
        if old.is_file() && !new.exists() {
            let _guard = LOCK.lock().unwrap();
            if old.is_file() && !new.exists() {
                std::fs::rename(&old, &new)
                    .with_context(|| format!("moving {} into {}", old.display(), mem.display()))?;
            }
        }
        Ok(())
    }

    /// The workspace's front page, `<workspace>/memory/MEMORY.md`, as it is;
    /// nothing when there is no file or it is blank.
    pub fn read_shared(&self) -> Result<Option<String>> {
        let p = self.shared.join(MEMORY_FILE);
        match std::fs::read_to_string(&p) {
            Ok(t) if t.trim().is_empty() => Ok(None),
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
        }
    }

    /// Keep the dated history of the workspace's front page after a write
    /// that changed it from `before`: a rule an agent replaced stays, with
    /// "until <today>", above the line that replaced it (`keep_history`).
    /// The program that runs the memory commands owns this pass; the agents
    /// do not. It returns whether the page was written.
    pub fn keep_shared_history(&self, before: Option<&str>, today: &str) -> Result<bool> {
        let Some(before) = before else {
            return Ok(false);
        };
        let _guard = LOCK.lock().unwrap();
        let p = self.shared.join(MEMORY_FILE);
        let Ok(after) = std::fs::read_to_string(&p) else {
            return Ok(false);
        };
        match keep_history(before, &after, today) {
            Some(kept) => {
                write_whole(&p, &kept)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// `recall`: the parts of the team's notes and of the agent's own notes that answer a
    /// question, found by meaning (`crate::recall`). `embed` is the model of the machine.
    pub fn recall(
        &self,
        question: &str,
        embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f32>>>,
    ) -> Result<String, String> {
        let hits = self.recall_hits(question, embed)?;
        Ok(crate::recall::words(question.trim(), &hits))
    }

    /// The parts that `recall` finds, each with its path (`/memories/workspace/…` for a
    /// note of the team, `/memories/agent/…` for one of the agent's own).
    pub fn recall_hits(
        &self,
        question: &str,
        embed: &dyn Fn(&[String]) -> Result<Vec<Vec<f32>>>,
    ) -> Result<Vec<crate::recall::Hit>, String> {
        let question = question.trim();
        if question.is_empty() {
            return Err("Error: give query: the question, in your own words".to_string());
        }
        let shared = format!("{ROOT}/{WORKSPACE_ROOT}");
        let own = format!("{ROOT}/{AGENT_ROOT}");
        let mine = self.memory_dir();
        let folders = [
            (shared.as_str(), self.shared.as_path()),
            (own.as_str(), mine.as_path()),
        ];
        crate::recall::search(&folders, question, 5, embed)
            .map_err(|e| format!("Error: the search did not run: {e:#}. Read the notes with view."))
    }

    // ------------------------------------------------------------- the tool

    /// Run one command of the memory tool. Ok is the text for the model;
    /// Err is the text of a refused command, sent back as an error result.
    pub fn run(&self, input: &Value) -> Result<String, String> {
        if let Err(e) = self.prepare() {
            return Err(format!("Error: the memory folder cannot be made: {e:#}"));
        }
        let command = input["command"].as_str().unwrap_or("");
        let path = input["path"].as_str().unwrap_or("");
        match command {
            "view" => self.view(path, input.get("view_range")),
            "create" => self.create(path, input["file_text"].as_str().unwrap_or("")),
            "str_replace" => self.str_replace(path, input["old_str"].as_str().unwrap_or(""), input["new_str"].as_str().unwrap_or("")),
            "insert" => self.insert(path, input["insert_line"].as_i64(), input["insert_text"].as_str().unwrap_or("")),
            "delete" => self.delete(path),
            "rename" => self.rename(input["old_path"].as_str().unwrap_or(""), input["new_path"].as_str().unwrap_or("")),
            "recall" => self.recall(input["query"].as_str().unwrap_or(""), &crate::recall::model),
            "" => Err("Error: no command given. Use view, create, str_replace, insert, delete, rename or recall".to_string()),
            other => Err(format!("Error: Unknown command {other}. Use view, create, str_replace, insert, delete, rename or recall")),
        }
    }

    /// Where a path of the model points, or why it is refused: it starts
    /// with `/memories/agent` or `/memories/workspace`, and it holds no
    /// `..`, no hidden name and no escape.
    fn resolve(&self, path: &str) -> Result<Place, String> {
        let given = path.trim();
        let rest = given
            .strip_prefix(ROOT)
            .filter(|r| r.is_empty() || r.starts_with('/'))
            .ok_or_else(|| format!("Error: The path {given} is outside {ROOT}. Memory paths start with {ROOT}/{AGENT_ROOT}/ or {ROOT}/{WORKSPACE_ROOT}/"))?;
        let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        for p in &parts {
            if *p == ".."
                || *p == "."
                || p.starts_with('.')
                || p.contains('\\')
                || p.contains('%')
                || p.contains('\0')
            {
                return Err(format!("Error: The path {given} is not allowed. Use plain names under {ROOT}/{AGENT_ROOT}/ or {ROOT}/{WORKSPACE_ROOT}/"));
            }
        }
        let Some((first, tail)) = parts.split_first() else {
            return Ok(Place::Root);
        };
        let (root, dir) = match *first {
            AGENT_ROOT => (AGENT_ROOT, self.memory_dir()),
            WORKSPACE_ROOT => (WORKSPACE_ROOT, self.shared.clone()),
            _ => return Err(format!("Error: The path {given} is outside {ROOT}/{AGENT_ROOT} and {ROOT}/{WORKSPACE_ROOT}")),
        };
        let rel: PathBuf = tail.iter().collect();
        Ok(Place::In { root, dir, rel })
    }

    fn roots(&self) -> Vec<(&'static str, PathBuf)> {
        vec![
            (AGENT_ROOT, self.memory_dir()),
            (WORKSPACE_ROOT, self.shared.clone()),
        ]
    }

    fn view(&self, path: &str, range: Option<&Value>) -> Result<String, String> {
        match self.resolve(path)? {
            Place::Root => {
                let mut lines = vec![format!(
                    "{}\t{ROOT}",
                    human(self.roots().iter().map(|(_, d)| dir_size(d)).sum())
                )];
                for (root, dir) in self.roots() {
                    lines.push(format!("{}\t{ROOT}/{root}", human(dir_size(&dir))));
                    let mut found = Vec::new();
                    walk(&dir, Path::new(""), 1, &mut found);
                    for rel in found {
                        lines.push(format!(
                            "{}\t{}",
                            human(size_of(&dir.join(&rel))),
                            shown(root, &rel)
                        ));
                    }
                }
                Ok(format!("{}\n{}", listing_head(ROOT), lines.join("\n")))
            }
            Place::In { root, dir, rel } => {
                let full = dir.join(&rel);
                let path = shown(root, &rel);
                if full.is_dir() {
                    let mut lines = vec![format!("{}\t{path}", human(dir_size(&full)))];
                    let mut found = Vec::new();
                    walk(&full, Path::new(""), 2, &mut found);
                    for r in found {
                        lines.push(format!(
                            "{}\t{}",
                            human(size_of(&full.join(&r))),
                            shown(root, &rel.join(&r))
                        ));
                    }
                    return Ok(format!("{}\n{}", listing_head(&path), lines.join("\n")));
                }
                let Some(text) = read_file(&full) else {
                    return Err(format!(
                        "The path {path} does not exist. Please provide a valid path."
                    ));
                };
                let lines: Vec<&str> = text.lines().collect();
                let n = lines.len();
                let (from, to) = match range.and_then(|r| r.as_array()) {
                    None => (1, n),
                    Some(r) => {
                        let a = r.first().and_then(|v| v.as_i64()).unwrap_or(1);
                        let b = r.get(1).and_then(|v| v.as_i64()).unwrap_or(-1);
                        let to = if b == -1 { n as i64 } else { b };
                        if a < 1 || (a as usize) > n.max(1) || to < a || to > n as i64 {
                            return Err(format!("Error: Invalid `view_range`: [{a}, {b}]. The lines of {path} run from 1 to {n}"));
                        }
                        (a as usize, to as usize)
                    }
                };
                let mut out = format!("Here's the content of {path} with line numbers:");
                let mut shown_chars = 0usize;
                let mut cut = false;
                for (i, l) in lines.iter().enumerate().take(to).skip(from - 1) {
                    if shown_chars + l.len() > VIEW_LIMIT {
                        cut = true;
                        break;
                    }
                    shown_chars += l.len();
                    out.push_str(&format!("\n{:>6}\t{l}", i + 1));
                }
                if cut {
                    out.push_str(&format!("\n… (the view stops at {VIEW_LIMIT} characters; use view_range to read the rest)"));
                }
                Ok(out)
            }
        }
    }

    fn create(&self, path: &str, text: &str) -> Result<String, String> {
        let Place::In { root, dir, rel } = self.resolve(path)? else {
            return Err(format!("Error: {ROOT} is a directory; create a file under {ROOT}/{AGENT_ROOT}/ or {ROOT}/{WORKSPACE_ROOT}/"));
        };
        let shown = shown(root, &rel);
        if rel.as_os_str().is_empty() {
            return Err(format!(
                "Error: {shown} is a directory; give a file path under it"
            ));
        }
        let full = dir.join(&rel);
        if full.is_dir() {
            return Err(format!("Error: The path {shown} is a directory"));
        }
        let _guard = LOCK.lock().unwrap();
        if full.starts_with(&self.dir) && self.agent_gone() {
            return Err(format!("Error: {shown} cannot be made: you left the workspace, and your memory is in the trash"));
        }
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Error: {shown} cannot be made: {e}"))?;
        }
        write_whole(&full, text).map_err(|e| format!("Error: {shown} cannot be written: {e:#}"))?;
        Ok(format!("File created successfully at: {shown}"))
    }

    fn str_replace(&self, path: &str, old: &str, new: &str) -> Result<String, String> {
        let (full, shown) = self.file_of(path)?;
        let Some(text) = read_file(&full) else {
            return Err(format!(
                "Error: The path {shown} does not exist. Please provide a valid path."
            ));
        };
        if old.is_empty() {
            return Err("Error: old_str is empty; give the text to replace".to_string());
        }
        let hits: Vec<usize> = text.match_indices(old).map(|(i, _)| i).collect();
        match hits.len() {
            0 => Err(format!(
                "No replacement was performed, old_str `{old}` did not appear verbatim in {shown}."
            )),
            1 => {
                let at = hits[0];
                let edited = format!("{}{}{}", &text[..at], new, &text[at + old.len()..]);
                let _guard = LOCK.lock().unwrap();
                write_whole(&full, &edited)
                    .map_err(|e| format!("Error: {shown} cannot be written: {e:#}"))?;
                let line = line_of(&text, at);
                let new_lines = new.lines().count().max(1);
                Ok(format!(
                    "The memory file has been edited.\n{}",
                    snippet(&edited, line, line + new_lines - 1)
                ))
            }
            _ => {
                let lines: Vec<String> = hits
                    .iter()
                    .map(|&i| line_of(&text, i).to_string())
                    .collect();
                Err(format!("No replacement was performed. Multiple occurrences of old_str `{old}` in lines: {}. Please ensure it is unique", lines.join(", ")))
            }
        }
    }

    fn insert(&self, path: &str, line: Option<i64>, text: &str) -> Result<String, String> {
        let (full, shown) = self.file_of(path)?;
        let Some(current) = read_file(&full) else {
            return Err(format!("Error: The path {shown} does not exist"));
        };
        let mut lines: Vec<&str> = current.lines().collect();
        let n = lines.len();
        let at = match line {
            Some(l) if l >= 0 && (l as usize) <= n => l as usize,
            other => {
                let given = other
                    .map(|l| l.to_string())
                    .unwrap_or_else(|| "none".to_string());
                return Err(format!("Error: Invalid `insert_line` parameter: {given}. It should be within the range of lines of the file: [0, {n}]"));
            }
        };
        let inserted: Vec<&str> = text
            .strip_suffix('\n')
            .unwrap_or(text)
            .split('\n')
            .collect();
        let tail = lines.split_off(at);
        lines.extend(inserted);
        lines.extend(tail);
        let mut edited = lines.join("\n");
        edited.push('\n');
        let _guard = LOCK.lock().unwrap();
        write_whole(&full, &edited)
            .map_err(|e| format!("Error: {shown} cannot be written: {e:#}"))?;
        Ok(format!("The file {shown} has been edited."))
    }

    fn delete(&self, path: &str) -> Result<String, String> {
        let Place::In { root, dir, rel } = self.resolve(path)? else {
            return Err(format!(
                "Error: {ROOT} is the memory directory and cannot be deleted"
            ));
        };
        let shown = shown(root, &rel);
        if rel.as_os_str().is_empty() {
            return Err(format!(
                "Error: {shown} is a root of the memory and cannot be deleted"
            ));
        }
        let full = dir.join(&rel);
        let _guard = LOCK.lock().unwrap();
        let done = if full.is_dir() {
            std::fs::remove_dir_all(&full)
        } else if full.is_file() {
            std::fs::remove_file(&full)
        } else {
            return Err(format!("Error: The path {shown} does not exist"));
        };
        done.map_err(|e| format!("Error: {shown} cannot be deleted: {e}"))?;
        Ok(format!("Successfully deleted {shown}"))
    }

    fn rename(&self, old_path: &str, new_path: &str) -> Result<String, String> {
        let Place::In {
            root: r1,
            dir: d1,
            rel: rel1,
        } = self.resolve(old_path)?
        else {
            return Err(format!(
                "Error: {ROOT} is the memory directory and cannot be renamed"
            ));
        };
        let from = shown(r1, &rel1);
        if rel1.as_os_str().is_empty() {
            return Err(format!(
                "Error: {from} is a root of the memory and cannot be renamed"
            ));
        }
        let Place::In {
            root: r2,
            dir: d2,
            rel: rel2,
        } = self.resolve(new_path)?
        else {
            return Err(format!("Error: The destination {ROOT} already exists"));
        };
        let to = shown(r2, &rel2);
        let (src, dst) = (d1.join(&rel1), d2.join(&rel2));
        if !src.exists() {
            return Err(format!("Error: The path {from} does not exist"));
        }
        if rel2.as_os_str().is_empty() || dst.exists() {
            return Err(format!("Error: The destination {to} already exists"));
        }
        let _guard = LOCK.lock().unwrap();
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Error: {to} cannot be made: {e}"))?;
        }
        std::fs::rename(&src, &dst).map_err(|e| format!("Error: {from} cannot be renamed: {e}"))?;
        Ok(format!("Successfully renamed {from} to {to}"))
    }

    /// A path that must name a file under one of the roots: its place on
    /// disk and its name for the model.
    fn file_of(&self, path: &str) -> Result<(PathBuf, String), String> {
        match self.resolve(path)? {
            Place::Root => Err(format!(
                "Error: The path {ROOT} does not exist. Please provide a valid path."
            )),
            Place::In { root, dir, rel } => {
                let shown = shown(root, &rel);
                if rel.as_os_str().is_empty() {
                    return Err(format!(
                        "Error: The path {shown} does not exist. Please provide a valid path."
                    ));
                }
                Ok((dir.join(&rel), shown))
            }
        }
    }
}

/// A front page after an edit, with the history the memory's rule asks for:
/// a dated line that the edit removed, in a section where the edit added a
/// line, is put back above the first added line of that section, with
/// "until <today>". A line removed from a section that got no new line was
/// deleted on purpose, and stays out; a line with "until" already is
/// history and stays as the edit left it. None when there is nothing to
/// put back.
pub fn keep_history(before: &str, after: &str, today: &str) -> Option<String> {
    let bullet = |l: &str| {
        let t = l.trim_start();
        (t.starts_with("- ") || t.starts_with("* ")) && t.len() > 2
    };
    let has_until = |l: &str| l.to_lowercase().contains("until ");
    // each line with the heading of its section
    let sections = |text: &str| -> Vec<(String, String)> {
        let mut head = String::new();
        text.lines()
            .map(|l| {
                if l.trim_start().starts_with('#') {
                    head = l.trim().to_string();
                }
                (head.clone(), l.to_string())
            })
            .collect()
    };
    let old = sections(before);
    let new = sections(after);
    let count =
        |list: &[(String, String)], line: &str| list.iter().filter(|(_, l)| l == line).count();
    let removed: Vec<&(String, String)> = old
        .iter()
        .filter(|(_, l)| bullet(l) && !has_until(l) && count(&new, l) < count(&old, l))
        .collect();
    if removed.is_empty() {
        return None;
    }
    // the first line the edit added in each section
    let mut first_added: Vec<(String, usize)> = Vec::new();
    for (i, (head, l)) in new.iter().enumerate() {
        if bullet(l)
            && count(&old, l) < count(&new, l)
            && !first_added.iter().any(|(h, _)| h == head)
        {
            first_added.push((head.clone(), i));
        }
    }
    let mut lines: Vec<String> = new.iter().map(|(_, l)| l.clone()).collect();
    let mut inserts: Vec<(usize, String)> = Vec::new();
    // the history lines that the edit wrote itself ("until …"): a removed
    // line that one of them keeps is not kept a second time
    let written: Vec<&str> = new
        .iter()
        .filter(|(_, l)| bullet(l) && has_until(l) && count(&old, l) < count(&new, l))
        .map(|(_, l)| l.as_str())
        .collect();
    for (head, l) in removed {
        if written.iter().any(|w| same_fact(l, w)) {
            continue;
        }
        if let Some((_, at)) = first_added.iter().find(|(h, _)| h == head) {
            inserts.push((*at, until(l, today)));
        }
    }
    if inserts.is_empty() {
        return None;
    }
    // from the end, so that the places stay right; lines for one place keep their order
    inserts.sort_by(|a, b| b.0.cmp(&a.0));
    let mut i = 0;
    while i < inserts.len() {
        let at = inserts[i].0;
        let mut group: Vec<String> = Vec::new();
        while i < inserts.len() && inserts[i].0 == at {
            group.push(inserts[i].1.clone());
            i += 1;
        }
        group.reverse();
        for (k, l) in group.into_iter().enumerate() {
            lines.insert(at + k, l);
        }
    }
    let mut out = lines.join("\n");
    if after.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

/// A line of the memory with "until <today>": in the brackets of its date
/// when it ends with one ("(2026-10-10)" becomes "(2026-10-10, until …)"),
/// else in brackets of its own.
/// True when the history line `kept` is about the fact of `line`: they
/// share a quoted text ("$4.2M"), or most words of the line are in it.
fn same_fact(line: &str, kept: &str) -> bool {
    let quoted = |t: &str| -> Vec<String> {
        let mut out = Vec::new();
        for (open, close) in [('"', '"'), ('“', '”'), ('`', '`')] {
            let mut rest = t;
            while let Some(a) = rest.find(open) {
                let after = &rest[a + open.len_utf8()..];
                let Some(b) = after.find(close) else { break };
                let q = after[..b].trim();
                if !q.is_empty() {
                    out.push(q.to_lowercase());
                }
                rest = &after[b + close.len_utf8()..];
            }
        }
        out
    };
    let k = kept.to_lowercase();
    if quoted(line).iter().any(|q| k.contains(q.as_str())) {
        return true;
    }
    // the words of the fact, with no dates and no short words
    let words = |t: &str| -> Vec<String> {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| {
                w.len() >= 3
                    && !w.chars().all(|c| c.is_ascii_digit())
                    && !matches!(*w, "the" | "and" | "until" | "set" | "was" | "for")
            })
            .map(str::to_string)
            .collect()
    };
    let mine = words(line);
    if mine.is_empty() {
        return false;
    }
    let theirs = words(kept);
    let shared = mine.iter().filter(|w| theirs.contains(w)).count();
    shared * 10 >= mine.len() * 6
}

fn until(line: &str, today: &str) -> String {
    let t = line.trim_end();
    if let Some(open) = t.rfind('(') {
        let inner = &t[open + 1..];
        if let Some(inner) = inner.strip_suffix(')') {
            if inner.len() >= 10 && inner[..10].chars().filter(|c| c.is_ascii_digit()).count() == 8
            {
                return format!("{}({inner}, until {today})", &t[..open]);
            }
        }
    }
    format!("{t} (until {today})")
}

// ------------------------------------------------------------------ helpers

/// Write a file whole, through a temporary file next to it.
fn write_whole(path: &Path, text: &str) -> Result<()> {
    let tmp = crate::workspace::temp_beside(path);
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .with_context(|| format!("moving {} to {}", tmp.display(), path.display()))?;
    Ok(())
}

fn read_file(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    std::fs::read(path)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).to_string())
}

/// The path as the model names it.
fn shown(root: &str, rel: &Path) -> String {
    let mut s = format!("{ROOT}/{root}");
    for part in rel.components() {
        s.push('/');
        s.push_str(&part.as_os_str().to_string_lossy());
    }
    s
}

fn listing_head(path: &str) -> String {
    format!("Here're the files and directories up to 2 levels deep in {path}, excluding hidden items and node_modules:")
}

/// The entries under `dir`, as paths relative to it, `depth` levels deep,
/// sorted, hidden names and node_modules left out.
fn walk(dir: &Path, rel: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<(String, bool)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || name == "node_modules" {
                return None;
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            Some((name, is_dir))
        })
        .collect();
    names.sort();
    for (name, is_dir) in names {
        let r = rel.join(&name);
        out.push(r.clone());
        if is_dir {
            walk(&dir.join(&name), &r, depth - 1, out);
        }
    }
}

fn size_of(path: &Path) -> u64 {
    if path.is_dir() {
        dir_size(path)
    } else {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
    }
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries.flatten().map(|e| size_of(&e.path())).sum()
}

/// A size as `du -h` shows it: `512B`, `1.5K`, `1.2M`.
fn human(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes}B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1}K", bytes as f64 / 1024.0)
    } else {
        format!("{:.1}M", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// The 1-based line that holds byte `at` of `text`.
fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

/// Lines `from` to `to` of `text` with four lines of context on each side,
/// numbered.
fn snippet(text: &str, from: usize, to: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = from.saturating_sub(5).max(0);
    let end = (to + 4).min(lines.len());
    lines[start..end]
        .iter()
        .enumerate()
        .map(|(i, l)| format!("{:>6}\t{l}", start + i + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod recall_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recall_finds_a_note_of_the_team_and_a_note_of_the_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let m = Memory::new(
            &tmp.path().join("agents/writer"),
            &tmp.path().join("memory"),
        );
        m.run(&json!({"command": "create", "path": "/memories/workspace/prices.md", "file_text": "# Prices\n\nThe plan costs 49 a month.\n"})).unwrap();
        m.run(&json!({"command": "create", "path": "/memories/agent/style.md", "file_text": "Titles carry the release name alone.\n"})).unwrap();
        // a stand-in for the model: one number for prices, one for releases
        let embed = |texts: &[String]| -> Result<Vec<Vec<f32>>> {
            Ok(texts
                .iter()
                .map(|t| {
                    let t = t.to_lowercase();
                    vec![
                        (t.contains("cost") || t.contains("expensive")) as u8 as f32,
                        (t.contains("release") || t.contains("ship")) as u8 as f32,
                    ]
                })
                .collect())
        };
        let found = m.recall("Is it expensive?", &embed).unwrap();
        assert!(
            found.contains("1. /memories/workspace/prices.md"),
            "{found}"
        );
        let found = m.recall("How do we name what we ship?", &embed).unwrap();
        assert!(found.contains("1. /memories/agent/style.md"), "{found}");
        assert!(m
            .recall(" ", &embed)
            .unwrap_err()
            .starts_with("Error: give query"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// service-e2e step 7: a session that writes after the person removed
    /// its agent makes no folder; the agent of the workspace gets its folder
    /// as before.
    #[test]
    fn a_removed_agent_gets_no_folder_back_from_a_late_write() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        std::fs::write(
            ws.join("workspace.json"),
            r#"{"name": "w", "agents": [{"name": "analyst"}], "tabs": []}"#,
        )
        .unwrap();
        let gone = Memory::new(&ws.join("agents/writer"), &ws.join("memory"));
        assert!(gone.prepare().is_err());
        assert!(gone.run(&serde_json::json!({"command": "create", "path": "/memories/agent/notes.md", "file_text": "x"})).is_err_and(|e| e.starts_with("Error")));
        assert!(
            !ws.join("agents/writer").exists(),
            "the folder of a removed agent stays in the trash"
        );
        let here = Memory::new(&ws.join("agents/analyst"), &ws.join("memory"));
        here.prepare().unwrap();
        assert!(ws.join("agents/analyst/memory").is_dir());
        // a folder outside a workspace is made as before
        let loose = Memory::new(&tmp.path().join("loose"), &tmp.path().join("memory"));
        loose.prepare().unwrap();
    }

    #[test]
    fn a_replaced_rule_keeps_its_old_line_with_until() {
        let before = "# The workspace\n\n## House rules\n- Titles carry the company name alone (2026-10-10)\n- Figures in millions\n\n## Decisions\n- Q3 deck goes to the board\n";
        // an agent replaced the title rule and deleted a decision
        let after = "# The workspace\n\n## House rules\n- Titles carry the company name and the quarter (2026-10-21)\n- Figures in millions\n\n## Decisions\n";
        let kept = keep_history(before, after, "2026-10-21").unwrap();
        assert_eq!(
            kept,
            "# The workspace\n\n## House rules\n- Titles carry the company name alone (2026-10-10, until 2026-10-21)\n- Titles carry the company name and the quarter (2026-10-21)\n- Figures in millions\n\n## Decisions\n"
        );
        // the pass is done once: the page as kept has nothing to put back
        assert!(keep_history(&kept, &kept, "2026-10-21").is_none());
        // a line with no date of its own gets "until" in brackets of its own
        let k = keep_history(
            "## Rules\n- Short titles\n",
            "## Rules\n- Titles of two lines\n",
            "2026-10-21",
        )
        .unwrap();
        assert_eq!(
            k,
            "## Rules\n- Short titles (until 2026-10-21)\n- Titles of two lines\n"
        );
        // history that is there already, and a new line with no removal, change nothing
        assert!(keep_history(
            "## R\n- A (2026-10-01, until 2026-10-05)\n",
            "## R\n- B\n",
            "2026-10-21"
        )
        .is_none());
        assert!(keep_history("## R\n- A\n", "## R\n- A\n- B\n", "2026-10-21").is_none());
        // the edit kept the old line itself, in its own words: the pass adds no second one
        let before =
            "# Workspace\n## House rules\n- 2026-10-21: Write money as \"$4.2M\" (set by yara)\n";
        let after = "# Workspace\n## House rules\n- 2026-10-21: Write money as \"4.2 million dollars\" (set by yara)\n- Until 2026-10-21 (later changed): money was written as \"$4.2M\".\n";
        assert!(
            keep_history(before, after, "2026-10-21").is_none(),
            "the old rule once"
        );
        // the same with no quotes, by its words
        let before = "## R\n- 2026-10-21: Titles in sentence case for every deck\n";
        let after = "## R\n- 2026-10-22: Titles in title case for every deck\n- 2026-10-21, until 2026-10-22: Titles in sentence case for every deck\n";
        assert!(keep_history(before, after, "2026-10-22").is_none());
        // a history line about another fact does not stand for the removed one
        let before = "## R\n- Short titles\n- British spelling\n";
        let after = "## R\n- Titles of two lines\n- British spelling\n- Until 2026-10-01: American spelling\n";
        let k = keep_history(before, after, "2026-10-21").unwrap();
        assert!(k.contains("- Short titles (until 2026-10-21)"), "{k}");
    }
    use serde_json::json;

    fn memory() -> (tempfile::TempDir, Memory) {
        let tmp = tempfile::tempdir().unwrap();
        let m = Memory::new(
            &tmp.path().join("agents/writer"),
            &tmp.path().join("memory"),
        );
        (tmp, m)
    }

    #[test]
    fn the_front_page_moves_into_the_memory_folder_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("agents/writer");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("MEMORY.md"),
            "# What I remember\n\n## The person\n- 2026-10-01: Prefers short titles\n",
        )
        .unwrap();
        let m = Memory::new(&dir, &tmp.path().join("memory"));
        m.prepare().unwrap();
        let front = dir.join("memory/MEMORY.md");
        let text = std::fs::read_to_string(&front).unwrap();
        assert!(text.contains("Prefers short titles"));
        assert!(!dir.join("MEMORY.md").exists(), "the old file moved");
        // a second old file does not replace the moved one
        std::fs::write(dir.join("MEMORY.md"), "stale\n").unwrap();
        m.prepare().unwrap();
        assert!(std::fs::read_to_string(&front)
            .unwrap()
            .contains("short titles"));
    }

    #[test]
    fn view_lists_the_two_roots_and_shows_a_file_with_line_numbers() {
        let (_tmp, m) = memory();
        let empty = m
            .run(&json!({"command": "view", "path": "/memories"}))
            .unwrap();
        assert_eq!(empty, "Here're the files and directories up to 2 levels deep in /memories, excluding hidden items and node_modules:\n0B\t/memories\n0B\t/memories/agent\n0B\t/memories/workspace", "{empty}");
        m.run(&json!({"command": "create", "path": "/memories/agent/MEMORY.md", "file_text": "# What I remember\n\n## The person\n- 2026-10-17: Prefers short titles\n"})).unwrap();
        m.run(&json!({"command": "create", "path": "/memories/workspace/house-style.md", "file_text": "Titles carry the company name alone.\n"})).unwrap();
        m.run(&json!({"command": "create", "path": "/memories/agent/decks/q3.md", "file_text": "Slide 4 is the one they rewrite most.\n"})).unwrap();
        std::fs::write(m.memory_dir().join(".hidden"), "x").unwrap();
        let all = m
            .run(&json!({"command": "view", "path": "/memories"}))
            .unwrap();
        let lines: Vec<&str> = all.lines().collect();
        assert_eq!(lines[0], "Here're the files and directories up to 2 levels deep in /memories, excluding hidden items and node_modules:");
        let paths: Vec<&str> = lines[1..]
            .iter()
            .map(|l| l.split('\t').nth(1).unwrap())
            .collect();
        assert_eq!(
            paths,
            [
                "/memories",
                "/memories/agent",
                "/memories/agent/MEMORY.md",
                "/memories/agent/decks",
                "/memories/workspace",
                "/memories/workspace/house-style.md"
            ],
            "{all}"
        );
        assert!(lines[3].starts_with("68B\t"), "{all}");
        assert!(!all.contains(".hidden"));
        let agent = m
            .run(&json!({"command": "view", "path": "/memories/agent"}))
            .unwrap();
        assert!(
            agent.contains("\t/memories/agent/decks/q3.md"),
            "two levels deep from the folder: {agent}"
        );
        let file = m
            .run(&json!({"command": "view", "path": "/memories/agent/MEMORY.md"}))
            .unwrap();
        assert_eq!(file, "Here's the content of /memories/agent/MEMORY.md with line numbers:\n     1\t# What I remember\n     2\t\n     3\t## The person\n     4\t- 2026-10-17: Prefers short titles");
        let part = m.run(&json!({"command": "view", "path": "/memories/agent/MEMORY.md", "view_range": [3, -1]})).unwrap();
        assert_eq!(part, "Here's the content of /memories/agent/MEMORY.md with line numbers:\n     3\t## The person\n     4\t- 2026-10-17: Prefers short titles");
        assert!(m.run(&json!({"command": "view", "path": "/memories/agent/MEMORY.md", "view_range": [4, 9]})).unwrap_err().contains("Invalid `view_range`"));
        assert_eq!(
            m.run(&json!({"command": "view", "path": "/memories/agent/none.md"}))
                .unwrap_err(),
            "The path /memories/agent/none.md does not exist. Please provide a valid path."
        );
    }

    #[test]
    fn create_overwrites_and_str_replace_edits_one_place() {
        let (_tmp, m) = memory();
        let p = "/memories/agent/notes.md";
        assert_eq!(m.run(&json!({"command": "create", "path": p, "file_text": "Favorite color: blue\nFavorite color: blue\nsize: small\n"})).unwrap(), "File created successfully at: /memories/agent/notes.md");
        let twice = m.run(&json!({"command": "str_replace", "path": p, "old_str": "Favorite color: blue", "new_str": "Favorite color: green"})).unwrap_err();
        assert_eq!(twice, "No replacement was performed. Multiple occurrences of old_str `Favorite color: blue` in lines: 1, 2. Please ensure it is unique");
        let none = m
            .run(&json!({"command": "str_replace", "path": p, "old_str": "colour", "new_str": "x"}))
            .unwrap_err();
        assert_eq!(none, "No replacement was performed, old_str `colour` did not appear verbatim in /memories/agent/notes.md.");
        let ok = m.run(&json!({"command": "str_replace", "path": p, "old_str": "size: small", "new_str": "size: large"})).unwrap();
        assert!(
            ok.starts_with("The memory file has been edited.\n     1\tFavorite color: blue"),
            "{ok}"
        );
        assert!(ok.ends_with("     3\tsize: large"), "{ok}");
        assert_eq!(
            std::fs::read_to_string(m.memory_dir().join("notes.md")).unwrap(),
            "Favorite color: blue\nFavorite color: blue\nsize: large\n"
        );
        // new_str left out deletes old_str
        m.run(&json!({"command": "str_replace", "path": p, "old_str": "size: large\n"}))
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(m.memory_dir().join("notes.md")).unwrap(),
            "Favorite color: blue\nFavorite color: blue\n"
        );
        assert_eq!(
            m.run(&json!({"command": "create", "path": p, "file_text": "fresh\n"}))
                .unwrap(),
            "File created successfully at: /memories/agent/notes.md"
        );
        assert_eq!(
            std::fs::read_to_string(m.memory_dir().join("notes.md")).unwrap(),
            "fresh\n"
        );
        assert_eq!(m.run(&json!({"command": "str_replace", "path": "/memories/agent/none.md", "old_str": "a", "new_str": "b"})).unwrap_err(), "Error: The path /memories/agent/none.md does not exist. Please provide a valid path.");
        assert!(
            m.run(&json!({"command": "str_replace", "path": "/memories/agent", "old_str": "a"}))
                .unwrap_err()
                .contains("does not exist"),
            "a directory is not a file"
        );
    }

    #[test]
    fn insert_puts_lines_after_the_given_one() {
        let (tmp, m) = memory();
        let p = "/memories/workspace/todo.md";
        m.run(&json!({"command": "create", "path": p, "file_text": "- one\n- two\n"}))
            .unwrap();
        assert_eq!(m.run(&json!({"command": "insert", "path": p, "insert_line": 0, "insert_text": "# Todo\n"})).unwrap(), "The file /memories/workspace/todo.md has been edited.");
        m.run(&json!({"command": "insert", "path": p, "insert_line": 3, "insert_text": "- three"}))
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("memory/todo.md")).unwrap(),
            "# Todo\n- one\n- two\n- three\n"
        );
        assert_eq!(m.run(&json!({"command": "insert", "path": p, "insert_line": 9, "insert_text": "x"})).unwrap_err(), "Error: Invalid `insert_line` parameter: 9. It should be within the range of lines of the file: [0, 4]");
        assert_eq!(m.run(&json!({"command": "insert", "path": "/memories/workspace/none.md", "insert_line": 0, "insert_text": "x"})).unwrap_err(), "Error: The path /memories/workspace/none.md does not exist");
    }

    #[test]
    fn delete_and_rename_keep_the_roots() {
        let (tmp, m) = memory();
        m.run(
            &json!({"command": "create", "path": "/memories/agent/draft.md", "file_text": "d\n"}),
        )
        .unwrap();
        m.run(
            &json!({"command": "create", "path": "/memories/agent/old/a.md", "file_text": "a\n"}),
        )
        .unwrap();
        assert_eq!(m.run(&json!({"command": "rename", "old_path": "/memories/agent/draft.md", "new_path": "/memories/workspace/final.md"})).unwrap(), "Successfully renamed /memories/agent/draft.md to /memories/workspace/final.md");
        assert!(tmp.path().join("memory/final.md").is_file());
        assert_eq!(m.run(&json!({"command": "rename", "old_path": "/memories/agent/draft.md", "new_path": "/memories/agent/x.md"})).unwrap_err(), "Error: The path /memories/agent/draft.md does not exist");
        m.run(&json!({"command": "create", "path": "/memories/agent/b.md", "file_text": "b\n"}))
            .unwrap();
        assert_eq!(m.run(&json!({"command": "rename", "old_path": "/memories/agent/b.md", "new_path": "/memories/workspace/final.md"})).unwrap_err(), "Error: The destination /memories/workspace/final.md already exists");
        assert!(m.run(&json!({"command": "rename", "old_path": "/memories/agent", "new_path": "/memories/agent2"})).unwrap_err().contains("cannot be renamed"));
        assert_eq!(
            m.run(&json!({"command": "delete", "path": "/memories/agent/old"}))
                .unwrap(),
            "Successfully deleted /memories/agent/old"
        );
        assert!(!m.memory_dir().join("old").exists());
        assert_eq!(
            m.run(&json!({"command": "delete", "path": "/memories/agent/old"}))
                .unwrap_err(),
            "Error: The path /memories/agent/old does not exist"
        );
        for root in ["/memories", "/memories/agent", "/memories/workspace/"] {
            assert!(
                m.run(&json!({"command": "delete", "path": root}))
                    .unwrap_err()
                    .contains("cannot be deleted"),
                "{root}"
            );
            assert!(m.memory_dir().is_dir() && tmp.path().join("memory").is_dir());
        }
    }

    #[test]
    fn a_path_outside_the_two_folders_is_refused() {
        let (tmp, m) = memory();
        std::fs::write(tmp.path().join("secret.env"), "KEY=1\n").unwrap();
        for p in [
            "/memories/../secret.env",
            "/memories/agent/../../secret.env",
            "/etc/passwd",
            "notes.md",
            "/memories/other/x.md",
            "/memoriesx/agent/a.md",
            "/memories/agent/.env",
            "/memories/agent/a\\b.md",
            "/memories/agent/%2e%2e/x",
        ] {
            let err = m.run(&json!({"command": "view", "path": p})).unwrap_err();
            assert!(err.starts_with("Error: The path"), "{p}: {err}");
            let err = m
                .run(&json!({"command": "create", "path": p, "file_text": "x"}))
                .unwrap_err();
            assert!(err.starts_with("Error:"), "{p}: {err}");
        }
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("secret.env")).unwrap(),
            "KEY=1\n"
        );
        assert!(!tmp.path().join("etc").exists());
        assert!(m
            .run(&json!({"command": "forget", "path": "/memories"}))
            .unwrap_err()
            .starts_with("Error: Unknown command forget"));
    }
}
