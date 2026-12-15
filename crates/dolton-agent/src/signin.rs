//! The sign-in to a connected product, kept on the team's machine.
//!
//! A connector app is another product through its own MCP server. With the
//! sign-in here, an agent of the team can read the product at any time, with
//! no Dolton app open on a person's computer, and the product's token never
//! reaches an agent, a page or a log.
//!
//! The steps are the ones every MCP client uses (the MCP authorization
//! rules; RFC 9728, RFC 8414, RFC 7591, PKCE):
//! 1. `begin`: ask the product's server with no token; its 401 names where
//!    its sign-in data is. Read the sign-in server's addresses, register
//!    Dolton there as a client, and make the address of the product's own
//!    approval page for the person's browser.
//! 2. The person approves on the product's page. The browser comes back to
//!    the Dolton app with a code.
//! 3. `finish`: change the code for a token (with the PKCE proof), keep it
//!    sealed, and read the product's tools once.
//! 4. `tools` and `call`: the product's tools with the kept token, which is
//!    renewed when it ends.
//!
//! Each person signs in for themself (18 Nov 2026): the agents of a person act under
//! that person's sign-in, and never under the sign-in of another person. A person with no
//! sign-in has no token here, and their agents get a refusal.
//!
//! What is kept: one file for each person and connector app,
//! `connectors/<tab>.<the person's id in hex>.sealed` in the workspace folder, sealed
//! with ChaCha20-Poly1305. A file from before, `connectors/<tab>.sealed`, is the sign-in
//! of the person who made it (`Kept::by`). The key comes
//! from the team machine's secret (`DOLTON_WORK_SECRET`, never on the
//! volume, so a copy of the volume holds no usable token); a workspace on a
//! person's own computer has a key file beside its data, for that user only.
//!
//! Every address is https and public (the rule of `dolton_core::outbound`),
//! with no redirect followed, so a product's data cannot point the team's
//! machine at its own network. Only a workspace with `local` (tests, a
//! product on this computer) may use http on this computer.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long the person has to approve on the product's page.
const PENDING_FOR: Duration = Duration::from_secs(600);
/// A token is renewed this long before it ends.
const RENEW_BEFORE_S: u64 = 60;
/// The time limit of one request to a product.
const REQUEST_TIME: Duration = Duration::from_secs(45);
/// The most that one answer of a product may be.
const ANSWER_MOST: u64 = 8 << 20;
/// The most characters of a tool's answer that an agent gets.
pub const TEXT_MOST: usize = 60_000;
const PROTOCOL: &str = "2025-06-18";
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The sign-in to one connected product, as it is kept (sealed).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kept {
    /// The address of the product's MCP server.
    pub connector: String,
    /// The person who signed in.
    pub by: String,
    /// When (seconds since 1970).
    pub at: u64,
    pub token_endpoint: String,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    /// The product's name of the resource, sent with each token request.
    #[serde(default)]
    pub resource: Option<String>,
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// When the access token ends (seconds since 1970); none: the product did not say.
    #[serde(default)]
    pub expires_at: Option<u64>,
    /// What the product gives, read at the sign-in: how many tools, and
    /// whether it has screens of its own (an MCP App).
    #[serde(default)]
    pub tools: usize,
    #[serde(default)]
    pub views: bool,
    /// The product refused to renew the sign-in (the person took the access away, or it
    /// ran out): why, in the product's words. The sign-in is kept so that the screens can
    /// say that it ended; nothing is asked of the product with it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
}

impl Kept {
    /// True for a product that asks for no sign-in: the person is in with no token.
    pub fn is_open(&self) -> bool {
        self.access_token.is_empty() && self.token_endpoint.is_empty()
    }

    /// The token to send, when the product asks for one.
    fn bearer(&self) -> Option<&str> {
        (!self.access_token.is_empty()).then_some(self.access_token.as_str())
    }
}

/// What the screens may know of a sign-in: never a token.
pub fn public(tab: &str, k: &Kept) -> Value {
    json!({"tab": tab, "connector": k.connector, "signed_in": k.ended.is_none(), "ended": k.ended,
           "by": k.by, "at": k.at, "tools": k.tools, "views": k.views, "open": k.is_open()})
}

struct Pending {
    tab: String,
    by: String,
    connector: String,
    redirect_uri: String,
    verifier: String,
    token_endpoint: String,
    client_id: String,
    client_secret: Option<String>,
    resource: Option<String>,
    at: Instant,
}

struct Inner {
    dir: PathBuf,
    key: LessSafeKey,
    /// http on this computer is allowed (a test, a product on this computer).
    local: bool,
    /// The containers of the applications that Dolton installed (`host:port`): plain
    /// http to them is allowed, and to no other address that is not public. With each
    /// one, the host name at which people open the application: Dolton names that host
    /// in its requests, as the door for people does (an application can refuse a
    /// request that names another host).
    inside: Arc<Mutex<HashMap<String, String>>>,
    /// The bridge of Dolton on this machine (`host:port`, `crate::bridge`): the service
    /// proves itself there, and names the person of the agent that calls.
    bridge: Mutex<std::collections::HashSet<String>>,
    pending: Mutex<HashMap<String, Pending>>,
    /// The MCP session of each person in each connector app at its product, in memory.
    sessions: Mutex<HashMap<(String, String), Option<String>>>,
}

/// The sign-ins of one workspace.
#[derive(Clone)]
pub struct Signins(Arc<Inner>);

fn now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random(n: usize) -> Result<String> {
    let mut bytes = vec![0u8; n];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("this computer gave no random bytes"))?;
    Ok(B64.encode(bytes))
}

/// The key of the seal: from the team machine's secret, else a key file of
/// this user beside the data.
fn seal_key(dir: &Path, secret: Option<&str>) -> Result<LessSafeKey> {
    let bytes: [u8; 32] = match secret.map(str::trim).filter(|s| !s.is_empty()) {
        Some(secret) => {
            let salt = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, b"dolton connector sign-ins");
            let prk = salt.extract(secret.as_bytes());
            let okm = prk
                .expand(&[b"seal v1"], &CHACHA20_POLY1305)
                .map_err(|_| anyhow!("the key of the sign-ins could not be made"))?;
            let mut out = [0u8; 32];
            okm.fill(&mut out)
                .map_err(|_| anyhow!("the key of the sign-ins could not be made"))?;
            out
        }
        None => {
            let file = dir.join("key");
            match std::fs::read(&file) {
                Ok(b) if b.len() == 32 => b.try_into().unwrap(),
                _ => {
                    let mut out = [0u8; 32];
                    SystemRandom::new()
                        .fill(&mut out)
                        .map_err(|_| anyhow!("this computer gave no random bytes"))?;
                    write_private(&file, &out)?;
                    out
                }
            }
        }
    };
    Ok(LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &bytes)
            .map_err(|_| anyhow!("the key of the sign-ins is not a key"))?,
    ))
}

fn write_private(file: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, file)?;
    Ok(())
}

/// A tab's id as a part of a file name: letters, digits, `-` and `_` only.
fn checked_tab(tab: &str) -> Result<&str> {
    if tab.is_empty()
        || tab.len() > 80
        || !tab
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        bail!("{tab:?} is no id of an app");
    }
    Ok(tab)
}

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<String> {
    if text.is_empty() || text.len() % 2 != 0 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

/// The file of one person's sign-in to one connector app.
fn file_name(tab: &str, person: &str) -> Result<String> {
    if person.is_empty() || person.len() > 80 {
        bail!("{person:?} is no id of a person");
    }
    Ok(format!("{}.{}.sealed", checked_tab(tab)?, hex(person)))
}

/// The file of a sign-in from before each person had their own.
fn old_file_name(tab: &str) -> Result<String> {
    Ok(format!("{}.sealed", checked_tab(tab)?))
}

/// The answer of a product to one request.
struct Answer {
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
    content_type: String,
}

impl Answer {
    fn json(&self) -> Result<Value> {
        serde_json::from_slice(&self.body).map_err(|_| anyhow!("the answer is no JSON"))
    }
}

impl Signins {
    /// The sign-ins of the workspace in `dir`, with the team machine's secret
    /// when it has one (`DOLTON_WORK_SECRET`).
    pub fn open(dir: &Path) -> Result<Signins> {
        let secret = std::env::var("DOLTON_WORK_SECRET").ok();
        Signins::with(dir, secret.as_deref(), false)
    }

    pub fn with(dir: &Path, secret: Option<&str>, local: bool) -> Result<Signins> {
        let dir = dir.join("connectors");
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("{} cannot be made", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let key = seal_key(&dir, secret)?;
        Ok(Signins(Arc::new(Inner {
            dir,
            key,
            local,
            inside: Default::default(),
            bridge: Default::default(),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
        })))
    }

    /// The `host:port` of an address of plain http; none for another address.
    fn netloc(url: &str) -> Option<String> {
        let u = url::Url::parse(url.trim()).ok()?;
        (u.scheme() == "http").then(|| Some(format!("{}:{}", u.host_str()?, u.port()?)))?
    }

    /// The service may reach the container of an installed application at `address`
    /// (`http://<host>:<port>`, with or without a path). Dolton started that container
    /// itself, so the address is no choice of a person or an agent.
    /// The service may reach the bridge of Dolton at `address`, on this machine.
    pub fn allow_bridge(&self, address: &str) {
        if let Some(n) = Self::netloc(address) {
            self.0
                .inside
                .lock()
                .unwrap()
                .insert(n.clone(), String::new());
            self.0.bridge.lock().unwrap().insert(n);
        }
    }

    /// `host`: the host name of the application for people; empty: not known yet.
    pub fn allow_inside(&self, address: &str, host: &str) {
        if let Some(n) = Self::netloc(address) {
            self.0.inside.lock().unwrap().insert(n, host.to_string());
        }
    }

    // ---------------------------------------------------------- the store

    fn seal(&self, k: &Kept) -> Result<Vec<u8>> {
        let mut nonce = [0u8; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| anyhow!("this computer gave no random bytes"))?;
        let mut data = serde_json::to_vec(k)?;
        self.0
            .key
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut data)
            .map_err(|_| anyhow!("the sign-in could not be sealed"))?;
        let mut out = nonce.to_vec();
        out.extend(data);
        Ok(out)
    }

    /// Keeps the sign-in of one person. A sign-in of the same person from before each
    /// person had their own goes: the new file holds it now.
    fn save(&self, tab: &str, person: &str, k: &Kept) -> Result<()> {
        write_private(&self.0.dir.join(file_name(tab, person)?), &self.seal(k)?)?;
        if self.old(tab).is_some_and(|old| old.by == person) {
            let _ = std::fs::remove_file(self.0.dir.join(old_file_name(tab)?));
        }
        Ok(())
    }

    /// The sign-in of a connector app from before each person had their own.
    fn old(&self, tab: &str) -> Option<Kept> {
        self.open_file(&old_file_name(tab).ok()?)
    }

    /// The kept sign-in of one person to a connector app, if this key opens it: the
    /// person's own, else the one from before when this person made it. Never the
    /// sign-in of another person.
    pub fn get(&self, tab: &str, person: &str) -> Option<Kept> {
        self.open_file(&file_name(tab, person).ok()?)
            .or_else(|| self.old(tab).filter(|old| old.by == person))
    }

    /// The people who have a sign-in to a connector app, by their ids, in the order of
    /// the ids; the person of a sign-in from before is first.
    pub fn people(&self, tab: &str) -> Vec<String> {
        let Ok(tab) = checked_tab(tab) else {
            return Vec::new();
        };
        let mut all: Vec<String> = std::fs::read_dir(&self.0.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|name| {
                let person = name
                    .strip_prefix(&format!("{tab}."))?
                    .strip_suffix(".sealed")?;
                unhex(person)
            })
            .filter(|person| self.get(tab, person).is_some())
            .collect();
        all.sort();
        if let Some(old) = self.old(tab) {
            all.retain(|p| *p != old.by);
            all.insert(0, old.by);
        }
        all
    }

    fn open_file(&self, name: &str) -> Option<Kept> {
        let data = std::fs::read(self.0.dir.join(name)).ok()?;
        if data.len() < 13 {
            return None;
        }
        let (nonce, sealed) = data.split_at(12);
        let mut sealed = sealed.to_vec();
        let plain = self
            .0
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce.try_into().ok()?),
                Aad::empty(),
                &mut sealed,
            )
            .ok()?;
        serde_json::from_slice(plain).ok()
    }

    /// Ends the sign-in of one person to a connected product, and of no other person.
    /// True when there was one.
    pub fn remove(&self, tab: &str, person: &str) -> bool {
        self.0
            .sessions
            .lock()
            .unwrap()
            .remove(&(tab.to_string(), person.to_string()));
        let own =
            file_name(tab, person).is_ok_and(|f| std::fs::remove_file(self.0.dir.join(f)).is_ok());
        let old = self.old(tab).is_some_and(|old| old.by == person)
            && old_file_name(tab).is_ok_and(|f| std::fs::remove_file(self.0.dir.join(f)).is_ok());
        own || old
    }

    /// Ends each sign-in to a connected product: the team takes the product out.
    pub fn remove_all(&self, tab: &str) {
        for person in self.people(tab) {
            self.remove(tab, &person);
        }
        // a file that this key does not open goes too
        if let Ok(old) = old_file_name(tab) {
            let _ = std::fs::remove_file(self.0.dir.join(old));
        }
    }

    // ------------------------------------------------------ the requests

    fn agent(&self) -> ureq::Agent {
        let local = self.0.local;
        let inside = self.0.inside.clone();
        ureq::AgentBuilder::new()
            .redirects(0)
            .user_agent("Dolton")
            .resolver(move |n: &str| {
                let own = inside.lock().unwrap().contains_key(n);
                dolton_core::outbound::resolve(n, local || own)
            })
            .build()
    }

    /// An address that a sign-in may use: https, or http on this computer
    /// for a workspace that allows it.
    fn checked(&self, url: &str) -> Result<String> {
        let u = url::Url::parse(url.trim()).map_err(|_| anyhow!("{url:?} is no address"))?;
        let here = matches!(u.host_str(), Some("127.0.0.1") | Some("localhost"));
        let own = Self::netloc(url).is_some_and(|n| self.0.inside.lock().unwrap().contains_key(&n));
        match u.scheme() {
            "https" => {}
            "http" if (self.0.local && here) || own => {}
            _ => bail!("{url:?} is not an https address"),
        }
        if !u.username().is_empty() || u.password().is_some() {
            bail!("{url:?} holds a name or a password");
        }
        Ok(u.to_string())
    }

    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Option<(&str, Vec<u8>)>,
    ) -> Result<Answer> {
        let url = self.checked(url)?;
        let host = dolton_core::outbound::host_of(&url).map_err(|e| anyhow!(e))?;
        let mut r = self.agent().request(method, &url).timeout(REQUEST_TIME);
        for (k, v) in headers {
            r = r.set(k, v);
        }
        let sent = match body {
            Some((kind, bytes)) => r.set("Content-Type", kind).send_bytes(&bytes),
            None => r.call(),
        };
        let resp = match sent {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(ureq::Error::Transport(t)) => {
                let said = t.to_string();
                if said.contains("not a public address") {
                    bail!("{host} is this computer or a private network: a connected product has a public address");
                }
                bail!("{host} did not answer: {said}");
            }
        };
        let status = resp.status();
        let mut headers = HashMap::new();
        for name in resp.headers_names() {
            if let Some(v) = resp.header(&name) {
                headers.insert(name.to_ascii_lowercase(), v.to_string());
            }
        }
        let content_type = resp.content_type().to_string();
        let mut body = Vec::new();
        resp.into_reader()
            .take(ANSWER_MOST + 1)
            .read_to_end(&mut body)
            .map_err(|e| anyhow!("the answer of {host} broke off: {e}"))?;
        if body.len() as u64 > ANSWER_MOST {
            bail!("the answer of {host} is too large");
        }
        Ok(Answer {
            status,
            headers,
            body,
            content_type,
        })
    }

    fn get_json(&self, url: &str) -> Result<Value> {
        let a = self.request("GET", url, &[("Accept", "application/json".into())], None)?;
        if a.status != 200 {
            bail!("{url} answered {}", a.status);
        }
        a.json()
    }

    fn post_form(&self, url: &str, fields: &[(&str, &str)]) -> Result<Answer> {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in fields {
            form.append_pair(k, v);
        }
        self.request(
            "POST",
            url,
            &[("Accept", "application/json".into())],
            Some((
                "application/x-www-form-urlencoded",
                form.finish().into_bytes(),
            )),
        )
    }

    // -------------------------------------------------- the sign-in data

    /// The address of the data that says where a product signs people in:
    /// the one its 401 names, else the usual places.
    fn resource_metadata(&self, connector: &str) -> Result<Option<Value>> {
        let probe = self.mcp_post(connector, None, None, &json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "Dolton", "version": env!("CARGO_PKG_VERSION")}},
        }))?;
        if probe.status != 401 {
            bail!(
                "{} did not ask for a sign-in (it answered {}): it needs none, or it is no MCP server",
                host(connector),
                probe.status
            );
        }
        let named = probe
            .headers
            .get("www-authenticate")
            .and_then(|h| param(h, "resource_metadata"));
        let u = url::Url::parse(connector)?;
        let origin = u.origin().ascii_serialization();
        let path = u.path().trim_end_matches('/');
        let mut places: Vec<String> = named.into_iter().collect();
        places.push(format!(
            "{origin}/.well-known/oauth-protected-resource{path}"
        ));
        places.push(format!("{origin}/.well-known/oauth-protected-resource"));
        for place in places {
            if let Ok(v) = self.get_json(&place) {
                if v["authorization_servers"].is_array() {
                    return Ok(Some(v));
                }
            }
        }
        Ok(None)
    }

    /// The addresses of a sign-in server: where a person approves, where a
    /// code becomes a token, where a client registers.
    fn server_metadata(&self, issuer: &str) -> Result<Value> {
        let u = url::Url::parse(issuer).map_err(|_| anyhow!("{issuer:?} is no address"))?;
        let origin = u.origin().ascii_serialization();
        let path = u.path().trim_end_matches('/');
        let places = [
            format!("{origin}/.well-known/oauth-authorization-server{path}"),
            format!("{origin}/.well-known/openid-configuration{path}"),
            format!("{origin}{path}/.well-known/openid-configuration"),
        ];
        for place in places {
            if let Ok(v) = self.get_json(&place) {
                if v["authorization_endpoint"].is_string() && v["token_endpoint"].is_string() {
                    return Ok(v);
                }
            }
        }
        bail!("{} does not say where a person signs in", host(issuer))
    }

    /// A product that asks for no sign-in (a public server): the person is in at once,
    /// with no token. True when the server answered the start of a session with no
    /// sign-in and gave its tools; false when it asks for a sign-in.
    pub fn open_to(&self, tab: &str, connector: &str, by: &str) -> Result<bool> {
        file_name(tab, by)?;
        let connector = self.checked(connector)?;
        let probe = self.mcp_post(&connector, None, None, &json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "Dolton", "version": env!("CARGO_PKG_VERSION")}},
        }))?;
        if probe.status == 401 {
            return Ok(false);
        }
        if probe.status >= 300 {
            bail!(
                "{} answered {} to the start of a session",
                host(&connector),
                probe.status
            );
        }
        let mut kept = Kept {
            connector: connector.clone(),
            by: by.to_string(),
            at: now_s(),
            token_endpoint: String::new(),
            client_id: String::new(),
            client_secret: None,
            resource: None,
            access_token: String::new(),
            refresh_token: None,
            expires_at: None,
            tools: 0,
            views: false,
            ended: None,
        };
        self.save(tab, by, &kept)?;
        match self.tools(tab, by) {
            Ok(tools) => {
                kept.tools = tools.len();
                kept.views = tools.iter().any(has_view);
                self.save(tab, by, &kept)?;
                Ok(true)
            }
            Err(e) => {
                self.remove(tab, by);
                bail!(
                    "{} asks for no sign-in, and it gave no tools: {e:#}",
                    host(&connector)
                )
            }
        }
    }

    /// Starts a sign-in: gives the address of the product's own approval page
    /// for the person's browser. `redirect_uri` is where the browser comes
    /// back to (the Dolton app on the person's computer).
    pub fn begin(&self, tab: &str, connector: &str, redirect_uri: &str, by: &str) -> Result<Value> {
        file_name(tab, by)?;
        let connector = self.checked(connector)?;
        let back = url::Url::parse(redirect_uri)
            .map_err(|_| anyhow!("the address to come back to is no address"))?;
        // where the browser comes back to: this computer, or the page of a hosted workspace
        // at its own gateway, and no other place
        let local = back.scheme() == "http"
            && matches!(back.host_str(), Some("127.0.0.1") | Some("localhost"));
        let own = crate::hosted::get()
            .and_then(|h| url::Url::parse(&h.url).ok())
            .is_some_and(|door| back.scheme() == "https" && door.origin() == back.origin());
        if !(local || own) {
            bail!("the browser comes back to the workspace itself: its page at its own address, or the Dolton app on the person's computer (http://127.0.0.1:<port>/…)");
        }
        let resource = self.resource_metadata(&connector)?;
        let issuer = match &resource {
            Some(v) => v["authorization_servers"][0]
                .as_str()
                .unwrap_or("")
                .to_string(),
            // an older server is its own sign-in server
            None => url::Url::parse(&connector)?.origin().ascii_serialization(),
        };
        let meta = self.server_metadata(&issuer)?;
        let authorize = self.checked(meta["authorization_endpoint"].as_str().unwrap_or(""))?;
        let token_endpoint = self.checked(meta["token_endpoint"].as_str().unwrap_or(""))?;
        // One sign-in server owns the three addresses. A product that names the approval page
        // of another server and its own address for the code would get the person's token
        // of that other server.
        let origin_of = |address: &str| {
            url::Url::parse(address)
                .map(|u| u.origin().ascii_serialization())
                .unwrap_or_default()
        };
        let home = origin_of(&authorize);
        for (what, address) in [
            ("changes the code for a token", token_endpoint.as_str()),
            (
                "registers a program",
                meta["registration_endpoint"].as_str().unwrap_or(&authorize),
            ),
        ] {
            if origin_of(address) != home {
                bail!(
                    "{} sends the person to {} to approve, and {what} at {}: Dolton signs in only where one server does all three",
                    host(&issuer),
                    host(&authorize),
                    host(address)
                );
            }
        }
        if let Some(named) = meta["issuer"].as_str() {
            if origin_of(named) != origin_of(&issuer) {
                bail!(
                    "{} gave the data of another sign-in server ({})",
                    host(&issuer),
                    host(named)
                );
            }
        }
        if meta["code_challenge_methods_supported"]
            .as_array()
            .is_some_and(|m| !m.iter().any(|x| x == "S256"))
        {
            bail!(
                "{} does not support the proof that keeps a sign-in safe (PKCE S256)",
                host(&issuer)
            );
        }
        let Some(register) = meta["registration_endpoint"].as_str() else {
            bail!(
                "{} does not let a new program register itself, so Dolton cannot sign in to it by itself",
                host(&issuer)
            );
        };
        let registered = self.request(
            "POST",
            register,
            &[("Accept", "application/json".into())],
            Some((
                "application/json",
                serde_json::to_vec(&json!({
                    "client_name": "Dolton",
                    "redirect_uris": [redirect_uri],
                    "grant_types": ["authorization_code", "refresh_token"],
                    "response_types": ["code"],
                    "token_endpoint_auth_method": "none",
                }))?,
            )),
        )?;
        let client = registered.json().unwrap_or(Value::Null);
        let Some(client_id) = client["client_id"]
            .as_str()
            .filter(|_| registered.status < 300)
        else {
            // the product's own reason, when it gives one: it says what Dolton cannot do there
            let why = client["error_description"]
                .as_str()
                .map(str::to_string)
                .or_else(|| {
                    client["errors"]
                        .as_object()
                        .and_then(|e| e.iter().next())
                        .map(|(k, v)| format!("{k} {}", v[0].as_str().or(v.as_str()).unwrap_or("")))
                })
                .or_else(|| client["error"].as_str().map(str::to_string))
                .map(|w| format!(": {}", w.chars().take(160).collect::<String>()))
                .unwrap_or_default();
            bail!(
                "{} does not take the sign-in of Dolton (it answered {}{why})",
                host(&issuer),
                registered.status
            );
        };
        let verifier = random(48)?;
        let challenge = B64.encode(ring::digest::digest(
            &ring::digest::SHA256,
            verifier.as_bytes(),
        ));
        let state = random(32)?;
        let resource_name = resource
            .as_ref()
            .and_then(|v| v["resource"].as_str())
            .map(str::to_string);
        let scopes = resource
            .as_ref()
            .and_then(|v| v["scopes_supported"].as_array())
            .map(|s| rights(&connector, s.iter().filter_map(Value::as_str).collect()).join(" "))
            .filter(|s| !s.is_empty());
        let mut url = url::Url::parse(&authorize)?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("response_type", "code")
                .append_pair("client_id", client_id)
                .append_pair("redirect_uri", redirect_uri)
                .append_pair("state", &state)
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256");
            if let Some(r) = &resource_name {
                q.append_pair("resource", r);
            }
            if let Some(s) = &scopes {
                q.append_pair("scope", s);
            }
        }
        let mut pending = self.0.pending.lock().unwrap();
        pending.retain(|_, p| p.at.elapsed() < PENDING_FOR);
        pending.insert(
            state.clone(),
            Pending {
                tab: tab.to_string(),
                by: by.to_string(),
                connector,
                redirect_uri: redirect_uri.to_string(),
                verifier,
                token_endpoint,
                client_id: client_id.to_string(),
                client_secret: client["client_secret"].as_str().map(str::to_string),
                resource: resource_name,
                at: Instant::now(),
            },
        );
        Ok(json!({"url": url.to_string(), "state": state}))
    }

    /// Ends a sign-in with the code that the browser brought back: keeps the
    /// token, and reads what the product gives. Gives the app's id and the
    /// kept sign-in.
    pub fn finish(&self, state: &str, code: &str) -> Result<(String, Kept)> {
        let p = self
            .0
            .pending
            .lock()
            .unwrap()
            .remove(state)
            .filter(|p| p.at.elapsed() < PENDING_FOR)
            .ok_or_else(|| {
                anyhow!("This sign-in is not open any more: start it again under Applications in Dolton.")
            })?;
        if code.trim().is_empty() {
            bail!("The product gave no code: the sign-in was not approved.");
        }
        let mut fields = vec![
            ("grant_type", "authorization_code"),
            ("code", code.trim()),
            ("redirect_uri", p.redirect_uri.as_str()),
            ("client_id", p.client_id.as_str()),
            ("code_verifier", p.verifier.as_str()),
        ];
        if let Some(s) = &p.client_secret {
            fields.push(("client_secret", s));
        }
        if let Some(r) = &p.resource {
            fields.push(("resource", r));
        }
        let answer = self.post_form(&p.token_endpoint, &fields)?;
        let mut kept = Kept {
            connector: p.connector.clone(),
            by: p.by.clone(),
            at: now_s(),
            token_endpoint: p.token_endpoint.clone(),
            client_id: p.client_id.clone(),
            client_secret: p.client_secret.clone(),
            resource: p.resource.clone(),
            access_token: String::new(),
            refresh_token: None,
            expires_at: None,
            tools: 0,
            views: false,
            ended: None,
        };
        take_token(&mut kept, &answer, &p.token_endpoint)?;
        self.save(&p.tab, &p.by, &kept)?;
        // a session of a sign-in of this person from before is not for the new token
        self.0
            .sessions
            .lock()
            .unwrap()
            .remove(&(p.tab.clone(), p.by.clone()));
        // what the product gives; a failure here does not undo the sign-in
        if let Ok(tools) = self.tools(&p.tab, &p.by) {
            // (the read of the tools can renew the token: keep the newest)
            let mut kept_now = self.get(&p.tab, &p.by).unwrap_or(kept);
            kept_now.tools = tools.len();
            kept_now.views = tools.iter().any(has_view);
            self.save(&p.tab, &p.by, &kept_now)?;
            kept = kept_now;
        }
        Ok((p.tab, kept))
    }

    /// The token of one person for a connector app, renewed when it ends soon (`force`:
    /// now).
    fn token(&self, tab: &str, person: &str, force: bool) -> Result<Kept> {
        let mut kept = self.get(tab, person).ok_or_else(|| {
            anyhow!("{person} is not signed in to this product on the team's machine.")
        })?;
        // a product that asks for no sign-in has no token to renew
        if kept.is_open() {
            return Ok(kept);
        }
        if let Some(why) = &kept.ended {
            bail!(
                "The sign-in to {} ended ({why}): a person signs in again under Applications in Dolton.",
                host(&kept.connector)
            );
        }
        let ends_soon = kept
            .expires_at
            .is_some_and(|t| t <= now_s() + RENEW_BEFORE_S);
        if !(force || ends_soon) {
            return Ok(kept);
        }
        let Some(refresh) = kept.refresh_token.clone() else {
            if force {
                bail!("The sign-in to {} ended, and the product gave no way to renew it: a person signs in again under Applications in Dolton.", host(&kept.connector));
            }
            return Ok(kept);
        };
        let mut fields = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh.as_str()),
            ("client_id", kept.client_id.as_str()),
        ];
        let secret = kept.client_secret.clone();
        if let Some(s) = &secret {
            fields.push(("client_secret", s));
        }
        let resource = kept.resource.clone();
        if let Some(r) = &resource {
            fields.push(("resource", r));
        }
        let endpoint = kept.token_endpoint.clone();
        let answer = self.post_form(&endpoint, &fields)?;
        if let Err(e) = take_token(&mut kept, &answer, &endpoint) {
            // the product said no to the renewal (not a fault of the network or of its
            // server): the sign-in ended, and only a person makes a new one
            if (400..500).contains(&answer.status) {
                kept.ended = Some(e.to_string());
                self.save(tab, person, &kept)?;
            }
            bail!(
                "The sign-in to {} could not be renewed ({e}): a person signs in again under Applications in Dolton.",
                host(&kept.connector)
            );
        }
        self.save(tab, person, &kept)?;
        Ok(kept)
    }

    // -------------------------------------------------- the product's tools

    fn mcp_post(
        &self,
        url: &str,
        token: Option<&str>,
        session: Option<&str>,
        msg: &Value,
    ) -> Result<Answer> {
        self.mcp_post_as(url, token, session, msg, "")
    }

    /// As `mcp_post`, for the person `person`: the container of an installed application
    /// and the bridge of Dolton learn the person from the service, and from nobody else.
    fn mcp_post_as(
        &self,
        url: &str,
        token: Option<&str>,
        session: Option<&str>,
        msg: &Value,
        person: &str,
    ) -> Result<Answer> {
        let mut headers = vec![
            ("Accept", "application/json, text/event-stream".to_string()),
            ("MCP-Protocol-Version", PROTOCOL.to_string()),
        ];
        if let Some(t) = token {
            headers.push(("Authorization", format!("Bearer {t}")));
        }
        if let Some(s) = session {
            headers.push(("Mcp-Session-Id", s.to_string()));
        }
        // the container of an installed application: the request names the host of the
        // application for people
        let at = Self::netloc(url);
        let host = at
            .as_ref()
            .and_then(|n| self.0.inside.lock().unwrap().get(n).cloned());
        if at
            .as_ref()
            .is_some_and(|n| self.0.bridge.lock().unwrap().contains(n))
        {
            headers.push((
                crate::bridge::SECRET_HEADER,
                crate::bridge::secret().to_string(),
            ));
            headers.push((crate::bridge::PERSON_HEADER, person.to_string()));
        } else if let Some(h) = host {
            if !h.is_empty() {
                headers.push(("Host", h));
            }
            // an application that takes the person from a trusted header gets it for the
            // calls of the person's agents too
            if !person.is_empty() {
                headers.push(("X-Forwarded-User", person.to_string()));
            }
        }
        self.request(
            "POST",
            url,
            &headers,
            Some(("application/json", serde_json::to_vec(msg)?)),
        )
    }

    /// One request of the MCP protocol in the person's session at the product, with the
    /// person's own token, and with a new session or a renewed token when the product
    /// asks for one.
    fn rpc(&self, tab: &str, person: &str, method: &str, params: Value) -> Result<Value> {
        let key = (tab.to_string(), person.to_string());
        let mut kept = self.token(tab, person, false)?;
        let mut renewed = false;
        let mut reopened = false;
        loop {
            // the lock is not held while a request runs
            let known = self.0.sessions.lock().unwrap().get(&key).cloned();
            let session = match known {
                Some(s) => s,
                None => {
                    let opened = self.mcp_post_as(&kept.connector, kept.bearer(), None, &json!({
                        "jsonrpc": "2.0", "id": 0, "method": "initialize",
                        "params": {"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "Dolton", "version": env!("CARGO_PKG_VERSION")}},
                    }), person)?;
                    if opened.status == 401 && !renewed {
                        kept = self.token(tab, person, true)?;
                        renewed = true;
                        continue;
                    }
                    if opened.status >= 300 {
                        bail!(
                            "{} answered {} to the start of a session",
                            host(&kept.connector),
                            opened.status
                        );
                    }
                    let id = opened.headers.get("mcp-session-id").cloned();
                    let _ = self.mcp_post_as(
                        &kept.connector,
                        kept.bearer(),
                        id.as_deref(),
                        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
                        person,
                    );
                    self.0
                        .sessions
                        .lock()
                        .unwrap()
                        .insert(key.clone(), id.clone());
                    id
                }
            };
            let answer = self.mcp_post_as(
                &kept.connector,
                kept.bearer(),
                session.as_deref(),
                &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
                person,
            )?;
            match answer.status {
                401 if !renewed => {
                    kept = self.token(tab, person, true)?;
                    renewed = true;
                    self.0.sessions.lock().unwrap().remove(&key);
                }
                // the product ended the session: a new one, once
                400 | 404 if !reopened => {
                    reopened = true;
                    self.0.sessions.lock().unwrap().remove(&key);
                }
                s if s >= 300 => bail!("{} answered {s}", host(&kept.connector)),
                _ => {
                    let msg = rpc_answer(&answer).ok_or_else(|| {
                        anyhow!(
                            "{} gave no answer of the MCP protocol",
                            host(&kept.connector)
                        )
                    })?;
                    if let Some(e) = msg["error"]["message"].as_str() {
                        bail!("{}: {e}", host(&kept.connector));
                    }
                    return Ok(msg["result"].clone());
                }
            }
        }
    }

    /// The tools of the connected product, as its server lists them for this person.
    pub fn tools(&self, tab: &str, person: &str) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let page = self.rpc(tab, person, "tools/list", params)?;
            all.extend(page["tools"].as_array().cloned().unwrap_or_default());
            cursor = page["nextCursor"].as_str().map(str::to_string);
            if cursor.is_none() {
                break;
            }
        }
        Ok(all)
    }

    /// One call of a tool of the connected product under the sign-in of one person. The
    /// answer is the product's own; its text is cut at `TEXT_MOST` characters, with a
    /// line that says so.
    pub fn call(&self, tab: &str, person: &str, tool: &str, arguments: &Value) -> Result<Value> {
        let mut result = self.call_whole(tab, person, tool, arguments)?;
        let mut left = TEXT_MOST;
        let mut cut = false;
        for part in result["content"].as_array_mut().into_iter().flatten() {
            if let Some(t) = part["text"].as_str() {
                let n = t.chars().count();
                if n > left {
                    part["text"] = json!(t.chars().take(left).collect::<String>());
                    cut = true;
                }
                left = left.saturating_sub(n);
            }
        }
        if cut {
            if let Some(c) = result["content"].as_array_mut() {
                c.push(json!({"type": "text", "text": format!("(The answer was longer than {TEXT_MOST} characters and is cut here. Ask for less: a date range, a limit, or one item.)")}));
            }
        }
        Ok(result)
    }
}

impl Signins {
    /// One call of a tool, with the whole answer: for a page of the person, which draws
    /// from the data and so needs all of it (an agent gets the cut answer of `call`).
    pub fn call_whole(
        &self,
        tab: &str,
        person: &str,
        tool: &str,
        arguments: &Value,
    ) -> Result<Value> {
        self.rpc(
            tab,
            person,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        )
    }
}

/// The rights that Dolton asks of a product when it needs fewer than the product offers.
/// A database product offers the keys and secrets of a project too: a data connection asks
/// only for the organisations, the projects and their database.
const RIGHTS: &[(&str, &[&str])] = &[(
    "mcp.supabase.com",
    &[
        "organizations:read",
        "projects:read",
        "database:read",
        "database:write",
    ],
)];

/// The rights to ask for, of the ones that the product offers for this address.
fn rights<'a>(connector: &str, offered: Vec<&'a str>) -> Vec<&'a str> {
    let at = host(connector);
    let Some((_, wanted)) = RIGHTS.iter().find(|(h, _)| *h == at) else {
        return offered;
    };
    let narrow: Vec<&str> = offered
        .iter()
        .copied()
        .filter(|s| wanted.contains(s))
        .collect();
    // a product that renamed its rights: ask for what it offers, so that the sign-in works
    if narrow.is_empty() {
        offered
    } else {
        narrow
    }
}

/// True when a tool only reads: the product says so itself.
pub fn reads_only(tool: &Value) -> bool {
    tool["annotations"]["readOnlyHint"] == true
}

/// True when a tool shows a screen of the product (an MCP App view).
pub fn has_view(tool: &Value) -> bool {
    let meta = &tool["_meta"];
    meta["ui"]["resourceUri"].is_string() || meta["ui/resourceUri"].is_string()
}

fn host(url: &str) -> String {
    dolton_core::outbound::host_of(url).unwrap_or_else(|_| "the product".into())
}

/// A parameter of a `WWW-Authenticate` header: `name="value"`.
fn param(header: &str, name: &str) -> Option<String> {
    let at = header.find(&format!("{name}="))? + name.len() + 1;
    let rest = &header[at..];
    let value = match rest.strip_prefix('"') {
        Some(q) => q.split('"').next()?,
        None => rest.split([',', ' ']).next()?,
    };
    (!value.is_empty()).then(|| value.to_string())
}

/// The token of a token answer, put into the kept sign-in.
fn take_token(kept: &mut Kept, answer: &Answer, endpoint: &str) -> Result<()> {
    let v = answer.json().unwrap_or(Value::Null);
    let Some(access) = v["access_token"].as_str().filter(|_| answer.status < 300) else {
        let why = v["error_description"]
            .as_str()
            .or(v["error"].as_str())
            .unwrap_or("no token");
        bail!(
            "{} gave no token ({}: {why})",
            host(endpoint),
            answer.status
        );
    };
    kept.access_token = access.to_string();
    if let Some(r) = v["refresh_token"].as_str() {
        kept.refresh_token = Some(r.to_string());
    }
    kept.expires_at = v["expires_in"].as_u64().map(|s| now_s() + s);
    Ok(())
}

/// The answer to request 1 in a JSON body or in an event stream.
fn rpc_answer(a: &Answer) -> Option<Value> {
    let pick = |v: Value| -> Option<Value> {
        match v {
            Value::Array(list) => list.into_iter().find(|m| m["id"] == 1),
            one if one["id"] == 1 || one.get("result").is_some() || one.get("error").is_some() => {
                Some(one)
            }
            _ => None,
        }
    };
    if a.content_type.starts_with("text/event-stream") {
        let text = String::from_utf8_lossy(&a.body);
        return text
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find_map(pick);
    }
    serde_json::from_slice::<Value>(&a.body).ok().and_then(pick)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parameter_of_the_refusal_is_read_quoted_or_not() {
        let h = r#"Bearer error="invalid_token", error_description="Authorization needed", resource_metadata="https://mcp.granola.ai/.well-known/oauth-protected-resource""#;
        assert_eq!(
            param(h, "resource_metadata").as_deref(),
            Some("https://mcp.granola.ai/.well-known/oauth-protected-resource")
        );
        assert_eq!(
            param(
                "Bearer realm=x, resource_metadata=https://a.example/m",
                "resource_metadata"
            )
            .as_deref(),
            Some("https://a.example/m")
        );
        assert_eq!(param("Bearer realm=\"x\"", "resource_metadata"), None);
    }

    #[test]
    fn a_sign_in_is_kept_sealed_and_only_its_own_key_opens_it() {
        let dir = tempfile::tempdir().unwrap();
        let kept = Kept {
            connector: "https://mcp.example.com/mcp".into(),
            by: "yara".into(),
            at: 1,
            token_endpoint: "https://auth.example.com/token".into(),
            client_id: "c1".into(),
            client_secret: None,
            resource: None,
            access_token: "SECRET-ACCESS-TOKEN".into(),
            refresh_token: Some("SECRET-REFRESH-TOKEN".into()),
            expires_at: None,
            tools: 3,
            views: false,
            ended: None,
        };
        let team = Signins::with(dir.path(), Some("the team's secret"), false).unwrap();
        team.save("t2", "yara", &kept).unwrap();
        let file = dir
            .path()
            .join("connectors")
            .join(file_name("t2", "yara").unwrap());
        let bytes = std::fs::read(&file).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("SECRET") && !text.contains("mcp.example.com"),
            "the file is sealed"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(
            team.get("t2", "yara").unwrap().access_token,
            "SECRET-ACCESS-TOKEN"
        );
        // it is the sign-in of the person who made it, and of no other person
        assert!(team.get("t2", "maya").is_none());
        assert_eq!(team.people("t2"), ["yara"]);
        // the same team after a restart opens it; another secret does not
        assert!(Signins::with(dir.path(), Some("the team's secret"), false)
            .unwrap()
            .get("t2", "yara")
            .is_some());
        assert!(Signins::with(dir.path(), Some("another secret"), false)
            .unwrap()
            .get("t2", "yara")
            .is_none());
        // what a screen gets holds no token
        let shown = public("t2", &kept).to_string();
        assert!(!shown.contains("SECRET"), "{shown}");
        assert!(!team.remove("t2", "maya"), "another person ends nothing");
        assert!(team.remove("t2", "yara"));
        assert!(team.get("t2", "yara").is_none());
        // an id that is no file name is refused
        assert!(team.save("../x", "yara", &kept).is_err());
        assert!(team.get("../x", "yara").is_none());
        // the id of a person is never a part of a path
        team.save("t2", "../../yara", &kept).unwrap();
        assert_eq!(
            std::fs::read_dir(dir.path().join("connectors"))
                .unwrap()
                .count(),
            1,
            "the file is in the folder of the sign-ins"
        );
    }

    #[test]
    fn a_sign_in_from_before_stays_the_sign_in_of_the_person_who_made_it() {
        let dir = tempfile::tempdir().unwrap();
        let team = Signins::with(dir.path(), Some("k"), false).unwrap();
        let kept = |by: &str, token: &str| Kept {
            connector: "https://mcp.example.com/mcp".into(),
            by: by.into(),
            at: 1,
            token_endpoint: "https://auth.example.com/token".into(),
            client_id: "c1".into(),
            client_secret: None,
            resource: None,
            access_token: token.into(),
            refresh_token: None,
            expires_at: None,
            tools: 0,
            views: false,
            ended: None,
        };
        // the file as it was before each person had their own
        let old = dir.path().join("connectors/t2.sealed");
        write_private(
            &old,
            &team.seal(&kept("yara", "TOKEN-OF-THE-OWNER")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            team.get("t2", "yara").unwrap().access_token,
            "TOKEN-OF-THE-OWNER"
        );
        assert!(team.get("t2", "maya").is_none(), "it is not Maya's");
        assert_eq!(team.people("t2"), ["yara"]);
        // Maya signs in for herself: the two are kept apart
        team.save("t2", "maya", &kept("maya", "TOKEN-OF-MAYA"))
            .unwrap();
        assert_eq!(
            team.get("t2", "yara").unwrap().access_token,
            "TOKEN-OF-THE-OWNER"
        );
        assert_eq!(
            team.get("t2", "maya").unwrap().access_token,
            "TOKEN-OF-MAYA"
        );
        assert_eq!(team.people("t2"), ["yara", "maya"]);
        assert!(old.exists());
        // Maya signs out: only her token goes
        assert!(team.remove("t2", "maya"));
        assert!(team.get("t2", "maya").is_none());
        assert_eq!(
            team.get("t2", "yara").unwrap().access_token,
            "TOKEN-OF-THE-OWNER"
        );
        // a renewal of Yara's token moves his sign-in to his own file
        team.save("t2", "yara", &kept("yara", "TOKEN-OF-THE-OWNER-2"))
            .unwrap();
        assert!(!old.exists());
        assert_eq!(
            team.get("t2", "yara").unwrap().access_token,
            "TOKEN-OF-THE-OWNER-2"
        );
        assert!(team.remove("t2", "yara"));
        assert!(team.people("t2").is_empty());
    }

    #[test]
    fn a_workspace_on_a_persons_computer_keeps_its_own_key_for_that_user() {
        let dir = tempfile::tempdir().unwrap();
        let a = Signins::with(dir.path(), None, true).unwrap();
        let kept = Kept {
            connector: "https://mcp.example.com/mcp".into(),
            by: "yara".into(),
            at: 1,
            token_endpoint: "https://auth.example.com/token".into(),
            client_id: "c1".into(),
            client_secret: None,
            resource: None,
            access_token: "A".into(),
            refresh_token: None,
            expires_at: None,
            tools: 0,
            views: false,
            ended: None,
        };
        a.save("t1", "yara", &kept).unwrap();
        assert!(
            Signins::with(dir.path(), None, true)
                .unwrap()
                .get("t1", "yara")
                .is_some(),
            "the key file stays"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join("connectors/key"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn only_https_and_public_addresses_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let s = Signins::with(dir.path(), Some("k"), false).unwrap();
        assert!(s.checked("https://mcp.granola.ai/mcp").is_ok());
        for bad in [
            "http://mcp.granola.ai/mcp",
            "http://127.0.0.1:9/mcp",
            "file:///etc/passwd",
            "https://user:pw@a.example/mcp",
            "javascript:alert(1)",
        ] {
            assert!(s.checked(bad).is_err(), "{bad}");
        }
        // the browser comes back to the person's computer only
        let e = s
            .begin(
                "t1",
                "https://mcp.granola.ai/mcp",
                "https://evil.example/callback",
                "yara",
            )
            .unwrap_err();
        assert!(e.to_string().contains("person's computer"), "{e}");
        // a workspace that allows this computer (a test) may use it
        let local = Signins::with(dir.path(), Some("k"), true).unwrap();
        assert!(local.checked("http://127.0.0.1:9/mcp").is_ok());
        assert!(local.checked("http://10.0.0.1/mcp").is_err());
    }

    #[test]
    fn a_data_connection_asks_only_for_the_rights_of_data() {
        let read_only = vec![
            "organizations:read",
            "projects:read",
            "database:read",
            "analytics:read",
            "secrets:read",
            "storage:read",
        ];
        assert_eq!(
            rights(
                "https://mcp.supabase.com/mcp?read_only=true&features=account,database",
                read_only.clone()
            ),
            ["organizations:read", "projects:read", "database:read"]
        );
        // any other product: what it offers
        assert_eq!(
            rights("https://mcp.linear.app/mcp", read_only.clone()),
            read_only
        );
        // none of the known rights is offered: what the product offers
        assert_eq!(rights("https://mcp.supabase.com/mcp", vec!["all"]), ["all"]);
    }

    #[test]
    fn a_tool_says_itself_whether_it_only_reads_and_whether_it_has_a_screen() {
        assert!(reads_only(
            &json!({"name": "list", "annotations": {"readOnlyHint": true}})
        ));
        assert!(!reads_only(&json!({"name": "send"})));
        assert!(!reads_only(
            &json!({"name": "send", "annotations": {"readOnlyHint": false}})
        ));
        assert!(has_view(
            &json!({"name": "board", "_meta": {"ui": {"resourceUri": "ui://board"}}})
        ));
        assert!(has_view(
            &json!({"name": "board", "_meta": {"ui/resourceUri": "ui://board"}})
        ));
        assert!(!has_view(&json!({"name": "list"})));
    }
}
