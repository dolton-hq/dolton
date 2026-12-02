//! The door of a hosted app: Dolton as the gateway of an app that the team
//! runs somewhere else (on its own host).
//!
//! Such an app keeps running where it runs. It has no sign-in of its own:
//! it lets in who Dolton says comes. The team's machine signs a short pass
//! ("a person of this team", "an agent of this team") with a key of the
//! team, and the app checks the pass with the team's PUBLIC key. No secret
//! goes between Dolton and the app, and the app's own settings stay on its
//! host.
//!
//! A pass is `<claim>.<signature>`, both base64url with no padding, as the
//! pass of the door (`dolton_core::pass`). The claim is JSON: `{"v": 2,
//! "team": "acme", "aud": "https://app.example.com", "kind": "person",
//! "sub": "yara", "name": "Yara", "iat": …, "exp": …}`. The signature is
//! Ed25519 over the bytes of the encoded claim. `v` is 2: the team's own
//! machine takes passes of version 1 only, so a pass that was given to an
//! app opens nothing in Dolton. `aud` is the origin of the app: a pass for
//! one app opens no other app.
//!
//! An app says that it has a door at `/.well-known/dolton`: `{"dolton": 1,
//! "tools": "/api/dolton/mcp", "enter": "/dolton/enter"}`. `tools` is the
//! least that a door has: it answers `tools/list` and `tools/call`
//! (JSON-RPC, as an MCP server) for a call that carries a pass as its
//! bearer token. `enter` is an extra: a page that takes a person's pass
//! from the fragment of its address (`#pass=`: a fragment goes to no server
//! log and to no other website) and lets the person in. An app with no
//! `enter` keeps its own sign-in for people.
//!
//! The person sets what agents may do with each tool of an app (`Rule`):
//! it runs, it asks the person first, or it is off.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Where an app says that it has a door.
pub const WELL_KNOWN: &str = "/.well-known/dolton";
/// How long the pass of one call of an agent holds.
const AGENT_MINUTES: u64 = 2;
/// How long the answer of an app about its door is kept.
const KNOWN_FOR: Duration = Duration::from_secs(300);
/// How long an app has to say that it has a door: a person waits for it when they open the app.
const FIND_TIME: Duration = Duration::from_secs(5);
const CALL_TIME: Duration = Duration::from_secs(30);
const ANSWER_MOST: u64 = 8 << 20;

/// The door of one app: the paths that it named.
#[derive(Clone, Debug, PartialEq)]
pub struct Door {
    /// The page that lets a person in with a pass; none: the app keeps its own sign-in.
    pub enter: Option<String>,
    pub tools: String,
}

/// How long the list of an app's tools is kept: a call reads the tool's marks from it.
const TOOLS_FOR: Duration = Duration::from_secs(60);

/// What the person lets the team's agents do with one tool of an app.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    /// The tool runs. Each call is kept in the record with the agent and its reason.
    Allowed,
    /// The person must say yes to each call. Dolton keeps no call for a later yes, so
    /// the call is refused, and the agent asks the person.
    Ask,
    /// The tool does not run for agents.
    Off,
}

impl Rule {
    pub fn parse(word: &str) -> Option<Rule> {
        match word {
            "allowed" => Some(Rule::Allowed),
            "ask" => Some(Rule::Ask),
            "off" => Some(Rule::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Rule::Allowed => "allowed",
            Rule::Ask => "ask",
            Rule::Off => "off",
        }
    }
}

/// The rules that the person set, by app and tool; only the service writes the file.
pub const RULES: &str = ".dolton-agent/door-rules.json";

/// The rule of a tool while the person said nothing: a tool that the app marks as one
/// that cannot be undone (`destructiveHint`) asks first; every other tool runs.
pub fn default_rule(tool: &Value) -> Rule {
    if tool["annotations"]["destructiveHint"] == true {
        Rule::Ask
    } else {
        Rule::Allowed
    }
}

fn read_rules(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join(RULES))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
}

/// The rule of one tool of the app in the tab `tab`: the person's, else the tool's own.
pub fn rule_of(dir: &Path, tab: &str, tool: &Value) -> Rule {
    read_rules(dir)[tab][tool["name"].as_str().unwrap_or("")]
        .as_str()
        .and_then(Rule::parse)
        .unwrap_or_else(|| default_rule(tool))
}

struct Inner {
    pair: Ed25519KeyPair,
    /// A workspace on a person's computer may reach an app on that computer.
    local: bool,
    known: Mutex<HashMap<String, (Instant, Option<Door>)>>,
    listed: Mutex<HashMap<String, (Instant, Vec<Value>)>>,
    checked: Mutex<HashMap<String, (Instant, Vec<String>)>>,
}

/// The team's key for the passes of its hosted apps, and what the apps said
/// about their doors.
#[derive(Clone)]
pub struct Doors(Arc<Inner>);

/// The team's id in a pass: the hosted team, or "local" on a person's computer.
pub fn team() -> String {
    crate::hosted::get()
        .map(|h| h.team.clone())
        .unwrap_or_else(|| "local".into())
}

/// The origin of an app (`https://app.example.com`): what a pass is for.
pub fn origin(web: &str) -> Result<String> {
    let u = url::Url::parse(web.trim()).map_err(|_| anyhow!("{web:?} is no address"))?;
    if u.host_str().is_none() {
        bail!("{web:?} names no host");
    }
    Ok(u.origin().ascii_serialization())
}

impl Doors {
    /// The doors of the workspace in `dir`. The key is made on the first
    /// use and stays in the workspace's private folder.
    pub fn open(dir: &Path) -> Result<Doors> {
        Doors::with(dir, false)
    }

    pub fn with(dir: &Path, local: bool) -> Result<Doors> {
        let own = dir.join(".dolton-agent");
        std::fs::create_dir_all(&own)
            .with_context(|| format!("{} cannot be made", own.display()))?;
        let file = own.join("app-pass.pk8");
        let doc = match std::fs::read_to_string(&file) {
            Ok(text) => B64
                .decode(text.trim())
                .map_err(|_| anyhow!("{} is not base64url", file.display()))?,
            Err(_) => {
                let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
                    .map_err(|_| anyhow!("no key could be made for the passes of apps"))?;
                let tmp = file.with_extension("tmp");
                std::fs::write(&tmp, B64.encode(doc.as_ref()))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
                }
                std::fs::rename(&tmp, &file)?;
                doc.as_ref().to_vec()
            }
        };
        let pair = Ed25519KeyPair::from_pkcs8(&doc)
            .map_err(|_| anyhow!("{} is no Ed25519 key", file.display()))?;
        Ok(Doors(Arc::new(Inner {
            pair,
            local,
            known: Mutex::new(HashMap::new()),
            listed: Mutex::new(HashMap::new()),
            checked: Mutex::new(HashMap::new()),
        })))
    }

    /// The team's public key, base64url: what an app takes to check a pass.
    /// It is no secret.
    pub fn public(&self) -> String {
        B64.encode(self.0.pair.public_key().as_ref())
    }

    /// A pass for the app at `web`: `kind` is person or agent, `sub` the id,
    /// `display` the name that people read.
    pub fn pass(
        &self,
        web: &str,
        kind: &str,
        sub: &str,
        display: &str,
        minutes: u64,
    ) -> Result<String> {
        if !matches!(kind, "person" | "agent") {
            bail!("the kind of a pass is person or agent");
        }
        let now = dolton_core::pass::now_s();
        let mut claim = json!({
            "v": 2, "team": team(), "aud": origin(web)?, "kind": kind, "sub": sub,
            "iat": now, "exp": now + minutes.max(1) * 60,
        });
        if !display.trim().is_empty() {
            claim["name"] = json!(display.trim());
        }
        Ok(signed(&self.0.pair, &claim))
    }

    /// What in the Dolton part of the app at `web` does not follow the standard of the
    /// door kit; empty: all is as it must be. Dolton asks the app for five things that it
    /// must refuse (an app that takes one of them lets anyone in), and reads the list of
    /// its tools. The answer is kept for some minutes.
    pub fn problems(&self, web: &str) -> Vec<String> {
        let Ok(at) = origin(web) else {
            return Vec::new();
        };
        if let Some((when, list)) = self.0.checked.lock().unwrap().get(&at) {
            if when.elapsed() < KNOWN_FOR {
                return list.clone();
            }
        }
        let Some(door) = self.found(web) else {
            return Vec::new();
        };
        let url = format!("{at}{}", door.tools);
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
        let now = dolton_core::pass::now_s();
        let claim = |aud: &str, kind: &str, exp: u64| json!({"v": 2, "team": team(), "aud": aud, "kind": kind, "sub": "dolton", "iat": now, "exp": exp});
        let mut out = Vec::new();
        // a key that is not the team's, made for this one question
        let other = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
            .ok()
            .and_then(|doc| Ed25519KeyPair::from_pkcs8(doc.as_ref()).ok());
        let mut must_refuse = vec![
            ("a call with no pass", None),
            (
                "a pass for another app",
                Some(signed(
                    &self.0.pair,
                    &claim("https://another-app.example", "agent", now + 120),
                )),
            ),
            (
                "a pass that is out of date",
                Some(signed(
                    &self.0.pair,
                    &claim(&at, "agent", now.saturating_sub(3600)),
                )),
            ),
            (
                "a person's pass (the tools are for agents)",
                Some(signed(&self.0.pair, &claim(&at, "person", now + 120))),
            ),
        ];
        if let Some(other) = &other {
            must_refuse.push((
                "a pass that the team did not sign",
                Some(signed(other, &claim(&at, "agent", now + 120))),
            ));
        }
        for (what, pass) in must_refuse {
            match self.request("POST", &url, pass.as_deref(), Some(&list), CALL_TIME) {
                Ok((401 | 403, _)) => {}
                Ok((status, _)) => out.push(format!(
                    "The app takes {what}: it answered {status}, and it must refuse with 401."
                )),
                Err(e) => {
                    // the app does not answer: nothing can be said about its part now
                    return vec![format!("The app did not answer the check: {e:#}")];
                }
            }
        }
        match self.tools(web, "dolton") {
            Ok(tools) => {
                if tools.is_empty() {
                    out.push("The app lists no tool.".into());
                }
                for t in &tools {
                    let name = t["name"].as_str().unwrap_or("");
                    let plain = !name.is_empty()
                        && name.starts_with(|c: char| c.is_ascii_lowercase())
                        && name
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
                    if !plain {
                        out.push(format!(
                            "The tool name {name:?} is not in snake_case (open_deal)."
                        ));
                    }
                    if t["description"].as_str().unwrap_or("").trim().len() < 10 {
                        out.push(format!("The tool {name} has no description for an agent."));
                    }
                    if t["inputSchema"]["type"] != "object" {
                        out.push(format!(
                            "The tool {name} has no input schema of type object."
                        ));
                    }
                    if !t["annotations"]["readOnlyHint"].is_boolean() {
                        out.push(format!("The tool {name} does not say if it only reads (annotations.readOnlyHint)."));
                    }
                }
            }
            Err(e) => out.push(format!("The list of tools could not be read: {e:#}")),
        }
        self.0
            .checked
            .lock()
            .unwrap()
            .insert(at, (Instant::now(), out.clone()));
        out
    }

    fn checked(&self, url: &str) -> Result<String> {
        let u = url::Url::parse(url.trim()).map_err(|_| anyhow!("{url:?} is no address"))?;
        let here = matches!(u.host_str(), Some("127.0.0.1") | Some("localhost"));
        match u.scheme() {
            "https" => {}
            "http" if self.0.local && here => {}
            _ => bail!("{url:?} is not an https address"),
        }
        Ok(u.to_string())
    }

    /// One request to the app. The answer: its status and its body.
    fn request(
        &self,
        method: &str,
        url: &str,
        pass: Option<&str>,
        body: Option<&Value>,
        time: Duration,
    ) -> Result<(u16, Vec<u8>)> {
        let url = self.checked(url)?;
        let host = dolton_core::outbound::host_of(&url).map_err(|e| anyhow!(e))?;
        let local = self.0.local;
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .user_agent("Dolton")
            .resolver(move |n: &str| dolton_core::outbound::resolve(n, local))
            .build();
        let mut r = agent
            .request(method, &url)
            .timeout(time)
            .set("Accept", "application/json");
        if let Some(p) = pass {
            r = r.set("Authorization", &format!("Bearer {p}"));
        }
        let sent = match body {
            Some(v) => r
                .set("Content-Type", "application/json")
                .send_bytes(&serde_json::to_vec(v)?),
            None => r.call(),
        };
        let resp = match sent {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(ureq::Error::Transport(t)) => bail!("{host} did not answer: {t}"),
        };
        let status = resp.status();
        let mut bytes = Vec::new();
        resp.into_reader()
            .take(ANSWER_MOST + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| anyhow!("the answer of {host} broke off: {e}"))?;
        if bytes.len() as u64 > ANSWER_MOST {
            bail!("the answer of {host} is too large");
        }
        Ok((status, bytes))
    }

    /// The door of the app at `web`, when the app has one. The answer is
    /// kept for a few minutes, a "no" too.
    pub fn found(&self, web: &str) -> Option<Door> {
        let at = origin(web).ok()?;
        if let Some((when, door)) = self.0.known.lock().unwrap().get(&at) {
            if when.elapsed() < KNOWN_FOR {
                return door.clone();
            }
        }
        let door = self
            .request("GET", &format!("{at}{WELL_KNOWN}"), None, None, FIND_TIME)
            .ok()
            .filter(|(status, _)| *status == 200)
            .and_then(|(_, body)| serde_json::from_slice::<Value>(&body).ok())
            .filter(|v| v["dolton"] == 1)
            .and_then(|v| {
                // the paths are of the app itself: a path, never another address
                let path = |k: &str| {
                    v[k].as_str()
                        .filter(|p| p.starts_with('/') && !p.starts_with("//") && p.len() <= 200)
                        .map(str::to_string)
                };
                Some(Door {
                    enter: path("enter"),
                    tools: path("tools")?,
                })
            });
        self.0
            .known
            .lock()
            .unwrap()
            .insert(at, (Instant::now(), door.clone()));
        door
    }

    fn rpc(&self, web: &str, agent: &str, method: &str, params: Value) -> Result<Value> {
        let door = self
            .found(web)
            .ok_or_else(|| anyhow!("the app has no door for agents"))?;
        let pass = self.pass(web, "agent", agent, "", AGENT_MINUTES)?;
        let (status, body) = self.request(
            "POST",
            &format!("{}{}", origin(web)?, door.tools),
            Some(&pass),
            Some(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})),
            CALL_TIME,
        )?;
        let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if status != 200 {
            bail!(
                "the app refused the call ({status}): {}",
                v["error"]["message"]
                    .as_str()
                    .or(v["error"].as_str())
                    .unwrap_or("no reason given")
            );
        }
        if !v["error"].is_null() {
            bail!(
                "the app refused the call: {}",
                v["error"]["message"].as_str().unwrap_or("no reason given")
            );
        }
        Ok(v["result"].clone())
    }

    /// The tools that the app gives to agents, as its door lists them. The list is
    /// kept for a minute.
    pub fn tools(&self, web: &str, agent: &str) -> Result<Vec<Value>> {
        let at = origin(web)?;
        if let Some((when, list)) = self.0.listed.lock().unwrap().get(&at) {
            if when.elapsed() < TOOLS_FOR {
                return Ok(list.clone());
            }
        }
        let list = self.rpc(web, agent, "tools/list", json!({}))?["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        self.0
            .listed
            .lock()
            .unwrap()
            .insert(at, (Instant::now(), list.clone()));
        Ok(list)
    }

    /// One call of a tool of the app, as the agent `agent`.
    pub fn call(&self, web: &str, agent: &str, tool: &str, arguments: &Value) -> Result<Value> {
        self.rpc(
            web,
            agent,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        )
    }
}

/// A claim, signed: `<claim>.<signature>`, both base64url with no padding.
fn signed(pair: &Ed25519KeyPair, claim: &Value) -> String {
    let claim = B64.encode(claim.to_string());
    let sig = B64.encode(pair.sign(claim.as_bytes()).as_ref());
    format!("{claim}.{sig}")
}

impl Doors {}

/// The check that an app makes of a pass, as the door module of an app does
/// it: the signature with the team's public key, the version, the app it is
/// for, the time. It gives the claim. (The team's machine does not use it;
/// it is here so that the format has one test in this code base.)
pub fn check(key: &str, pass: &str, aud: &str, now_s: u64) -> Result<Value, String> {
    let (claim, sig) = pass
        .trim()
        .split_once('.')
        .ok_or("a pass is <claim>.<signature>")?;
    let key = B64
        .decode(key.trim())
        .map_err(|_| "the key is not base64url")?;
    let sig = B64
        .decode(sig)
        .map_err(|_| "the signature is not base64url")?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(claim.as_bytes(), &sig)
        .map_err(|_| "the pass is not signed by the team")?;
    let v: Value = B64
        .decode(claim)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or("the claim is not JSON")?;
    if v["v"] != 2 {
        return Err("a pass of another version".into());
    }
    if v["aud"].as_str() != Some(aud) {
        return Err("the pass is for another app".into());
    }
    if v["exp"].as_u64().is_none_or(|exp| exp + 30 < now_s) {
        return Err("the pass is out of date".into());
    }
    if !matches!(v["kind"].as_str(), Some("person" | "agent")) {
        return Err("the pass is of no person and no agent".into());
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_for_an_app_is_checked_with_the_teams_public_key_only() {
        let dir = tempfile::tempdir().unwrap();
        let doors = Doors::with(dir.path(), true).unwrap();
        let now = dolton_core::pass::now_s();
        let pass = doors
            .pass(
                "https://desk.example.com/deals",
                "person",
                "yara",
                "Yara",
                5,
            )
            .unwrap();
        let who = check(&doors.public(), &pass, "https://desk.example.com", now).unwrap();
        assert_eq!(
            (
                who["kind"].as_str(),
                who["sub"].as_str(),
                who["name"].as_str()
            ),
            (Some("person"), Some("yara"), Some("Yara"))
        );
        // for another app, late, or changed: no
        assert!(
            check(&doors.public(), &pass, "https://other.example.com", now)
                .unwrap_err()
                .contains("another app")
        );
        assert!(check(
            &doors.public(),
            &pass,
            "https://desk.example.com",
            now + 3600
        )
        .unwrap_err()
        .contains("out of date"));
        let (claim, sig) = pass.split_once('.').unwrap();
        let forged = format!("{}.{sig}", claim.replace('a', "b"));
        assert!(check(&doors.public(), &forged, "https://desk.example.com", now).is_err());
        // another team's key does not open it
        let other = Doors::with(tempfile::tempdir().unwrap().path(), true).unwrap();
        assert!(
            check(&other.public(), &pass, "https://desk.example.com", now)
                .unwrap_err()
                .contains("not signed by the team")
        );
        // the key stays: the same workspace signs with the same key the next time
        let again = Doors::with(dir.path(), true).unwrap();
        assert_eq!(again.public(), doors.public());
    }

    #[test]
    fn a_pass_for_an_app_opens_nothing_in_dolton_itself() {
        // The team's machine takes passes of version 1, signed by the gateway. A pass
        // of an app is version 2: it is refused even when it had the gateway's key.
        let dir = tempfile::tempdir().unwrap();
        let doors = Doors::with(dir.path(), true).unwrap();
        let pass = doors
            .pass("https://desk.example.com", "person", "yara", "", 5)
            .unwrap();
        let gate = dolton_core::pass::Gate::new(&doors.public(), &team()).unwrap();
        let e = gate.check(&pass, dolton_core::pass::now_s()).unwrap_err();
        assert!(e.contains("another version"), "{e}");
    }

    #[test]
    fn the_origin_of_an_app_is_what_a_pass_is_for() {
        assert_eq!(
            origin("https://deals.example.org/deals?x=1").unwrap(),
            "https://deals.example.org"
        );
        assert_eq!(
            origin("http://127.0.0.1:3000/").unwrap(),
            "http://127.0.0.1:3000"
        );
        assert!(origin("not an address").is_err());
    }
}
