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
/// The writes of this process to the memory files take turns.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Debug)]
pub struct Memory {
    /// The agent's folder: `agents/<name>/`.
    dir: PathBuf,
    /// The workspace's shared folder: `<workspace>/memory/`.
    shared: PathBuf,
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

#[cfg(test)]
mod recall_tests {
    use super::*;

    #[test]
    fn recall_finds_a_note_of_the_team_and_a_note_of_the_agent() {
        let tmp = tempfile::tempdir().unwrap();
        let m = Memory::new(
            &tmp.path().join("agents/writer"),
            &tmp.path().join("memory"),
        );
        m.prepare().unwrap();
        std::fs::write(tmp.path().join("memory/prices.md"), "# Prices\n\nThe plan costs 49 a month.\n").unwrap();
        std::fs::write(m.memory_dir().join("style.md"), "Titles carry the release name alone.\n").unwrap();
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

}
