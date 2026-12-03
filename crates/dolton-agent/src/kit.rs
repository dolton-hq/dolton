//! The kit of the applications, the applications that come with Dolton, and the install
//! of an application (3 Dec 2026).
//!
//! **The kit** is the look and the parts that the page of an application uses
//! (`kit/kit.css`, `kit/kit.js`) and a guide for the agent that writes the page
//! (`kit/guide.md`). The workspace serves it at the address of each page, under `kit/`,
//! so a page that an agent makes looks as the other applications and needs almost no
//! code. A page is free to use nothing of it: an application that was built in another
//! place lives in the workspace as it is.
//!
//! **An application as a folder** has a file `dolton-app.json` (`{"dolton_application": 1,
//! "title", "description"}`) and its page in `page/` (`index.html` first). It holds no
//! records: an install gives the page, and the data are the team's own.
//!
//! **The install** makes a new application of the workspace from such a folder: one that
//! comes with Dolton (`starter`, `deals`, `customers`), one of a repository on GitHub, or
//! one that the command line read from a folder of the computer. The page of an
//! application from outside is the script of a stranger: it reads and writes nothing of
//! the team until a person allows it (`inapp::allow_copy`), as a copy from another
//! workspace.

use crate::http::Http;
use crate::workspace::Tab;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

/// The files of the kit, as a page asks for them under `kit/`.
const KIT: &[(&str, &str)] = &[
    ("kit.css", include_str!("kit/kit.css")),
    ("kit.js", include_str!("kit/kit.js")),
    ("guide.md", include_str!("kit/guide.md")),
];

/// One file of the kit.
pub fn file(path: &str) -> Option<&'static str> {
    KIT.iter()
        .find(|(name, _)| *name == path)
        .map(|(_, text)| *text)
}

/// The names of the files of the kit.
pub fn files() -> Vec<&'static str> {
    KIT.iter().map(|(name, _)| *name).collect()
}

/// The applications that come with Dolton: the name, `dolton-app.json`, the page.
const BUILT_IN: &[(&str, &str, &str)] = &[
    (
        "starter",
        include_str!("kit/apps/starter/dolton-app.json"),
        include_str!("kit/apps/starter/page/index.html"),
    ),
    (
        "deals",
        include_str!("kit/apps/deals/dolton-app.json"),
        include_str!("kit/apps/deals/page/index.html"),
    ),
    (
        "customers",
        include_str!("kit/apps/customers/dolton-app.json"),
        include_str!("kit/apps/customers/page/index.html"),
    ),
];

/// The start of a new application (`dolton create`).
pub const STARTER: &str = "starter";

/// The applications that come with Dolton and that a person installs by name, each with
/// what it is.
pub fn names() -> Vec<(&'static str, String)> {
    BUILT_IN
        .iter()
        .filter(|(name, _, _)| *name != STARTER)
        .map(|(name, about, _)| {
            let v: Value = serde_json::from_str(about).unwrap_or_default();
            (*name, v["description"].as_str().unwrap_or("").to_string())
        })
        .collect()
}

/// An application before it is installed: its name, its page, and where it came from.
pub struct Bundle {
    pub title: String,
    pub description: String,
    /// The files of the page, each with its path below `page/`.
    pub files: Vec<(String, Vec<u8>)>,
    /// Where it came from; empty for one that comes with Dolton.
    pub from: String,
}

/// The most that an application from outside holds, packed and unpacked.
const PACKED_MOST: u64 = 32 << 20;
const UNPACKED_MOST: u64 = 64 << 20;

fn about(text: &str) -> Result<(String, String)> {
    let v: Value = serde_json::from_str(text).map_err(|_| anyhow!("dolton-app.json is no JSON"))?;
    if v["dolton_application"] != 1 {
        bail!("dolton-app.json does not say \"dolton_application\": 1");
    }
    let word = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
    Ok((word("title"), word("description")))
}

/// An application that comes with Dolton, by its name.
pub fn built_in(name: &str) -> Option<Bundle> {
    let (_, manifest, page) = BUILT_IN.iter().find(|(n, _, _)| *n == name)?;
    let (title, description) = about(manifest).ok()?;
    Some(Bundle {
        title,
        description,
        files: vec![("index.html".to_string(), page.as_bytes().to_vec())],
        from: String::new(),
    })
}

/// The files of a folder, as the command line sends them (`{"path", "base64"}` each,
/// with `dolton-app.json` and `page/…`), become an application.
pub fn from_files(files: &[(String, Vec<u8>)], from: &str) -> Result<Bundle> {
    let manifest = files
        .iter()
        .find(|(p, _)| p == "dolton-app.json")
        .ok_or_else(|| {
            anyhow!("{from} is no application for Dolton: it has no file dolton-app.json")
        })?;
    let (title, description) = about(&String::from_utf8_lossy(&manifest.1))?;
    let page: Vec<(String, Vec<u8>)> = files
        .iter()
        .filter_map(|(p, b)| Some((p.strip_prefix("page/")?.to_string(), b.clone())))
        // no hidden file (a tool of the computer may leave one beside each file)
        .filter(|(p, _)| !p.is_empty() && !p.split('/').any(|part| part.starts_with('.')))
        .collect();
    if !page.iter().any(|(p, _)| p == "index.html") {
        bail!("{from} has no page: the file page/index.html is not there");
    }
    Ok(Bundle {
        title,
        description,
        files: page,
        from: from.to_string(),
    })
}

/// The parts of an address of GitHub: the owner, the repository, the branch or tag (empty:
/// the default one), and the folder inside (empty: the root).
/// `https://github.com/owner/repo` and `https://github.com/owner/repo/tree/<ref>/<folder>`.
pub fn github(address: &str) -> Option<(String, String, String, String)> {
    let rest = address
        .trim()
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")?;
    let ok = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    let mut parts = rest.split('/');
    let owner = parts.next()?.to_string();
    let repo = parts.next()?.trim_end_matches(".git").to_string();
    if !ok(&owner) || !ok(&repo) {
        return None;
    }
    let (at, folder) = match parts.next() {
        None => (String::new(), String::new()),
        Some("tree") => {
            let at = parts.next()?.to_string();
            let folder: Vec<&str> = parts.collect();
            if !ok(&at) || folder.iter().any(|p| !ok(p)) {
                return None;
            }
            (at, folder.join("/"))
        }
        Some(_) => return None,
    };
    Some((owner, repo, at, folder))
}

/// The files of a packed folder (`.tar.gz`), each with its path: regular files only.
fn unpack(packed: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(packed)
        .take(UNPACKED_MOST + 1)
        .read_to_end(&mut tar)
        .map_err(|_| anyhow!("the download is no packed folder"))?;
    if tar.len() as u64 > UNPACKED_MOST {
        bail!("the repository is larger than {} MB", UNPACKED_MOST >> 20);
    }
    let text = |b: &[u8]| {
        String::from_utf8_lossy(b)
            .trim_end_matches('\0')
            .trim()
            .to_string()
    };
    let mut out = Vec::new();
    let mut at = 0;
    // a long name of the next file, from a header before it
    let mut long: Option<String> = None;
    while at + 512 <= tar.len() {
        let head = &tar[at..at + 512];
        if head.iter().all(|b| *b == 0) {
            break;
        }
        let size = usize::from_str_radix(&text(&head[124..136]), 8).unwrap_or(0);
        let kind = head[156];
        let body = tar
            .get(at + 512..at + 512 + size)
            .ok_or_else(|| anyhow!("the packed folder is cut short"))?;
        let name = {
            let (name, prefix) = (text(&head[0..100]), text(&head[345..500]));
            if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            }
        };
        match kind {
            // the name of the next file, when it is too long for a header
            b'L' => long = Some(text(body)),
            b'x' => {
                long = String::from_utf8_lossy(body).lines().find_map(|l| {
                    l.split_once(' ')
                        .and_then(|(_, pair)| pair.strip_prefix("path="))
                        .map(str::to_string)
                })
            }
            b'0' | 0 => out.push((long.take().unwrap_or(name), body.to_vec())),
            _ => long = None,
        }
        at += 512 + size.div_ceil(512) * 512;
    }
    Ok(out)
}

/// An application of a repository on GitHub. Only GitHub is asked: the address is made
/// from the names in `address`, so an agent cannot send the workspace to another place.
/// `DOLTON_GITHUB` names another place for the download (a test).
pub fn from_github(address: &str) -> Result<Bundle> {
    let (owner, repo, at, folder) = github(address).ok_or_else(|| {
        anyhow!("give the address of a repository on GitHub, as https://github.com/owner/name (or .../tree/<branch>/<folder>)")
    })?;
    let base = std::env::var("DOLTON_GITHUB")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "https://codeload.github.com".into());
    let url = format!(
        "{}/{owner}/{repo}/tar.gz/{}",
        base.trim_end_matches('/'),
        if at.is_empty() { "HEAD" } else { &at }
    );
    let answer = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout(Duration::from_secs(120))
        .build()
        .get(&url)
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(404, _) => anyhow!(
                "GitHub has no public repository {owner}/{repo}{}",
                if at.is_empty() {
                    String::new()
                } else {
                    format!(" with the branch or tag {at}")
                }
            ),
            e => anyhow!("the download from GitHub failed: {e}"),
        })?;
    let mut packed = Vec::new();
    answer
        .into_reader()
        .take(PACKED_MOST + 1)
        .read_to_end(&mut packed)
        .context("the download from GitHub stopped")?;
    if packed.len() as u64 > PACKED_MOST {
        bail!("the repository is larger than {} MB", PACKED_MOST >> 20);
    }
    // each path starts with one folder for the repository; then the folder that was asked
    let inside = if folder.is_empty() {
        String::new()
    } else {
        format!("{folder}/")
    };
    let files: Vec<(String, Vec<u8>)> = unpack(&packed)?
        .into_iter()
        .filter_map(|(path, bytes)| {
            let rest = path.split_once('/')?.1;
            Some((rest.strip_prefix(inside.as_str())?.to_string(), bytes))
        })
        .collect();
    let from = format!(
        "github.com/{owner}/{repo}{}",
        if folder.is_empty() {
            String::new()
        } else {
            format!("/{folder}")
        }
    );
    from_files(&files, &from)
}

/// An application by what a person or an agent names: one that comes with Dolton, or the
/// address of a repository on GitHub.
pub fn named(source: &str) -> Result<Bundle> {
    let source = source.trim();
    if let Some(b) = built_in(source).filter(|_| source != STARTER) {
        return Ok(b);
    }
    if source.starts_with("https://") {
        return from_github(source);
    }
    bail!(
        "{source:?} is no application that comes with Dolton ({}), and no address of a repository on GitHub (https://github.com/owner/name)",
        names().iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
    )
}

fn text_file(path: &str) -> bool {
    [".html", ".css", ".js", ".json", ".md", ".txt", ".svg"]
        .iter()
        .any(|end| path.ends_with(end))
}

/// A new application of the workspace from `bundle`. `title`: its name here; empty: its
/// own name. `by_agent`: the agent that installed it with the tool `setup`; empty: a
/// person did. `allowed_by`: the person who allowed the page of an application from
/// outside at the install; none: its page waits for the yes of a person.
pub fn install(
    h: &Http,
    bundle: Bundle,
    title: &str,
    by_agent: &str,
    allowed_by: Option<&str>,
) -> Result<Tab> {
    let title = match title.trim() {
        "" => bundle.title.as_str(),
        t => t,
    };
    if bundle.files.len() > crate::inapp::FILES_MOST_PAGE {
        bail!(
            "the page of an application holds {} files at most",
            crate::inapp::FILES_MOST_PAGE
        );
    }
    let made = crate::applications::make(h, title, by_agent)?;
    let shown = made
        .title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    let by = if by_agent.is_empty() {
        h.load().map(|ws| ws.person()).unwrap_or_default()
    } else {
        by_agent.to_string()
    };
    let put = || -> Result<()> {
        for (path, bytes) in &bundle.files {
            // the name that the person gave is the name on the page
            let bytes = match std::str::from_utf8(bytes) {
                Ok(text) if text_file(path) => text.replace("{{title}}", &shown).into_bytes(),
                _ => bytes.clone(),
            };
            crate::inapp::set_file_by(h, &made.id, "page", path, Some(&bytes), &by)?;
        }
        if !bundle.from.is_empty() {
            crate::inapp::note_origin(
                h,
                &made.id,
                &json!({
                    "from": bundle.from, "installed": true,
                    "allowed": allowed_by.is_some(), "allowed_by": allowed_by.unwrap_or(""),
                    "at": dolton_core::collab::now_rfc3339(),
                }),
            )?;
        }
        Ok(())
    };
    if let Err(e) = put() {
        // nothing half stays: the new application goes
        let _ = h.remove_tab(&made.id);
        crate::inapp::set_aside(h, &made.id);
        return Err(e);
    }
    Ok(made)
}

/// What an agent is told after it wrote a file of a page that does not follow the kit:
/// advice, and no refusal (a page that was built in another place stays as it is).
pub fn advice(path: &str, text: &str) -> Option<String> {
    let page = path.ends_with(".html");
    if !page && !path.ends_with(".css") {
        return None;
    }
    let mut found = Vec::new();
    if page && path == "index.html" && !text.contains("kit/kit.css") {
        found.push("it does not link the kit (kit/kit.css and kit/kit.js)");
    }
    // a colour of the page's own: #1a2b3c, rgb(…), hsl(…)
    let bytes = text.as_bytes();
    let hex = bytes
        .windows(7)
        .any(|w| w[0] == b'#' && w[1..].iter().all(u8::is_ascii_hexdigit));
    if hex || text.contains("rgb(") || text.contains("rgba(") || text.contains("hsl(") {
        found.push("it writes colours of its own (use the tokens of the kit, as var(--ink) and var(--line))");
    }
    if text.contains("font-family") {
        found.push("it sets a font of its own");
    }
    if found.is_empty() {
        return None;
    }
    Some(format!(
        " This file does not follow the kit of Dolton: {}. With the kit the page looks as the other applications of the workspace, in light and in dark: read it first (read_file with part kit and path guide.md).",
        found.join("; ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_of_github_gives_its_parts_and_nothing_else_is_taken() {
        assert_eq!(
            github("https://github.com/acme/open-crm"),
            Some((
                "acme".into(),
                "open-crm".into(),
                String::new(),
                String::new()
            ))
        );
        assert_eq!(
            github("https://github.com/acme/tools.git/"),
            Some(("acme".into(), "tools".into(), String::new(), String::new()))
        );
        assert_eq!(
            github("https://github.com/acme/tools/tree/v2/apps/crm"),
            Some((
                "acme".into(),
                "tools".into(),
                "v2".into(),
                "apps/crm".into()
            ))
        );
        for no in [
            "http://github.com/acme/tools",
            "https://github.com.evil.example/acme/tools",
            "https://example.com/acme/tools",
            "https://github.com/acme",
            "https://github.com/acme/tools/blob/main/x",
            "https://github.com/acme/../tools",
            "https://github.com/acme/tools/tree/main/../../etc",
            "https://github.com/ac me/tools",
        ] {
            assert_eq!(github(no), None, "{no}");
        }
    }

    #[test]
    fn each_application_that_comes_with_dolton_is_whole_and_uses_the_kit() {
        for (name, _, _) in BUILT_IN {
            let b = built_in(name).unwrap_or_else(|| panic!("{name}"));
            assert!(!b.title.is_empty() && !b.description.is_empty(), "{name}");
            let page = String::from_utf8(b.files[0].1.clone()).unwrap();
            assert!(
                page.contains("kit/kit.css")
                    && page.contains("kit/kit.js")
                    && page.contains("{{title}}"),
                "{name}"
            );
            assert_eq!(advice("index.html", &page), None, "{name} follows the kit");
        }
        assert!(
            file("kit.css").is_some() && file("kit.js").is_some() && file("guide.md").is_some()
        );
        assert!(names().iter().all(|(n, _)| *n != STARTER));
        // the kit itself has no question that Dolton cannot answer for a page in a frame
        assert!(file("kit.css")
            .unwrap()
            .contains("(prefers-color-scheme: dark)"));
    }

    #[test]
    fn advice_names_what_does_not_follow_the_kit() {
        let own = "<!doctype html><style>body{color:#112233;font-family:Arial}</style>";
        let said = advice("index.html", own).unwrap();
        assert!(
            said.contains("does not link the kit")
                && said.contains("colours of its own")
                && said.contains("font of its own"),
            "{said}"
        );
        assert_eq!(advice("notes.md", own), None);
        assert_eq!(advice("more.css", ".x{color:var(--ink)}"), None);
    }

    #[test]
    fn a_packed_folder_gives_its_files() {
        // one file "repo-main/page/index.html" with the text "hi", as tar writes it
        let mut head = vec![0u8; 512];
        let name = b"repo-main/page/index.html";
        head[..name.len()].copy_from_slice(name);
        head[124..135].copy_from_slice(b"00000000002");
        head[156] = b'0';
        let mut tar = head;
        let mut body = vec![0u8; 512];
        body[..2].copy_from_slice(b"hi");
        tar.extend(body);
        tar.extend(vec![0u8; 1024]);
        let mut packed = Vec::new();
        {
            let mut gz = flate2::write::GzEncoder::new(&mut packed, flate2::Compression::default());
            std::io::Write::write_all(&mut gz, &tar).unwrap();
        }
        assert_eq!(
            unpack(&packed).unwrap(),
            vec![("repo-main/page/index.html".to_string(), b"hi".to_vec())]
        );
        assert!(unpack(b"no gzip").is_err());
    }
}
