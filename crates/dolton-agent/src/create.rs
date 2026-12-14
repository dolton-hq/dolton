//! The commands of a person for the applications of a workspace on this computer
//! (3 Dec 2026): `dolton create <name>` makes a new application from the starter of the
//! kit; `dolton install <source>` installs one that comes with Dolton, one of a repository
//! on GitHub, or one in a folder of this computer; `dolton export <name> <folder>` writes
//! an application of the workspace as a folder that another person installs.
//!
//! The commands speak to the service of the workspace on this computer, as the page of
//! the workspace does. The workspace is the folder that `--workspace` names; else the
//! current folder, when it is a workspace; else the workspace that `dolton open` opened
//! last.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

fn home() -> PathBuf {
    std::env::var("DOLTON_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".dolton")
        })
}

/// `dolton open` keeps the folder that it opened: the next command with no folder means it.
pub fn remember(dir: &Path) {
    let home = home();
    if std::fs::create_dir_all(&home).is_ok() {
        let _ = std::fs::write(home.join("workspace"), dir.display().to_string());
    }
}

/// The folder of the workspace, and the address of its service (started when it does not
/// run).
fn workspace(named: Option<PathBuf>) -> Result<(PathBuf, String)> {
    let dir = match named {
        Some(d) => d,
        None => {
            let here = std::env::current_dir()?;
            if crate::open::is_workspace(&here) {
                here
            } else {
                std::fs::read_to_string(home().join("workspace"))
                    .ok()
                    .map(|t| PathBuf::from(t.trim()))
                    .filter(|d| crate::open::is_workspace(d))
                    .ok_or_else(|| anyhow!("no workspace yet: start one with `dolton open ~/dolton/my-team`, or name its folder with --workspace <folder>"))?
            }
        }
    };
    let dir = std::path::absolute(&dir)?;
    if !crate::open::is_workspace(&dir) {
        bail!(
            "{} is no workspace: start one with `dolton open <folder>`",
            dir.display()
        );
    }
    let url = crate::open::open(&dir)?.url;
    Ok((dir, url))
}

fn post(url: &str, body: Value) -> Result<Value> {
    match ureq::post(&format!("{url}/api/applications")).send_json(body) {
        Ok(r) => Ok(r.into_json()?),
        Err(ureq::Error::Status(_, r)) => {
            let v: Value = r.into_json().unwrap_or_default();
            bail!(
                "{}",
                v["error"].as_str().unwrap_or("the workspace refused it")
            )
        }
        Err(e) => bail!("the workspace did not answer: {e}"),
    }
}

fn name_of(dir: &Path) -> String {
    crate::workspace::Workspace::load(dir)
        .map(|ws| ws.name)
        .unwrap_or_default()
}

/// What a person reads after a new application is there: where it is, and what to do next.
fn made(dir: &Path, url: &str, v: &Value) {
    let (id, title) = (
        v["id"].as_str().unwrap_or(""),
        v["title"].as_str().unwrap_or(""),
    );
    println!(
        "The application \"{title}\" is in the workspace \"{}\".",
        name_of(dir)
    );
    println!("The page: {url}/home#applications/{id}");
    if v["waits"] == true {
        println!("It came from outside your workspace, so its page reads and writes nothing yet. Open the page and allow it there.");
    }
    println!("Now tell your agent what you want, for example:");
    println!("  In Dolton, change the application \"{title}\": <what it must show and do>.");
}

/// `dolton create <name>`: a new application of the workspace, from the starter of the kit.
pub fn create(name: &str, folder: Option<PathBuf>) -> Result<()> {
    let (dir, url) = workspace(folder)?;
    let v = post(&url, json!({"make": name}))?;
    made(&dir, &url, &v);
    Ok(())
}

fn files_of(base: &Path, at: &Path, out: &mut Vec<Value>) -> Result<()> {
    for e in std::fs::read_dir(at)? {
        let p = e?.path();
        let hidden = p
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if hidden {
            continue;
        }
        if p.is_dir() {
            files_of(base, &p, out)?;
        } else if let Ok(rel) = p.strip_prefix(base) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            if rel == "dolton-app.json" || rel.starts_with("page/") {
                out.push(json!({"path": rel, "base64": base64::engine::general_purpose::STANDARD.encode(std::fs::read(&p)?)}));
            }
        }
    }
    Ok(())
}

/// `dolton install [<source>]`: with no source, the applications that come with Dolton.
/// `yes`: the person allows the page of an application from outside now.
pub fn install(
    source: Option<String>,
    title: Option<String>,
    folder: Option<PathBuf>,
    yes: bool,
) -> Result<()> {
    let Some(source) = source else {
        println!("The applications that come with Dolton:");
        for (name, about) in crate::kit::names() {
            println!("  dolton install {name:<12} {about}");
        }
        println!(
            "Any open-source application of a repository on GitHub: dolton install https://github.com/<owner>/<name>"
        );
        println!("An application in a folder of this computer: dolton install <folder>");
        return Ok(());
    };
    let (dir, url) = workspace(folder)?;
    let local = Path::new(&source);
    // a repository on GitHub that holds an application of any kind: Dolton runs it in a
    // container (`crate::install`). One in Dolton's own form (`dolton-app.json`: a page
    // and records) lives in the workspace itself, as before
    if !local.is_dir() {
        if let Some(repo) = crate::recipe::source_of(&source) {
            if crate::recipe::held(&repo).is_some() || !crate::install::is_own_form(&source) {
                return crate::install::by_link(&repo, title, &dir, &url, yes);
            }
        }
    }
    let outside = local.is_dir() || source.starts_with("https://");
    // the page of an application from outside is the script of another person: the yes
    // is of a person at the keyboard, or of --yes; an agent that runs this gets no yes
    let allow = outside
        && (yes
            || {
                std::io::stdin().is_terminal()
                    && {
                        eprint!("This application comes from outside your workspace. Its page will read and write the records of this application, and read what your team knows. Allow its page now? [y/N] ");
                        let mut answer = String::new();
                        std::io::stdin().read_line(&mut answer).is_ok()
                            && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
                    }
            });
    let what = if local.is_dir() {
        let base = std::path::absolute(local)?;
        let mut files = Vec::new();
        files_of(&base, &base, &mut files)
            .with_context(|| format!("reading {}", base.display()))?;
        json!({"from": format!("the folder {}", base.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()), "files": files})
    } else {
        json!(source)
    };
    let v = post(
        &url,
        json!({"install": what, "title": title.unwrap_or_default(), "allow": allow}),
    )?;
    made(&dir, &url, &v);
    Ok(())
}

/// `dolton export <name> <folder>`: an application of the workspace as a folder
/// (`dolton-app.json` and `page/`), with no records. Put it in a repository on GitHub,
/// and another person installs it with `dolton install <address>`.
pub fn export(name: &str, to: &Path, folder: Option<PathBuf>) -> Result<()> {
    let (dir, url) = workspace(folder)?;
    let list: Value = ureq::get(&format!("{url}/api/applications"))
        .call()
        .map_err(|e| anyhow!("the workspace did not answer: {e}"))?
        .into_json()?;
    let app = list["applications"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| {
            a["kind"] == "hosted"
                && (a["id"] == name
                    || a["title"]
                        .as_str()
                        .is_some_and(|t| t.eq_ignore_ascii_case(name)))
        })
        .ok_or_else(|| anyhow!("the workspace has no application {name:?} of its own"))?;
    let (id, title) = (
        app["id"].as_str().unwrap_or(""),
        app["title"].as_str().unwrap_or(""),
    );
    let page = dir.join(crate::inapp::DIR).join(id).join("page");
    if !page.join("index.html").is_file() {
        bail!("the application \"{title}\" has no page yet");
    }
    if to.exists() && std::fs::read_dir(to)?.next().is_some() {
        bail!("{} is not empty: give a new folder", to.display());
    }
    std::fs::create_dir_all(to.join("page"))?;
    let mut n = 0;
    copy(&page, &to.join("page"), &mut n)?;
    std::fs::write(
        to.join("dolton-app.json"),
        serde_json::to_string_pretty(
            &json!({"dolton_application": 1, "title": title, "description": ""}),
        )? + "\n",
    )?;
    println!(
        "The application \"{title}\" is in {} ({n} files of its page, no records).",
        to.display()
    );
    println!("Write what it is into dolton-app.json (description). Put the folder in a repository on GitHub, and another person installs it:");
    println!("  dolton install https://github.com/<owner>/<name>");
    Ok(())
}

/// `dolton installed`: the applications that Dolton installed from a repository.
pub fn apps(folder: Option<PathBuf>) -> Result<()> {
    let (dir, url) = workspace(folder)?;
    crate::install::list(&dir, &url)
}

/// `dolton remove <name>`: an installed application leaves the workspace.
pub fn remove(name: &str, folder: Option<PathBuf>, data: bool) -> Result<()> {
    let (dir, url) = workspace(folder)?;
    crate::install::remove(name, &dir, &url, data)
}

fn copy(from: &Path, to: &Path, n: &mut usize) -> Result<()> {
    for e in std::fs::read_dir(from)? {
        let p = e?.path();
        let Some(name) = p.file_name() else { continue };
        if p.is_dir() {
            std::fs::create_dir_all(to.join(name))?;
            copy(&p, &to.join(name), n)?;
        } else {
            std::fs::copy(&p, to.join(name))?;
            *n += 1;
        }
    }
    Ok(())
}
