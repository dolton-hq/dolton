//! The runner (14 Dec 2026): the one part of Dolton that starts containers.
//!
//! The workspace decides what runs (`crate::installs`): it holds the recipe, the keys and
//! the yes of a person, and it writes a plan: each container with its image, its settings
//! and its folders. The runner does the plan with Docker, and nothing more: it reads no
//! recipe and takes no decision.
//!
//! - On a person's computer the runner is a thread of the workspace's service
//!   (`on_this_computer`): the person runs Dolton as themself, and Docker is theirs.
//! - On the server of a team the runner is a process of its own (`dolton runner`), in a
//!   container that holds the socket of Docker. The service of the team does not hold it:
//!   a fault in a route of the service starts no container. The runner asks the service
//!   for work with a key that only the two know (`KEY_VAR`).

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The label of each container, network and volume of an installed application.
const LABEL: &str = "dolton.app";
/// The label that holds the mark of the plan that a container runs.
const MARK: &str = "dolton.mark";
/// The key that the runner of a server gives to the service of its team.
pub const KEY_VAR: &str = "DOLTON_RUNNER_KEY";
/// How often the runner asks for work.
const EACH: Duration = Duration::from_secs(2);

/// One container of a plan.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct One {
    /// Its name in Docker.
    pub cname: String,
    /// Its name for the other containers of the application.
    pub alias: String,
    /// Its image. Empty: the image that the plan builds.
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub data: Vec<String>,
    #[serde(default)]
    pub command: Vec<String>,
    /// A port of this computer (for it only) and the port in the container.
    #[serde(default)]
    pub publish: Option<(u16, u16)>,
}

/// The image that a plan builds from the repository.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Built {
    /// `github.com/<owner>/<name>`.
    pub source: String,
    pub dockerfile: String,
    pub context: String,
    /// The text of the Dockerfile, when the repository has none and the recipe brings it.
    #[serde(default)]
    pub text: String,
    /// A folder of this computer that holds the repository already. Empty: the runner
    /// fetches it.
    #[serde(default)]
    pub dir: String,
}

/// What the runner does for one application.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub name: String,
    pub source: String,
    /// The sum of the plan: containers that run this mark are not started again.
    #[serde(default)]
    pub mark: String,
    /// A container that joins the network of the application: the service of the team,
    /// which sends the requests of the people and the agents. Empty on a person's computer.
    #[serde(default)]
    pub join: String,
    #[serde(default)]
    pub build: Option<Built>,
    pub containers: Vec<One>,
}

/// A word that goes to the command line of Docker as it is: it starts with a letter or
/// a digit (never with `-`, which would be an option), and it holds no space.
fn plain(word: &str, more: &str) -> bool {
    word.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && word.len() <= 300
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
}

/// A path inside a repository: no `..`, and not from the top of the disk.
fn inside_repo(path: &str) -> bool {
    path == "."
        || (plain(path, "._-/") && !path.split('/').any(|part| part == ".." || part.is_empty()))
}

impl Plan {
    /// The runner holds the right to start any container, so it takes a plan only in the
    /// form that it knows: names of Dolton, an image by its name, folders of the
    /// container, a repository on GitHub. No word of a plan is an option of Docker.
    fn check(&self) -> Result<()> {
        if !dolton_core::is_app_name(&self.name) {
            bail!("{:?} is no name of an application", self.name);
        }
        let main = container(&self.name);
        if !(self.join.is_empty() || plain(&self.join, "._-")) {
            bail!("{:?} is no name of a container", self.join);
        }
        if self.containers.is_empty() || self.containers.len() > 15 {
            bail!("a plan has one to fifteen containers");
        }
        for one in &self.containers {
            let ours = one.cname == main
                || one
                    .cname
                    .strip_prefix(&format!("{main}-"))
                    .is_some_and(dolton_core::is_service_name);
            if !ours || !dolton_core::is_service_name(&one.alias) {
                bail!("{:?} is no container of {}", one.cname, self.name);
            }
            if !(plain(&one.image, "._-/:@") || (one.image.is_empty() && self.build.is_some())) {
                bail!("{:?} is no name of an image", one.image);
            }
            if one
                .data
                .iter()
                .any(|d| !d.starts_with('/') || !plain(&d[1..], "._-/") || d.contains(".."))
            {
                bail!(
                    "the data folders of {} are whole paths of the container",
                    one.cname
                );
            }
            if one.env.keys().any(|k| !plain(k, "_") || k.contains('='))
                || one.env.values().any(|v| v.contains(['\n', '\r']))
            {
                bail!("a setting of {} is no setting of one line", one.cname);
            }
        }
        if let Some(b) = &self.build {
            let repo = b.source.strip_prefix("github.com/").unwrap_or("");
            let parts: Vec<&str> = repo.split('/').collect();
            if parts.len() != 2 || !parts.iter().all(|p| plain(p, "._-")) {
                bail!("{:?} is no repository on GitHub", b.source);
            }
            if !inside_repo(&b.dockerfile) || !inside_repo(&b.context) || b.dockerfile == "." {
                bail!("the build names paths inside the repository only");
            }
        }
        Ok(())
    }
}

/// One run of Docker: its output, or its error in the words of Docker.
fn docker(args: &[&str]) -> Result<String> {
    let out = Command::new("docker")
        .args(args)
        .output()
        .map_err(|_| anyhow!("Docker is not on this computer. An installed application runs in a container: install Docker, then try again."))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last: Vec<&str> = err.lines().rev().take(6).collect();
        bail!(
            "docker {} failed: {}",
            args.first().copied().unwrap_or(""),
            last.into_iter().rev().collect::<Vec<_>>().join(" | ")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Docker answers on this computer.
pub fn ready() -> Result<()> {
    docker(&["version", "--format", "{{.Server.Version}}"])
        .map(|_| ())
        .map_err(|e| anyhow!("{e:#}. If Docker is installed, start it."))
}

/// A file that only this user reads.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("writing {}", path.display()))?;
    // a file that was there with wider rights gets the narrow ones
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    f.write_all(text.as_bytes())?;
    Ok(())
}

/// The name of the main container of an application, and of its network.
pub fn container(name: &str) -> String {
    format!("dolton-{name}")
}

/// The volume of one data folder of an application: its name comes from the application
/// and the folder, so each container of the application that names the folder gets it.
fn volume_of(name: &str, folder: &str) -> String {
    let mut slug = String::new();
    for c in folder.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(60).collect();
    // two folders can give one slug ("/a.b" and "/a/b"): a short sum of the path keeps them apart
    let sum = blake3::hash(folder.as_bytes()).to_hex();
    format!("dolton-{name}-{slug}-{}", &sum[..6])
}

fn runs(cname: &str) -> bool {
    docker(&["inspect", "-f", "{{.State.Running}}", cname]).is_ok_and(|s| s == "true")
}

fn logs_of(cname: &str) -> String {
    Command::new("docker")
        .args(["logs", "--tail", "25", cname])
        .output()
        .map(|o| {
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        })
        .unwrap_or_default()
}

/// The repository in a folder, as GitHub has it now.
pub fn fetch(source: &str, to: &Path) -> Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p)?;
    }
    let url = format!("https://{source}.git");
    let out = Command::new("git")
        .args(["clone", "--depth", "1", "--quiet", &url])
        .arg(to)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|_| {
            anyhow!("git is not on this computer: Dolton needs it to read a repository")
        })?;
    if !out.status.success() {
        bail!(
            "GitHub did not give the repository https://{source}: {}",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .last()
                .unwrap_or("")
        );
    }
    Ok(())
}

/// The image of the plan is on this computer: built from the repository, or taken from
/// its registry. The name of the built image comes back.
fn image_ready(plan: &Plan, work: &Path) -> Result<String> {
    let Some(b) = &plan.build else {
        for one in &plan.containers {
            if docker(&["image", "inspect", "-f", "{{.Id}}", &one.image]).is_err() {
                docker(&["pull", "-q", &one.image])?;
            }
        }
        return Ok(String::new());
    };
    let dir = if !b.dir.is_empty() && Path::new(&b.dir).is_dir() {
        PathBuf::from(&b.dir)
    } else {
        let to = work.join(&plan.name).join("repo");
        fetch(&b.source, &to)?;
        to
    };
    let file = dir.join(&b.dockerfile);
    if !b.text.is_empty() {
        std::fs::write(&file, &b.text)?;
    }
    let tag = format!("dolton-{}:local", plan.name);
    docker(&[
        "build",
        "-q",
        "-t",
        &tag,
        "-f",
        &file.display().to_string(),
        &dir.join(&b.context).display().to_string(),
    ])?;
    for one in plan.containers.iter().filter(|o| !o.image.is_empty()) {
        if docker(&["image", "inspect", "-f", "{{.Id}}", &one.image]).is_err() {
            docker(&["pull", "-q", &one.image])?;
        }
    }
    Ok(tag)
}

fn run_one(plan: &Plan, one: &One, image: &str, work: &Path) -> Result<()> {
    let _ = docker(&["rm", "-f", &one.cname]);
    let net = container(&plan.name);
    let label = format!("{LABEL}={}", plan.name);
    // the settings go to Docker in a file that only this user reads, and the file goes
    // after the start: a list of processes shows no key
    let envf = work.join(format!("{}.env", one.cname));
    let mut text = String::new();
    for (k, v) in &one.env {
        text.push_str(&format!("{k}={v}\n"));
    }
    write_private(&envf, &text)?;
    let mut args: Vec<String> = [
        "run",
        "-d",
        "--name",
        &one.cname,
        "--network",
        &net,
        "--network-alias",
        &one.alias,
        "--restart",
        "unless-stopped",
        "--label",
        &label,
        "--label",
        &format!("dolton.source={}", plan.source),
        "--label",
        &format!("{MARK}={}", plan.mark),
        "--security-opt",
        "no-new-privileges",
        "--env-file",
        &envf.display().to_string(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if let Some((host, inside)) = one.publish {
        args.push("-p".into());
        args.push(format!("127.0.0.1:{host}:{inside}"));
    }
    for d in &one.data {
        // the same folder in two containers of one application is one volume (an
        // application and its worker share their files)
        let volume = volume_of(&plan.name, d);
        if docker(&["volume", "inspect", &volume]).is_err() {
            docker(&["volume", "create", "--label", &label, &volume])?;
        }
        args.push("-v".into());
        args.push(format!("{volume}:{d}"));
    }
    args.push(image.to_string());
    args.extend(one.command.iter().cloned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = docker(&refs).map(|_| ());
    let _ = std::fs::remove_file(&envf);
    done
}

/// The service of the team is in the network of the application: it reaches the
/// application by the name of its container.
fn joined(plan: &Plan) -> Result<()> {
    if plan.join.is_empty() {
        return Ok(());
    }
    match docker(&["network", "connect", &container(&plan.name), &plan.join]) {
        Err(e) if !format!("{e:#}").contains("already exists") => Err(e),
        _ => Ok(()),
    }
}

/// The containers of the plan run. Containers that run this plan already are left as
/// they are: a second call costs nothing.
pub fn apply(plan: &Plan, work: &Path) -> Result<()> {
    plan.check()?;
    let net = container(&plan.name);
    let same = plan.containers.iter().all(|one| {
        runs(&one.cname)
            && docker(&[
                "inspect",
                "-f",
                &format!("{{{{index .Config.Labels \"{MARK}\"}}}}"),
                &one.cname,
            ])
            .is_ok_and(|m| m == plan.mark)
    });
    if same {
        return joined(plan);
    }
    let built = image_ready(plan, work)?;
    if docker(&["network", "inspect", &net]).is_err() {
        docker(&[
            "network",
            "create",
            "--label",
            &format!("{LABEL}={}", plan.name),
            &net,
        ])?;
    }
    for one in &plan.containers {
        let image = if one.image.is_empty() {
            &built
        } else {
            &one.image
        };
        run_one(plan, one, image, work)?;
    }
    joined(plan)
}

/// The containers of an application stop and go, with its network. Its data stay in
/// their volumes, unless `data` says to remove them too.
pub fn remove(name: &str, join: &str, data: bool) -> Result<()> {
    let label = format!("label={LABEL}={name}");
    let ids = docker(&["ps", "-aq", "--filter", &label])?;
    for id in ids.split_whitespace() {
        docker(&["rm", "-f", id])?;
    }
    if !join.is_empty() {
        let _ = docker(&["network", "disconnect", "-f", &container(name), join]);
    }
    let _ = docker(&["network", "rm", &container(name)]);
    if data {
        // by the label: a name is matched in part, and "notes" is a part of "notes-2"
        let vols = docker(&["volume", "ls", "-q", "--filter", &label])?;
        for v in vols.split_whitespace() {
            let _ = docker(&["volume", "rm", v]);
        }
    }
    Ok(())
}

/// Why the main container of an application does not run, with the last lines of its
/// log. None: it runs. A container that Docker starts again and again does not run: it
/// stopped each time.
fn stopped(name: &str) -> Option<String> {
    let cname = container(name);
    let state = docker(&[
        "inspect",
        "-f",
        "{{.State.Running}} {{.State.Restarting}} {{.RestartCount}}",
        &cname,
    ])
    .unwrap_or_default();
    let mut parts = state.split_whitespace();
    let running = parts.next() == Some("true");
    let restarting = parts.next() == Some("true");
    let restarts: u32 = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    // A container that ran, stopped some times and runs now is up: only one that does not
    // run, or that Docker starts again at this moment, stopped.
    ((!running && !restarting) || (restarting && restarts >= 2)).then(|| {
        format!(
            "The application stopped at its start. The last lines of its log:\n{}",
            logs_of(&cname)
        )
    })
}

/// One round of the runner on the work that the service gave: what was done, as the
/// results that the service takes.
fn round(work: &Value, dir: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    for p in work["run"].as_array().into_iter().flatten() {
        let name = p["name"].as_str().unwrap_or("").to_string();
        let done = serde_json::from_value::<Plan>(p.clone())
            .map_err(|e| anyhow!("the plan is not one that this runner knows: {e}"))
            .and_then(|plan| apply(&plan, dir));
        out.push(match done {
            Ok(()) => json!({"name": name, "ok": true}),
            Err(e) => json!({"name": name, "ok": false, "why": format!("{e:#}")}),
        });
    }
    for r in work["remove"].as_array().into_iter().flatten() {
        let name = r["name"].as_str().unwrap_or("").to_string();
        if !dolton_core::is_app_name(&name) {
            continue;
        }
        let join = r["join"].as_str().unwrap_or("");
        if !(join.is_empty() || plain(join, "._-")) {
            continue;
        }
        let done = remove(&name, join, r["data"].as_bool().unwrap_or(false));
        out.push(match done {
            Ok(()) => json!({"name": name, "removed": true}),
            Err(e) => json!({"name": name, "removed": false, "why": format!("{e:#}")}),
        });
    }
    for n in work["logs"].as_array().into_iter().flatten() {
        let name = n.as_str().unwrap_or("");
        if dolton_core::is_app_name(name) {
            out.push(json!({"name": name, "log": logs_of(&container(name))}));
        }
    }
    for n in work["watch"].as_array().into_iter().flatten() {
        let name = n.as_str().unwrap_or("");
        if !dolton_core::is_app_name(name) {
            continue;
        }
        if let Some(why) = stopped(name) {
            out.push(json!({"name": name, "ok": false, "watch": true, "why": why}));
        }
    }
    out
}

/// The runner of a person's computer: a thread of the service of the workspace. It ends
/// with the service.
pub fn on_this_computer(h: crate::http::Http) {
    let dir = h.dir.join(crate::installs::FETCHED);
    std::thread::spawn(move || loop {
        let work = crate::installs::work(&h);
        for result in round(&work, &dir) {
            crate::installs::result(&h, &result);
        }
        std::thread::sleep(EACH);
    });
}

/// `dolton runner`: the runner of a server. It asks the service of the team for work
/// until it is stopped.
pub fn on_a_server(url: &str) -> Result<()> {
    let key = std::env::var(KEY_VAR)
        .ok()
        .filter(|k| k.len() >= 32)
        .ok_or_else(|| {
            anyhow!("{KEY_VAR} is not set: the runner of a server starts with scripts/self-host.sh")
        })?;
    ready()?;
    let url = url.trim_end_matches('/');
    let dir = std::env::temp_dir().join("dolton-runner");
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(20))
        .build();
    let bearer = format!("Bearer {key}");
    println!("The runner of Dolton asks {url} for work.");
    loop {
        let work: Option<Value> = agent
            .get(&format!("{url}/_runner/work"))
            .set("Authorization", &bearer)
            .call()
            .ok()
            .and_then(|r| r.into_json().ok());
        if let Some(work) = work {
            for result in round(&work, &dir) {
                let _ = agent
                    .post(&format!("{url}/_runner/result"))
                    .set("Authorization", &bearer)
                    .send_json(result);
            }
        }
        std::thread::sleep(EACH);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_folder_of_an_application_is_one_volume_in_each_of_its_containers() {
        let a = volume_of("twenty", "/app/packages/twenty-server/.local-storage");
        assert!(
            a.starts_with("dolton-twenty-app-packages-twenty-server-local-storage-"),
            "{a}"
        );
        assert_eq!(
            a,
            volume_of("twenty", "/app/packages/twenty-server/.local-storage")
        );
        assert_ne!(volume_of("x", "/a.b"), volume_of("x", "/a/b"));
        assert_ne!(volume_of("x", "/data"), volume_of("y", "/data"));
    }

    #[test]
    fn the_runner_takes_a_plan_in_the_form_that_it_knows_only() {
        let good = || Plan {
            name: "notes".into(),
            source: "github.com/acme/notes".into(),
            mark: "m".into(),
            join: "0a1b2c3d4e5f".into(),
            build: Some(Built {
                source: "github.com/acme/notes".into(),
                dockerfile: "deploy/Dockerfile".into(),
                context: ".".into(),
                ..Default::default()
            }),
            containers: vec![
                One {
                    cname: "dolton-notes-db".into(),
                    alias: "db".into(),
                    image: "postgres:17".into(),
                    data: vec!["/var/lib/postgresql/data".into()],
                    ..Default::default()
                },
                One {
                    cname: "dolton-notes".into(),
                    alias: "app".into(),
                    env: BTreeMap::from([("PORT".to_string(), "8000".to_string())]),
                    publish: Some((40000, 8000)),
                    ..Default::default()
                },
            ],
        };
        good().check().unwrap();
        let bad = |change: &dyn Fn(&mut Plan), what: &str| {
            let mut p = good();
            change(&mut p);
            assert!(p.check().is_err(), "{what}");
        };
        // no word of a plan is an option of Docker
        bad(
            &|p| p.containers[0].image = "--privileged".into(),
            "an image that is an option",
        );
        bad(
            &|p| p.containers[0].image = "postgres:17 --privileged".into(),
            "an image with a space",
        );
        bad(
            &|p| p.containers[1].cname = "host".into(),
            "a container that is not Dolton's",
        );
        bad(
            &|p| p.containers[0].cname = "dolton-other".into(),
            "a container of another application",
        );
        bad(
            &|p| p.containers[0].data = vec!["/var/run/docker.sock:/x".into()],
            "a folder of the computer",
        );
        bad(
            &|p| p.containers[0].data = vec!["-v".into()],
            "a folder that is an option",
        );
        bad(
            &|p| p.join = "--network=host".into(),
            "a join that is an option",
        );
        bad(&|p| p.name = "../x".into(), "a name with a path");
        bad(
            &|p| p.build.as_mut().unwrap().dockerfile = "../../etc/passwd".into(),
            "a Dockerfile outside the repository",
        );
        bad(
            &|p| p.build.as_mut().unwrap().context = "/".into(),
            "a build folder from the top of the disk",
        );
        bad(
            &|p| p.build.as_mut().unwrap().source = "github.com/acme/notes --upload-pack=x".into(),
            "a repository with an option",
        );
        bad(
            &|p| {
                p.containers[1].env.insert("A\nB".into(), "1".into());
            },
            "a setting of two lines",
        );
        bad(&|p| p.containers.clear(), "no container");
    }

    #[test]
    fn a_file_with_keys_is_for_this_user_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("a/app.env");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "old").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&f, "A=1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "A=1\n");
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
