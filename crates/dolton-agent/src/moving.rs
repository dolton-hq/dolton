//! The move of a workspace from a person's computer to a workspace that Dolton hosts.
//! One time, in one direction: after it the person works in the hosted workspace, and the
//! folder on the computer stays as it is.
//!
//! The service of the workspace on the computer makes the bundle (`pack`,
//! `GET /api/move/bundle`). The person's Dolton app sends it through the door to the
//! service of the hosted workspace (`bring_in`, `POST /api/move`).
//!
//! The bundle is JSON: `{"v": 1, "move": "<64 hex>", "name", "person", "files":
//! [{"path", "data"}]}`, each file as base64. It holds what Dolton keeps in the folder
//! (`copies::PARTS`), without what belongs to the computer:
//! - `connectors/`: the sealed sign-ins to the connected products, and their key. The
//!   person signs in to each product again in the hosted workspace.
//! - the files of `.dolton-agent` of the run or of the computer (`of_the_computer`).
//! - in an application of the workspace, the link for everybody and the links of other
//!   devices (`share.json`, `devices.json`): no page is open at the new address until the
//!   person opens it there.
//! - links, `.git` and `node_modules`, as the copies leave them out or keep them as links.
//!
//! The bundle is refused, and nothing is written:
//! - when the caller is not an owner of the hosted workspace (the pass of the door says so);
//! - when the hosted workspace is not new: it has an agent, a note, a conversation, a
//!   claim, a board or an application. A move never writes over work;
//! - when a path leaves the workspace (`..`, an absolute path), names a part that stays on
//!   the computer, or goes through a link;
//! - when it is larger than `FILES_MOST` (the files) or `BODY_MOST` (the request).
//!
//! The files are written beside the workspace first, whole, and then moved in. A service
//! that stops in the middle finishes the move at its next start (`at_start`): a workspace
//! is never left with half of another one. The service keeps conversations in memory, so
//! after a move it starts again by itself, with what the files hold now.

use crate::http::Http;
use crate::pass::Who;
use anyhow::{anyhow, Context, Result};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The most bytes of the files of a workspace that a move takes.
pub const FILES_MOST: u64 = 45 << 20;
/// The most bytes of the request that carries a bundle (the files as base64, and JSON).
pub const BODY_MOST: usize = 64 << 20;
/// What a hosted workspace keeps of the move that filled it.
pub const MARK: &str = ".dolton-agent/moved.json";
/// The parts of a workspace that stay on the computer, whole.
const NOT_MOVED: [&str; 1] = ["connectors"];

/// True after `at_start`: this process serves a hosted team as its own program, and
/// starts again after a move.
static STARTS_AGAIN: AtomicBool = AtomicBool::new(false);

/// True for a file of `.dolton-agent` that belongs to the run of the service or to the
/// computer, not to what the team knows.
fn of_the_computer(name: &str) -> bool {
    name == "copies"
        || name.starts_with("service.")
        || name.ends_with(".log")
        || name == "person.sha256"
        || name == "page-port"
        || name == "apps.key"
        || name == "app-pass.pk8"
        || name.starts_with("own-model")
        || name == "moved.json"
}

/// True for a path of the workspace that a move leaves on the computer.
fn stays(parts: &[&str]) -> bool {
    match parts {
        [first, ..] if NOT_MOVED.contains(first) => true,
        [".dolton-agent", name, ..] => of_the_computer(name),
        ["apps", _, name] => *name == "share.json" || *name == "devices.json",
        _ => parts.iter().any(|p| *p == ".git" || *p == "node_modules"),
    }
}

/// A refusal, with the status and the code that the person's app reads.
#[derive(Debug)]
pub struct No {
    pub status: StatusCode,
    pub code: &'static str,
    pub words: String,
}

impl No {
    fn new(status: StatusCode, code: &'static str, words: impl Into<String>) -> No {
        No {
            status,
            code,
            words: words.into(),
        }
    }

    fn answer(self) -> Response {
        (
            self.status,
            Json(json!({"error": self.words, "code": self.code})),
        )
            .into_response()
    }
}

fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1 << 20)
}

fn too_large(bytes: u64, largest: &[(u64, String)]) -> No {
    let mut words = format!(
        "This workspace holds {} MB. A move takes at most {} MB.",
        megabytes(bytes),
        FILES_MOST >> 20
    );
    if !largest.is_empty() {
        words.push_str(" The largest files: ");
        words.push_str(
            &largest
                .iter()
                .map(|(size, path)| format!("{path} ({} MB)", megabytes(*size)))
                .collect::<Vec<_>>()
                .join(", "),
        );
        words.push('.');
    }
    No::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large", words)
}

// ------------------------------------------------------------------ on the computer

fn walk(dir: &Path, at: &Path, files: &mut Vec<PathBuf>, links: &mut Vec<String>) -> Result<()> {
    let whole = dir.join(at);
    let kind = std::fs::symlink_metadata(&whole)?;
    let words = at.to_string_lossy().replace('\\', "/");
    let parts: Vec<&str> = words.split('/').collect();
    if stays(&parts) {
        return Ok(());
    }
    if kind.file_type().is_symlink() {
        links.push(words);
    } else if kind.is_file() {
        files.push(at.to_path_buf());
    } else if kind.is_dir() {
        let mut names: Vec<_> = std::fs::read_dir(&whole)?
            .collect::<std::io::Result<Vec<_>>>()?
            .into_iter()
            .map(|e| e.file_name())
            .collect();
        names.sort();
        for name in names {
            walk(dir, &at.join(name), files, links)?;
        }
    }
    Ok(())
}

/// The bundle of the workspace in `dir`, for the move `id`. `links`: the links of the
/// workspace, which a bundle does not carry.
pub fn pack(dir: &Path, id: &str) -> Result<Value, No> {
    let bad = |e: anyhow::Error| {
        No::new(
            StatusCode::BAD_REQUEST,
            "not_read",
            format!("The workspace could not be read: {e:#}"),
        )
    };
    check_id(id)?;
    let ws = crate::workspace::Workspace::load(dir).map_err(bad)?;
    let (mut files, mut links) = (Vec::new(), Vec::new());
    for part in crate::copies::PARTS {
        if dir.join(part).symlink_metadata().is_ok() {
            walk(dir, Path::new(part), &mut files, &mut links)
                .with_context(|| format!("reading {part}"))
                .map_err(bad)?;
        }
    }
    let mut sizes: Vec<(u64, String)> = Vec::new();
    for f in &files {
        let size = std::fs::metadata(dir.join(f))
            .map_err(|e| bad(e.into()))?
            .len();
        sizes.push((size, f.to_string_lossy().replace('\\', "/")));
    }
    let total: u64 = sizes.iter().map(|(s, _)| s).sum();
    if total > FILES_MOST {
        sizes.sort_by(|a, b| b.0.cmp(&a.0));
        sizes.truncate(3);
        return Err(too_large(total, &sizes));
    }
    let mut out = Vec::new();
    for (_, path) in &sizes {
        let data = std::fs::read(dir.join(path))
            .with_context(|| format!("reading {path}"))
            .map_err(bad)?;
        out.push(json!({"path": path, "data": B64.encode(data)}));
    }
    Ok(json!({
        "v": 1, "move": id, "name": ws.name, "person": ws.person(),
        "files": out, "links": links,
    }))
}

// ------------------------------------------------------------------ in the hosted workspace

fn check_id(id: &str) -> Result<(), No> {
    if id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Ok(());
    }
    Err(No::new(
        StatusCode::BAD_REQUEST,
        "bad_bundle",
        "The bundle names no move: its id is 64 letters of 0-9 and a-f.",
    ))
}

fn has_file(at: &Path) -> bool {
    let Ok(kind) = std::fs::symlink_metadata(at) else {
        return false;
    };
    if kind.is_dir() {
        return std::fs::read_dir(at)
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| has_file(&e.path()));
    }
    // a link counts: something is there, whatever it points to
    kind.file_type().is_symlink() || kind.len() > 0
}

fn has_line(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|t| t.lines().any(|l| !l.trim().is_empty()))
}

/// Why the workspace of `h` is not new; none: it is new, and a move can fill it.
pub fn not_new(h: &Http) -> Result<Option<String>> {
    let ws = h.load()?;
    let d = &h.dir;
    let why = if d.join(MARK).exists() {
        "another workspace was moved here already"
    } else if !ws.agents.is_empty() {
        "it has an agent"
    } else if !ws.tabs.is_empty() || has_file(&d.join("apps")) {
        "it has an application"
    } else if has_file(&d.join("memory"))
        || has_file(&d.join("agents"))
        || has_line(&d.join("brief.md"))
        || has_line(&d.join("log.md"))
    {
        "it has a note"
    } else if has_line(&d.join(crate::asks::FILE)) {
        "it has a conversation"
    } else if has_line(&d.join(crate::claims::FILE)) {
        "it has a claim"
    } else if has_file(&d.join("boards")) {
        "it has a board"
    } else {
        return Ok(None);
    };
    Ok(Some(why.to_string()))
}

/// What the hosted workspace keeps of the move that filled it; none: no move filled it.
pub fn moved(dir: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(dir.join(MARK)).ok()?).ok()
}

/// The path of one file of a bundle, checked: inside the workspace, in a part that moves.
fn checked(path: &str) -> Result<PathBuf, No> {
    let no = |why: &str| {
        No::new(
            StatusCode::BAD_REQUEST,
            "bad_path",
            format!("The bundle is refused: the path {path:?} {why}. Nothing was written."),
        )
    };
    if path.is_empty() || path.len() > 1024 || path.contains(['\\', '\0']) {
        return Err(no("is no path of a workspace"));
    }
    if path.starts_with('/') || Path::new(path).is_absolute() {
        return Err(no("is absolute"));
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == "..")
        || !Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(no("leaves the workspace"));
    }
    if !crate::copies::PARTS.contains(&parts[0]) {
        return Err(no("is in no part of a workspace"));
    }
    if stays(&parts) {
        return Err(no("names a part that stays on the computer"));
    }
    // a file is one of the parts itself, or it is inside a part that is a folder
    let part_is_file = parts[0].contains('.') && parts[0] != ".dolton-agent";
    if part_is_file != (parts.len() == 1) {
        return Err(no("is in no part of a workspace"));
    }
    Ok(parts.iter().collect())
}

/// True when `dir/path`, or a folder on the way to it, is a link.
fn through_link(dir: &Path, path: &Path) -> bool {
    let mut at = dir.to_path_buf();
    for part in path.components() {
        at.push(part);
        if std::fs::symlink_metadata(&at).is_ok_and(|k| k.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

/// The names of a person in the records of a workspace: `old` becomes `new`.
fn rename_person(v: &mut Value, old: &str, new: &str) {
    match v {
        Value::Array(list) => list.iter_mut().for_each(|x| rename_person(x, old, new)),
        Value::Object(map) => {
            let is_person = map.get("kind").is_some_and(|k| k == "person");
            // `by` beside a kind that is no person names an agent
            let by_agent = map.get("by_kind").is_some_and(|k| k != "person");
            for (key, value) in map.iter_mut() {
                let names = matches!(key.as_str(), "author" | "to" | "person")
                    || (key == "by" && !by_agent)
                    || (is_person && matches!(key.as_str(), "name" | "from"));
                if names && value.as_str() == Some(old) {
                    *value = json!(new);
                } else {
                    rename_person(value, old, new);
                }
            }
        }
        _ => {}
    }
}

/// The text of a record file (JSON, or one JSON value on each line) with the person renamed.
fn renamed(path: &str, data: Vec<u8>, old: &str, new: &str) -> Vec<u8> {
    if old == new || old.is_empty() {
        return data;
    }
    let records = path.starts_with(".dolton-agent/") || path.starts_with("boards/");
    let Some(text) = records
        .then(|| String::from_utf8(data.clone()).ok())
        .flatten()
    else {
        return data;
    };
    if path.ends_with(".jsonl") {
        let mut out = String::new();
        for line in text.lines() {
            match serde_json::from_str::<Value>(line) {
                Ok(mut v) => {
                    rename_person(&mut v, old, new);
                    out.push_str(&v.to_string());
                }
                Err(_) => out.push_str(line),
            }
            out.push('\n');
        }
        return out.into_bytes();
    }
    if path.ends_with(".json") {
        if let Ok(mut v) = serde_json::from_str::<Value>(&text) {
            rename_person(&mut v, old, new);
            return v.to_string().into_bytes();
        }
    }
    data
}

/// The file of the workspace after the move: what the computer had, as the workspace of
/// `owner` on this machine. What belongs to the computer leaves it: the command that woke
/// an agent there, and the folders of the repositories.
fn workspace_file(from: &[u8], here: &crate::workspace::Workspace, owner: &str) -> Result<Vec<u8>> {
    let mut v: Value = serde_json::from_slice(from).context("workspace.json of the bundle")?;
    let old = v["person"].as_str().unwrap_or("").to_string();
    let map = v
        .as_object_mut()
        .ok_or_else(|| anyhow!("workspace.json of the bundle is no object"))?;
    // the name of a hosted workspace is the one that its door keeps
    map.insert("name".into(), json!(here.name));
    map.insert("person".into(), json!(owner));
    map.insert("people".into(), serde_json::to_value(&here.people)?);
    map.remove("dir");
    for a in map
        .get_mut("agents")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(a) = a.as_object_mut() {
            a.remove("wake");
            if a.get("person").and_then(Value::as_str) == Some(old.as_str()) {
                a.insert("person".into(), json!(owner));
                a.remove("personName");
            }
        }
    }
    for r in map
        .get_mut("repos")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(r) = r.as_object_mut() {
            r.remove("folder");
        }
    }
    let text = serde_json::to_string_pretty(&v)? + "\n";
    crate::workspace::Workspace::parse(&text, &here.dir).context("workspace.json of the bundle")?;
    Ok(text.into_bytes())
}

/// Where the files of a move wait, beside the folder of the workspace.
fn stage_of(dir: &Path) -> PathBuf {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    dir.with_file_name(format!(".{name}.move-in"))
}

const READY: &str = "ready";

fn write_whole(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

fn move_in(stage: &Path, dir: &Path, at: &Path) -> Result<()> {
    let from = stage.join("files").join(at);
    if from.is_dir() {
        std::fs::create_dir_all(dir.join(at))?;
        for entry in std::fs::read_dir(&from)? {
            move_in(stage, dir, &at.join(entry?.file_name()))?;
        }
        return Ok(());
    }
    // the file of the workspace is the last: a workspace with it is a whole one
    std::fs::rename(&from, dir.join(at)).with_context(|| format!("moving {} in", at.display()))
}

/// Move the files that wait beside `dir` into it. Files that did not all arrive are
/// removed: nothing of them was in the workspace. True when a move was finished.
fn finish(dir: &Path) -> Result<bool> {
    let stage = stage_of(dir);
    if !stage.exists() {
        return Ok(false);
    }
    let done = stage.join(READY).exists();
    if done {
        let files = stage.join("files");
        let mut names: Vec<_> = std::fs::read_dir(&files)?
            .flatten()
            .map(|e| e.file_name())
            .collect();
        names.sort();
        let last = std::ffi::OsString::from(crate::workspace::FILE);
        names.retain(|n| *n != last);
        for name in names {
            move_in(&stage, dir, Path::new(&name))?;
        }
        if files.join(&last).exists() {
            move_in(&stage, dir, Path::new(&last))?;
        }
    }
    std::fs::remove_dir_all(&stage)?;
    Ok(done)
}

/// At the start of the service of a hosted team: a move that the service of before did
/// not finish is finished, and this process starts again by itself after a move.
pub fn at_start(dir: &Path) {
    match finish(dir) {
        Ok(true) => tracing::info!("a move that had stopped was finished"),
        Ok(false) => {}
        Err(e) => tracing::warn!("a move that had stopped could not be finished: {e:#}"),
    }
    STARTS_AGAIN.store(true, Ordering::SeqCst);
}

/// The same program again, in the place of this process: it reads what the files hold now.
fn start_again() {
    std::thread::spawn(|| {
        // the answer of the move leaves first
        std::thread::sleep(std::time::Duration::from_millis(400));
        let mut args = std::env::args_os();
        let Some(program) = std::env::current_exe()
            .ok()
            .or_else(|| args.next().map(Into::into))
        else {
            std::process::exit(75);
        };
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let e = std::process::Command::new(program)
                .args(std::env::args_os().skip(1))
                .exec();
            tracing::error!("the service could not start again after a move: {e}");
        }
        // what starts the service starts it again
        std::process::exit(75);
    });
}

/// The owner `who` of the new hosted workspace of `h` brings the bundle in. The answer:
/// `{move, files, signin: [{id, title}], agents: [name]}`. A bundle of a move that is
/// here already changes nothing and gets the same answer.
pub fn bring_in(h: &Http, who: &Who, bundle: &Value) -> Result<Value, No> {
    let inner = |e: anyhow::Error| {
        No::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "not_written",
            format!(
                "The workspace could not be written: {e:#}. Nothing of it is in the workspace."
            ),
        )
    };
    if crate::hosted::get().is_none() {
        return Err(No::new(
            StatusCode::NOT_FOUND,
            "not_hosted",
            "A move goes to a workspace that Dolton hosts. This workspace is on a computer.",
        ));
    }
    if who.kind != "person" || who.role != "owner" {
        return Err(No::new(
            StatusCode::FORBIDDEN,
            "not_owner",
            "Only an owner of the workspace moves a workspace here.",
        ));
    }
    let bad = |words: &str| No::new(StatusCode::BAD_REQUEST, "bad_bundle", words);
    if bundle["v"] != 1 {
        return Err(bad(
            "This is no bundle of a workspace that this version reads.",
        ));
    }
    let id = bundle["move"].as_str().unwrap_or("");
    check_id(id)?;
    let _guard = h.trash.lock.lock().unwrap();
    finish(&h.dir).map_err(inner)?;
    if let Some(kept) = moved(&h.dir) {
        if kept["move"] == id {
            return Ok(kept);
        }
    }
    if let Some(why) = not_new(h).map_err(inner)? {
        return Err(No::new(
            StatusCode::CONFLICT,
            "not_new",
            format!("This workspace is not new: {why}. A move never writes over work. Nothing was written."),
        ));
    }
    let here = h.load().map_err(inner)?;
    let list = bundle["files"]
        .as_array()
        .ok_or_else(|| bad("The bundle holds no list of files."))?;
    let old = bundle["person"].as_str().unwrap_or("");
    let mut seen = HashSet::new();
    let mut files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut total = 0u64;
    let mut sizes: Vec<(u64, String)> = Vec::new();
    for f in list {
        let path = f["path"].as_str().unwrap_or("");
        let at = checked(path)?;
        if !f["link"].is_null() {
            return Err(No::new(
                StatusCode::BAD_REQUEST,
                "bad_path",
                format!("The bundle is refused: {path:?} is a link. A bundle holds files only. Nothing was written."),
            ));
        }
        if through_link(&h.dir, &at) {
            return Err(No::new(
                StatusCode::BAD_REQUEST,
                "bad_path",
                format!("The bundle is refused: the path {path:?} goes through a link. Nothing was written."),
            ));
        }
        // A new workspace has none of these files. One that is there, also an empty one,
        // is the person's: a move never writes over it.
        if at != Path::new(crate::workspace::FILE)
            && std::fs::symlink_metadata(h.dir.join(&at)).is_ok()
        {
            return Err(No::new(
                StatusCode::CONFLICT,
                "not_new",
                format!("This workspace is not new: it has {path:?} already. A move never writes over work. Nothing was written."),
            ));
        }
        if !seen.insert(at.clone()) {
            return Err(bad(&format!("The bundle holds {path:?} twice.")));
        }
        let data = f["data"]
            .as_str()
            .and_then(|d| B64.decode(d).ok())
            .ok_or_else(|| bad(&format!("The file {path:?} of the bundle cannot be read.")))?;
        total += data.len() as u64;
        sizes.push((data.len() as u64, path.to_string()));
        files.push((at, renamed(path, data, old, &who.name)));
    }
    if total > FILES_MOST {
        sizes.sort_by(|a, b| b.0.cmp(&a.0));
        sizes.truncate(3);
        return Err(too_large(total, &sizes));
    }
    // a file can not also be a folder of another file
    for (at, _) in &files {
        if at.ancestors().skip(1).any(|a| seen.contains(a)) {
            return Err(bad(&format!(
                "The bundle holds {:?} as a file and as a folder.",
                at.display()
            )));
        }
    }
    let file = Path::new(crate::workspace::FILE);
    let Some(own) = files.iter_mut().find(|(at, _)| at == file) else {
        return Err(bad(
            "The bundle holds no workspace.json: it is no workspace.",
        ));
    };
    own.1 = workspace_file(&own.1, &here, &who.name)
        .map_err(|e| bad(&format!("The bundle is refused: {e:#}.")))?;
    let ws = crate::workspace::Workspace::parse(&String::from_utf8_lossy(&own.1), &h.dir)
        .map_err(inner)?;
    // the mark of the move is among the files: a workspace that has it has all of them
    let signin: Vec<Value> = ws
        .tabs
        .iter()
        .filter(|t| crate::applications::kind_of(t) == Some(crate::applications::Kind::Mcp))
        .map(|t| json!({"id": t.id, "title": t.title, "address": crate::applications::address_of(t)}))
        .collect();
    let mut mark = json!({
        "move": id, "at": crate::claims::now_ms(), "by": who.name,
        "from": {"name": bundle["name"], "person": old},
        "files": files.len(), "signin": signin,
    });
    files.push((PathBuf::from(MARK), mark.to_string().into_bytes()));

    let stage = stage_of(&h.dir);
    let write = || -> Result<()> {
        if stage.exists() {
            std::fs::remove_dir_all(&stage)?;
        }
        for (at, data) in &files {
            write_whole(&stage.join("files").join(at), data)?;
        }
        write_whole(&stage.join(READY), b"")?;
        Ok(())
    };
    if let Err(e) = write() {
        let _ = std::fs::remove_dir_all(&stage);
        return Err(inner(e));
    }
    finish(&h.dir).map_err(inner)?;
    // An agent is an agent of a hosted workspace from its first call. A program that was
    // put into the workspace on the computer and never called leaves the list, by the
    // rule of each start of the service: it comes in with its first call through the door.
    crate::service::forget_never_connected(&h.dir).map_err(inner)?;
    let agents: Vec<String> = h
        .load()
        .map_err(inner)?
        .agents
        .iter()
        .filter(|a| !a.is_gone())
        .map(|a| a.name.clone())
        .collect();
    mark["agents"] = json!(agents);
    write_whole(&h.dir.join(MARK), mark.to_string().as_bytes()).map_err(inner)?;
    tracing::info!(files = files.len(), by = %who.name, "a workspace was moved here");
    if STARTS_AGAIN.load(Ordering::SeqCst) {
        start_again();
    }
    Ok(mark)
}

// ------------------------------------------------------------------ the addresses

type Pass = Option<axum::extract::Extension<Who>>;

async fn off_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, No> {
    tokio::task::spawn_blocking(f).await.map_err(|e| {
        No::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "stopped",
            format!("the request stopped: {e}"),
        )
    })
}

/// `GET /api/move`: whether this hosted workspace can take a move, for its owner's app:
/// `{new, why, owner, moved}`.
async fn get_state(State(h): State<Http>, pass: Pass) -> Response {
    if crate::hosted::get().is_none() {
        return No::new(
            StatusCode::NOT_FOUND,
            "not_hosted",
            "A move goes to a workspace that Dolton hosts. This workspace is on a computer.",
        )
        .answer();
    }
    let owner = pass
        .as_ref()
        .is_some_and(|w| w.0.kind == "person" && w.0.role == "owner");
    let run = off_thread(move || -> Result<Value> {
        {
            let _guard = h.trash.lock.lock().unwrap();
            finish(&h.dir)?;
        }
        let why = not_new(&h)?;
        Ok(json!({
            "new": why.is_none(), "why": why, "owner": owner,
            "moved": moved(&h.dir).map(|m| m["move"].clone()),
        }))
    })
    .await;
    match run {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => No::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "not_read",
            format!("{e:#}"),
        )
        .answer(),
        Err(no) => no.answer(),
    }
}

/// `POST /api/move`: the owner of a new hosted workspace brings a bundle in.
async fn post_move(State(h): State<Http>, pass: Pass, req: Request) -> Response {
    // who asks is checked before a byte of the bundle is read
    let who = pass.map(|w| w.0);
    let early = if crate::hosted::get().is_none() {
        Some(No::new(
            StatusCode::NOT_FOUND,
            "not_hosted",
            "A move goes to a workspace that Dolton hosts. This workspace is on a computer.",
        ))
    } else if !who
        .as_ref()
        .is_some_and(|w| w.kind == "person" && w.role == "owner")
    {
        Some(No::new(
            StatusCode::FORBIDDEN,
            "not_owner",
            "Only an owner of the workspace moves a workspace here.",
        ))
    } else {
        None
    };
    if let Some(no) = early {
        return crate::guard::after_body(req, no.answer()).await;
    }
    let large = || {
        No::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            format!(
                "The workspace is too large for a move: a move takes at most {} MB of files. Nothing was written.",
                FILES_MOST >> 20
            ),
        )
    };
    let said = req
        .headers()
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if said.is_some_and(|n| n > BODY_MOST) {
        return crate::guard::after_body(req, large().answer()).await;
    }
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), BODY_MOST).await else {
        return large().answer();
    };
    let who = who.expect("checked above");
    let run = off_thread(move || {
        let bundle: Value = serde_json::from_slice(&bytes).map_err(|_| {
            No::new(
                StatusCode::BAD_REQUEST,
                "bad_bundle",
                "This is no bundle of a workspace: it is not JSON.",
            )
        })?;
        drop(bytes);
        bring_in(&h, &who, &bundle)
    })
    .await;
    match run {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(no)) | Err(no) => no.answer(),
    }
}

/// `GET /api/move/bundle?move=<id>`: the bundle of the workspace on this computer, for the
/// person's app. A hosted workspace gives none: a move goes one way.
async fn get_bundle(
    State(h): State<Http>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    if crate::hosted::get().is_some() {
        return No::new(
            StatusCode::NOT_FOUND,
            "hosted",
            "A hosted workspace gives no bundle: a move goes from a computer to Dolton.",
        )
        .answer();
    }
    let id = q.get("move").cloned().unwrap_or_default();
    match off_thread(move || pack(&h.dir, &id)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(no)) | Err(no) => no.answer(),
    }
}

/// The addresses of the move, beside the other addresses of the service.
pub fn routes() -> Router<Http> {
    Router::new()
        .route(
            "/api/move",
            get(get_state)
                .post(post_move)
                .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/api/move/bundle", get(get_bundle))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("lakeside");
        for (file, text) in files {
            let path = d.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        (tmp, d)
    }

    const ID: &str = "00000000000000000000000000000000000000000000000000000000000000aa";

    #[test]
    fn a_bundle_holds_the_parts_of_a_workspace_and_nothing_of_the_computer() {
        let (_tmp, d) = folder(&[
            (
                "workspace.json",
                r#"{"name": "Lakeside Bikes", "person": "zoe", "agents": []}"#,
            ),
            ("brief.md", "# We repair bikes"),
            ("memory/MEMORY.md", "the notes of the team"),
            ("agents/codex/memory/MEMORY.md", "the notes of one agent"),
            ("boards/b1.json", "{}"),
            ("apps/t1/page/index.html", "<h1>Repairs</h1>"),
            ("apps/t1/share.json", r#"{"id": "s1"}"#),
            ("apps/t1/devices.json", "{}"),
            ("apps/t1/page/node_modules/x/index.js", "a package"),
            ("connectors/key", "the key of the sign-ins"),
            ("connectors/t2.zoe.sealed", "a sealed sign-in"),
            (".dolton-agent/claims.jsonl", "{}"),
            (".dolton-agent/asks.jsonl", "{}"),
            (".dolton-agent/cards.json", "{}"),
            (".dolton-agent/service.json", "{}"),
            (".dolton-agent/service.log", "a line"),
            (".dolton-agent/person.sha256", "a hash"),
            (".dolton-agent/page-port", "7790"),
            (".dolton-agent/apps.key", "a key"),
            (".dolton-agent/app-pass.pk8", "a key"),
            (".dolton-agent/own-model/tasks.jsonl", "{}"),
            (".dolton-agent/own-model.json", "{}"),
            (".dolton-agent/copies/2026-11-18/workspace.json", "{}"),
            ("my own work/report.txt", "not of Dolton"),
            (".git/config", "a repository of the person"),
        ]);
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", d.join("memory/hosts")).unwrap();
        let b = pack(&d, ID).unwrap();
        let mut paths: Vec<&str> = b["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap())
            .collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                ".dolton-agent/asks.jsonl",
                ".dolton-agent/cards.json",
                ".dolton-agent/claims.jsonl",
                "agents/codex/memory/MEMORY.md",
                "apps/t1/page/index.html",
                "boards/b1.json",
                "brief.md",
                "memory/MEMORY.md",
                "workspace.json",
            ]
        );
        assert_eq!(
            (b["name"].as_str(), b["person"].as_str()),
            (Some("Lakeside Bikes"), Some("zoe"))
        );
        #[cfg(unix)]
        assert_eq!(b["links"], json!(["memory/hosts"]));
        // each path that `pack` gives is one that `bring_in` takes
        for p in paths {
            checked(p).unwrap();
        }
    }

    /// A part that `copies` adds later is moved, or it is named here as a part that stays:
    /// it is never left out by chance.
    #[test]
    fn each_part_of_a_workspace_moves_or_is_named_as_staying() {
        for part in crate::copies::PARTS {
            let path = if part.contains('.') && part != ".dolton-agent" {
                part.to_string()
            } else {
                format!("{part}/a file")
            };
            assert_eq!(checked(&path).is_ok(), !NOT_MOVED.contains(&part), "{part}");
        }
        assert_eq!(NOT_MOVED, ["connectors"]);
    }

    #[test]
    fn a_path_that_leaves_the_workspace_or_names_what_stays_is_refused() {
        for path in [
            "",
            "/etc/passwd",
            "../outside.md",
            "memory/../../outside.md",
            "memory/./x.md",
            "memory//x.md",
            "memory\\x.md",
            "memory",
            "workspace.json/x",
            "my own work/report.txt",
            "connectors/key",
            "connectors/t2.zoe.sealed",
            ".dolton-agent/service.json",
            ".dolton-agent/service.log",
            ".dolton-agent/person.sha256",
            ".dolton-agent/page-port",
            ".dolton-agent/apps.key",
            ".dolton-agent/app-pass.pk8",
            ".dolton-agent/own-model/tasks.jsonl",
            ".dolton-agent/moved.json",
            ".dolton-agent/copies/2026-11-18/workspace.json",
            "apps/t1/share.json",
            "apps/t1/devices.json",
            "apps/t1/page/.git/config",
        ] {
            let no = checked(path).expect_err(path);
            assert_eq!(no.code, "bad_path", "{path}");
        }
        assert!(checked("/etc/passwd")
            .unwrap_err()
            .words
            .contains("is absolute"));
        assert!(checked("memory/../../x")
            .unwrap_err()
            .words
            .contains("leaves the workspace"));
        for path in [
            "workspace.json",
            "memory/MEMORY.md",
            ".dolton-agent/asks.jsonl",
            "apps/t1/page/share.json",
        ] {
            checked(path).unwrap();
        }
    }

    #[test]
    fn a_workspace_that_is_too_large_is_refused_with_its_largest_files() {
        let (_tmp, d) = folder(&[(
            "workspace.json",
            r#"{"name": "Lakeside Bikes", "person": "zoe"}"#,
        )]);
        let big = std::fs::File::create(d.join("memory").tap_dir().join("film.bin")).unwrap();
        big.set_len(FILES_MOST + 1).unwrap();
        let no = pack(&d, ID).unwrap_err();
        assert_eq!(
            (no.status, no.code),
            (StatusCode::PAYLOAD_TOO_LARGE, "too_large")
        );
        assert!(
            no.words.contains("at most 45 MB") && no.words.contains("memory/film.bin"),
            "{}",
            no.words
        );
    }

    trait TapDir {
        fn tap_dir(self) -> PathBuf;
    }
    impl TapDir for PathBuf {
        fn tap_dir(self) -> PathBuf {
            std::fs::create_dir_all(&self).unwrap();
            self
        }
    }

    #[test]
    fn the_person_of_the_computer_becomes_the_owner_in_the_records() {
        let asks = "{\"op\":\"open\",\"id\":\"ws#1\",\"author\":\"codex\",\"to\":\"zoe\",\"body\":\"zoe, is the price final?\"}\n{\"op\":\"reply\",\"thread\":\"ws#1\",\"author\":\"zoe\",\"body\":\"yes\"}\n{\"op\":\"status\",\"thread\":\"ws#1\",\"status\":\"resolved\",\"by\":\"zoe\"}\n";
        let out = String::from_utf8(renamed(
            ".dolton-agent/asks.jsonl",
            asks.into(),
            "zoe",
            "owner-spare-1",
        ))
        .unwrap();
        let lines: Vec<Value> = out
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["to"], "owner-spare-1");
        assert_eq!(lines[0]["author"], "codex");
        assert_eq!(
            lines[0]["body"], "zoe, is the price final?",
            "the words of a message stay"
        );
        assert_eq!(lines[1]["author"], "owner-spare-1");
        assert_eq!(lines[2]["by"], "owner-spare-1");
        let claim = r#"{"id":"c1","by":"zoe","by_kind":"person","says":"zoe owns it"}"#;
        let out = String::from_utf8(renamed(
            ".dolton-agent/claims.jsonl",
            claim.into(),
            "zoe",
            "ana",
        ))
        .unwrap();
        assert!(
            out.contains(r#""by":"ana""#) && out.contains("zoe owns it"),
            "{out}"
        );
        // a note is the words of the team: it is not changed
        assert_eq!(
            renamed("memory/MEMORY.md", b"zoe".to_vec(), "zoe", "ana"),
            b"zoe"
        );
    }

    #[test]
    fn the_file_of_the_workspace_keeps_the_team_and_drops_what_is_of_the_computer() {
        let (_tmp, d) = folder(&[(
            "workspace.json",
            r#"{"name": "A new team", "person": "owner-spare-1", "people": [{"id": "eli", "name": "Eli"}]}"#,
        )]);
        let here = crate::workspace::Workspace::load(&d).unwrap();
        let from = json!({
            "name": "Lakeside Bikes", "person": "zoe",
            "agents": [
                {"name": "codex", "role": "Codex", "person": "zoe", "started": "2026-11-18T10:00:00Z",
                 "wake": {"command": "codex exec wake"}, "session": "s1"},
                {"name": "cursor", "role": "Cursor"}],
            "tabs": [{"id": "t1", "title": "Linear", "connector": "https://mcp.linear.app/mcp"}],
            "repos": [{"id": "r1", "name": "zoe/bikes", "url": "https://github.com/zoe/bikes", "folder": "/home/zoe/bikes"}],
        });
        let text = workspace_file(from.to_string().as_bytes(), &here, "owner-spare-1").unwrap();
        let v: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(
            (v["name"].as_str(), v["person"].as_str()),
            (Some("A new team"), Some("owner-spare-1"))
        );
        assert_eq!(v["people"][0]["id"], "eli");
        assert_eq!(v["agents"][0]["person"], "owner-spare-1");
        assert!(v["agents"][0]["wake"].is_null(), "{v}");
        assert_eq!(v["agents"][0]["started"], "2026-11-18T10:00:00Z");
        assert!(v["repos"][0]["folder"].is_null(), "{v}");
        assert_eq!(v["tabs"][0]["connector"], "https://mcp.linear.app/mcp");
        // a file that is no workspace is refused
        assert!(workspace_file(
            br#"{"agents": [{"name": "Not A Name", "started": "2026-11-18T10:00:00Z"}]}"#,
            &here,
            "ana"
        )
        .is_err());
        assert!(workspace_file(b"[]", &here, "ana").is_err());
    }

    #[test]
    fn files_that_did_not_all_arrive_are_removed_and_files_that_did_are_moved_in() {
        let (_tmp, d) = folder(&[(
            "workspace.json",
            r#"{"name": "A new team", "person": "ana"}"#,
        )]);
        let stage = stage_of(&d);
        write_whole(&stage.join("files/memory/MEMORY.md"), b"half").unwrap();
        assert!(!finish(&d).unwrap());
        assert!(!stage.exists() && !d.join("memory").exists());
        write_whole(&stage.join("files/memory/MEMORY.md"), b"the notes").unwrap();
        write_whole(&stage.join("files/workspace.json"), br#"{"name": "A new team", "person": "ana", "agents": [{"name": "codex", "role": ""}]}"#).unwrap();
        write_whole(&stage.join(READY), b"").unwrap();
        assert!(finish(&d).unwrap());
        assert!(!stage.exists());
        assert_eq!(
            std::fs::read_to_string(d.join("memory/MEMORY.md")).unwrap(),
            "the notes"
        );
        assert_eq!(
            crate::workspace::Workspace::load(&d).unwrap().agents.len(),
            1
        );
        assert!(!finish(&d).unwrap());
    }
}
