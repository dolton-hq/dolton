//! The recipe of an application that Dolton installs from a repository (13 Dec 2026).
//!
//! A person gives the link of a repository on GitHub (`dolton install <link>`). A recipe
//! says how the application of that repository runs for a team: its image (or its build),
//! its port, the folders that hold its data, its settings, the keys that it needs, how it
//! knows who a person is, and where its tools for agents are.
//!
//! Where a recipe comes from, in this order:
//!
//! 1. The store: the folder `recipes/` of Dolton's own repository. A recipe is there
//!    after it passed the check, so the same repository installs with no agent. The
//!    program holds the store of its release, and reads the newest store from GitHub.
//! 2. The repository itself: its author put a `dolton.recipe.json` at its top.
//! 3. The coding agent of the person, which studies the repository (`crate::study`).
//!
//! A recipe is data and never a program. Dolton starts containers from it with fixed
//! arguments and no shell, and each name, path and address of it is checked here first:
//! a recipe of a stranger cannot name a folder of the computer or a setting of Docker.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The file of a recipe at the top of a repository.
pub const FILE: &str = "dolton.recipe.json";
/// The version of the form that this program reads.
pub const VERSION: u32 = 1;
/// Where the newest store is: `<owner>/<name>.json` under it.
const STORE_AT: &str = "https://raw.githubusercontent.com/dolton-hq/dolton/main/recipes";
/// A test or a team with its own store gives another address in this variable.
const STORE_VAR: &str = "DOLTON_RECIPES";
/// How long the first start of an application may take, when its recipe does not say.
pub const START_SECONDS: u32 = 300;
/// The least time that an application has for its first start, whatever its recipe says.
const START_LEAST: u32 = 120;

/// The store that this program holds: the recipes of its release.
const HELD: &[(&str, &str)] = &[
    (
        "every-app/open-seo",
        include_str!("../../../recipes/every-app/open-seo.json"),
    ),
    (
        "firecrawl/firecrawl",
        include_str!("../../../recipes/firecrawl/firecrawl.json"),
    ),
    (
        "langfuse/langfuse",
        include_str!("../../../recipes/langfuse/langfuse.json"),
    ),
    (
        "librechat-ai/librechat",
        include_str!("../../../recipes/librechat-ai/librechat.json"),
    ),
    (
        "miniflux/v2",
        include_str!("../../../recipes/miniflux/v2.json"),
    ),
    (
        "mintplex-labs/anything-llm",
        include_str!("../../../recipes/mintplex-labs/anything-llm.json"),
    ),
    (
        "open-webui/open-webui",
        include_str!("../../../recipes/open-webui/open-webui.json"),
    ),
    (
        "sissbruecker/linkding",
        include_str!("../../../recipes/sissbruecker/linkding.json"),
    ),
    (
        "siyuan-note/siyuan",
        include_str!("../../../recipes/siyuan-note/siyuan.json"),
    ),
    (
        "tiddlywiki/tiddlywiki5",
        include_str!("../../../recipes/tiddlywiki/tiddlywiki5.json"),
    ),
];

fn slash() -> String {
    "/".into()
}

fn one() -> String {
    "one".into()
}

/// One key that the application needs from the person (a key of a paid service).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Key {
    /// The name of the setting that takes the key.
    pub name: String,
    /// What the key is for, in one sentence for the person.
    #[serde(default)]
    pub what: String,
    /// True: the application does not start without it.
    #[serde(default)]
    pub needed: bool,
    /// True: the key is a token of the application's own API that a person makes in the
    /// page of the application after its start. Dolton keeps it and sends it with the
    /// requests of the agents (`{key:<name>}` in `api`); it is no setting of the container.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub api: bool,
}

/// How the image of the application is built from the repository.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Build {
    /// The Dockerfile, as a path in the repository.
    #[serde(default)]
    pub dockerfile: String,
    /// The folder of the build, as a path in the repository ("." is its top).
    #[serde(default)]
    pub context: String,
    /// The text of the Dockerfile, when the repository has none: the agent that studied
    /// the repository wrote it, and the recipe brings it to each machine that builds.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// The HTTP API of the application, for the agents of the team (`crate::bridge`): the
/// application has no MCP server, and its API answers behind Dolton.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Api {
    /// What an agent that has never seen the API needs: where it is, its main paths with
    /// their methods, the form of a body.
    #[serde(default)]
    pub about: String,
    /// One path that answers a GET with data on a new install: Dolton tries it.
    #[serde(rename = "try")]
    pub try_path: String,
    /// Headers that each request to the API needs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// The value of the `Authorization` header, when the API needs one: with
    /// `{secret:<word>}` for a value that a setting gives the application at its start.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub auth: String,
}

/// A second container that the application needs (a database, a cache).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct With {
    /// Its name: the application reaches it under this host name.
    pub name: String,
    pub image: String,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    #[serde(default)]
    pub data: Vec<String>,
    #[serde(default)]
    pub command: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    pub dolton_recipe: u32,
    /// The repository: `github.com/<owner>/<name>`.
    pub source: String,
    pub title: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub licence: String,
    /// A ready image. Empty: the image is built from the repository (`build`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<Build>,
    /// The words that start the application, when the image's own start is not right.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// The port on which the application answers inside its container.
    pub port: u16,
    /// The folders of the container that hold what must stay after a restart.
    #[serde(default)]
    pub data: Vec<String>,
    /// The settings of the application. A value can hold `{host}` (the host name of the
    /// application for people), `{address}` (its whole address) and `{secret:<word>}` (a
    /// random value that Dolton makes one time for this install and keeps).
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    #[serde(default)]
    pub keys: Vec<Key>,
    /// The path that answers when the application is up.
    #[serde(default = "slash")]
    pub health: String,
    #[serde(default)]
    pub start_seconds: u32,
    /// How the application knows a person. `one`: it has no accounts, each person of the
    /// team is the same user in it. `header`: it takes the person from a header that the
    /// proxy in front of it sets (`person_header`). `own`: it has its own sign-in, and a
    /// person signs in to it again.
    #[serde(default = "one")]
    pub people: String,
    /// With `people` = `header`: the header that carries the mail address of the person.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub person_header: String,
    /// The path of the application's own MCP server. Empty: it has none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tools: String,
    /// Its HTTP API for the agents, when it has no MCP server of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<Api>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub with: Vec<With>,
}

/// `github.com/<owner>/<name>` of a link to a repository on GitHub, in small letters; none
/// for other words. It reads `https://github.com/owner/name`, the same with `.git` or a
/// path behind it, and `github.com/owner/name`.
pub fn source_of(link: &str) -> Option<String> {
    let l = link.trim();
    let rest = l
        .strip_prefix("https://")
        .or_else(|| l.strip_prefix("http://"))
        .unwrap_or(l);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    let rest = rest.strip_prefix("github.com/")?;
    let mut parts = rest.split(['/', '?', '#']);
    let owner = parts.next()?;
    let name = parts.next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    let ok = |w: &str| {
        !w.is_empty()
            && w.len() <= 100
            && !w.starts_with('.')
            && w.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (ok(owner) && ok(name)).then(|| format!("github.com/{owner}/{name}").to_lowercase())
}

/// The name of an application in addresses and in Docker, from the name of its
/// repository: small letters, digits and `-`, a letter first, 30 characters at most.
pub fn name_of(source: &str) -> String {
    let repo = source.rsplit('/').next().unwrap_or(source);
    let mut name = String::new();
    for c in repo.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            name.push(c);
        } else if !name.ends_with('-') && !name.is_empty() {
            name.push('-');
        }
    }
    let name: String = name.trim_matches('-').chars().take(30).collect();
    let name = name.trim_matches('-').to_string();
    if name.is_empty() || !name.starts_with(|c: char| c.is_ascii_lowercase()) {
        format!("app-{name}").trim_matches('-').to_string()
    } else {
        name
    }
}

/// True for a name of an application or of a second container.
pub fn is_name(name: &str) -> bool {
    dolton_core::is_app_name(name)
}

fn is_setting(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// An image of a registry: a name with no space and no option of Docker in it.
fn is_image(image: &str) -> bool {
    !image.is_empty()
        && image.len() <= 300
        && !image.starts_with('-')
        && image
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '/' | ':' | '@'))
}

/// A folder inside a container: a whole path, with no `..`, and not the root.
fn is_folder(path: &str) -> bool {
    path.starts_with('/')
        && path.len() > 1
        && path.len() <= 300
        && !path.split('/').any(|p| p == "..")
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_'))
}

/// A path inside the repository: no start at the root, no `..`.
fn is_inside(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 300
        && !path.starts_with('/')
        && !path.starts_with('-')
        && !path.split('/').any(|p| p == "..")
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_'))
}

fn is_web_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 300
        && !path.contains("//")
        && path.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '?' | '=' | '&')
        })
}

fn is_header(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 60
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn settings_ok(what: &str, settings: &BTreeMap<String, String>) -> Result<()> {
    if settings.len() > 100 {
        bail!("{what} has more than 100 settings");
    }
    for (name, value) in settings {
        if !is_setting(name) {
            bail!("{what}: {name:?} is no name of a setting (letters, digits and _)");
        }
        if value.len() > 2000 || value.contains(['\n', '\r', '\0']) {
            bail!("{what}: the value of {name} is too long or has a line break");
        }
    }
    Ok(())
}

impl Recipe {
    /// A recipe from its text, checked.
    pub fn read(text: &str) -> Result<Recipe> {
        let r: Recipe =
            serde_json::from_str(text).map_err(|e| anyhow!("the recipe is no valid file: {e}"))?;
        r.check()?;
        Ok(r)
    }

    /// Each part of the recipe is of the form that Dolton runs. The error says the part.
    pub fn check(&self) -> Result<()> {
        if self.dolton_recipe != VERSION {
            bail!(
                "the recipe has version {} and this Dolton reads version {VERSION}: run `dolton update`",
                self.dolton_recipe
            );
        }
        if source_of(&self.source).as_deref() != Some(self.source.as_str()) {
            bail!(
                "the source {:?} is not of the form github.com/<owner>/<name>",
                self.source
            );
        }
        let title = self.title.trim();
        if title.is_empty() || title.chars().count() > 60 || title.contains(['\n', '\r']) {
            bail!("the recipe needs a title of 60 characters at most");
        }
        if self.about.chars().count() > 300 || self.licence.chars().count() > 120 {
            bail!(
                "the recipe says too much: `about` has 300 characters at most, and `licence` 120"
            );
        }
        match (&self.build, self.image.is_empty()) {
            (None, true) => bail!("the recipe names no image and no build"),
            (Some(_), false) => bail!("the recipe names an image and a build: one only"),
            (None, false) => {
                if !is_image(&self.image) {
                    bail!("{:?} is no name of an image", self.image);
                }
            }
            (Some(b), true) => {
                if !is_inside(&b.dockerfile) {
                    bail!(
                        "the build needs its Dockerfile as a path in the repository, not {:?}",
                        b.dockerfile
                    );
                }
                if !(b.context == "." || is_inside(&b.context)) {
                    bail!(
                        "the build needs its folder as a path in the repository, not {:?}",
                        b.context
                    );
                }
                if b.text.len() > 64 * 1024 {
                    bail!("the Dockerfile of the recipe is longer than 64 KB");
                }
            }
        }
        if self.port == 0 {
            bail!("the recipe needs the port of the application");
        }
        if self.data.len() > 20 {
            bail!("the recipe names more than 20 data folders");
        }
        for d in &self.data {
            if !is_folder(d) {
                bail!("{d:?} is no folder of the container for data");
            }
        }
        settings_ok("the recipe", &self.settings)?;
        if self.keys.len() > 30 {
            bail!("the recipe names more than 30 keys");
        }
        for k in &self.keys {
            if !is_setting(&k.name) {
                bail!("{:?} is no name of a key (letters, digits and _)", k.name);
            }
            if self.settings.contains_key(&k.name) {
                bail!("{} is a key and a setting: one only", k.name);
            }
            if k.what.chars().count() > 300 {
                bail!("the recipe says too much about the key {}", k.name);
            }
        }
        if !is_web_path(&self.health) {
            bail!(
                "{:?} is no path for the health of the application",
                self.health
            );
        }
        if self.start_seconds > 3600 {
            bail!("an application has one hour at most for its first start");
        }
        match self.people.as_str() {
            "one" | "own" => {
                if !self.person_header.is_empty() {
                    bail!("`person_header` goes with `people` = `header` only");
                }
            }
            "header" => {
                if !is_header(&self.person_header) {
                    bail!(
                        "with `people` = `header`, the recipe names the header in `person_header`"
                    );
                }
            }
            other => bail!("`people` is one, header or own, not {other:?}"),
        }
        if !(self.tools.is_empty() || is_web_path(&self.tools)) {
            bail!("{:?} is no path of an MCP server", self.tools);
        }
        if let Some(api) = &self.api {
            if !self.tools.is_empty() {
                bail!("the recipe names an MCP server (`tools`) and an HTTP API (`api`): one only");
            }
            if !is_web_path(&api.try_path) {
                bail!("`api.try` is one path of the API that answers a GET, such as /api/items, not {:?}", api.try_path);
            }
            if api.about.chars().count() > 2500 {
                bail!("`api.about` is longer than 2500 characters");
            }
            if api.headers.len() > 10
                || api.headers.iter().any(|(k, v)| {
                    !is_header(k)
                        || v.len() > 500
                        || v.contains(['\n', '\r'])
                        || k.to_ascii_lowercase().starts_with("x-forwarded-")
                        || k.eq_ignore_ascii_case("host")
                        || k.eq_ignore_ascii_case(&self.person_header)
                })
            {
                bail!("`api.headers` holds at most 10 headers of one line each, and none that says who asks");
            }
            if api.auth.len() > 500 || api.auth.contains(['\n', '\r']) {
                bail!("`api.auth` is the value of one Authorization header");
            }
            // a key that the API names is a key of the recipe, for the API
            let named = |text: &str| -> Vec<String> {
                text.split("{key:")
                    .skip(1)
                    .filter_map(|t| t.split_once('}').map(|(n, _)| n.to_string()))
                    .collect()
            };
            for n in api
                .headers
                .values()
                .flat_map(|v| named(v))
                .chain(named(&api.auth))
            {
                if !self.keys.iter().any(|k| k.name == n && k.api) {
                    bail!("`api` names the key {n:?}: list it in `keys` with \"api\": true");
                }
            }
        }
        if self.command.len() > 30 || self.command.iter().any(|w| w.len() > 500) {
            bail!("the start command of the recipe is too long");
        }
        // (an application such as Dify needs about ten: a database, a cache, a vector
        // store, a worker, a sandbox)
        if self.with.len() > 14 {
            bail!("the recipe names more than 14 other containers");
        }
        let mut names = std::collections::BTreeSet::new();
        for w in &self.with {
            // (the name of a service in a Compose file: an application calls its other
            // containers by these names, and many have a `_`)
            if !dolton_core::is_service_name(&w.name) || !names.insert(&w.name) {
                bail!(
                    "{:?} is no name of a container, or the recipe has it two times",
                    w.name
                );
            }
            if !is_image(&w.image) {
                bail!("{:?} is no name of an image", w.image);
            }
            settings_ok(&format!("the container {}", w.name), &w.settings)?;
            for d in &w.data {
                if !is_folder(d) {
                    bail!("{d:?} is no folder of the container {} for data", w.name);
                }
            }
            if w.command.len() > 30 || w.command.iter().any(|c| c.len() > 500) {
                bail!("the start command of the container {} is too long", w.name);
            }
        }
        Ok(())
    }

    /// How long the application has for its first start.
    pub fn start(&self) -> u32 {
        // a recipe that gives too little time does not make a good application fail
        if self.start_seconds == 0 {
            START_SECONDS
        } else {
            self.start_seconds.max(START_LEAST)
        }
    }
}

/// The path of a source in the store: `<owner>/<name>`.
fn store_key(source: &str) -> Option<&str> {
    source.strip_prefix("github.com/")
}

/// The recipe of a repository from the store: the newest store on GitHub first, else the
/// store that this program holds. None: the store has no recipe for it.
pub fn from_store(source: &str) -> Option<Recipe> {
    let key = store_key(source)?;
    let base = std::env::var(STORE_VAR).unwrap_or_else(|_| STORE_AT.to_string());
    let fresh = (!base.is_empty())
        .then(|| {
            ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(4))
                .user_agent("Dolton")
                .build()
                .get(&format!("{}/{key}.json", base.trim_end_matches('/')))
                .call()
                .ok()?
                .into_string()
                .ok()
        })
        .flatten()
        .and_then(|text| Recipe::read(&text).ok())
        // a file of the store that names another repository is not the recipe of this one
        .filter(|r| r.source == source);
    fresh.or_else(|| held(source))
}

/// The recipe that this program holds for a repository.
pub fn held(source: &str) -> Option<Recipe> {
    let key = store_key(source)?;
    HELD.iter()
        .find(|(k, _)| *k == key)
        .and_then(|(_, text)| Recipe::read(text).ok())
        .filter(|r| r.source == source)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_seo() -> Recipe {
        held("github.com/every-app/open-seo").unwrap()
    }

    #[test]
    fn a_link_to_github_gives_the_source_and_the_name_of_the_application() {
        for link in [
            "https://github.com/every-app/open-seo",
            "https://github.com/Every-App/Open-SEO.git",
            "github.com/every-app/open-seo/tree/main/docs",
            "https://www.github.com/every-app/open-seo?tab=readme",
        ] {
            assert_eq!(
                source_of(link).as_deref(),
                Some("github.com/every-app/open-seo"),
                "{link}"
            );
        }
        for no in [
            "https://gitlab.com/a/b",
            "https://github.com/onlyowner",
            "deals",
            "https://github.com/a/..",
            "https://github.com/a b/c",
        ] {
            assert_eq!(source_of(no), None, "{no}");
        }
        assert_eq!(name_of("github.com/every-app/open-seo"), "open-seo");
        assert_eq!(name_of("github.com/x/My_App.v2"), "my-app-v2");
        assert_eq!(name_of("github.com/x/2048"), "app-2048");
        assert!(is_name(&name_of("github.com/x/---")));
    }

    #[test]
    fn each_recipe_of_the_store_is_valid_and_is_in_the_list_of_the_program() {
        for (key, text) in HELD {
            let r = Recipe::read(text).unwrap_or_else(|e| panic!("{key}: {e:#}"));
            assert_eq!(r.source, format!("github.com/{key}"));
        }
        // a file in recipes/ that the program does not hold would never be read
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../recipes");
        let mut files = 0;
        for owner in std::fs::read_dir(&root).unwrap() {
            let owner = owner.unwrap().path();
            if !owner.is_dir() {
                continue;
            }
            for f in std::fs::read_dir(&owner).unwrap() {
                let f = f.unwrap().path();
                let key = format!(
                    "{}/{}",
                    owner.file_name().unwrap().to_string_lossy(),
                    f.file_stem().unwrap().to_string_lossy()
                );
                assert!(HELD.iter().any(|(k, _)| *k == key), "{key} is not in HELD");
                files += 1;
            }
        }
        assert_eq!(files, HELD.len());
    }

    #[test]
    fn the_recipe_of_openseo_says_what_dolton_runs() {
        let r = open_seo();
        assert_eq!(
            (r.port, r.people.as_str(), r.tools.as_str()),
            (3001, "one", "/mcp")
        );
        assert_eq!(r.start(), 420);
    }

    #[test]
    fn a_recipe_that_dolton_cannot_run_safely_is_refused_with_its_cause() {
        let bad = |change: &dyn Fn(&mut Recipe), part: &str| {
            let mut r = open_seo();
            change(&mut r);
            let e = format!("{:#}", r.check().unwrap_err());
            assert!(e.contains(part), "{e:?} does not name {part:?}");
        };
        bad(&|r| r.dolton_recipe = 2, "version");
        bad(
            &|r| r.source = "github.com/Every-App/open-seo".into(),
            "source",
        );
        bad(&|r| r.title.clear(), "title");
        bad(&|r| r.image.clear(), "no image and no build");
        bad(&|r| r.image = "--privileged".into(), "no name of an image");
        bad(&|r| r.image = "a b".into(), "no name of an image");
        bad(
            &|r| {
                r.build = Some(Build {
                    dockerfile: "Dockerfile".into(),
                    context: ".".into(),
                    ..Default::default()
                })
            },
            "one only",
        );
        bad(&|r| r.port = 0, "port");
        bad(&|r| r.data = vec!["/".into()], "no folder");
        bad(&|r| r.data = vec!["/app/../etc".into()], "no folder");
        bad(&|r| r.data = vec!["data".into()], "no folder");
        bad(
            &|r| {
                r.settings.insert("A-B".into(), "x".into());
            },
            "no name of a setting",
        );
        bad(
            &|r| {
                r.settings.insert("A".into(), "x\ny".into());
            },
            "line break",
        );
        bad(
            &|r| {
                r.keys.push(Key {
                    name: "PORT".into(),
                    ..Key::default()
                })
            },
            "a key and a setting",
        );
        bad(&|r| r.health = "health".into(), "health");
        bad(&|r| r.people = "all".into(), "one, header or own");
        bad(&|r| r.people = "header".into(), "person_header");
        bad(&|r| r.tools = "mcp".into(), "MCP server");
        bad(
            &|r| {
                r.with = vec![With {
                    name: "Db".into(),
                    image: "postgres:17".into(),
                    ..With::default()
                }]
            },
            "no name of a container",
        );
        // a build names paths inside the repository only
        let mut r = open_seo();
        r.image.clear();
        r.build = Some(Build {
            dockerfile: "../Dockerfile".into(),
            context: ".".into(),
            ..Default::default()
        });
        assert!(r.check().is_err());
        r.build = Some(Build {
            dockerfile: "deploy/Dockerfile".into(),
            context: ".".into(),
            ..Default::default()
        });
        r.check().unwrap();
        // a second container
        r.with = vec![With {
            name: "db".into(),
            image: "postgres:17".into(),
            data: vec!["/var/lib/postgresql/data".into()],
            ..With::default()
        }];
        r.check().unwrap();
    }

    #[test]
    fn a_store_file_for_another_repository_is_not_taken() {
        assert!(held("github.com/every-app/other").is_none());
        assert!(held("gitlab.com/every-app/open-seo").is_none());
    }
}
