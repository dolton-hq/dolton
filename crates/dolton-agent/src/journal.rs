//! The plain files of a team beside its notes: `brief.md` (the context of the team in
//! the person's own words: each agent gets its first lines at its start) and `log.md`
//! (one entry for the start of each session of an agent, append-only). Also the small
//! helpers for a time and a text that people read.

use anyhow::Result;
use std::io::Write;
use std::path::Path;

pub const BRIEF: &str = "brief.md";
pub const LOG: &str = "log.md";

const BRIEF_TEMPLATE: &str = "# Brief\n\n<!-- The project context for every agent of this workspace: the goal, who it is for, the deadlines, the house rules. Each session reads the first lines of this file. -->\n";
const LOG_HEAD: &str = "# Log\n\nThe sessions of this workspace, oldest first. Each entry starts with \"## [date time] kind | agent | session\". Add entries at the end; do not change old ones.\n";

/// Milliseconds since 1970, now.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A time as the person reads it in `log.md`: `2026-10-23 14:05`, local time.
pub fn local_text(ms: i64) -> String {
    let secs = (ms / 1000) as libc::time_t;
    // SAFETY: localtime_r fills the tm that we own from a time that we own.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

/// A count with its word: "1 change", "2 changes".
pub fn count(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// The text cut to `n` characters, with "…" when it was longer.
pub fn cut(text: &str, n: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(n) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_string(),
    }
}

// ------------------------------------------------------------------ brief

/// `brief.md`, made from the template when it is not there.
pub fn ensure_brief(dir: &Path) -> Result<()> {
    let p = dir.join(BRIEF);
    if !p.exists() {
        std::fs::write(&p, BRIEF_TEMPLATE)?;
    }
    Ok(())
}

/// The lines of `brief.md` that say something (no title, no blank line, no
/// comment), at most `n`.
pub fn brief_lines(dir: &Path, n: usize) -> Vec<String> {
    let text = std::fs::read_to_string(dir.join(BRIEF)).unwrap_or_default();
    let mut out = Vec::new();
    let mut in_comment = false;
    for l in text.lines() {
        let t = l.trim();
        if in_comment || t.starts_with("<!--") {
            in_comment = !t.contains("-->");
            continue;
        }
        if t.is_empty() || t == "# Brief" {
            continue;
        }
        out.push(l.trim_end().to_string());
        if out.len() == n {
            break;
        }
    }
    out
}

// -------------------------------------------------------------------- log

/// One entry of `log.md`.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Local time, `2026-10-23 14:05`.
    pub at: String,
    /// `start`; a file from before has `handoff` entries too.
    pub kind: String,
    pub agent: String,
    pub session: String,
    pub body: String,
}

/// The entries of a `log.md` text, oldest first. Lines before the first
/// entry (the head) are not an entry.
pub fn parse_log(text: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("## [") {
            if let Some((at, tail)) = rest.split_once("] ") {
                let mut parts = tail.split(" | ").map(str::trim);
                let (kind, agent, session) = (
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or(""),
                );
                out.push(Entry {
                    at: at.into(),
                    kind: kind.into(),
                    agent: agent.into(),
                    session: session.into(),
                    body: String::new(),
                });
                continue;
            }
        }
        if let Some(e) = out.last_mut() {
            e.body.push_str(line);
            e.body.push('\n');
        }
    }
    for e in &mut out {
        e.body = e.body.trim().to_string();
    }
    out
}

pub fn read_log(dir: &Path) -> Vec<Entry> {
    parse_log(&std::fs::read_to_string(dir.join(LOG)).unwrap_or_default())
}

/// Add one entry at the end of `log.md` (made with its head when new), in
/// one write. Only this function writes the head of an entry: a line of the
/// body that would read as one gets a space before it.
pub fn append_log(
    dir: &Path,
    at_ms: i64,
    kind: &str,
    agent: &str,
    session: &str,
    body: &str,
) -> Result<()> {
    let p = dir.join(LOG);
    let mut text = if p.exists() {
        String::new()
    } else {
        LOG_HEAD.to_string()
    };
    text.push_str(&format!(
        "\n## [{}] {kind} | {agent} | {session}\n",
        local_text(at_ms)
    ));
    for line in body.trim().lines() {
        if line.starts_with("## [") {
            text.push(' ');
        }
        text.push_str(line);
        text.push('\n');
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)?
        .write_all(text.as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_is_appended_and_read_back() {
        let tmp = tempfile::tempdir().unwrap();
        let at = now_ms();
        append_log(tmp.path(), at, "start", "claude-code", "s-1", "").unwrap();
        append_log(tmp.path(), at, "start", "codex", "s-2", "").unwrap();
        let text = std::fs::read_to_string(tmp.path().join(LOG)).unwrap();
        assert!(
            text.starts_with("# Log\n")
                && text.contains(&format!("\n## [{}] start | codex | s-2\n", local_text(at))),
            "{text}"
        );
        let log = read_log(tmp.path());
        assert_eq!(log.len(), 2);
        assert_eq!(
            log[0],
            Entry {
                at: local_text(at),
                kind: "start".into(),
                agent: "claude-code".into(),
                session: "s-1".into(),
                body: String::new(),
            }
        );
        // an entry of a file from before, with a body: a line of it that reads as the
        // head of an entry is no entry
        append_log(
            tmp.path(),
            at,
            "handoff",
            "claude-code",
            "s-1",
            "## [Q3] figures | done\nNext: the deck.",
        )
        .unwrap();
        let log = read_log(tmp.path());
        assert_eq!(
            (log.len(), log[2].body.as_str()),
            (3, "## [Q3] figures | done\nNext: the deck.")
        );
        assert_eq!(cut("abcdef", 3), "abc…");
        assert_eq!(cut("abc", 3), "abc");
        assert_eq!(
            (count(1, "item"), count(2, "item")),
            ("1 item".into(), "2 items".into())
        );
    }

    #[test]
    fn the_brief_starts_as_a_template_with_nothing_to_say() {
        let tmp = tempfile::tempdir().unwrap();
        ensure_brief(tmp.path()).unwrap();
        assert!(brief_lines(tmp.path(), 5).is_empty());
        std::fs::write(
            tmp.path().join(BRIEF),
            "# Brief\n<!-- a\nb -->\nA pitch for Acme.\n\nDue 1 November.\nThird.\n",
        )
        .unwrap();
        ensure_brief(tmp.path()).unwrap();
        assert_eq!(
            brief_lines(tmp.path(), 2),
            ["A pitch for Acme.", "Due 1 November."]
        );
    }
}
