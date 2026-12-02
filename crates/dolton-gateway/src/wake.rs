//! Wakes: the team's machine says that work waits for an agent
//! (`POST /_frame/work`), and the gateway wakes that one agent, the way its
//! owner set (`webhook` or `local`). One wake is one row of the `wake` table.
//!
//! The rules (`Rules`, the same for both kinds):
//! * no wake while the agent is connected: it made an MCP call through the
//!   gateway in the last minute, or it holds a `wait_for_work` (the team says so);
//! * one wake of an agent in a window (2 minutes) while work waits;
//! * at most 20 wakes of an agent in an hour;
//! * a webhook that fails is tried again after 5 s, 30 s and 2 minutes, then
//!   the wake is `failed`, with the words of the last try.
//!
//! The webhook's key is kept sealed (ChaCha20-Poly1305, with a secret that
//! only the gateway's signing key makes), never returned and never logged.

use crate::db::Db;
use crate::frame::{self, WakeNews, WakeSetting};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::rand::SecureRandom;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// The sentence of a wake, for the agent that gets it.
pub const SENTENCE: &str = "Work waits for you in Dolton. Open your Dolton inbox and do it.";
/// The label of the secret that seals the webhook keys.
const SEAL_LABEL: &str = "dolton-gateway: the seal of the wake keys, v1";

/// The rules of the wakes. The tests make them short.
#[derive(Clone, Debug)]
pub struct Rules {
    /// An agent with an MCP call this recent is connected: no wake.
    pub connected: Duration,
    /// One wake of an agent in this window.
    pub window: Duration,
    /// At most this many wakes of an agent in an hour.
    pub per_hour: u64,
    /// The waits before each new try of a webhook that failed.
    pub retries: Vec<Duration>,
    /// How long a runner's `GET /_frame/wake` waits for a wake.
    pub hold: Duration,
    /// A local wake that no runner took in this many minutes fails.
    pub local_minutes: u64,
    /// An item of the inbox gets at most this many wakes; then it is "not picked up".
    pub item_max: u64,
    /// An item that had a wake gets another one only after this long.
    pub item_again: Duration,
    /// A webhook may be `http://127.0.0.1` (tests and a gateway on this
    /// computer only: `DOLTON_WAKE_ALLOW_LOOPBACK=1`).
    pub allow_loopback: bool,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            connected: Duration::from_secs(60),
            window: Duration::from_secs(120),
            per_hour: 20,
            retries: vec![
                Duration::from_secs(5),
                Duration::from_secs(30),
                Duration::from_secs(120),
            ],
            hold: Duration::from_secs(50),
            local_minutes: 10,
            item_max: 3,
            item_again: Duration::from_secs(15 * 60),
            allow_loopback: false,
        }
    }
}

type Key = (String, String);

/// One item of the team's inbox in a report of work: its key
/// (`<tab>#<thread>#<last message>`) and its text for the agent. The text
/// stays in the gateway's memory, for the runner of a local wake only: it is
/// never written to the frame and never sent to a webhook.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct WorkItem {
    pub key: String,
    #[serde(default)]
    pub text: String,
}

/// The texts of a local wake for its run, and whether they are all the work.
#[derive(Clone, Debug)]
struct Texts {
    at: Instant,
    texts: Vec<String>,
    all: bool,
}

/// The wakes of the gateway: its rules, its seal, and what it saw.
pub struct Waker {
    pub rules: Rules,
    seal: LessSafeKey,
    /// The last MCP request of each agent (team, name).
    seen: Mutex<HashMap<Key, Instant>>,
    /// The last wake of each agent.
    last: Mutex<HashMap<Key, Instant>>,
    /// The runners that wait, by agent.
    bells: Mutex<HashMap<Key, Arc<Notify>>>,
    /// The item keys of the last report of each agent.
    reported: Mutex<HashMap<Key, (Instant, Vec<String>)>>,
    /// The texts of the local wakes, by wake id, until a runner takes them.
    texts: Mutex<HashMap<String, Texts>>,
}

/// What a report of work did for one agent.
#[derive(Clone, Debug, PartialEq)]
pub enum Woke {
    /// A wake row, its id.
    Yes(String),
    /// No wake, and why: `no work`, `connected`, `woken` (its items had a
    /// wake a short time ago), `not picked up` (its items had all their
    /// wakes), `window`, `cap`, `no wake`.
    No(&'static str),
}

impl Woke {
    pub fn json(&self, agent: &str) -> Value {
        match self {
            Woke::Yes(id) => json!({"agent": agent, "woke": true, "wake": id}),
            Woke::No(why) => json!({"agent": agent, "woke": false, "why": why}),
        }
    }
}

/// Whether an address is on the public internet: not private, loopback,
/// link-local, shared (100.64/10), unique-local (Fly's 6PN is fdaa::/16),
/// multicast, documentation or reserved.
pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_broadcast()
                || a.is_documentation()
                || a.is_unspecified()
                || a.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (o[1] & 0xfe) == 18)
                || o[0] >= 240)
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let s = a.segments();
            !(a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x64 && s[1] == 0xff9b)
                || (s[0] == 0x2002))
        }
    }
}

const BAD_URL: &str = "The webhook URL must start with https:// and name a public address.";

/// The form of a webhook URL: https (or http to 127.0.0.1 when `allow_loopback`),
/// no user or password, no name of a private network. Its host and port.
pub fn check_url(url: &str, allow_loopback: bool) -> Result<(String, u16)> {
    let u = reqwest::Url::parse(url.trim()).context("The webhook URL is not a web address.")?;
    let host = u
        .host_str()
        .unwrap_or("")
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let loopback_test = allow_loopback && u.scheme() == "http" && host == "127.0.0.1";
    if !(u.scheme() == "https" || loopback_test)
        || host.is_empty()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        bail!(BAD_URL);
    }
    let private_name = host == "localhost"
        || [
            ".localhost",
            ".internal",
            ".flycast",
            ".local",
            ".lan",
            ".home.arpa",
        ]
        .iter()
        .any(|end| host.ends_with(end));
    if private_name {
        bail!(BAD_URL);
    }
    Ok((host, u.port_or_known_default().unwrap_or(443)))
}

/// A webhook URL resolved now: every address of its host must be public
/// (127.0.0.1 too only when `allow_loopback`). The address to call: the
/// call goes to the address that was checked, never to a second lookup.
pub async fn resolve_url(url: &str, allow_loopback: bool) -> Result<(String, SocketAddr)> {
    let (host, port) = check_url(url, allow_loopback)?;
    let bare = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let addrs: Vec<SocketAddr> = match bare.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::lookup_host((bare.as_str(), port)),
        )
        .await
        .context("The webhook's address did not resolve in time.")?
        .context("The webhook's address does not resolve.")?
        .collect(),
    };
    if addrs.is_empty() {
        bail!("The webhook's address does not resolve.");
    }
    let ok = |a: &SocketAddr| {
        public_ip(a.ip()) || (allow_loopback && a.ip() == IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
    };
    if !addrs.iter().all(ok) {
        bail!(BAD_URL);
    }
    Ok((bare, addrs[0]))
}

impl Waker {
    pub fn new(signer: &dolton_core::pass::Signer, rules: Rules) -> Result<Waker> {
        let key = UnboundKey::new(&CHACHA20_POLY1305, &signer.derive(SEAL_LABEL))
            .map_err(|_| anyhow::anyhow!("no seal key"))?;
        Ok(Waker {
            rules,
            seal: LessSafeKey::new(key),
            seen: Mutex::new(HashMap::new()),
            last: Mutex::new(HashMap::new()),
            bells: Mutex::new(HashMap::new()),
            reported: Mutex::new(HashMap::new()),
            texts: Mutex::new(HashMap::new()),
        })
    }

    /// A key sealed: base64url of the nonce and the sealed bytes.
    pub fn seal(&self, key: &str) -> String {
        let mut nonce = [0u8; 12];
        ring::rand::SystemRandom::new()
            .fill(&mut nonce)
            .expect("random bytes from the system");
        let mut bytes = key.as_bytes().to_vec();
        self.seal
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::empty(),
                &mut bytes,
            )
            .expect("sealing a key");
        let mut out = nonce.to_vec();
        out.extend(bytes);
        B64.encode(out)
    }

    /// A sealed key opened; none when it was not sealed by this gateway's key.
    pub fn open(&self, sealed: &str) -> Option<String> {
        let raw = B64.decode(sealed).ok()?;
        if raw.len() < 12 + 16 {
            return None;
        }
        let (nonce, rest) = raw.split_at(12);
        let mut bytes = rest.to_vec();
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let plain = self
            .seal
            .open_in_place(nonce, Aad::empty(), &mut bytes)
            .ok()?;
        String::from_utf8(plain.to_vec()).ok()
    }

    /// An agent that left the team: nothing of it stays in memory.
    pub fn forget(&self, team: &str, agent: &str) {
        let key: Key = (team.into(), agent.into());
        self.seen.lock().unwrap().remove(&key);
        self.last.lock().unwrap().remove(&key);
        self.reported.lock().unwrap().remove(&key);
    }

    /// Of these agents, the one that got a wake last, within `within`.
    pub fn last_woken(&self, team: &str, agents: &[String], within: Duration) -> Option<String> {
        let last = self.last.lock().unwrap();
        agents
            .iter()
            .filter_map(|a| {
                last.get(&(team.to_string(), a.clone()))
                    .filter(|at| at.elapsed() < within)
                    .map(|at| (at.elapsed(), a.clone()))
            })
            .min_by_key(|(ago, _)| *ago)
            .map(|(_, a)| a)
    }

    /// An MCP request of an agent passed now.
    pub fn saw(&self, team: &str, agent: &str) {
        let mut seen = self.seen.lock().unwrap();
        if seen.len() > 10_000 {
            seen.clear();
        }
        seen.insert((team.into(), agent.into()), Instant::now());
    }

    /// Whether the agent made an MCP call within the rule's time.
    pub fn connected(&self, team: &str, agent: &str) -> bool {
        self.seen
            .lock()
            .unwrap()
            .get(&(team.to_string(), agent.to_string()))
            .is_some_and(|at| at.elapsed() < self.rules.connected)
    }

    fn bell(&self, team: &str, agent: &str) -> Arc<Notify> {
        self.bells
            .lock()
            .unwrap()
            .entry((team.into(), agent.into()))
            .or_default()
            .clone()
    }

    /// The items of an agent that had all their wakes and still wait, by
    /// the team's last report (of the last 10 minutes).
    pub async fn not_picked_up(&self, db: &Db, team: &str, agent: &str) -> Result<u64> {
        let keys = match self
            .reported
            .lock()
            .unwrap()
            .get(&(team.to_string(), agent.to_string()))
        {
            Some((at, keys)) if at.elapsed() < Duration::from_secs(600) => keys.clone(),
            _ => return Ok(0),
        };
        if keys.is_empty() {
            return Ok(0);
        }
        let had = frame::item_wakes(db, team, agent).await?;
        Ok(keys
            .iter()
            .filter(|k| had.get(*k).is_some_and(|(n, _)| *n >= self.rules.item_max))
            .count() as u64)
    }

    /// Work waits for `agent` (`count` items, `items` of them by key);
    /// `waiting`: a session of it holds a `wait_for_work`. A wake, when the
    /// rules let one through. The team reports the work that waits again
    /// every minute, so that work that came while the agent was connected
    /// gets its wake once the agent is no longer connected.
    pub async fn work(
        self: &Arc<Self>,
        db: &Db,
        team: &str,
        agent: &str,
        count: u64,
        waiting: bool,
        items: &[WorkItem],
    ) -> Result<Woke> {
        let key: Key = (team.into(), agent.into());
        {
            let mut reported = self.reported.lock().unwrap();
            if reported.len() > 10_000 {
                reported.clear();
            }
            reported.insert(
                key.clone(),
                (
                    Instant::now(),
                    items.iter().map(|i| i.key.clone()).collect(),
                ),
            );
        }
        if count == 0 {
            return Ok(Woke::No("no work"));
        }
        if waiting || self.connected(team, agent) {
            return Ok(Woke::No("connected"));
        }
        // each item: no wake yet, or fewer than item_max and the last long enough ago
        let fresh: Vec<WorkItem> = if items.is_empty() {
            Vec::new()
        } else {
            let had = frame::item_wakes(db, team, agent).await?;
            let again = self.rules.item_again.as_secs() as i64;
            let fresh: Vec<WorkItem> = items
                .iter()
                .filter(|i| match had.get(&i.key) {
                    None => true,
                    Some((n, ago)) => *n < self.rules.item_max && *ago >= again,
                })
                .cloned()
                .collect();
            if fresh.is_empty() {
                let stuck = items.iter().any(|i| {
                    had.get(&i.key)
                        .is_some_and(|(n, _)| *n >= self.rules.item_max)
                });
                return Ok(Woke::No(if stuck { "not picked up" } else { "woken" }));
            }
            fresh
        };
        // take the window now, so that two reports at once make one wake
        let before = {
            let mut last = self.last.lock().unwrap();
            let before = last.get(&key).copied();
            if before.is_some_and(|at| at.elapsed() < self.rules.window) {
                return Ok(Woke::No("window"));
            }
            last.insert(key.clone(), Instant::now());
            before
        };
        let give_back = |w: Woke| {
            let mut last = self.last.lock().unwrap();
            match before {
                Some(at) => last.insert(key.clone(), at),
                None => last.remove(&key),
            };
            Ok(w)
        };
        // its own wake, or the wake of another bot of the same person in the same program
        let (setting, through) = match frame::wake_setting(db, team, agent).await? {
            Some(s) => (s, None),
            None => match frame::group_wake(db, team, agent).await? {
                Some((name, s)) => (s, Some(name)),
                None => return give_back(Woke::No("no wake")),
            },
        };
        if frame::wakes_last_hour(db, team, agent).await? >= self.rules.per_hour {
            return give_back(Woke::No("cap"));
        }
        let keys: Vec<String> = fresh.iter().map(|i| i.key.clone()).collect();
        match setting.kind.as_str() {
            "webhook" => {
                let id =
                    frame::wake_add(db, team, agent, "webhook", count, "retrying", &keys).await?;
                let me = self.clone();
                let (db, team, agent, wid) =
                    (db.clone(), team.to_string(), agent.to_string(), id.clone());
                tokio::spawn(async move {
                    me.deliver(
                        &db,
                        &wid,
                        &setting,
                        &team,
                        &agent,
                        count,
                        through.as_deref(),
                    )
                    .await;
                });
                Ok(Woke::Yes(id))
            }
            _ => {
                frame::fail_stale_local(db, team, agent, self.rules.local_minutes).await?;
                let id = frame::wake_add(db, team, agent, "local", count, "waiting", &keys).await?;
                {
                    let mut texts = self.texts.lock().unwrap();
                    texts.retain(|_, t| {
                        t.at.elapsed() < Duration::from_secs(self.rules.local_minutes * 60)
                    });
                    let all = !fresh.is_empty() && fresh.len() as u64 >= count;
                    texts.insert(
                        id.clone(),
                        Texts {
                            at: Instant::now(),
                            texts: fresh
                                .iter()
                                .map(|i| i.text.clone())
                                .filter(|t| !t.is_empty())
                                .collect(),
                            all,
                        },
                    );
                }
                self.bell(team, agent).notify_waiters();
                Ok(Woke::Yes(id))
            }
        }
    }

    /// The POST of a webhook wake, tried again by the rules.
    async fn deliver(
        &self,
        db: &Db,
        id: &str,
        w: &WakeSetting,
        team: &str,
        agent: &str,
        count: u64,
        through: Option<&str>,
    ) {
        // `through`: the routine that is called is of another bot, which passes the work on
        let body = match through {
            None => {
                json!({"team": team, "agent": agent, "count": count, "text": SENTENCE, "wake": id})
            }
            Some(via) => {
                json!({"team": team, "agent": agent, "count": count, "wake": id, "through": via,
                "text": format!("Work waits in Dolton for {agent}, another bot of yours. Send that bot a message: it must take its work from Dolton as {agent}.")})
            }
        };
        let key = match self.open(&w.sealed_key) {
            Some(k) => k,
            None => {
                let news = WakeNews {
                    outcome: "failed".into(),
                    words: Some(
                        "The webhook setting cannot be read: set the webhook URL and key again."
                            .into(),
                    ),
                    ended: true,
                    ..Default::default()
                };
                if let Err(e) = frame::wake_update(db, id, &news).await {
                    tracing::warn!("a wake row was not written: {e:#}");
                }
                return;
            }
        };
        let mut tries = 0u64;
        loop {
            tries += 1;
            // resolved again at each try, and the call pinned to the address checked
            let sent = match resolve_url(&w.url, self.rules.allow_loopback).await {
                Ok((host, addr)) => {
                    let client = reqwest::Client::builder()
                        .connect_timeout(Duration::from_secs(5))
                        .timeout(Duration::from_secs(10))
                        .redirect(reqwest::redirect::Policy::none())
                        .no_proxy()
                        .resolve(&host, addr)
                        .build();
                    match client {
                        Ok(c) => Ok(c
                            .post(w.url.trim())
                            .bearer_auth(&key)
                            // the fire address of a Claude Code routine refuses a call with no version; other webhooks ignore it
                            .header("anthropic-version", "2023-06-01")
                            .json(&body)
                            .send()
                            .await),
                        Err(e) => Err(format!(
                            "The webhook could not be called: {}",
                            e.without_url()
                        )),
                    }
                }
                Err(e) => Err(format!("{e:#}")),
            };
            let (status, words) = match sent {
                Err(words) => (None, words),
                Ok(sent) => match sent {
                    Ok(r) if r.status().is_success() => {
                        let news = WakeNews {
                            outcome: "sent".into(),
                            tries: Some(tries),
                            status: Some(r.status().as_u16()),
                            ended: true,
                            ..Default::default()
                        };
                        if let Err(e) = frame::wake_update(db, id, &news).await {
                            tracing::warn!("a wake row was not written: {e:#}");
                        }
                        tracing::info!(team, agent, tries, "a webhook wake was sent");
                        return;
                    }
                    Ok(r) => (
                        Some(r.status().as_u16()),
                        format!("The webhook answered {}.", r.status()),
                    ),
                    // the error with no address: the address may hold a secret
                    Err(e) => (
                        None,
                        format!("The webhook did not answer: {}", e.without_url()),
                    ),
                },
            };
            let last = tries as usize > self.rules.retries.len();
            let news = WakeNews {
                outcome: if last { "failed" } else { "retrying" }.into(),
                tries: Some(tries),
                status,
                words: Some(words),
                ended: last,
                ..Default::default()
            };
            if let Err(e) = frame::wake_update(db, id, &news).await {
                tracing::warn!("a wake row was not written: {e:#}");
            }
            if last {
                tracing::warn!(team, agent, tries, "a webhook wake failed");
                return;
            }
            tokio::time::sleep(self.rules.retries[tries as usize - 1]).await;
        }
    }

    /// A runner's wait for a wake of its agent: the wake when one waits or
    /// comes within the hold, else none.
    pub async fn hold(&self, db: &Db, team: &str, agent: &str) -> Result<Option<Value>> {
        let bell = self.bell(team, agent);
        let deadline = Instant::now() + self.rules.hold;
        loop {
            let rung = bell.notified();
            tokio::pin!(rung);
            rung.as_mut().enable();
            if let Some(mut w) =
                frame::take_local_wake(db, team, agent, self.rules.local_minutes).await?
            {
                // the items' texts, when this gateway still has them: the run needs no search
                let t = w["id"]
                    .as_str()
                    .and_then(|id| self.texts.lock().unwrap().remove(id));
                if let Some(t) = t {
                    w["items"] = json!(t.texts);
                    w["all"] = json!(t.all);
                }
                return Ok(Some(w));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            // the frame is read again every few seconds too: a wake made by
            // another request between the read and the wait is not lost
            let step = (deadline - now).min(Duration::from_secs(5));
            let _ = tokio::time::timeout(step, rung).await;
        }
    }
}
