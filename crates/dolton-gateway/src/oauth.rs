//! Sign-in by approval: an agent's program (Claude Code, Grok Bot, any MCP
//! client) connects to the door with no token to paste. The program asks,
//! the owner of the team approves in the Dolton app (or on the page, when the
//! browser has their session), and the program gets a token of the agent the
//! owner chose. It is the MCP authorization flow (OAuth 2.1 with PKCE):
//!
//! | Route | For |
//! |---|---|
//! | `GET /.well-known/oauth-protected-resource[/mcp]` | where the door's sign-in is (RFC 9728) |
//! | `GET /.well-known/oauth-authorization-server[/mcp]` | the addresses of the sign-in (RFC 8414) |
//! | `POST /oauth/register` | a program names itself and gets a client id (RFC 7591) |
//! | `GET /oauth/authorize` | the page of one request: "Open Dolton to approve" |
//! | `GET /oauth/request/{id}` | the page asks whether the owner answered |
//! | `GET`, `POST /_frame/approvals/{id}` | the owner reads the request and answers it |
//! | `POST /oauth/token` | the program trades its code for the agent's token |
//!
//! A Grok bot says its name first (`crate::setup`): its request then names that agent.
//!
//! Nothing is stored for a program: its client id is its own name and return
//! addresses, signed by the gateway. A request lives 10 minutes and a code 2
//! minutes, in memory. The token is an ordinary token of the agent: the owner
//! sees it and revokes it like any other.

use crate::control::owner;
use crate::frame;
use crate::serve::{header_str, https, say, Gateway};
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ring::rand::SecureRandom;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The label of the secret that signs the client ids.
pub const LABEL: &str = "dolton-gateway: the sign-in by approval, v1";
const REQUEST_LIFE: Duration = Duration::from_secs(600);
const CODE_LIFE: Duration = Duration::from_secs(120);
/// At most this many requests wait at once: more are refused, not kept.
const REQUESTS_MOST: usize = 500;

/// A program that asks: its name for people and where it may be sent back.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Client {
    n: String,
    r: Vec<String>,
}

struct Pending {
    client_name: String,
    client_id: String,
    redirect_uri: String,
    state: String,
    challenge: String,
    at: Instant,
    /// The agent that the program says it is (`crate::setup`: the name that the person's
    /// browser kept for a Grok bot). A suggestion for the owner's answer only.
    hint: Option<String>,
    /// The owner's answer: the address the browser goes to.
    answer: Option<String>,
    /// A secret that only the browser which opened the request's page holds (a cookie).
    /// Only that browser reads the answer, and an owner in that browser needs no code.
    starter: String,
    /// The short code that the request's page shows. An owner who answers from another
    /// place (the Dolton app) gives it: they answer the request that is in front of them,
    /// not one that a stranger started and sent them a link to.
    code: String,
    /// Wrong codes so far.
    tries: u8,
}

/// The cookie of the browser that opened the page of a request.
fn ask_cookie(id: &str) -> String {
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    format!("dolton_ask_{safe}")
}

fn cookie_of(h: &HeaderMap, name: &str) -> String {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default()
}

/// Four digits for a person to read from one screen and type on another.
fn short_code() -> String {
    let mut b = [0u8; 2];
    ring::rand::SystemRandom::new()
        .fill(&mut b)
        .expect("the system gives random bytes");
    format!("{:04}", u16::from_be_bytes(b) % 10_000)
}

/// Where the program is sent back to, for the owner to read: "this computer" for a
/// program on the person's own computer, else the name of the host.
fn returns_to(redirect: &str) -> String {
    let rest = redirect.split_once("://").map(|(_, r)| r).unwrap_or("");
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = if host.starts_with('[') {
        host.split(']')
            .next()
            .map(|h| format!("{h}]"))
            .unwrap_or_default()
    } else {
        host.split(':').next().unwrap_or("").to_string()
    };
    match host.as_str() {
        "" => "an unknown place".into(),
        "127.0.0.1" | "localhost" | "[::1]" => "this computer".into(),
        _ => host,
    }
}

const TRIES_MOST: u8 = 5;

struct Grant {
    team: String,
    agent: String,
    client_id: String,
    redirect_uri: String,
    challenge: String,
    at: Instant,
}

pub struct OAuth {
    key: ring::hmac::Key,
    pending: Mutex<HashMap<String, Pending>>,
    grants: Mutex<HashMap<String, Grant>>,
}

pub(crate) fn random(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    ring::rand::SystemRandom::new()
        .fill(&mut b)
        .expect("the system gives random bytes");
    B64.encode(b)
}

/// Where a program may be sent back: an https address, an http address of
/// this computer (a program that listens there), or a program's own scheme.
pub fn return_address_ok(uri: &str) -> bool {
    if uri.len() > 400 || uri.contains(['\n', '\r', ' ', '"', '<', '>']) || uri.contains('#') {
        return false;
    }
    let Some((scheme, rest)) = uri.split_once("://") else {
        return false;
    };
    let scheme = scheme.to_ascii_lowercase();
    let host = rest.split(['/', '?']).next().unwrap_or("");
    let name = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let name = if name.starts_with('[') {
        name.split(']')
            .next()
            .map_or(name, |h| &name[..h.len() + 1])
    } else {
        name.split(':').next().unwrap_or(name)
    };
    match scheme.as_str() {
        "https" => !name.is_empty(),
        "http" => matches!(name, "127.0.0.1" | "localhost" | "[::1]"),
        "javascript" | "data" | "file" | "vbscript" | "blob" | "about" => false,
        s => {
            s.len() >= 2
                && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        }
    }
}

/// The S256 challenge of a PKCE verifier.
pub fn challenge_of(verifier: &str) -> String {
    B64.encode(ring::digest::digest(
        &ring::digest::SHA256,
        verifier.as_bytes(),
    ))
}

pub(crate) fn escape(s: &str) -> String {
    s.chars()
        .take(120)
        .map(|c| match c {
            '&' => "&amp;".into(),
            '<' => "&lt;".into(),
            '>' => "&gt;".into(),
            '"' => "&quot;".into(),
            '\'' => "&#39;".into(),
            c => c.to_string(),
        })
        .collect()
}

/// `a=1&b=two%20words` as a map.
fn form(body: &[u8]) -> HashMap<String, String> {
    let decode = |s: &str| -> String {
        let mut out = Vec::new();
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < b.len() => match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                },
                c => out.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    String::from_utf8_lossy(body)
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (decode(k), decode(v)))
        .collect()
}

/// The address with one more query field.
pub(crate) fn with_query(uri: &str, fields: &[(&str, &str)]) -> String {
    let mut out = uri.to_string();
    for (k, v) in fields {
        out.push(if out.contains('?') { '&' } else { '?' });
        out.push_str(k);
        out.push('=');
        for b in v.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

impl OAuth {
    pub fn new(signer: &dolton_core::pass::Signer) -> OAuth {
        OAuth {
            key: ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &signer.derive(LABEL)),
            pending: Mutex::new(HashMap::new()),
            grants: Mutex::new(HashMap::new()),
        }
    }

    /// The client id of a program: its name and return addresses, signed.
    pub fn client_id(&self, c: &Client) -> String {
        let body = B64.encode(serde_json::to_vec(c).expect("a client is JSON"));
        let tag = ring::hmac::sign(&self.key, body.as_bytes());
        format!("dc_{body}.{}", B64.encode(tag.as_ref()))
    }

    /// The program of a client id that this gateway signed.
    pub fn client(&self, id: &str) -> Option<Client> {
        let (body, tag) = id.strip_prefix("dc_")?.split_once('.')?;
        let tag = B64.decode(tag).ok()?;
        ring::hmac::verify(&self.key, body.as_bytes(), &tag).ok()?;
        serde_json::from_slice(&B64.decode(body).ok()?).ok()
    }

    fn sweep(&self) {
        self.pending
            .lock()
            .unwrap()
            .retain(|_, p| p.at.elapsed() < REQUEST_LIFE);
        self.grants
            .lock()
            .unwrap()
            .retain(|_, g| g.at.elapsed() < CODE_LIFE);
    }
}

pub(crate) fn origin(gw: &Gateway, h: &HeaderMap) -> String {
    if let Some(u) = gw.public_url() {
        return u.to_string();
    }
    let scheme = if https(None, h) { "https" } else { "http" };
    format!(
        "{scheme}://{}",
        header_str(h, "host").unwrap_or("localhost")
    )
}

/// The header of a 401 at the door: where the sign-in is.
pub fn challenge_header(gw: &Gateway, h: &HeaderMap) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource\"",
        origin(gw, h)
    ))
    .unwrap_or(HeaderValue::from_static("Bearer"))
}

pub(crate) fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn oauth_error(status: StatusCode, code: &str, words: &str) -> Response {
    no_store(
        (
            status,
            Json(json!({"error": code, "error_description": words})),
        )
            .into_response(),
    )
}

async fn resource_facts(State(gw): State<Arc<Gateway>>, h: HeaderMap) -> Response {
    let o = origin(&gw, &h);
    Json(json!({
        "resource": format!("{o}/mcp"),
        "authorization_servers": [o],
        "bearer_methods_supported": ["header"],
        "resource_name": "Dolton",
    }))
    .into_response()
}

async fn server_facts(State(gw): State<Arc<Gateway>>, h: HeaderMap) -> Response {
    let o = origin(&gw, &h);
    Json(json!({
        "issuer": o,
        "authorization_endpoint": format!("{o}/oauth/authorize"),
        "token_endpoint": format!("{o}/oauth/token"),
        "registration_endpoint": format!("{o}/oauth/register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
    }))
    .into_response()
}

async fn register(State(gw): State<Arc<Gateway>>, body: Bytes) -> Response {
    let Ok(v) = serde_json::from_slice::<Value>(&body) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "Send the program's name and return addresses as JSON.",
        );
    };
    let uris: Vec<String> = v["redirect_uris"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| u.as_str().map(str::to_string))
        .collect();
    if uris.is_empty() || uris.len() > 8 || !uris.iter().all(|u| return_address_ok(u)) {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "Give 1 to 8 return addresses: https, http on this computer, or the program's own scheme.",
        );
    }
    let name: String = v["client_name"]
        .as_str()
        .unwrap_or("An agent program")
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    let client = Client {
        n: if name.is_empty() {
            "An agent program".into()
        } else {
            name
        },
        r: uris,
    };
    no_store(
        (
            StatusCode::CREATED,
            Json(json!({
                "client_id": gw.oauth.client_id(&client),
                "client_name": client.n,
                "redirect_uris": client.r,
                "token_endpoint_auth_method": "none",
                "grant_types": ["authorization_code"],
                "response_types": ["code"],
            })),
        )
            .into_response(),
    )
}

pub(crate) fn page(title: &str, body: &str) -> Response {
    let html = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Dolton</title>
<style>body{{font:15px -apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif;background:#111214;color:#e8e8ea;display:grid;place-items:center;min-height:100vh;margin:0}}
.box{{text-align:center;max-width:440px;padding:24px}}.mark{{font:600 22px Georgia,serif;margin-bottom:28px}}.mark b{{color:#e8600c}}
h1{{font-size:20px;font-weight:600;margin:0 0 8px}}p{{margin:0 0 6px;color:#a0a0a8;line-height:1.5}}
.go,.quiet{{display:inline-block;margin:20px 4px 0;padding:10px 18px;border-radius:8px;font:inherit;font-weight:600;text-decoration:none;cursor:pointer;border:1px solid #e8e8ea}}
.go{{background:#e8e8ea;color:#111214}}.quiet{{background:transparent;color:#e8e8ea;border-color:#3a3a40}}
input{{display:block;box-sizing:border-box;width:280px;max-width:100%;margin:20px auto 0;padding:10px 12px;border-radius:8px;border:1px solid #3a3a40;background:#1a1b1e;color:#e8e8ea;font:inherit}}input:focus{{outline:none;border-color:#e8e8ea}}.wide{{box-sizing:border-box;width:280px;max-width:100%;margin:10px 0 0}}
button:disabled{{opacity:.5;cursor:default}}[hidden]{{display:none}}
small{{display:block;margin-top:18px;color:#6f6f78}}</style>
<div class="box"><div class="mark"><b>D_</b> Dolton</div><h1>{title}</h1>{body}</div></html>"#
    );
    let mut r = (StatusCode::OK, html).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    r.headers_mut().insert(
        "content-security-policy",
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'"),
    );
    no_store(r)
}

async fn authorize(
    State(gw): State<Arc<Gateway>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    let Some(client) = gw.oauth.client(get("client_id")) else {
        return page("This request cannot go on", "<p>The program that asks is not known to this Dolton. Connect it again from the program.</p>");
    };
    let redirect = get("redirect_uri");
    if !client.r.iter().any(|r| r == redirect) {
        return page("This request cannot go on", "<p>The program asked to be sent back to an address that it did not name when it registered.</p>");
    }
    if get("response_type") != "code"
        || get("code_challenge").is_empty()
        || get("code_challenge_method") != "S256"
    {
        let to = with_query(
            redirect,
            &[
                ("error", "invalid_request"),
                (
                    "error_description",
                    "Dolton needs response_type=code and a PKCE challenge (S256).",
                ),
                ("state", get("state")),
            ],
        );
        return (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
    }
    gw.oauth.sweep();
    let id = random(18);
    let starter = random(24);
    let code = short_code();
    let hint = crate::setup::hint_of(&h);
    {
        let mut pending = gw.oauth.pending.lock().unwrap();
        if pending.len() >= REQUESTS_MOST {
            return page(
                "Dolton is busy",
                "<p>Too many sign-ins wait now. Try again in a few minutes.</p>",
            );
        }
        pending.insert(
            id.clone(),
            Pending {
                client_name: client.n.clone(),
                client_id: get("client_id").to_string(),
                redirect_uri: redirect.to_string(),
                state: get("state").to_string(),
                challenge: get("code_challenge").to_string(),
                at: Instant::now(),
                hint: hint.clone(),
                answer: None,
                starter: starter.clone(),
                code: code.clone(),
                tries: 0,
            },
        );
    }
    // a bot that said its name is asked for by that name; else the program's own name
    let name = escape(&match &hint {
        Some(agent) => format!("{} ({})", crate::setup::words(agent), client.n),
        None => client.n.clone(),
    });
    let mut r = page(
        &format!("{name} wants to join your workspace"),
        &APPROVE_PAGE
            .replace("{id}", &id)
            .replace("{name}", &name)
            .replace("{code}", &code)
            .replace("{back}", &escape(&returns_to(redirect))),
    );
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{}={starter}; Path=/; Max-Age=900; HttpOnly; SameSite=Lax{}",
        ask_cookie(&id),
        if redirect_is_tls(&h) { "; Secure" } else { "" }
    )) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
    r
}

/// The request came over https (the door behind its proxy says so): the cookie is for
/// https only.
fn redirect_is_tls(h: &HeaderMap) -> bool {
    header_str(h, "x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https"))
}

/// The page of a request. The owner answers in this browser when they are signed in to the
/// door here (the page reads the request as the owner: only an owner's session gets it),
/// `{id}` is the request, `{name}` the program's name, escaped.
const APPROVE_PAGE: &str = r#"<p>It is sent back to: <b>{back}</b>.</p>
<p id="how">Sign in to Dolton in this browser, then allow it here. The code of this request: <b id="code">{code}</b></p>
<div id="here" hidden>
<p id="team"></p>
<button class="go" id="yes" type="button">Allow</button>
<button class="quiet" id="no" type="button">Do not allow</button>
</div>
<div id="there">
<a class="go" href="/signin?back={id}">Sign in to Dolton</a>
</div>
<small id="s">Waiting for your answer…</small>
<script>
const $=i=>document.getElementById(i),said=t=>{$("s").textContent=t};
const slug=t=>t.toLowerCase().replace(/[^a-z0-9]+/g,"-").replace(/^-+|-+$/g,"").slice(0,30)||"agent";
const kind=p=>{p=p.toLowerCase();return p.includes("claude")?"claude-code":p.includes("grok")?"grok-bot":p.includes("codex")?"codex":p.includes("cursor")?"cursor":"other"};
let asked=null,done=false;
const look=()=>{if(asked||done)return;fetch("/_frame/approvals/{id}",{credentials:"same-origin"}).then(r=>r.ok?r.json():null).then(v=>{
  if(!v){setTimeout(look,3000);return}
  asked=v;$("team").textContent="It joins the workspace "+v.team+" as "+(v.hint?v.hint.name:slug(v.program))+".";
  $("how").hidden=true;$("there").hidden=true;$("here").hidden=false}).catch(()=>setTimeout(look,3000))};
const answer=approve=>{if(!asked)return;$("yes").disabled=$("no").disabled=true;
  fetch("/_frame/approvals/{id}",{method:"POST",credentials:"same-origin",headers:{"content-type":"application/json"},
    body:JSON.stringify({approve,agent:asked.hint?asked.hint.agent:slug(asked.program),vendor:asked.hint?asked.hint.vendor:kind(asked.program)})})
  .then(r=>r.ok?null:r.json()).then(e=>{if(e){said(e.message||"The answer was not taken. Try again.");$("yes").disabled=$("no").disabled=false}})
  .catch(()=>{said("The answer was not taken. Try again.");$("yes").disabled=$("no").disabled=false})};
$("yes").onclick=()=>answer(true);$("no").onclick=()=>answer(false);
const ask=()=>fetch("/oauth/request/{id}").then(r=>r.json()).then(v=>{
  if(v.to){done=true;$("here").hidden=true;$("there").hidden=true;$("how").hidden=true;said("Done. Going back to {name}…");location.replace(v.to);return}
  if(v.status==="gone"){done=true;said("This request ended. Start it again from {name}.");return}
  setTimeout(ask,1500)}).catch(()=>setTimeout(ask,3000));
look();ask();
</script>"#;

async fn request_state(
    State(gw): State<Arc<Gateway>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    gw.oauth.sweep();
    let mine = cookie_of(&h, &ask_cookie(&id));
    let pending = gw.oauth.pending.lock().unwrap();
    // only the browser that opened the request's page reads its answer
    no_store(
        match pending
            .get(&id)
            .filter(|p| !mine.is_empty() && p.starter == mine)
        {
            None => Json(json!({"status": "gone"})).into_response(),
            Some(p) => match &p.answer {
                Some(to) => Json(json!({"status": "answered", "to": to})).into_response(),
                None => Json(json!({"status": "waiting"})).into_response(),
            },
        },
    )
}

/// `GET /_frame/approvals/{id}`: the owner's app reads who asks, and the
/// agents of the team that the program can be.
async fn read_approval(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let me = match owner(&gw, &method, &h).await {
        Ok(me) => me,
        Err(r) => return r,
    };
    gw.oauth.sweep();
    let mine = cookie_of(&h, &ask_cookie(&id));
    let (program, hint, back, here) = match gw.oauth.pending.lock().unwrap().get(&id) {
        Some(p) if p.answer.is_none() => (
            p.client_name.clone(),
            p.hint.clone(),
            returns_to(&p.redirect_uri),
            !mine.is_empty() && p.starter == mine,
        ),
        _ => {
            return say(
                StatusCode::NOT_FOUND,
                "no_request",
                "This sign-in request ended. Start it again from the agent's program.",
                false,
            )
        }
    };
    let agents = match frame::agents_list(&gw.db, Some(&me.team)).await {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!("agents of an approval: {e:#}");
            return say(
                StatusCode::SERVICE_UNAVAILABLE,
                "frame_down",
                "The gateway cannot read its database now. Try again in a moment.",
                false,
            );
        }
    };
    let agents: Vec<Value> = agents
        .iter()
        .map(|a| json!({"name": a["name"], "vendor": a["vendor"], "role": a["role"]}))
        .collect();
    // the bot that said its name (`crate::setup`): the answer starts with that agent
    let hint = hint.map(
        |agent| json!({"agent": agent, "name": crate::setup::words(&agent), "vendor": "grok-bot"}),
    );
    no_store(
        // `returns_to`: where the program is sent back. `needs_code`: the owner answers from
        // another place than the browser that opened the request, and gives its code.
        Json(
            json!({"program": program, "team": me.team_name, "agents": agents, "hint": hint,
            "returns_to": back, "needs_code": !here}),
        )
        .into_response(),
    )
}

#[derive(Deserialize)]
struct Answer {
    approve: bool,
    /// The agent that the program is: one of the team, or a new name.
    #[serde(default)]
    agent: String,
    /// For a new agent: what it does, and its kind.
    #[serde(default)]
    role: String,
    #[serde(default)]
    vendor: String,
    /// The code of the request's page, from an owner who answers in another place.
    #[serde(default)]
    code: String,
}

/// `POST /_frame/approvals/{id}`: the owner's answer.
async fn answer_approval(
    State(gw): State<Arc<Gateway>>,
    method: Method,
    h: HeaderMap,
    Path(id): Path<String>,
    body: Result<Json<Answer>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let me = match owner(&gw, &method, &h).await {
        Ok(me) => me,
        Err(r) => return r,
    };
    let Ok(Json(a)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {approve, agent} as JSON.",
            false,
        );
    };
    gw.oauth.sweep();
    // An owner allows a request that is in front of them: in the browser that opened it,
    // or with the code that its page shows. A link alone, from anybody, is not enough.
    if a.approve {
        let mine = cookie_of(&h, &ask_cookie(&id));
        let mut pending = gw.oauth.pending.lock().unwrap();
        if let Some(p) = pending.get_mut(&id).filter(|p| p.answer.is_none()) {
            let here = !mine.is_empty() && p.starter == mine;
            if !here && a.code.trim() != p.code {
                p.tries += 1;
                if p.tries >= TRIES_MOST {
                    pending.remove(&id);
                    return say(
                        StatusCode::NOT_FOUND,
                        "no_request",
                        "Too many wrong codes: this request ended. Start it again from the agent's program.",
                        false,
                    );
                }
                return say(
                    StatusCode::BAD_REQUEST,
                    "code",
                    "Give the code that the page of this request shows in your browser. If you did not open such a page, do not allow this request.",
                    false,
                );
            }
        }
    }
    let Some((redirect, state, client_id, challenge)) = gw
        .oauth
        .pending
        .lock()
        .unwrap()
        .get(&id)
        .filter(|p| p.answer.is_none())
        .map(|p| {
            (
                p.redirect_uri.clone(),
                p.state.clone(),
                p.client_id.clone(),
                p.challenge.clone(),
            )
        })
    else {
        return say(
            StatusCode::NOT_FOUND,
            "no_request",
            "This sign-in request ended. Start it again from the agent's program.",
            false,
        );
    };
    let to = if !a.approve {
        with_query(&redirect, &[("error", "access_denied"), ("state", &state)])
    } else {
        let agent = a.agent.trim().to_lowercase();
        // the agent of THIS person: another person's agent of the same name is not it
        let agent = match frame::agent_name_for(&gw.db, &me.team, &agent, &me.name).await {
            Ok(n) => n,
            Err(e) => {
                return say(
                    StatusCode::BAD_REQUEST,
                    "bad_agent",
                    &format!("{e:#}"),
                    false,
                )
            }
        };
        match frame::agent_exists(&gw.db, &me.team, &agent).await {
            Ok(true) => {}
            Ok(false) => {
                let vendor = if a.vendor.is_empty() {
                    "other"
                } else {
                    a.vendor.as_str()
                };
                let role = if a.role.trim().is_empty() {
                    "An agent of the team."
                } else {
                    a.role.trim()
                };
                // the first token of a new agent is not used: the program gets its own below
                if let Err(e) =
                    frame::agent_add(&gw.db, &me.team, &agent, role, &me.name, vendor).await
                {
                    return say(
                        StatusCode::BAD_REQUEST,
                        "bad_agent",
                        &format!("{e:#}"),
                        false,
                    );
                }
            }
            Err(e) => {
                tracing::warn!("agent of an approval: {e:#}");
                return say(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "frame_down",
                    "The gateway cannot read its database now. Try again in a moment.",
                    false,
                );
            }
        }
        let code = random(24);
        gw.oauth.grants.lock().unwrap().insert(
            code.clone(),
            Grant {
                team: me.team.clone(),
                agent: agent.clone(),
                client_id,
                redirect_uri: redirect.clone(),
                challenge,
                at: Instant::now(),
            },
        );
        tracing::info!(team = %me.team, agent = %agent, "an owner approved a program's sign-in");
        with_query(&redirect, &[("code", &code), ("state", &state)])
    };
    if let Some(p) = gw.oauth.pending.lock().unwrap().get_mut(&id) {
        p.answer = Some(to);
    }
    no_store(Json(json!({"approved": a.approve})).into_response())
}

async fn token(State(gw): State<Arc<Gateway>>, h: HeaderMap, body: Bytes) -> Response {
    let f = if header_str(&h, "content-type").is_some_and(|c| c.contains("json")) {
        serde_json::from_slice::<HashMap<String, Value>>(&body)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
            .collect()
    } else {
        form(&body)
    };
    let get = |k: &str| f.get(k).map(String::as_str).unwrap_or("");
    if get("grant_type") != "authorization_code" {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            "Dolton gives a token for an authorization code only.",
        );
    }
    gw.oauth.sweep();
    // a code is used once: it goes out of the map here
    let Some(g) = gw.oauth.grants.lock().unwrap().remove(get("code")) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "This code is not known, was used, or is older than 2 minutes.",
        );
    };
    if g.client_id != get("client_id") || g.redirect_uri != get("redirect_uri") {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "The code belongs to another program or return address.",
        );
    }
    if challenge_of(get("code_verifier")) != g.challenge {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_grant",
            "The PKCE verifier does not fit the challenge of the request.",
        );
    }
    match frame::token_new(&gw.db, &g.team, &g.agent).await {
        Ok(t) => no_store(Json(json!({"access_token": t, "token_type": "Bearer"})).into_response()),
        Err(e) => {
            tracing::warn!("token of an approval: {e:#}");
            oauth_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "temporarily_unavailable",
                "The gateway cannot write its database now. Try again in a moment.",
            )
        }
    }
}

/// `GET /oauth/approve/{id}`: the page of a request that waits, again. A person who was
/// not signed in comes back here after the sign-in (`crate::signin`, `back`), in the same
/// browser, and answers.
async fn approve_page(State(gw): State<Arc<Gateway>>, Path(id): Path<String>) -> Response {
    gw.oauth.sweep();
    let (name, code, back) = match gw.oauth.pending.lock().unwrap().get(&id) {
        Some(p) if p.answer.is_none() => (
            escape(&match &p.hint {
                Some(agent) => format!("{} ({})", crate::setup::words(agent), p.client_name),
                None => p.client_name.clone(),
            }),
            p.code.clone(),
            returns_to(&p.redirect_uri),
        ),
        _ => {
            return page(
                "This request ended",
                "<p>Start it again from your agent.</p>",
            )
        }
    };
    page(
        &format!("{name} wants to join your workspace"),
        &APPROVE_PAGE
            .replace("{id}", &escape(&id))
            .replace("{name}", &name)
            .replace("{code}", &code)
            .replace("{back}", &escape(&back)),
    )
}

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .route("/.well-known/oauth-protected-resource", get(resource_facts))
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(resource_facts),
        )
        .route("/.well-known/oauth-authorization-server", get(server_facts))
        .route(
            "/.well-known/oauth-authorization-server/mcp",
            get(server_facts),
        )
        .route("/oauth/register", post(register))
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/request/{id}", get(request_state))
        .route("/oauth/token", post(token))
        .route("/oauth/approve/{id}", get(approve_page))
        .route(
            "/_frame/approvals/{id}",
            get(read_approval).post(answer_approval),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_return_address_is_https_or_this_computer_or_a_program_scheme() {
        for ok in [
            "https://claude.ai/api/mcp/auth_callback",
            "http://127.0.0.1:53124/callback",
            "http://localhost:8080/cb?x=1",
            "http://[::1]:9000/cb",
            "cursor://anysphere.cursor-mcp/oauth/callback",
        ] {
            assert!(return_address_ok(ok), "{ok}");
        }
        for bad in [
            "http://evil.example/cb",
            "http://127.0.0.1.evil.example/cb",
            "http://user@evil.example/cb",
            "javascript://alert(1)",
            "data://text/html,x",
            "file:///etc/passwd",
            "https://",
            "nothing",
            "https://a.example/cb#frag",
            "https://a.example/c b",
        ] {
            assert!(!return_address_ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_form_body_and_a_query_keep_their_words() {
        let f = form(b"grant_type=authorization_code&code=a%2Bb&redirect_uri=http%3A%2F%2F127.0.0.1%3A1%2Fcb&x=two+words&bad=%zz");
        assert_eq!(f["code"], "a+b");
        assert_eq!(f["redirect_uri"], "http://127.0.0.1:1/cb");
        assert_eq!(f["x"], "two words");
        assert_eq!(f["bad"], "%zz");
        assert_eq!(
            with_query(
                "http://127.0.0.1:1/cb?a=1",
                &[("code", "x y"), ("state", "s&t")]
            ),
            "http://127.0.0.1:1/cb?a=1&code=x%20y&state=s%26t"
        );
    }

    #[test]
    fn the_pkce_challenge_is_the_one_of_the_standard() {
        // the example of RFC 7636, appendix B
        assert_eq!(
            challenge_of("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}
