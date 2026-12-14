//! The copies of a workspace on a person's computer: one for each of the last `KEEP`
//! days, and one for each of the `KEEP_WEEKS` weeks before them. A fault that nobody sees
//! for a week (an agent that empties the notes) then still has a copy from before it. A fault of Dolton, of an agent or of a person that damages the notes of
//! the team then loses one day at most. The service makes the copy of a day at its first
//! hour of that day (`crate::service`).
//!
//! The copies are not in the folder of the workspace. They are where a program keeps its
//! own data (`root`: on a Mac, `~/Library/Application Support/Dolton/copies`), one folder
//! for each workspace. So a person does not see them, an agent that works in the folder
//! of the workspace does not meet them, and they stay when the folder of the workspace
//! is damaged or gone.
//!
//! A copy holds what Dolton keeps in the folder (`PARTS`), and nothing else of it: a
//! person can make a folder with their own work in it a workspace, and that work is not
//! Dolton's to copy. Each file of these parts is copied, whatever its size: a file that a
//! copy leaves out is a file that cannot come back. (On a Mac a copy of a file that did
//! not change takes no new room on the disk.)
//!
//! To go back: `restore` puts the parts of a copy in the place of the parts of the
//! workspace. What was there is not deleted: it is moved beside the copies
//! (`replaced-<time>`). `open` does this by itself when the workspace lost its
//! `workspace.json` (`restore_if_lost`); a person does it with `dolton-agent restore`.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

/// Another place for the copies of all workspaces (the tests give one).
pub const ROOT_VAR: &str = "DOLTON_COPIES";
/// Where a workspace kept its copies in version 0.3.1: inside its own folder.
const OLD_DIR: &str = ".dolton-agent/copies";
/// How many days are kept; how many weeks before them (the last copy of each week); and
/// how many states that a restore replaced.
pub const KEEP: usize = 7;
pub const KEEP_WEEKS: usize = 8;
const KEEP_REPLACED: usize = 3;
/// A restore or a copy that another process makes now.
const LOCK: &str = ".lock";
/// What Dolton keeps in the folder of a workspace.
pub(crate) const PARTS: [&str; 11] = [
    "workspace.json",
    "brief.md",
    "log.md",
    "CLAIMS.md",
    "memory",
    "agents",
    "connectors",
    "boards",
    "apps",
    // the files of the team and its objects, as they are now; their history and old
    // versions are in `.dolton-agent/drive`
    "drive",
    ".dolton-agent",
];

/// Where the copies of all workspaces of this person are; none: the computer names no
/// home folder.
pub fn root() -> Option<PathBuf> {
    if let Some(given) = std::env::var_os(ROOT_VAR).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(given));
    }
    let home = PathBuf::from(std::env::var_os("HOME").filter(|v| !v.is_empty())?);
    Some(if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Dolton/copies")
    } else {
        match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            Some(data) => PathBuf::from(data).join("dolton/copies"),
            None => home.join(".local/share/dolton/copies"),
        }
    })
}

/// The folder of the copies of the workspace `dir` under `root`: the name of the folder
/// of the workspace, and a mark of its whole path (two workspaces can have one name).
pub fn store_in(root: &Path, dir: &Path) -> PathBuf {
    let whole = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mark: String =
        ring::digest::digest(&ring::digest::SHA256, whole.to_string_lossy().as_bytes())
            .as_ref()
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
    let name: String = whole
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    root.join(format!("{name}-{mark}"))
}

/// The folder of the copies of the workspace `dir`.
pub fn store(dir: &Path) -> Option<PathBuf> {
    Some(store_in(&root()?, dir))
}

/// True for a file of `.dolton-agent` that says how the service runs now, not what the
/// team knows.
fn of_the_run(name: &str) -> bool {
    // (`runner`: the repositories that an install fetched, which GitHub has)
    name == "copies" || name == "runner" || name.starts_with("service.") || name.ends_with(".log")
}

/// Copy `from` to `to`: the files and the folders. A link is copied as a link: what it
/// points to is not the workspace's. How many files and links were copied.
fn copy_all(from: &Path, to: &Path, top: bool) -> Result<usize> {
    let kind = std::fs::symlink_metadata(from)?;
    if kind.file_type().is_symlink() {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
            .with_context(|| format!("copying the link {}", from.display()))?;
        return Ok(1);
    }
    if kind.is_file() {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(from, to).with_context(|| format!("copying {}", from.display()))?;
        return Ok(1);
    }
    std::fs::create_dir_all(to)?;
    let mut count = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        // a folder of Git or of packages inside an application is not the team's notes
        if text == ".git" || text == "node_modules" || (top && of_the_run(&text)) {
            continue;
        }
        count += copy_all(&entry.path(), &to.join(&name), false)?;
    }
    Ok(count)
}

/// The folders of `store` whose name `is` true for, the oldest first.
fn named(store: &Path, is: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(store)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| is(n))
        .collect();
    names.sort();
    names
}

/// The days that `store` has a whole copy of, the oldest first. A copy is whole when it
/// has the file of the workspace and that file is JSON: nothing else is put back.
pub fn days(store: &Path) -> Vec<String> {
    named(store, |n| is_day(n) && whole(&store.join(n)))
}

/// True when the folder `at` holds a workspace whose file can be read.
fn whole(at: &Path) -> bool {
    std::fs::read_to_string(at.join(crate::workspace::FILE))
        .ok()
        .is_some_and(|text| serde_json::from_str::<serde_json::Value>(&text).is_ok())
}

/// The number of the week of `day` (`2026-11-18`), counted from a fixed day.
fn week_of(day: &str) -> i64 {
    let n = |r: std::ops::Range<usize>| day[r].parse::<i64>().unwrap_or(0);
    let (y, m, d) = (n(0..4), n(5..7), n(8..10));
    // the days since 1 March of the year 0, by the rule of the calendar
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    (365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d).div_euclid(7)
}

/// The copies of `days` (the oldest first) that leave: all but the last `KEEP` days and,
/// before them, the last copy of each of the last `KEEP_WEEKS` weeks.
fn leaving(days: &[String]) -> Vec<String> {
    let older = &days[..days.len().saturating_sub(KEEP)];
    let mut weeks: Vec<i64> = Vec::new();
    let mut gone = Vec::new();
    for day in older.iter().rev() {
        let week = week_of(day);
        if weeks.contains(&week) || weeks.len() >= KEEP_WEEKS {
            gone.push(day.clone());
        } else {
            weeks.push(week);
        }
    }
    gone
}

/// One process at a time copies or restores in `store`. The lock says which process holds
/// it: the lock of a process that ended is no lock.
struct Lock(PathBuf);

impl Lock {
    fn take(store: &Path) -> Result<Lock> {
        make_private(store)?;
        let file = store.join(LOCK);
        for _ in 0..2 {
            let made = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file);
            if let Ok(mut made) = made {
                use std::io::Write;
                let _ = write!(made, "{}", std::process::id());
                return Ok(Lock(file));
            }
            let holder = std::fs::read_to_string(&file)
                .ok()
                .and_then(|t| t.trim().parse::<i32>().ok());
            // SAFETY: signal 0 sends nothing: it asks if the process is there.
            let lives = holder.is_some_and(|pid| pid > 1 && unsafe { libc::kill(pid, 0) } == 0);
            let old = std::fs::metadata(&file)
                .and_then(|m| m.modified())
                .is_ok_and(|t| t.elapsed().unwrap_or_default().as_secs() > 600);
            if lives && !old {
                break;
            }
            let _ = std::fs::remove_file(&file);
        }
        bail!("another copy or restore of this workspace runs now")
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Make the folder `store` when it is not there, for this user only: the copies hold what
/// the workspace holds, the sealed sign-ins too.
fn make_private(store: &Path) -> Result<()> {
    std::fs::create_dir_all(store)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(store, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("{} could not be closed to other users", store.display()))?;
    }
    Ok(())
}

/// `2026-11-18`.
fn is_day(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| {
            if i == 4 || i == 7 {
                *c == b'-'
            } else {
                c.is_ascii_digit()
            }
        })
}

/// Remove the oldest folders of `names` in `store`, all but the last `keep`.
fn drop_old(store: &Path, names: &[String], keep: usize) {
    for old in names.iter().take(names.len().saturating_sub(keep)) {
        if let Err(e) = std::fs::remove_dir_all(store.join(old)) {
            tracing::warn!("the copy {old} could not be removed: {e}");
        }
    }
}

/// The copies that version 0.3.1 kept inside the folder of the workspace go to `store`.
/// A copy gets its name there only when it is whole.
fn take_old(dir: &Path, store: &Path) {
    let old = dir.join(OLD_DIR);
    for day in days(&old) {
        if store.join(&day).exists() {
            continue;
        }
        let half = store.join(format!(".half-{day}"));
        let _ = std::fs::remove_dir_all(&half);
        if copy_all(&old.join(&day), &half, false).is_err()
            || std::fs::rename(&half, store.join(&day)).is_err()
        {
            return;
        }
    }
    if old.is_dir() {
        let _ = std::fs::remove_dir_all(&old);
    }
}

/// Make the copy of `day` in `store` when the workspace `dir` has none of that day, and
/// remove the copies that are older than the last `KEEP`. True when a copy was made. The
/// copy gets its name only when it is whole: a copy that was stopped half-way is no copy.
pub fn keep(dir: &Path, store: &Path, day: &str) -> Result<bool> {
    anyhow::ensure!(is_day(day), "{day:?} is not a day");
    let _lock = Lock::take(store)?;
    take_old(dir, store);
    let done = store.join(day);
    if done.exists() {
        return Ok(false);
    }
    let half = store.join(format!(".half-{day}"));
    if half.exists() {
        std::fs::remove_dir_all(&half)?;
    }
    std::fs::create_dir_all(&half)?;
    // which workspace these copies are of, for a person who looks here
    let _ = std::fs::write(store.join("of.txt"), dir.to_string_lossy().as_bytes());
    let mut count = 0;
    for part in PARTS {
        let from = dir.join(part);
        if from.exists() {
            count += copy_all(&from, &half.join(part), part == ".dolton-agent")?;
        }
    }
    // a workspace whose file cannot be read is damaged: its state is no copy, and it
    // pushes no good copy out
    if !whole(&half) {
        std::fs::remove_dir_all(&half)?;
        bail!("the file of the workspace cannot be read: no copy of this state is kept");
    }
    std::fs::rename(&half, &done)?;
    tracing::info!(day, files = count, "the copy of the day was made");
    for old in leaving(&days(store)) {
        if let Err(e) = std::fs::remove_dir_all(store.join(&old)) {
            tracing::warn!("the copy of {old} could not be removed: {e}");
        }
    }
    Ok(true)
}

/// Move `from` to `to`; across two disks, copy all of it first and remove it after. A
/// link is moved as a link.
fn move_all(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let kind = std::fs::symlink_metadata(from)?;
    if kind.file_type().is_symlink() {
        #[cfg(unix)]
        std::os::unix::fs::symlink(std::fs::read_link(from)?, to)?;
        std::fs::remove_file(from)?;
        return Ok(());
    }
    copy_all(from, to, false)?;
    let gone = if kind.is_dir() {
        std::fs::remove_dir_all(from)
    } else {
        std::fs::remove_file(from)
    };
    gone.with_context(|| {
        format!(
            "{} is saved whole in {} and could not be taken away",
            from.display(),
            to.display()
        )
    })
}

/// Put the copy of `day` (the last one when none is given) in the place of the parts of
/// the workspace `dir`. What was there is moved to `store/replaced-<now>`, not deleted.
/// The service of the workspace must not run. The day that was put back.
pub fn restore(dir: &Path, store: &Path, day: Option<&str>, now: &str) -> Result<String> {
    let _lock = Lock::take(store)?;
    let have = days(store);
    let day = match day {
        Some(d) if have.iter().any(|h| h == d) => d.to_string(),
        Some(d) => bail!(
            "there is no copy of {d}; the copies are of: {}",
            if have.is_empty() {
                "no day".to_string()
            } else {
                have.join(", ")
            }
        ),
        None => have
            .last()
            .cloned()
            .context("this workspace has no copy yet")?,
    };
    let now: String = now
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let aside = store.join(format!("replaced-{now}"));
    anyhow::ensure!(
        !aside.exists(),
        "a restore of this minute exists: try again in a minute"
    );
    let from = store.join(&day);
    for part in PARTS {
        let here = dir.join(part);
        if std::fs::symlink_metadata(&here).is_ok() {
            move_all(&here, &aside.join(part))
                .with_context(|| format!("moving {} away", here.display()))?;
        }
        if from.join(part).exists() {
            if let Err(e) = copy_all(&from.join(part), &here, false) {
                // the part as it was comes back: a restore that stops leaves no hole
                let _ = if here.is_dir() {
                    std::fs::remove_dir_all(&here)
                } else {
                    std::fs::remove_file(&here)
                };
                if std::fs::symlink_metadata(aside.join(part)).is_ok() {
                    move_all(&aside.join(part), &here)
                        .with_context(|| format!("{part} of before is in {}", aside.display()))?;
                }
                return Err(e).with_context(|| {
                    format!("{part} could not be put back from the copy of {day}; it is as it was")
                });
            }
        }
    }
    drop_old(
        store,
        &named(store, |n| n.starts_with("replaced-")),
        KEEP_REPLACED,
    );
    tracing::info!(day, "the workspace was put back from its copy");
    Ok(day)
}

/// When the workspace `dir` lost its `workspace.json` and a copy of it exists, put the
/// last copy back. Lost: the file is gone, or it is not JSON in a folder that is Dolton's
/// (it has `.dolton-agent`). A file of another program in a folder that is not Dolton's is
/// not touched. The day that was put back.
pub fn restore_if_lost(dir: &Path, store: &Path, now: &str) -> Result<Option<String>> {
    let file = dir.join(crate::workspace::FILE);
    let lost = match std::fs::read_to_string(&file) {
        Ok(text) => {
            serde_json::from_str::<serde_json::Value>(&text).is_err()
                && dir.join(".dolton-agent").is_dir()
        }
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    };
    if !lost || days(store).is_empty() {
        return Ok(None);
    }
    restore(dir, store, None, now).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workspace and, beside it, the place of its copies.
    fn workspace() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("Lakeside");
        for (file, text) in [
            ("workspace.json", r#"{"name": "Lakeside", "agents": []}"#),
            ("brief.md", "# Brief"),
            ("memory/MEMORY.md", "the notes of the team"),
            ("agents/builder/memory/MEMORY.md", "the notes of one agent"),
            ("apps/t1/page/index.html", "<h1>Orders</h1>"),
            ("apps/t1/page/node_modules/x/index.js", "a package"),
            (".dolton-agent/claims.jsonl", "{}"),
            (".dolton-agent/service.json", "{}"),
            (".dolton-agent/service.log", "a line"),
            ("my own work/report.txt", "not of Dolton"),
            (".git/config", "a repository of the person"),
        ] {
            let path = d.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let store = store_in(&tmp.path().join("copies"), &d);
        (tmp, d, store)
    }

    #[test]
    fn the_copies_are_outside_the_folder_of_the_workspace_one_place_for_each() {
        let root = Path::new("/data/copies");
        let a = store_in(root, Path::new("/Users/pat/Dolton/team"));
        let b = store_in(root, Path::new("/Users/pat/Other/team"));
        assert!(a.starts_with(root) && b.starts_with(root));
        assert_ne!(a, b, "two workspaces of one name");
        assert_eq!(a, store_in(root, Path::new("/Users/pat/Dolton/team")));
        let name = a.file_name().unwrap().to_string_lossy().to_string();
        assert!(
            name.starts_with("team-") && name.len() == "team-".len() + 32,
            "{name}"
        );
        let odd = store_in(root, Path::new("/Users/pat/My work: 1/"));
        assert!(!odd
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains([' ', ':', '/']));
    }

    #[test]
    fn a_copy_holds_what_dolton_keeps_and_nothing_else_of_the_folder() {
        let (_tmp, d, store) = workspace();
        std::fs::create_dir_all(d.join("drive/objects/Firm")).unwrap();
        std::fs::write(
            d.join("drive/objects/Firm/acme.json"),
            "{\"name\": \"Acme\"}",
        )
        .unwrap();
        assert!(keep(&d, &store, "2026-11-18").unwrap());
        assert!(
            !d.join(OLD_DIR).exists(),
            "nothing of a copy is in the workspace"
        );
        let copy = store.join("2026-11-18");
        for file in [
            "workspace.json",
            "brief.md",
            "memory/MEMORY.md",
            "agents/builder/memory/MEMORY.md",
            "apps/t1/page/index.html",
            "drive/objects/Firm/acme.json",
            ".dolton-agent/claims.jsonl",
        ] {
            assert_eq!(
                std::fs::read(copy.join(file)).unwrap(),
                std::fs::read(d.join(file)).unwrap(),
                "{file}"
            );
        }
        for file in [
            "my own work",
            ".git",
            "apps/t1/page/node_modules",
            ".dolton-agent/service.json",
            ".dolton-agent/service.log",
        ] {
            assert!(!copy.join(file).exists(), "{file} is in the copy");
        }
    }

    #[test]
    fn the_last_seven_days_stay_and_one_copy_of_each_week_before_them() {
        let (_tmp, d, store) = workspace();
        // a copy that was stopped half-way, from a run of before
        std::fs::create_dir_all(store.join(".half-2026-09-01")).unwrap();
        // each day of September, October and November 2026
        let mut all = Vec::new();
        for (month, last) in [(9, 30), (10, 31), (11, 30)] {
            for day in 1..=last {
                all.push(format!("2026-{month:02}-{day:02}"));
            }
        }
        for day in &all {
            assert!(keep(&d, &store, day).unwrap(), "{day}");
        }
        assert!(
            !keep(&d, &store, "2026-11-30").unwrap(),
            "the copy of a day is made once"
        );
        let have = days(&store);
        assert_eq!(have.len(), KEEP + KEEP_WEEKS, "{have:?}");
        assert_eq!(
            &have[KEEP_WEEKS..],
            &all[all.len() - KEEP..],
            "the last seven days"
        );
        // the weeks before: one copy each, one week apart
        let weeks = &have[..KEEP_WEEKS];
        for pair in weeks.windows(2) {
            assert_eq!(week_of(&pair[1]) - week_of(&pair[0]), 1, "{weeks:?}");
        }
        assert!(weeks.first().unwrap().as_str() < "2026-10-08", "{weeks:?}");
        assert!(keep(&d, &store, "not a day").is_err());
        assert!(keep(&d, &store, "../../../x").is_err());
    }

    #[test]
    fn a_damaged_workspace_makes_no_copy_and_pushes_no_good_copy_out() {
        let (_tmp, d, store) = workspace();
        assert!(keep(&d, &store, "2026-11-01").unwrap());
        std::fs::write(d.join("workspace.json"), "{\"name\": \"Lak").unwrap();
        for day in 2..=20 {
            assert!(keep(&d, &store, &format!("2026-11-{day:02}")).is_err());
        }
        assert_eq!(days(&store), ["2026-11-01"], "the good copy is still there");
        // a folder with the name of a day that is no whole copy is not a copy
        std::fs::create_dir_all(store.join("2026-11-21/memory")).unwrap();
        assert_eq!(days(&store), ["2026-11-01"]);
        assert!(restore(&d, &store, Some("2026-11-21"), "t1").is_err());
        assert_eq!(
            restore_if_lost(&d, &store, "t2").unwrap().as_deref(),
            Some("2026-11-01")
        );
    }

    #[test]
    fn a_folder_that_is_not_doltons_is_not_touched_and_one_process_works_at_a_time() {
        let (_tmp, d, store) = workspace();
        assert!(keep(&d, &store, "2026-11-18").unwrap());
        // the same place, now a folder of another program with a file that is no JSON
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("workspace.json"), "# a file of another program").unwrap();
        assert_eq!(restore_if_lost(&d, &store, "t1").unwrap(), None);
        assert_eq!(
            std::fs::read_to_string(d.join("workspace.json")).unwrap(),
            "# a file of another program"
        );
        let held = Lock::take(&store).unwrap();
        assert!(keep(&d, &store, "2026-11-19").is_err());
        assert!(restore(&d, &store, None, "t2").is_err());
        drop(held);
        // the lock of a process that ended is no lock
        std::fs::write(store.join(LOCK), "999999999").unwrap();
        assert!(restore(&d, &store, None, "t3").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_workspace_is_kept_as_a_link() {
        let (tmp, d, store) = workspace();
        let outside = tmp.path().join("outside.md");
        std::fs::write(&outside, "a file of the person").unwrap();
        std::os::unix::fs::symlink(&outside, d.join("memory/linked.md")).unwrap();
        assert!(keep(&d, &store, "2026-11-18").unwrap());
        std::fs::remove_file(d.join("memory/linked.md")).unwrap();
        restore(&d, &store, None, "t1").unwrap();
        assert_eq!(
            std::fs::read_link(d.join("memory/linked.md")).unwrap(),
            outside
        );
        assert_eq!(
            std::fs::read_to_string(&outside).unwrap(),
            "a file of the person"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_restore_that_cannot_put_a_part_back_leaves_that_part_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, d, store) = workspace();
        assert!(keep(&d, &store, "2026-11-18").unwrap());
        std::fs::write(d.join("memory/MEMORY.md"), "the notes of today").unwrap();
        // the copy of the notes cannot be read
        let locked = store.join("2026-11-18/memory/MEMORY.md");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let e = format!("{:#}", restore(&d, &store, None, "t1").unwrap_err());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(e.contains("it is as it was"), "{e}");
        assert_eq!(
            std::fs::read_to_string(d.join("memory/MEMORY.md")).unwrap(),
            "the notes of today"
        );
    }

    #[test]
    fn the_copies_of_version_0_3_1_leave_the_folder_of_the_workspace() {
        let (_tmp, d, store) = workspace();
        let old = d.join(OLD_DIR).join("2026-11-17");
        std::fs::create_dir_all(old.join("memory")).unwrap();
        std::fs::write(old.join("memory/MEMORY.md"), "the notes of the day before").unwrap();
        std::fs::write(old.join("workspace.json"), r#"{"name": "Lakeside"}"#).unwrap();
        assert!(keep(&d, &store, "2026-11-18").unwrap());
        assert_eq!(days(&store), ["2026-11-17", "2026-11-18"]);
        assert_eq!(
            std::fs::read_to_string(store.join("2026-11-17/memory/MEMORY.md")).unwrap(),
            "the notes of the day before"
        );
        assert!(!d.join(OLD_DIR).exists());
        assert!(!store.join("2026-11-18/.dolton-agent/copies").exists());
    }

    #[test]
    fn a_restore_puts_a_day_back_and_keeps_what_was_there() {
        let (_tmp, d, store) = workspace();
        assert!(keep(&d, &store, "2026-11-18").unwrap());
        // a fault: the notes are empty, an application is gone, a new file came
        std::fs::write(d.join("memory/MEMORY.md"), "").unwrap();
        std::fs::remove_dir_all(d.join("apps")).unwrap();
        std::fs::write(d.join("memory/new.md"), "written after the copy").unwrap();
        assert!(keep(&d, &store, "2026-11-19").unwrap());

        let e = restore(&d, &store, Some("2026-11-01"), "t1")
            .unwrap_err()
            .to_string();
        assert!(e.contains("2026-11-18, 2026-11-19"), "{e}");
        assert_eq!(
            restore(&d, &store, Some("2026-11-18"), "2026-11-19 10:30").unwrap(),
            "2026-11-18"
        );
        assert_eq!(
            std::fs::read_to_string(d.join("memory/MEMORY.md")).unwrap(),
            "the notes of the team"
        );
        assert!(d.join("apps/t1/page/index.html").is_file());
        assert!(
            !d.join("memory/new.md").exists(),
            "the workspace is the copy"
        );
        // what the restore replaced is kept, and the person's own work was not touched
        let aside = store.join("replaced-2026-11-19-10-30");
        assert_eq!(
            std::fs::read_to_string(aside.join("memory/MEMORY.md")).unwrap(),
            ""
        );
        assert_eq!(
            std::fs::read_to_string(aside.join("memory/new.md")).unwrap(),
            "written after the copy"
        );
        assert_eq!(
            std::fs::read_to_string(d.join("my own work/report.txt")).unwrap(),
            "not of Dolton"
        );
        assert!(d.join(".git/config").is_file());
        // with no day: the last copy
        assert_eq!(restore(&d, &store, None, "t2").unwrap(), "2026-11-19");
        assert_eq!(
            std::fs::read_to_string(d.join("memory/MEMORY.md")).unwrap(),
            ""
        );
    }

    #[test]
    fn a_workspace_that_lost_its_file_comes_back_by_itself_and_a_whole_one_is_not_touched() {
        let (_tmp, d, store) = workspace();
        assert_eq!(
            restore_if_lost(&d, &store, "t0").unwrap(),
            None,
            "no copy yet"
        );
        assert!(keep(&d, &store, "2026-11-18").unwrap());
        std::fs::write(d.join("memory/MEMORY.md"), "the notes of today").unwrap();
        assert_eq!(
            restore_if_lost(&d, &store, "t1").unwrap(),
            None,
            "the workspace is whole"
        );
        assert_eq!(
            std::fs::read_to_string(d.join("memory/MEMORY.md")).unwrap(),
            "the notes of today"
        );
        // the file is damaged
        std::fs::write(d.join("workspace.json"), r#"{"name": "Lakes"#).unwrap();
        assert_eq!(
            restore_if_lost(&d, &store, "t2").unwrap().as_deref(),
            Some("2026-11-18")
        );
        assert!(std::fs::read_to_string(d.join("workspace.json"))
            .unwrap()
            .contains("Lakeside"));
        // the whole folder is gone
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(
            restore_if_lost(&d, &store, "t3").unwrap().as_deref(),
            Some("2026-11-18")
        );
        assert_eq!(
            std::fs::read_to_string(d.join("memory/MEMORY.md")).unwrap(),
            "the notes of the team"
        );
        // at most three states that a restore replaced stay
        for t in ["t4", "t5", "t6"] {
            restore(&d, &store, None, t).unwrap();
        }
        assert_eq!(
            named(&store, |n| n.starts_with("replaced-")).len(),
            KEEP_REPLACED
        );
    }
}
