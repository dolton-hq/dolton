//! A later version of Dolton on the computer of a person.
//!
//! The service of a workspace asks GitHub one time a day which release is the latest
//! (`look`). The question carries nothing of the person or of the work: it is one request
//! for the address of the latest release. When that release is newer than this program,
//! the next agent that starts a session is told (`words_for_agent`), so that it asks its
//! person. The agent is told one time a day at most. `dolton update` takes the release
//! (`run`): the same download and the same check of the sum as `install.sh`.
//!
//! A team on a server does none of this: the person who runs the server takes a new
//! version there (`scripts/self-host.sh up`).

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the service found, in the folder of the workspace: `{"latest": "0.2.3",
/// "checked": <ms>, "told": "2026-12-03"}`.
pub const FILE: &str = ".dolton-agent/update.json";

/// How often the service asks.
pub const LOOK_EVERY: Duration = Duration::from_secs(24 * 3600);

/// The version of this program.
pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The releases of the project: `https://github.com/dolton-hq/dolton/releases`.
/// `DOLTON_RELEASES` names another address (a test, or a copy of the releases that a firm
/// keeps); `DOLTON_REPO` names another repository on GitHub, as for `install.sh`.
fn releases() -> String {
    if let Some(base) = env("DOLTON_RELEASES") {
        return base.trim_end_matches('/').to_string();
    }
    let repo = env("DOLTON_REPO").unwrap_or_else(|| "dolton-hq/dolton".into());
    format!("https://github.com/{repo}/releases")
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

/// `DOLTON_UPDATE_CHECK=off` stops the question to GitHub for each workspace of this
/// computer. A build for development asks only when `DOLTON_RELEASES` names where.
fn asks() -> bool {
    if env("DOLTON_UPDATE_CHECK").is_some_and(|v| v.eq_ignore_ascii_case("off")) {
        return false;
    }
    !cfg!(debug_assertions) || env("DOLTON_RELEASES").is_some()
}

/// The numbers of a version: "v0.2.3" and "0.2.3" give [0, 2, 3].
fn numbers(version: &str) -> Option<Vec<u64>> {
    let v = version.trim().trim_start_matches('v');
    let parts: Option<Vec<u64>> = v.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

/// True when the version `a` is later than `than`.
pub fn newer(a: &str, than: &str) -> bool {
    match (numbers(a), numbers(than)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// The version of the latest release, with no "v": GitHub answers the address
/// `/releases/latest` with the address of the release, which ends with its tag.
pub fn latest() -> Result<String> {
    let url = format!("{}/latest", releases());
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_secs(15))
        .build();
    let answer = match agent.get(&url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => bail!("no answer from {url}: {e}"),
    };
    let to = answer.header("location").unwrap_or_default().to_string();
    let tag = to.rsplit('/').next().unwrap_or_default();
    match numbers(tag) {
        Some(_) => Ok(tag.trim_start_matches('v').to_string()),
        None => bail!(
            "{url} did not name a release (it answered {})",
            answer.status()
        ),
    }
}

fn read(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
}

fn write(dir: &Path, v: &Value) {
    let file = dir.join(FILE);
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(file, v.to_string());
}

/// The service asks which release is the latest and keeps the answer. Nothing is asked
/// in a hosted team, when the person turned the question off in Settings, or with
/// `DOLTON_UPDATE_CHECK=off`.
pub fn look(dir: &Path) {
    if crate::hosted::get().is_some() || !asks() {
        return;
    }
    let on = crate::workspace::Workspace::load(dir)
        .map(|ws| ws.updates.look)
        .unwrap_or(true);
    if !on {
        return;
    }
    match latest() {
        Ok(version) => {
            let mut v = read(dir);
            v["latest"] = json!(version);
            v["checked"] = json!(crate::journal::now_ms());
            write(dir, &v);
        }
        Err(e) => tracing::debug!("the latest release could not be read: {e:#}"),
    }
}

/// The release that the service found, when it is newer than this program and the person
/// did not turn the question off.
pub fn found(dir: &Path) -> Option<String> {
    if crate::hosted::get().is_some() {
        return None;
    }
    let latest = read(dir)["latest"].as_str()?.to_string();
    let on = crate::workspace::Workspace::load(dir)
        .map(|ws| ws.updates.look)
        .unwrap_or(true);
    (on && newer(&latest, current())).then_some(latest)
}

/// A path as one word of a shell command, whatever characters its name has.
fn word(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

fn today() -> String {
    dolton_core::collab::now_rfc3339()
        .chars()
        .take(10)
        .collect()
}

/// The words for an agent at the start of its session, one time a day at most: a newer
/// release is out, and the agent asks its person.
pub fn words_for_agent(dir: &Path) -> Option<String> {
    let latest = found(dir)?;
    let mut v = read(dir);
    let day = today();
    if v["told"].as_str() == Some(day.as_str()) {
        return None;
    }
    v["told"] = json!(day);
    write(dir, &v);
    let exe = std::env::current_exe()
        .map(|p| word(&p))
        .unwrap_or_else(|_| "dolton".into());
    Some(format!(
        "A new version of Dolton is out: {latest}. This workspace runs {now}. Ask your person one time, in one sentence, if they want the new version now. On a yes, run this command in a shell: {exe} update {dir}. It downloads the release, checks its sum, and starts this workspace again; the files, the messages and the settings stay. After it, your connection to Dolton starts again: if a call fails, connect again. On a no, go on with the work and do not ask again in this session.",
        now = current(),
        dir = word(dir),
    ))
}

/// The line that `dolton open` prints when a newer release is out.
pub fn line_for_open(dir: &Path) -> Option<String> {
    let latest = found(dir)?;
    Some(format!(
        "Version {latest} is out (this is {}). To take it: dolton update {}",
        current(),
        word(dir)
    ))
}

/// The name of the file of a release for this computer, as `install.sh` names it.
fn file_name() -> Result<&'static str> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "dolton-aarch64-apple-darwin.tar.gz",
        ("linux", "aarch64") => "dolton-aarch64-unknown-linux-gnu.tar.gz",
        ("linux", "x86_64") => "dolton-x86_64-unknown-linux-gnu.tar.gz",
        (os, arch) => bail!("there is no release for {os} on {arch}: build Dolton from the code"),
    })
}

fn download(url: &str) -> Result<Vec<u8>> {
    let answer = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .build()
        .get(url)
        .call()
        .map_err(|e| anyhow!("the download of {url} failed: {e}"))?;
    let mut bytes = Vec::new();
    answer
        .into_reader()
        .take(512 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .with_context(|| format!("the download of {url} stopped"))?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `dolton update [<folder>]`: take the latest release in the place of this program.
/// With a folder, the workspace in it starts again with the new program.
pub fn run(folder: Option<PathBuf>) -> Result<()> {
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .context("the file of this program was not found")?;
    let latest = latest()?;
    if !newer(&latest, current()) {
        println!("dolton {} is the newest version.", current());
        return Ok(());
    }
    let name = file_name()?;
    let base = format!("{}/download/v{latest}", releases());
    println!("Downloading {name} of version {latest}");
    let packed = download(&format!("{base}/{name}"))?;
    let sum = String::from_utf8_lossy(&download(&format!("{base}/{name}.sha256"))?).to_string();
    let want = sum
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let got = hex(ring::digest::digest(&ring::digest::SHA256, &packed).as_ref());
    if want.is_empty() || want != got {
        bail!("the sum of the download is not the sum of the release: nothing was changed");
    }
    // unpacked beside the program, so that the new file takes its place in one step
    let home = exe.parent().context("the program has no folder")?;
    let work = home.join(format!(".dolton-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).with_context(|| {
        format!(
            "{} cannot be written: run the install line again, as the person who installed Dolton",
            home.display()
        )
    })?;
    let done = (|| -> Result<()> {
        let pack = work.join(name);
        std::fs::write(&pack, &packed)?;
        let unpacked = std::process::Command::new("tar")
            .arg("xzf")
            .arg(&pack)
            .arg("-C")
            .arg(&work)
            .status()
            .context("the command tar is needed")?;
        if !unpacked.success() {
            bail!("the download could not be unpacked: nothing was changed");
        }
        let new = work.join("dolton");
        if !new.is_file() {
            bail!("the release has no program dolton: nothing was changed");
        }
        std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        std::fs::rename(&new, &exe)
            .with_context(|| format!("{} could not be replaced", exe.display()))?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&work);
    done?;
    println!("Installed dolton {latest}: {}", exe.display());
    match folder {
        // the service of the old program stops, and the new program starts its own
        Some(folder) => {
            let _ = std::process::Command::new(&exe)
                .arg("stop")
                .arg(&folder)
                .stdout(std::process::Stdio::null())
                .status();
            let ok = std::process::Command::new(&exe)
                .arg("open")
                .arg(&folder)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                bail!(
                    "the new version is installed, but the workspace did not start: run dolton open \"{}\"",
                    folder.display()
                );
            }
        }
        None => println!("A workspace that runs keeps the old version until you start it again: dolton open <folder>"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_newer_by_its_numbers() {
        assert!(newer("0.2.10", "0.2.9"));
        assert!(newer("v0.3.0", "0.2.9"));
        assert!(newer("1.0.0", "0.9.9"));
        assert!(!newer("0.2.2", "0.2.2"));
        assert!(!newer("0.2.1", "0.2.2"));
        assert!(!newer("latest", "0.2.2"), "words are no version");
        assert!(!newer("", "0.2.2"));
    }

    #[test]
    fn a_path_is_one_word_of_a_shell_command() {
        assert_eq!(word(Path::new("/a/my team")), "'/a/my team'");
        assert_eq!(word(Path::new("/a/it's $(x)")), "'/a/it'\\''s $(x)'");
    }
}
