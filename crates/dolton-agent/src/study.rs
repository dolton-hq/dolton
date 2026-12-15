//! The coding agent of this computer studies a repository and writes its recipe
//! (13 Dec 2026).
//!
//! When the store has no recipe for a repository and the repository brings none,
//! `dolton install <link>` starts the coding agent that the person has on this computer
//! (Claude Code, else Codex) in the folder of the repository, with the guide of Dolton
//! (`kit/install-guide.md`). The agent reads the repository and writes
//! `dolton.recipe.json`. It may read, search and write files in that folder; it runs no
//! command. Dolton checks the recipe (`crate::recipe`), and the person sees what will run
//! and says yes, before anything of the repository runs.
//!
//! Dolton starts an agent only here: at the command of the person, on the person's own
//! computer, with the person's own program.

use crate::recipe::Recipe;
use anyhow::{anyhow, bail, Result};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What the agent reads: how to study a repository and the form of a recipe.
pub const GUIDE: &str = include_str!("kit/install-guide.md");
/// The agent program to use: `claude`, `codex`, or the path of one of them.
const AGENT_VAR: &str = "DOLTON_AGENT";
/// The model that the agent program uses; empty: the choice of the program.
const MODEL_VAR: &str = "DOLTON_AGENT_MODEL";
/// The most seconds for one study.
const TIME_VAR: &str = "DOLTON_AGENT_SECONDS";
/// The goal is two minutes; five pass.
const MOST: Duration = Duration::from_secs(300);

fn on_path(program: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|d| d.join(program).is_file())
}

/// The agent program of this computer, and its kind (`claude` or `codex`).
fn agent() -> Result<(String, &'static str)> {
    if let Some(given) = std::env::var(AGENT_VAR)
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        let name = Path::new(given.trim())
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let kind = if name.starts_with("codex") {
            "codex"
        } else {
            "claude"
        };
        return Ok((given.trim().to_string(), kind));
    }
    if on_path("claude") {
        return Ok(("claude".into(), "claude"));
    }
    if on_path("codex") {
        return Ok(("codex".into(), "codex"));
    }
    bail!("The store has no recipe for this repository, and this computer has no coding agent to write one (Claude Code or Codex). Install one, or write {} at the top of the repository.", crate::recipe::FILE)
}

/// The task of the agent. `again`: Dolton refused the recipe that the agent wrote.
/// `failed`: Dolton ran that recipe and the application did not start.
fn task(source: &str, again: Option<&str>) -> String {
    let mut t = format!(
        "{GUIDE}\n\nThe repository is in the current folder. Its source is `{source}`: write exactly that in `source`. Write `{}` at the top of this folder now.",
        crate::recipe::FILE
    );
    match again {
        Some(why) if why.starts_with(DID_NOT_START) => t.push_str(&format!(
            "\n\nYou wrote a recipe already, and Dolton ran it. {why}\nRead your `{}`, find the cause in the repository (a setting that is missing, a wrong port or command, a container that it needs, too little time for the start), correct the recipe, and write the file again.",
            crate::recipe::FILE
        )),
        Some(why) => t.push_str(&format!(
            "\n\nYou wrote a recipe already, and Dolton refused it: {why}\nRead your `{}`, correct that part, and write the file again.",
            crate::recipe::FILE
        )),
        None => {}
    }
    t
}

/// The first words of the cause when the application of a recipe did not start.
const DID_NOT_START: &str = "The application did not start";

/// The agent wrote a recipe, Dolton ran it, and the application did not start: the agent
/// corrects the recipe one time, with the cause and the last lines of the log.
pub fn correct_recipe(source: &str, clone: &Path, cause: &str) -> Result<Recipe> {
    let (program, kind) = agent()?;
    let most = std::env::var(TIME_VAR)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(MOST);
    // the recipe that ran is in the folder: the agent reads it and writes it again
    let cause: String = cause.chars().take(4000).collect();
    run(
        &program,
        kind,
        clone,
        &task(source, Some(&format!("{DID_NOT_START}: {cause}"))),
        most,
    )?;
    eprintln!();
    read(source, clone)
}

/// One run of the agent in `clone`. It ends when the agent ends, or after `most`.
fn run(program: &str, kind: &str, clone: &Path, prompt: &str, most: Duration) -> Result<()> {
    let model = std::env::var(MODEL_VAR).unwrap_or_default();
    let mut cmd = Command::new(program);
    match kind {
        "codex" => {
            cmd.args([
                "exec",
                "--skip-git-repo-check",
                "--sandbox",
                "workspace-write",
                "--ephemeral",
            ]);
            if !model.is_empty() {
                cmd.args(["--model", &model]);
            }
            cmd.arg(prompt);
        }
        _ => {
            cmd.args([
                "-p",
                prompt,
                "--allowedTools",
                "Read",
                "Glob",
                "Grep",
                "Write",
                "--permission-mode",
                "acceptEdits",
                "--strict-mcp-config",
                "--no-session-persistence",
            ]);
            if !model.is_empty() {
                cmd.args(["--model", &model]);
            }
        }
    }
    // what the agent prints goes to a file beside the repository: a pipe that nobody
    // reads would stop an agent that prints much
    let said = clone.parent().unwrap_or(clone).join("agent.log");
    let log = std::fs::File::create(&said)?;
    let mut child = cmd
        .current_dir(clone)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()
        .map_err(|e| anyhow!("{program} did not start: {e}"))?;
    let start = Instant::now();
    let mut dot = Instant::now();
    loop {
        match child.try_wait()? {
            Some(status) => {
                if !status.success() && !clone.join(crate::recipe::FILE).is_file() {
                    let all = std::fs::read_to_string(&said).unwrap_or_default();
                    let last = all
                        .lines()
                        .rev()
                        .find(|l| !l.trim().is_empty())
                        .unwrap_or("")
                        .to_string();
                    bail!("{program} ended with an error and wrote no recipe: {last}");
                }
                return Ok(());
            }
            None if start.elapsed() > most => {
                let _ = child.kill();
                let _ = child.wait();
                bail!(
                    "{program} did not write the recipe in {} seconds. Give it more time with {TIME_VAR}=<seconds>, or run the command again.",
                    most.as_secs()
                );
            }
            None => {
                std::thread::sleep(Duration::from_millis(300));
                if dot.elapsed() >= Duration::from_secs(15) {
                    eprint!(".");
                    dot = Instant::now();
                }
            }
        }
    }
}

/// What the agent wrote in `clone`: the recipe, or the cause for which the repository
/// cannot run as an application of a team.
fn read(source: &str, clone: &Path) -> Result<Recipe> {
    let file = clone.join(crate::recipe::FILE);
    let text = std::fs::read_to_string(&file)
        .map_err(|_| anyhow!("the agent wrote no {}", crate::recipe::FILE))?;
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
        if let Some(why) = v["cannot"].as_str().filter(|w| !w.trim().is_empty()) {
            let _ = std::fs::remove_file(&file);
            bail!(
                "CANNOT: {}",
                why.trim().chars().take(300).collect::<String>()
            );
        }
    }
    let mut r = Recipe::read(&text)?;
    if r.source != source {
        bail!(
            "its source is {:?} and the repository is {source:?}",
            r.source
        );
    }
    if let Some(b) = &r.build {
        if !clone.join(&b.dockerfile).is_file() {
            bail!(
                "it names the Dockerfile {:?}, and the repository has no such file",
                b.dockerfile
            );
        }
        if !clone.join(&b.context).is_dir() {
            bail!(
                "it names the build folder {:?}, and the repository has no such folder",
                b.context
            );
        }
    }
    // a Dockerfile that the agent wrote is no file of the repository: the recipe brings
    // its text, so each machine that builds the image has it
    if let Some(b) = &mut r.build {
        let tracked = std::process::Command::new("git")
            .arg("-C")
            .arg(clone)
            .args(["ls-files", "--error-unmatch", &b.dockerfile])
            .output()
            .is_ok_and(|o| o.status.success());
        if !tracked && clone.join(".git").exists() {
            b.text = std::fs::read_to_string(clone.join(&b.dockerfile))?;
        }
    }
    Ok(r)
}

/// The agent studies the repository in `clone` and writes its recipe. A recipe that
/// Dolton refuses goes back to the agent one time, with the cause. Gives the recipe and
/// the name of the agent program.
pub fn write_recipe(source: &str, clone: &Path) -> Result<(Recipe, String)> {
    let (program, kind) = agent()?;
    let most = std::env::var(TIME_VAR)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .map(Duration::from_secs)
        .unwrap_or(MOST);
    let label = if kind == "codex" {
        "Codex"
    } else {
        "Claude Code"
    };
    eprint!("{label} studies the repository");
    let _ = std::fs::remove_file(clone.join(crate::recipe::FILE));
    run(&program, kind, clone, &task(source, None), most)?;
    eprintln!();
    match read(source, clone) {
        Ok(r) => Ok((r, label.to_string())),
        Err(e) if format!("{e:#}").starts_with("CANNOT: ") => {
            bail!(
                "This repository does not run as an application of a team: {}",
                format!("{e:#}").trim_start_matches("CANNOT: ")
            )
        }
        Err(first) => {
            eprint!("The recipe was not valid ({first:#}). {label} corrects it");
            run(
                &program,
                kind,
                clone,
                &task(source, Some(&format!("{first:#}"))),
                most,
            )?;
            eprintln!();
            let r = read(source, clone).map_err(|e| {
                anyhow!(
                    "{label} did not write a valid recipe for {source}: {e:#}. The file is {}.",
                    clone.join(crate::recipe::FILE).display()
                )
            })?;
            Ok((r, label.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{"dolton_recipe": 1, "source": "github.com/acme/notes", "title": "Notes",
        "build": {"dockerfile": "Dockerfile", "context": "."}, "port": 8000}"#;

    /// A stand-in for an agent program: a shell script that writes `what` as the recipe.
    fn fake_agent(dir: &Path, script: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("claude-fake");
        std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    #[test]
    fn what_the_agent_wrote_is_read_and_checked_against_the_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let clone = tmp.path();
        assert!(
            format!("{:#}", read("github.com/acme/notes", clone).unwrap_err()).contains("wrote no")
        );
        std::fs::write(clone.join(crate::recipe::FILE), GOOD).unwrap();
        // the Dockerfile that the recipe names must be in the repository
        let e = format!("{:#}", read("github.com/acme/notes", clone).unwrap_err());
        assert!(e.contains("no such file"), "{e}");
        std::fs::write(clone.join("Dockerfile"), "FROM scratch").unwrap();
        assert_eq!(read("github.com/acme/notes", clone).unwrap().port, 8000);
        // a recipe for another repository is not taken
        assert!(read("github.com/acme/other", clone).is_err());
        // the agent says that the repository is no application
        std::fs::write(
            clone.join(crate::recipe::FILE),
            r#"{"dolton_recipe": 1, "cannot": "It is a library with no web server."}"#,
        )
        .unwrap();
        let e = format!("{:#}", read("github.com/acme/notes", clone).unwrap_err());
        assert_eq!(e, "CANNOT: It is a library with no web server.");
    }

    #[test]
    fn an_agent_program_writes_the_recipe_and_a_slow_one_is_stopped() {
        let tmp = tempfile::tempdir().unwrap();
        let clone = tmp.path().join("repo");
        std::fs::create_dir_all(&clone).unwrap();
        std::fs::write(clone.join("Dockerfile"), "FROM scratch").unwrap();
        let good = fake_agent(
            tmp.path(),
            &format!("cat > {} <<'EOF'\n{GOOD}\nEOF", crate::recipe::FILE),
        );
        run(&good, "claude", &clone, "write it", Duration::from_secs(20)).unwrap();
        assert_eq!(
            read("github.com/acme/notes", &clone).unwrap().title,
            "Notes"
        );
        // the task names the file, the source and, the second time, the cause
        let t = task("github.com/acme/notes", Some("the port is 0"));
        assert!(t.contains("dolton.recipe.json") && t.contains("`github.com/acme/notes`"));
        assert!(t.contains("the port is 0"));
        // an agent that does not end
        std::fs::remove_file(clone.join(crate::recipe::FILE)).unwrap();
        let slow = fake_agent(tmp.path(), "sleep 30");
        let e = run(
            &slow,
            "claude",
            &clone,
            "write it",
            Duration::from_millis(400),
        )
        .unwrap_err();
        assert!(
            format!("{e:#}").contains("did not write the recipe"),
            "{e:#}"
        );
        // an agent that fails says its last line
        let bad = fake_agent(tmp.path(), "echo 'not signed in' >&2; exit 3");
        let e = run(&bad, "claude", &clone, "write it", Duration::from_secs(20)).unwrap_err();
        assert!(format!("{e:#}").contains("not signed in"), "{e:#}");
    }
}
