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
        std::fs::write(
            tmp.path().join("memory/prices.md"),
            "# Prices\n\nThe plan costs 49 a month.\n",
        )
        .unwrap();
        std::fs::write(
            m.memory_dir().join("style.md"),
            "Titles carry the release name alone.\n",
        )
        .unwrap();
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
