//! The gateway's server. For each request: who it is for (an agent's
//! `Authorization: Bearer dolton_…`, or a person's session cookie), from the
//! frame; a fresh pass signed for them; the request on to the team's
//! machine, and its answer back as it comes (event streams too). A write of
//! work (an MCP `tools/call`, a write to an `/api/` address) lands in the
//! call log after the answer has started.

use crate::db::Db;
use crate::frame::{self, Call, Identity, Lookup};
use crate::shared;
use crate::wake::{Rules, Waker};
use axum::body::Body;
use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use dolton_core::pass::{Signer, HEADER as PASS_HEADER};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The cookie of a person's session at a gateway that is reached over plain HTTP (one
/// computer).
pub const COOKIE: &str = "dolton_session";
/// The same over HTTPS. A browser takes a cookie with the prefix `__Host-` only from the
/// host itself, never for a parent host. An installed application has its pages at
/// `<name>.<the host of the gateway>` and is the code of another project: without the
/// prefix, such a page could put a session of its own choice into the person's browser.
pub const HOST_COOKIE: &str = "__Host-dolton_session";

/// The name of the session cookie for a request.
pub(crate) fn session_cookie_name(https: bool) -> &'static str {
    if https {
        HOST_COOKIE
    } else {
        COOKIE
    }
}
/// How long the gateway trusts what the frame said about a token: a
/// revoked token stops working within this time.
pub const CACHE_TTL: Duration = Duration::from_secs(3);
/// A token's `last_used` is written at most this often.
const TOUCH_EVERY: Duration = Duration::from_secs(60);
/// The largest MCP message the gateway reads (to find the tool's name).
const MCP_BODY_MAX: usize = 16 << 20;
/// How much of a logged answer the gateway looks at for its outcome.
const TAP_MAX: usize = 256 << 10;
/// How long the gateway trusts what the frame said about the agents of a
/// shared connection: a new bot can name itself within this time.
const GROUP_TTL: Duration = Duration::from_secs(30);
/// How long a pass lasts: it is checked once, when the request lands.
const PASS_MINUTES: u64 = 2;

/// The headers that stay with one hop.
pub(crate) const HOP: [&str; 9] = [
    "host",
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];
/// The headers only the gateway sets: whatever a client sends in them goes.
pub(crate) const STRIP: [&str; 14] = [
    "authorization",
    "x-dolton-vendor",
    "x-dolton-person",
    "x-dolton-person-name",
    "x-dolton-team-name",
    PASS_HEADER,
    "x-dolton-actor",
    "x-dalton-agent",
    "x-dalton-role",
    "x-dolton-door",
    "x-forwarded-prefix",
    // who asks, for an installed application: the team's machine sets them
    "x-forwarded-host",
    "x-forwarded-user",
    "x-forwarded-email",
];

const NO_TOKEN: &str = "This Dolton gateway lets in a known agent or person only. An agent sends `Authorization: Bearer <its dolton_ token>` (the team's owner makes one with `dolton-gateway agent add`). A person opens the one-time link of `dolton-gateway person link`.";
const UNKNOWN: &str = "This token is not known here. Check that the whole token was copied, or ask the team's owner for a new one (`dolton-gateway token new`, or `person link` for a person).";
const EXPIRED: &str =
    "This session has ended. Ask the team's owner for a new link (`dolton-gateway person link`).";

/// The gateway: its frame, its key, and where it is.
pub struct Gateway {
    pub db: Db,
    pub(crate) signer: Signer,
    /// The address agents and people use (`DOLTON_GATEWAY_URL`), for the
    /// upload addresses of the team's machine; none: from the Host header.
    public_url: Option<String>,
    pub(crate) http: reqwest::Client,
    cache: Mutex<HashMap<String, (Instant, Lookup)>>,
    touched: Mutex<HashMap<String, Instant>>,
    /// The team whose machine serves the engine's shared files to a
    /// request with no identity; none: the only team of the frame.
    asset_team: Option<String>,
    asset_upstream: Mutex<Option<(Instant, Option<String>)>>,
    /// The wakes of the agents (`crate::wake`).
    pub wake: Arc<Waker>,
    /// The sign-in by approval of an agent's program (`crate::oauth`).
    pub oauth: crate::oauth::OAuth,
    /// The sign-in of a person with Google or GitHub (`crate::signin`).
    pub signin: crate::signin::SignIn,
    /// The agents of a shared connection, by team and agent (`crate::shared`).
    groups: Mutex<HashMap<String, (Instant, Vec<shared::Member>)>>,
    /// The sessions on the team's machine of the other agents of a shared
    /// connection: by team, the client's session and the agent.
    sibling_sessions: Mutex<HashMap<String, String>>,
    /// The sessions of people at the hosts of installed applications (`crate::apphost`).
    pub(crate) apps: crate::apphost::AppHosts,
}

impl Gateway {
    pub fn new(
        db: Db,
        signer: Signer,
        public_url: Option<String>,
        asset_team: Option<String>,
    ) -> anyhow::Result<Arc<Gateway>> {
        Gateway::with_rules(db, signer, public_url, asset_team, Rules::default())
    }

    /// The same, with other rules of the wakes (the tests make them short).
    pub fn with_rules(
        db: Db,
        signer: Signer,
        public_url: Option<String>,
        asset_team: Option<String>,
        rules: Rules,
    ) -> anyhow::Result<Arc<Gateway>> {
        let providers = crate::signin::providers_from_env();
        Gateway::with_signin(db, signer, public_url, asset_team, rules, providers)
    }

    /// The same, with these sign-in providers (the tests give a fake one).
    pub fn with_signin(
        db: Db,
        signer: Signer,
        public_url: Option<String>,
        asset_team: Option<String>,
        rules: Rules,
        providers: Vec<crate::signin::Provider>,
    ) -> anyhow::Result<Arc<Gateway>> {
        let signin = crate::signin::SignIn::new(&signer, providers);
        let wake = Arc::new(Waker::new(&signer, rules)?);
        let oauth = crate::oauth::OAuth::new(&signer);
        // no total timeout: an event stream stays open as long as its page;
        // no redirects: the client follows the team machine's redirects itself
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Arc::new(Gateway {
            db,
            signer,
            public_url: public_url.map(|u| u.trim_end_matches('/').to_string()),
            http,
            oauth,
            signin,
            cache: Mutex::new(HashMap::new()),
            touched: Mutex::new(HashMap::new()),
            asset_team,
            asset_upstream: Mutex::new(None),
            wake,
            groups: Mutex::new(HashMap::new()),
            sibling_sessions: Mutex::new(HashMap::new()),
            apps: Default::default(),
        }))
    }

    /// What the frame said about tokens is read again at the next request
    /// (the team's name changed).
    pub fn forget_identities(&self) {
        self.cache.lock().unwrap().clear();
    }

    /// The address agents and people use, when it is set.
    pub fn public_url(&self) -> Option<&str> {
        self.public_url.as_deref()
    }

    pub(crate) async fn identify(&self, token: &str) -> anyhow::Result<Lookup> {
        let key = frame::hash(token);
        if let Some((at, l)) = self.cache.lock().unwrap().get(&key) {
            if at.elapsed() < CACHE_TTL {
                return Ok(l.clone());
            }
        }
        let l = frame::lookup(&self.db, token).await?;
        let mut cache = self.cache.lock().unwrap();
        if cache.len() > 10_000 {
            cache.clear();
        }
        cache.insert(key, (Instant::now(), l.clone()));
        Ok(l)
    }

    /// The agents that share this agent's connection; empty: it has its own
    /// (also when the frame does not answer: the call goes on as the token's agent).
    async fn shared_group(&self, id: &Identity) -> Vec<shared::Member> {
        let key = format!("{}/{}", id.team, id.name);
        if let Some((at, g)) = self.groups.lock().unwrap().get(&key) {
            if at.elapsed() < GROUP_TTL {
                return g.clone();
            }
        }
        let g = match frame::shared_group(&self.db, &id.team, &id.name).await {
            Ok(g) => g,
            Err(e) => {
                tracing::warn!("shared group: {e:#}");
                return Vec::new();
            }
        };
        let mut groups = self.groups.lock().unwrap();
        if groups.len() > 10_000 {
            groups.clear();
        }
        groups.insert(key, (Instant::now(), g.clone()));
        g
    }

    async fn asset_upstream(&self) -> anyhow::Result<Option<String>> {
        if let Some((at, u)) = self.asset_upstream.lock().unwrap().clone() {
            if at.elapsed() < Duration::from_secs(60) {
                return Ok(u);
            }
        }
        let u = frame::asset_upstream(&self.db, self.asset_team.as_deref()).await?;
        *self.asset_upstream.lock().unwrap() = Some((Instant::now(), u.clone()));
        Ok(u)
    }

    fn touch(self: &Arc<Self>, id: &Identity) {
        {
            let mut t = self.touched.lock().unwrap();
            if t.get(&id.token_id)
                .is_some_and(|at| at.elapsed() < TOUCH_EVERY)
            {
                return;
            }
            if t.len() > 10_000 {
                t.clear();
            }
            t.insert(id.token_id.clone(), Instant::now());
        }
        let (gw, token_id) = (self.clone(), id.token_id.clone());
        tokio::spawn(async move {
            if let Err(e) = frame::touch(&gw.db, &token_id).await {
                tracing::warn!("last use of a token not written: {e:#}");
            }
        });
    }

    fn record(self: &Arc<Self>, call: Call) {
        let gw = self.clone();
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        rt.spawn(async move {
            if let Err(e) = frame::record(&gw.db, &call).await {
                tracing::warn!(what = %call.what, "a call was not logged: {e:#}");
            }
        });
    }
}

/// Where a person lands after the sign-in: the page of their workspace, which the team's
/// own service gives (`dolton-agent`, `admin.html`).
pub const HOME: &str = "/home";

/// The routes: `/health`, `/enter` and `/_frame/` (`crate::control`) here,
/// everything else to the team.
pub fn router(gw: Arc<Gateway>) -> Router {
    // the runner behind feeds and jobs: it asks each team that is due
    crate::runner::start(gw.clone());
    Router::new()
        .route("/health", get(|| async { "ok" }))
        // the picture in the tab of the browser, for a person with no session too
        .route(
            "/favicon.ico",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "image/svg+xml"),
                        (header::CACHE_CONTROL, "public, max-age=86400"),
                    ],
                    dolton_core::MARK_SVG,
                )
            }),
        )
        .route("/enter", get(enter).post(enter_app))
        .route("/join", get(join_page).post(join))
        .merge(crate::control::routes())
        .merge(crate::oauth::routes())
        .merge(crate::setup::routes())
        .merge(crate::signin::routes())
        .merge(crate::web::routes())
        .merge(crate::apphost::routes())
        .fallback(forward)
        .layer(axum::middleware::from_fn_with_state(
            gw.clone(),
            application_host_first,
        ))
        .with_state(gw)
}

/// The host of an installed application is the application's, at each address: also at
/// an address that the gateway has itself (`/health`, `/signin`, `/favicon.ico`). So this
/// comes before each route: its own sign-in, then the team's machine.
async fn application_host_first(
    State(gw): State<Arc<Gateway>>,
    req: Request,
    next: axum::middleware::Next,
) -> Response {
    if let Some(app) =
        header_str(req.headers(), "host").and_then(|h| crate::apphost::name_in(&gw, h))
    {
        return crate::apphost::serve(gw, req, app).await;
    }
    next.run(req).await
}

pub(crate) fn say(status: StatusCode, code: &str, words: &str, browser: bool) -> Response {
    let mut res = if browser {
        (status, format!("{words}\n")).into_response()
    } else {
        (status, Json(json!({"error": words, "code": code}))).into_response()
    };
    if status == StatusCode::UNAUTHORIZED {
        res.headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    res
}

/// True for the address that a person opens in a browser to see a workspace: the start of
/// the gateway and the page of a workspace. With no session it leads to the sign-in, and
/// not to words about tokens.
fn page_of_a_person(method: &Method, path: &str, browser: bool) -> bool {
    browser
        && method == Method::GET
        && matches!(path.trim_end_matches('/'), "" | "/home" | "/admin")
}

fn to_signin() -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, "/signin")]).into_response()
}

pub(crate) fn header_str<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

fn wants_html(h: &HeaderMap) -> bool {
    header_str(h, "accept").is_some_and(|a| a.contains("text/html"))
}

fn session_cookie(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().to_string())
}

/// The token of a request, and whether it came in the session cookie. `https`: the gateway
/// is reached over HTTPS (`https`), so only the cookie with the `__Host-` prefix counts.
pub(crate) fn credential(h: &HeaderMap, https: bool) -> Option<(String, bool)> {
    if let Some(auth) = header_str(h, "authorization") {
        let (scheme, rest) = auth.trim().split_once(' ').unwrap_or((auth, ""));
        if scheme.eq_ignore_ascii_case("bearer") && !rest.trim().is_empty() {
            return Some((rest.trim().to_string(), false));
        }
    }
    session_cookie(h, session_cookie_name(https)).map(|t| (t, true))
}

/// The host of a Host header, with no port.
fn host_name(host: &str) -> &str {
    if host.starts_with('[') {
        host.split(']')
            .next()
            .map_or(host, |h| &host[..h.len() + 1])
    } else {
        host.split(':').next().unwrap_or(host)
    }
}

fn loopback(h: &HeaderMap) -> bool {
    let host = host_name(header_str(h, "host").unwrap_or(""));
    matches!(host, "127.0.0.1" | "localhost" | "[::1]") || host.ends_with(".localhost")
}

/// Whether people reach the gateway over HTTPS: its public address says so
/// when it is set (`DOLTON_GATEWAY_URL`); else the proxy in front that ended
/// TLS (`X-Forwarded-Proto`, as Fly's proxy sends); else only a loopback
/// host is taken as plain HTTP. Never the listen address: behind Fly's
/// proxy the gateway itself hears plain HTTP.
pub(crate) fn https(public_url: Option<&str>, h: &HeaderMap) -> bool {
    if let Some(u) = public_url {
        return u.starts_with("https://");
    }
    match header_str(h, "x-forwarded-proto") {
        Some(p) => p
            .split(',')
            .next()
            .is_some_and(|p| p.trim().eq_ignore_ascii_case("https")),
        None => !loopback(h),
    }
}

/// `GET /enter?code=…`: a one-time code of `person link` for a session
/// cookie, then the team's Home page.
async fn enter(
    State(gw): State<Arc<Gateway>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let browser = wants_html(&headers);
    let Some(code) = q.get("code").map(|c| c.trim()).filter(|c| !c.is_empty()) else {
        return say(
            StatusCode::BAD_REQUEST,
            "no_code",
            "This link has no code: open the whole link that `dolton-gateway person link` printed.",
            browser,
        );
    };
    match frame::enter(&gw.db, code).await {
        Ok(Some(frame::Entered { token, person, .. })) => {
            tracing::info!(person = %person, "a person entered");
            let secure = if https(gw.public_url.as_deref(), &headers) {
                "; Secure"
            } else {
                ""
            };
            let cookie = format!(
                "{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
                session_cookie_name(!secure.is_empty()),
                frame::SESSION_DAYS * 86_400
            );
            // a person who signed in from the page of an agent's request goes back to it;
            // else a person who enters in a browser lands in the web form, when this gateway has it
            let back = headers
                .get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .filter_map(|c| c.trim().split_once('='))
                .find(|(k, _)| *k == crate::signin::BACK_COOKIE)
                .and_then(|(_, v)| crate::signin::request_id(v.trim()))
                .map(|id| format!("/oauth/approve/{id}"));
            // else the person lands on the page of their workspace (the team's own page,
            // `/home`): a person manages the agents there
            let land = match &back {
                Some(page) => page.as_str(),
                None => HOME,
            };
            let mut res = (StatusCode::SEE_OTHER, [(header::LOCATION, land)]).into_response();
            if let Ok(v) = HeaderValue::from_str(&cookie) {
                res.headers_mut().append(header::SET_COOKIE, v);
            }
            if back.is_some() {
                // the way back is used one time
                if let Ok(v) = HeaderValue::from_str(&format!("{}=; Path=/enter; HttpOnly; SameSite=Lax; Max-Age=0{secure}", crate::signin::BACK_COOKIE)) {
                    res.headers_mut().append(header::SET_COOKIE, v);
                }
            }
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
        Ok(None) => say(
            StatusCode::UNAUTHORIZED,
            "used_link",
            "This link was used already, or it is too old: a link works once, for a few minutes. Ask the team's owner for a new one (`dolton-gateway person link`).",
            browser,
        ),
        Err(e) => {
            tracing::warn!("enter: {e:#}");
            say(
                StatusCode::SERVICE_UNAVAILABLE,
                "frame_down",
                "The gateway cannot read its database now. Try the link again in a moment.",
                browser,
            )
        }
    }
}

/// `POST /enter` with `{"code": "…"}`: the same swap for an app that is no
/// browser (the desktop app). The answer is the session token as JSON, which
/// the app keeps and sends as `Authorization: Bearer` on the pages and
/// `/api`, never on `/mcp`.
/// The page of an invite in a browser: it says what the link is for and how to use it.
async fn join_page(
    State(gw): State<Arc<Gateway>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let code = q.get("invite").map(|c| c.trim()).unwrap_or("");
    let words = match frame::invite_team(&gw.db, code).await {
        Ok(Some((_, name))) => format!(
            "<h1>You are invited to {}</h1><p>Give your name, and you are in the workspace.</p><p><input id=\"n\" placeholder=\"Your name\" style=\"font:inherit;padding:8px 10px;width:260px\"> <button id=\"go\" style=\"font:inherit;padding:8px 16px\">Join</button></p><p id=\"s\" style=\"color:#a94408\"></p><script>const go=document.getElementById(\"go\"),n=document.getElementById(\"n\"),s=document.getElementById(\"s\");go.onclick=async()=>{{if(!n.value.trim()){{s.textContent=\"Give your name first.\";return}}go.disabled=true;try{{const r=await fetch(\"/join\",{{method:\"POST\",headers:{{\"content-type\":\"application/json\"}},body:JSON.stringify({{invite:new URLSearchParams(location.search).get(\"invite\"),name:n.value.trim()}})}});const v=await r.json();if(!r.ok||!v.code){{s.textContent=v.error||\"The invite was not taken.\";go.disabled=false;return}}location.href=\"/enter?code=\"+encodeURIComponent(v.code)}}catch(e){{s.textContent=\"The door did not answer. Try again.\";go.disabled=false}}}};n.onkeydown=e=>{{if(e.key===\"Enter\")go.click()}};</script>",
            html(&name)
        ),
        Ok(None) => "<h1>This invite does not work</h1><p>It was used already, or it is older than a week. Ask the person who sent it for a new one.</p>".to_string(),
        Err(_) => "<h1>Try again in a moment</h1><p>The door of the workspace cannot read its database now.</p>".to_string(),
    };
    let page = format!(
        "<!doctype html><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Dolton</title><body style=\"font:16px/1.6 system-ui;max-width:520px;margin:15vh auto;padding:0 24px;color:#222\">{words}</body>"
    );
    let mut res = axum::response::Html(page).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A person uses an invite from the Dolton app: `{invite, name}`. They become a person of
/// the workspace; the answer is a one-time code, which the app enters with (`/enter`).
async fn join(
    State(gw): State<Arc<Gateway>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(b)) = body else {
        return say(
            StatusCode::BAD_REQUEST,
            "bad_body",
            "Send {invite, name} as JSON.",
            false,
        );
    };
    let (invite, name) = (
        b["invite"].as_str().unwrap_or("").trim(),
        b["name"].as_str().unwrap_or("").trim(),
    );
    match frame::invite_use(&gw.db, invite, name).await {
        Ok(Some((person, code))) => {
            tracing::info!(person = %person, "a person joined a workspace by an invite");
            let mut res = Json(json!({"code": code, "person": person})).into_response();
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
        Ok(None) => say(
            StatusCode::UNAUTHORIZED,
            "used_invite",
            "This invite was used already, or it is older than a week. Ask the person who sent it for a new one.",
            false,
        ),
        Err(e) => say(StatusCode::BAD_REQUEST, "bad_join", &format!("{e:#}"), false),
    }
}

async fn enter_app(
    State(gw): State<Arc<Gateway>>,
    body: Result<Json<Value>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let code = body
        .ok()
        .and_then(|Json(v)| v["code"].as_str().map(|c| c.trim().to_string()))
        .filter(|c| !c.is_empty());
    let Some(code) = code else {
        return say(
            StatusCode::BAD_REQUEST,
            "no_code",
            "Send {\"code\": \"<the code of the link of `dolton-gateway person link`>\"} as JSON.",
            false,
        );
    };
    match frame::enter(&gw.db, &code).await {
        Ok(Some(e)) => {
            tracing::info!(person = %e.person, "a person entered (app)");
            let mut res = Json(json!({
                "token": e.token,
                "person": e.person,
                "team": e.team,
                "expires_in_days": frame::SESSION_DAYS,
            }))
            .into_response();
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            res
        }
        Ok(None) => say(
            StatusCode::UNAUTHORIZED,
            "used_link",
            "This link was used already, or it is too old: a link works once, for a few minutes. Ask the team's owner for a new one (`dolton-gateway person link`).",
            false,
        ),
        Err(e) => {
            tracing::warn!("enter: {e:#}");
            say(
                StatusCode::SERVICE_UNAVAILABLE,
                "frame_down",
                "The gateway cannot read its database now. Try the link again in a moment.",
                false,
            )
        }
    }
}

/// What of a request goes in the call log.
#[derive(Clone, Debug, PartialEq)]
enum Log {
    No,
    /// MCP `tools/call`: the tool's name.
    Tools(String),
    /// Another MCP message: in the log only when it fails.
    Mcp(String),
    /// A write to an `/api/` address: method and path.
    Write(String),
}

fn class(method: &Method, path: &str) -> Log {
    let safe = matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS);
    if path == "/mcp" {
        if *method == Method::POST {
            Log::Mcp("POST /mcp".into())
        } else {
            Log::No
        }
    } else if path.starts_with("/mcp/files/") && !safe {
        // the rest of the path is the upload's token: not in the log
        Log::Write(format!("{method} /mcp/files/…"))
    } else if !safe && (path.starts_with("/api/") || path.contains("/api/")) && !is_read(path) {
        Log::Write(format!("{method} {path}"))
    } else {
        Log::No
    }
}

/// A POST of a site that only reads (a query, a sum, an export, the
/// errors a page reports): not work, not logged.
fn is_read(path: &str) -> bool {
    [
        "/api/query",
        "/api/aggregate",
        "/api/sql",
        "/api/export/rows",
        "/api/page-errors",
        "/api/inbox/wait",
    ]
    .iter()
    .any(|end| path.ends_with(end))
        || (path.contains("/api/collections/") && path.ends_with("/query"))
}

fn messages(v: Value) -> Vec<Value> {
    match v {
        Value::Array(list) => list,
        Value::Null => Vec::new(),
        one => vec![one],
    }
}

/// The arguments of a tool that name what the call is on: the app, the
/// file, the action, the collection, the agent asked. Names only.
const NAMED: [&str; 6] = ["tab", "path", "name", "collection", "page", "to"];
/// The longest name in the log, and the most files of one write named.
const NAME_MOST: usize = 60;
const FILES_MOST: usize = 6;

/// One tool call in the log: the tool, then the names of what it is on
/// (`site_write_file t4 pages/index.jsx`, `site_call_action t4 approve_price`),
/// so the trace of a build says what was built in which order. Never a value
/// of the call: no text, no record, no query of a page.
fn tool_words(m: &Value) -> String {
    // a name, whole, or nothing: an argument of this name that holds other
    // words (the `page` of new_tab is the source of a page) is not in the log
    let short = |v: &str| -> String {
        let v = v.split(['?', '#']).next().unwrap_or("").trim();
        let is_name = !v.is_empty()
            && v.chars().count() <= NAME_MOST
            && v.chars()
                .all(|c| c.is_alphanumeric() || " _-./()@:".contains(c));
        if is_name {
            v.to_string()
        } else {
            String::new()
        }
    };
    let args = &m["params"]["arguments"];
    let mut words = vec![m["params"]["name"].as_str().unwrap_or("?").to_string()];
    for key in NAMED {
        if let Some(v) = args[key].as_str().map(short).filter(|v| !v.is_empty()) {
            words.push(v);
        }
    }
    // the files of one write: a list of {path}, or an object by path
    let files: Vec<String> = match &args["files"] {
        Value::Array(list) => list
            .iter()
            .filter_map(|f| f["path"].as_str())
            .map(short)
            .collect(),
        Value::Object(by_path) => by_path.keys().map(|k| short(k)).collect(),
        _ => Vec::new(),
    };
    if !files.is_empty() {
        let more = files.len().saturating_sub(FILES_MOST);
        let mut named = files
            .into_iter()
            .filter(|f| !f.is_empty())
            .take(FILES_MOST)
            .collect::<Vec<_>>()
            .join(" ");
        if more > 0 {
            named.push_str(&format!(" +{more}"));
        }
        words.push(named);
    }
    words.join(" ")
}

/// The class of an MCP POST, from its JSON-RPC message (or batch).
fn mcp_class(body: &[u8]) -> Log {
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return Log::Mcp("POST /mcp".into());
    };
    let msgs = messages(v);
    let tools: Vec<String> = msgs
        .iter()
        .filter(|m| m["method"] == "tools/call")
        .map(tool_words)
        .collect();
    if !tools.is_empty() {
        return Log::Tools(tools.join(", "));
    }
    let methods: Vec<&str> = msgs.iter().filter_map(|m| m["method"].as_str()).collect();
    // a client's probe of what the server is (Claude Code sends it before
    // initialize, and the team answers 400): no work, not logged
    if !methods.is_empty() && methods.iter().all(|m| *m == "server/discover") {
        return Log::No;
    }
    Log::Mcp(
        format!("POST /mcp {}", methods.join(", "))
            .trim()
            .to_string(),
    )
}

/// The JSON-RPC messages of an MCP answer: a JSON body, or the `data:`
/// lines of an event stream.
fn answer_messages(event_stream: bool, body: &[u8]) -> Vec<Value> {
    if event_stream {
        String::from_utf8_lossy(body)
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .flat_map(messages)
            .collect()
    } else {
        serde_json::from_slice::<Value>(body)
            .map(messages)
            .unwrap_or_default()
    }
}

fn words_of(v: &Value) -> Option<String> {
    ["error", "words", "message"]
        .iter()
        .find_map(|k| match &v[*k] {
            Value::String(s) => Some(s.clone()),
            Value::Object(o) => o.get("message").and_then(Value::as_str).map(str::to_string),
            _ => None,
        })
}

/// The outcome by the status, with the words of the body.
fn by_status(status: u16, body: &[u8]) -> (&'static str, Option<String>) {
    let outcome = match status {
        500.. => "error",
        400.. => "refused",
        _ => return ("ok", None),
    };
    let words = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| words_of(&v))
        .or_else(|| Some(String::from_utf8_lossy(body).trim().to_string()));
    (outcome, words)
}

/// The outcome of a logged call, from its answer.
fn judge(
    log: &Log,
    status: u16,
    event_stream: bool,
    body: &[u8],
    whole: bool,
) -> (&'static str, Option<String>) {
    if status >= 400 || !whole {
        return by_status(status, if whole { body } else { b"" });
    }
    match log {
        Log::Tools(_) | Log::Mcp(_) => {
            let msgs = answer_messages(event_stream, body);
            if let Some(e) = msgs.iter().find(|m| !m["error"].is_null()) {
                return (
                    "error",
                    words_of(e).or_else(|| Some(e["error"].to_string())),
                );
            }
            if let Some(r) = msgs.iter().find(|m| m["result"]["isError"] == true) {
                // the last text is the tool's answer: a first call of a
                // session carries the session's start text before it
                let words = r["result"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["text"].as_str())
                    .next_back()
                    .map(str::to_string);
                return ("refused", words);
            }
            ("ok", None)
        }
        Log::Write(_) => match serde_json::from_slice::<Value>(body) {
            Ok(v) if v["ok"] == false => ("refused", words_of(&v)),
            _ => ("ok", None),
        },
        Log::No => ("ok", None),
    }
}

/// What the gateway needs to log a call once its answer has gone.
struct Pending {
    gw: Arc<Gateway>,
    id: Identity,
    log: Log,
    started: Instant,
}

impl Pending {
    fn finish(self, status: u16, outcome: &str, words: Option<String>) {
        // an answer to an agent ended now (a wait_for_work may have held it a minute): it is connected
        if self.id.kind == "agent" {
            self.gw.wake.saw(&self.id.team, &self.id.name);
        }
        let what = match &self.log {
            Log::No => return,
            Log::Mcp(_) if outcome == "ok" => return,
            Log::Tools(w) | Log::Mcp(w) | Log::Write(w) => w.clone(),
        };
        self.gw.record(Call {
            team: self.id.team.clone(),
            who_kind: self.id.kind.clone(),
            who: self.id.name.clone(),
            what,
            outcome: outcome.into(),
            words,
            status,
            ms: self.started.elapsed().as_millis() as u64,
        });
    }
}

/// The answer's bytes as they pass, up to `TAP_MAX`; the call is logged
/// when the answer ends (or the client goes).
struct Tap {
    pending: Option<Pending>,
    status: u16,
    event_stream: bool,
    buf: Vec<u8>,
    whole: bool,
}

impl Tap {
    fn see(&mut self, b: &[u8]) {
        if !self.whole {
            return;
        }
        if self.buf.len() + b.len() > TAP_MAX {
            self.whole = false;
            self.buf = Vec::new();
        } else {
            self.buf.extend_from_slice(b);
        }
    }
}

impl Drop for Tap {
    fn drop(&mut self) {
        if let Some(p) = self.pending.take() {
            let (outcome, words) = judge(
                &p.log,
                self.status,
                self.event_stream,
                &self.buf,
                self.whole,
            );
            p.finish(self.status, outcome, words);
        }
    }
}

fn refuse_logged(
    p: Pending,
    status: StatusCode,
    code: &str,
    words: &str,
    browser: bool,
) -> Response {
    p.finish(status.as_u16(), "refused", Some(words.to_string()));
    say(status, code, words, browser)
}

/// A file of the engine that every site page loads, asked with no
/// identity (from a site's sandboxed frame): passed on with no pass to the
/// asset team's machine, which serves these files to anyone. Not logged.
async fn shared_file(gw: &Arc<Gateway>, req: Request, browser: bool) -> Response {
    let upstream = match gw.asset_upstream().await {
        Ok(Some(u)) => u,
        Ok(None) => return say(StatusCode::UNAUTHORIZED, "no_token", NO_TOKEN, browser),
        Err(e) => {
            tracing::warn!("asset team: {e:#}");
            return say(
                StatusCode::SERVICE_UNAVAILABLE,
                "frame_down",
                "The gateway cannot read its database now. Try again in a moment.",
                browser,
            );
        }
    };
    let (mut parts, _) = req.into_parts();
    for name in HOP.iter().chain(STRIP.iter()).chain([&"cookie"]) {
        parts.headers.remove(*name);
    }
    let target = format!(
        "{upstream}{}",
        parts.uri.path_and_query().map_or("/", |p| p.as_str())
    );
    let res = match gw
        .http
        .request(parts.method.clone(), &target)
        .headers(parts.headers)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("the asset team's machine does not answer: {e}");
            return say(
                StatusCode::BAD_GATEWAY,
                "upstream_down",
                "The team's machine does not answer now (it may be starting). Try again in a moment.",
                browser,
            );
        }
    };
    let mut out = Response::builder().status(res.status().as_u16());
    for (k, v) in res.headers() {
        if !HOP.contains(&k.as_str()) {
            out = out.header(k, v);
        }
    }
    out.body(Body::from_stream(res.bytes_stream()))
        .unwrap_or_else(|e| {
            say(
                StatusCode::BAD_GATEWAY,
                "bad_answer",
                &e.to_string(),
                browser,
            )
        })
}

/// The team of the address of an application's page (`/apps/<team>/<app>/t/<token>/…`),
/// when the path is one.
pub fn app_page_team(path: &str) -> Option<String> {
    let mut parts = path.strip_prefix("/apps/")?.split('/');
    let team = parts.next()?;
    let (_app, kind, token) = (parts.next()?, parts.next()?, parts.next());
    let ok = |s: &str| {
        (1..=40).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    let page = kind == "t" && token.is_some_and(|t| !t.is_empty());
    (ok(team) && page).then(|| team.to_string())
}

/// The most of the body of a request of an application's page.
const APP_BODY_MAX: usize = 9 << 20;

/// A request of an application's page goes to its team with no identity: the team's
/// machine checks the token in the address and serves that one application.
async fn app_page(gw: &Arc<Gateway>, req: Request, team: String, browser: bool) -> Response {
    let upstream = match frame::team_upstream(&gw.db, &team).await {
        Ok(Some(u)) => u,
        Ok(None) => return say(StatusCode::NOT_FOUND, "no_team", "No such team.", browser),
        Err(e) => {
            tracing::warn!("team of a page: {e:#}");
            return say(
                StatusCode::SERVICE_UNAVAILABLE,
                "frame_down",
                "The gateway cannot read its database now. Try again in a moment.",
                browser,
            );
        }
    };
    let (mut parts, body) = req.into_parts();
    // a page carries no cookie
    for name in HOP.iter().chain(STRIP.iter()).chain([&"cookie"]) {
        parts.headers.remove(*name);
    }
    let Ok(bytes) = axum::body::to_bytes(body, APP_BODY_MAX).await else {
        return say(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "This is too large for an application's page.",
            browser,
        );
    };
    let target = format!(
        "{upstream}{}",
        parts.uri.path_and_query().map_or("/", |p| p.as_str())
    );
    let res = match gw
        .http
        .request(parts.method.clone(), &target)
        .headers(parts.headers)
        .body(bytes)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("the team's machine does not answer a page: {e}");
            return say(
                StatusCode::BAD_GATEWAY,
                "upstream_down",
                "The team's machine does not answer now (it may be starting). Try again in a moment.",
                browser,
            );
        }
    };
    let mut out = Response::builder().status(res.status().as_u16());
    for (k, v) in res.headers() {
        if !HOP.contains(&k.as_str()) {
            out = out.header(k, v);
        }
    }
    out.body(Body::from_stream(res.bytes_stream()))
        .unwrap_or_else(|e| {
            say(
                StatusCode::BAD_GATEWAY,
                "bad_answer",
                &e.to_string(),
                browser,
            )
        })
}

/// How one MCP message goes to the team's machine.
#[derive(Debug, PartialEq)]
enum Plan {
    /// As it came, the answer passed on as it comes.
    Direct,
    /// A call of the token's own agent on a shared connection.
    Own,
    /// `tools/list` of a shared connection: the answer gets the argument `as`.
    List(Vec<shared::Member>),
    /// A call of another agent of a shared connection, in that agent's own
    /// session on the team's machine. `program`: the token's agent.
    Sibling { program: String },
}

const SESSION_HEADER: &str = "mcp-session-id";

/// Opens a session of the agent of `headers` (its pass) on the team's machine.
/// The team's machine learns an agent that the frame put into the team (a move from
/// another team of the person): the gateway opens one session as that agent, as the
/// agent's own first call would. So the other agents of the team see it at once.
pub(crate) async fn introduce(gw: &Gateway, team: &str, agent: &str) -> anyhow::Result<()> {
    let upstream = frame::asset_upstream(&gw.db, Some(team))
        .await?
        .ok_or_else(|| anyhow::anyhow!("the team has no machine"))?;
    let agents = frame::agents_list(&gw.db, Some(team)).await?;
    let me = agents
        .iter()
        .find(|a| a["name"] == agent)
        .ok_or_else(|| anyhow::anyhow!("the team has no agent {agent}"))?;
    let (role, vendor) = (
        me["role"].as_str().unwrap_or(""),
        me["vendor"].as_str().unwrap_or("other"),
    );
    let pass = gw
        .signer
        .pass(team, "agent", agent, role, agent, PASS_MINUTES)
        .map_err(|e| anyhow::anyhow!("no pass: {e}"))?;
    let team_name = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        frame::team_name(&gw.db, team).await?.as_bytes(),
    );
    let mut h = HeaderMap::new();
    for (name, value) in [
        (PASS_HEADER, pass),
        ("x-dolton-team-name", team_name),
        ("x-dolton-vendor", vendor.to_string()),
    ] {
        h.insert(name, HeaderValue::from_str(&value)?);
    }
    let program = match vendor {
        "grok-bot" => "Grok Bot",
        "claude-code" => "Claude Code",
        "codex" => "Codex",
        "cursor" => "Cursor",
        _ => agent,
    };
    open_session(
        gw,
        &h,
        &format!("{}/mcp", upstream.trim_end_matches('/')),
        program,
    )
    .await?;
    Ok(())
}

/// The team's machine forgets an agent that left the team (it went to another workspace of
/// its person, or to none): the call is made as the owner, as the owner's app would.
pub(crate) async fn forget(
    gw: &Gateway,
    team: &str,
    agent: &str,
    person: &str,
    display: &str,
) -> anyhow::Result<()> {
    let upstream = frame::asset_upstream(&gw.db, Some(team))
        .await?
        .ok_or_else(|| anyhow::anyhow!("the team has no machine"))?;
    let pass = gw
        .signer
        .pass(team, "person", person, "owner", display, PASS_MINUTES)
        .map_err(|e| anyhow::anyhow!("no pass: {e}"))?;
    let res = gw
        .http
        .delete(format!(
            "{}/api/agents/{agent}",
            upstream.trim_end_matches('/')
        ))
        .header(PASS_HEADER, pass)
        .send()
        .await?;
    if !res.status().is_success() && res.status() != StatusCode::NOT_FOUND {
        anyhow::bail!("the team's machine answered {}", res.status());
    }
    Ok(())
}

/// How long the gateway waits for one team's machine when a person's first page asks all
/// their workspaces at once: a machine that sleeps or is down does not hold the page.
const NEEDS_WAIT: Duration = Duration::from_secs(4);

/// The conversations of one team that wait for this person, as the team's machine gives
/// them to that person (it keeps a question of another person out of `needs_you`).
pub(crate) async fn waiting_for(
    gw: &Gateway,
    team: &str,
    person: &str,
    role: &str,
    display: &str,
) -> anyhow::Result<Vec<Value>> {
    let upstream = frame::team_upstream(&gw.db, team)
        .await?
        .ok_or_else(|| anyhow::anyhow!("the team has no machine"))?;
    let pass = gw
        .signer
        .pass(team, "person", person, role, display, PASS_MINUTES)
        .map_err(|e| anyhow::anyhow!("no pass: {e}"))?;
    let res = gw
        .http
        .get(format!(
            "{}/api/talk/conversations",
            upstream.trim_end_matches('/')
        ))
        .header(PASS_HEADER, pass)
        .timeout(NEEDS_WAIT)
        .send()
        .await?;
    if !res.status().is_success() {
        anyhow::bail!("the team's machine answered {}", res.status());
    }
    let v: Value = res.json().await?;
    Ok(v["conversations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["state"] == "needs_you")
        .cloned()
        .collect())
}

async fn open_session(
    gw: &Gateway,
    headers: &HeaderMap,
    target: &str,
    program: &str,
) -> anyhow::Result<String> {
    let mut h = headers.clone();
    h.remove(SESSION_HEADER);
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    h.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/json, text/event-stream"),
    );
    let (init, ready) = shared::opening(program);
    let res = gw
        .http
        .post(target)
        .headers(h.clone())
        .body(init.to_string())
        .send()
        .await?;
    if !res.status().is_success() {
        anyhow::bail!("the team's machine answered {} to initialize", res.status());
    }
    let session = res
        .headers()
        .get(SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| anyhow::anyhow!("the team's machine gave no session"))?
        .to_string();
    let _ = res.bytes().await;
    h.insert(SESSION_HEADER, HeaderValue::from_str(&session)?);
    gw.http
        .post(target)
        .headers(h)
        .body(ready.to_string())
        .send()
        .await?;
    Ok(session)
}

/// A message of a shared connection: sent on, its whole answer read, and
/// the answer given back with the client's own session.
#[allow(clippy::too_many_arguments)]
async fn shared_forward(
    gw: &Arc<Gateway>,
    id: &Identity,
    plan: Plan,
    mut headers: HeaderMap,
    target: &str,
    bytes: axum::body::Bytes,
    pending: Pending,
    browser: bool,
) -> Response {
    let down = |pending: Pending, why: String| {
        tracing::warn!(team = %id.team, "a shared connection: {why}");
        let words =
            "The team's machine does not answer now (it may be starting). Try again in a moment.";
        pending.finish(502, "error", Some(words.into()));
        say(StatusCode::BAD_GATEWAY, "upstream_down", words, browser)
    };
    let client_session = headers
        .get(SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let key = format!(
        "{}/{}/{}",
        id.team,
        client_session.as_deref().unwrap_or(""),
        id.name
    );
    let sibling = match &plan {
        Plan::Sibling { program } => Some(program.clone()),
        _ => None,
    };
    let mut tries = 0;
    let res = loop {
        if let Some(program) = &sibling {
            let known = gw.sibling_sessions.lock().unwrap().get(&key).cloned();
            let session = match known {
                Some(s) => s,
                None => match open_session(gw, &headers, target, program).await {
                    Ok(s) => {
                        let mut all = gw.sibling_sessions.lock().unwrap();
                        if all.len() > 10_000 {
                            all.clear();
                        }
                        all.insert(key.clone(), s.clone());
                        s
                    }
                    Err(e) => return down(pending, format!("{e:#}")),
                },
            };
            match HeaderValue::from_str(&session) {
                Ok(v) => headers.insert(SESSION_HEADER, v),
                Err(e) => return down(pending, e.to_string()),
            };
        }
        let sent = gw
            .http
            .post(target)
            .headers(headers.clone())
            .body(bytes.clone())
            .send()
            .await;
        match sent {
            // the agent's session ended on the team's machine (it started again): a new one, once
            Ok(r) if sibling.is_some() && r.status() == StatusCode::NOT_FOUND && tries == 0 => {
                gw.sibling_sessions.lock().unwrap().remove(&key);
                tries += 1;
            }
            Ok(r) => break r,
            Err(e) => return down(pending, e.to_string()),
        }
    };
    let status = res.status();
    let mut out = Response::builder().status(status.as_u16());
    for (k, v) in res.headers() {
        let name = k.as_str();
        if !HOP.contains(&name)
            && name != "content-length"
            && !(sibling.is_some() && name == SESSION_HEADER)
        {
            out = out.header(k, v);
        }
    }
    // the client keeps its own session: the agent's session is the gateway's
    if let (Some(_), Some(s)) = (&sibling, &client_session) {
        out = out.header(SESSION_HEADER, s);
    }
    let event_stream = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.starts_with("text/event-stream"));
    let answer = match res.bytes().await {
        Ok(b) => b.to_vec(),
        Err(e) => return down(pending, e.to_string()),
    };
    let answer = match &plan {
        Plan::List(group) => shared::with_as(&answer, group).unwrap_or(answer),
        _ => answer,
    };
    let (outcome, words) = judge(&pending.log, status.as_u16(), event_stream, &answer, true);
    pending.finish(status.as_u16(), outcome, words);
    out.body(Body::from(answer)).unwrap_or_else(|e| {
        say(
            StatusCode::BAD_GATEWAY,
            "bad_answer",
            &format!("The team machine's answer could not be passed on: {e}"),
            browser,
        )
    })
}

pub(crate) async fn forward(State(gw): State<Arc<Gateway>>, req: Request) -> Response {
    let started = Instant::now();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let browser = wants_html(req.headers());

    let headers_of_request = req.headers().clone();
    let over_https = https(gw.public_url.as_deref(), req.headers());
    let Some((token, by_cookie)) = credential(req.headers(), over_https) else {
        if dolton_core::pass::is_shared_file(method.as_str(), &path) {
            return shared_file(&gw, req, browser).await;
        }
        // the page of an application that lives in a workspace: it is closed in and
        // carries no cookie; the token in its address is checked by the team itself
        if let Some(team) = app_page_team(&path) {
            return app_page(&gw, req, team, browser).await;
        }
        // a person who opens the workspace in a browser, with no session: the page to sign in
        if page_of_a_person(&method, &path, browser) {
            return to_signin();
        }
        let mut res = say(StatusCode::UNAUTHORIZED, "no_token", NO_TOKEN, browser);
        if path == "/mcp" || path.starts_with("/mcp/") {
            // an agent's program reads here where it can sign in by approval
            res.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                crate::oauth::challenge_header(&gw, &headers_of_request),
            );
        }
        return res;
    };
    let mut id = match gw.identify(&token).await {
        Ok(Lookup::Found(id)) => id,
        // a session of a browser that the gateway does not know any more: sign in again
        Ok(Lookup::Unknown | Lookup::Expired)
            if by_cookie && page_of_a_person(&method, &path, browser) =>
        {
            return to_signin()
        }
        Ok(Lookup::Unknown) => {
            return say(StatusCode::UNAUTHORIZED, "unknown_token", UNKNOWN, browser)
        }
        Ok(Lookup::Revoked(at)) => {
            let words =
                format!("This token was revoked ({at}). Ask the team's owner for a new one.");
            return say(StatusCode::UNAUTHORIZED, "revoked_token", &words, browser);
        }
        Ok(Lookup::Expired) => {
            return say(StatusCode::UNAUTHORIZED, "session_ended", EXPIRED, browser)
        }
        Err(e) => {
            tracing::warn!("identify: {e:#}");
            return say(
                StatusCode::SERVICE_UNAVAILABLE,
                "frame_down",
                "The gateway cannot read its database now. Try again in a moment.",
                browser,
            );
        }
    };
    gw.touch(&id);
    if id.kind == "agent" && id.out {
        // connected to Dolton, in no workspace: nothing of a team answers it
        return say(
            StatusCode::FORBIDDEN,
            "no_workspace",
            "You are connected to Dolton, but you are in no workspace now. Tell your person: open Dolton, press the three dots of a workspace, and choose you there.",
            browser,
        );
    }
    let mcp = path == "/mcp" || path.starts_with("/mcp/");
    if id.kind == "agent" && mcp {
        gw.wake.saw(&id.team, &id.name);
    }

    let mut pending = Pending {
        gw: gw.clone(),
        id: id.clone(),
        log: class(&method, &path),
        started,
    };
    if id.kind == "agent" && !mcp {
        return refuse_logged(pending, StatusCode::FORBIDDEN, "agent_token",
            "An agent's token reaches /mcp only: connect the agent to <this gateway>/mcp. The pages are for people, who enter with the link of `dolton-gateway person link`.", browser);
    }
    if id.kind == "person" && mcp {
        return refuse_logged(pending, StatusCode::FORBIDDEN, "person_session",
            "The MCP address is for agents: a person's session opens the pages. An agent needs its own token (`dolton-gateway agent add`).", browser);
    }
    if by_cookie && !matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) {
        if let Some(origin) = header_str(req.headers(), "origin") {
            let host = header_str(req.headers(), "host").unwrap_or("");
            if origin.split_once("://").map(|(_, h)| h) != Some(host) {
                return refuse_logged(pending, StatusCode::FORBIDDEN, "other_origin",
                    "This write comes from another site: the gateway takes a person's writes from the team's own pages only.", browser);
            }
        }
    }

    let (mut parts, body) = req.into_parts();
    let mut plan = Plan::Direct;
    let mut mcp_bytes: Option<axum::body::Bytes> = None;
    let body = if method == Method::POST && path == "/mcp" {
        let Ok(bytes) = axum::body::to_bytes(body, MCP_BODY_MAX).await else {
            return refuse_logged(pending, StatusCode::PAYLOAD_TOO_LARGE, "too_large",
                "An MCP message through the gateway is 16 MB at most. Send a file to the upload address of add_file.", browser);
        };
        pending.log = mcp_class(&bytes);
        let mut bytes = bytes;
        // a connection that several agents share: each call names its agent
        let group = if id.kind == "agent" {
            gw.shared_group(&id).await
        } else {
            Vec::new()
        };
        if !group.is_empty() {
            // a run that a wake started: a call with no name is the woken agent's
            let names: Vec<String> = group.iter().map(|(n, _)| n.clone()).collect();
            let woken = gw
                .wake
                .last_woken(&id.team, &names, Duration::from_secs(900));
            match shared::route_woken(&bytes, &group, woken.as_deref(), &id.name) {
                shared::Route::Pass => {}
                shared::Route::List => plan = Plan::List(group),
                shared::Route::Refuse(answer) => {
                    let words = answer["result"]["content"][0]["text"]
                        .as_str()
                        .map(str::to_string);
                    pending.finish(200, "refused", words);
                    return Json(answer).into_response();
                }
                shared::Route::Join { name, body } => {
                    // a bot of the same person, program and sign-in that the hub does not
                    // know yet: it joins under its own name, and this call is its first
                    match frame::shared_join(&gw.db, &id.team, &id.name, &name).await {
                        Ok(who) => {
                            tracing::info!(team = %id.team, agent = %who, through = %id.name, "a bot joined a shared connection");
                            gw.groups.lock().unwrap().clear();
                            bytes = body.into();
                            plan = Plan::Sibling {
                                program: id.name.clone(),
                            };
                            id.display = who.clone();
                            id.name = who;
                            id.role =
                                "A bot that joined on the connection of its person's other bots."
                                    .to_string();
                            pending.id = id.clone();
                            gw.wake.saw(&id.team, &id.name);
                        }
                        Err(e) => {
                            let words = format!("You did not join: {e:#}.");
                            pending.finish(200, "refused", Some(words.clone()));
                            let id_of = serde_json::from_slice::<serde_json::Value>(&body)
                                .ok()
                                .map(|m| m["id"].clone())
                                .unwrap_or(serde_json::Value::Null);
                            return Json(serde_json::json!({
                                "jsonrpc": "2.0", "id": id_of,
                                "result": {"isError": true, "content": [{"type": "text", "text": words}]},
                            }))
                            .into_response();
                        }
                    }
                }
                shared::Route::Call { who, body } => {
                    bytes = body.into();
                    if who != id.name {
                        let role = group
                            .iter()
                            .find(|(n, _)| *n == who)
                            .map(|(_, r)| r.clone())
                            .unwrap_or_default();
                        plan = Plan::Sibling {
                            program: id.name.clone(),
                        };
                        id.display = who.clone();
                        id.name = who;
                        id.role = role;
                        pending.id = id.clone();
                        gw.wake.saw(&id.team, &id.name);
                    } else {
                        plan = Plan::Own;
                    }
                }
            }
        }
        mcp_bytes = Some(bytes.clone());
        Some(reqwest::Body::from(bytes))
    } else if matches!(method, Method::GET | Method::HEAD) {
        None
    } else {
        Some(reqwest::Body::wrap_stream(body.into_data_stream()))
    };

    // the headers: none of one hop, none that only the gateway sets, no
    // session cookie; then the pass and the gateway's address
    let door = gw.public_url.clone().unwrap_or_else(|| {
        let host = header_str(&parts.headers, "host").unwrap_or("localhost");
        format!(
            "{}://{host}",
            if https(None, &parts.headers) {
                "https"
            } else {
                "http"
            }
        )
    });
    let cookies: Vec<String> = parts
        .headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.split('=').next() != Some(COOKIE))
        .map(str::to_string)
        .collect();
    let headers = &mut parts.headers;
    for name in HOP.iter().chain(STRIP.iter()).chain([&"cookie"]) {
        headers.remove(*name);
    }
    if !cookies.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&cookies.join("; ")) {
            headers.insert(header::COOKIE, v);
        }
    }
    let pass = match gw.signer.pass(
        &id.team,
        &id.kind,
        &id.name,
        &id.role,
        &id.display,
        PASS_MINUTES,
    ) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("no pass: {e}");
            pending.finish(
                500,
                "error",
                Some("the gateway could not sign a pass".into()),
            );
            return say(
                StatusCode::INTERNAL_SERVER_ERROR,
                "no_pass",
                "The gateway could not sign a pass for this request.",
                browser,
            );
        }
    };
    // the team's name from the frame, its one source: the team's machine keeps a copy of it
    let team_name = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        id.team_name.as_bytes(),
    );
    // the program of an agent as its owner said it: what a client says of itself is not it
    // (a Grok bot's client names another program). The bots of one connection are of one program
    for (name, value) in [
        (PASS_HEADER, pass),
        ("x-dolton-door", door),
        ("x-dolton-team-name", team_name),
        ("x-dolton-vendor", id.vendor.clone()),
        // whose agent it is: a question of the agent to its person goes to that person
        ("x-dolton-person", id.owner.clone()),
        (
            "x-dolton-person-name",
            base64::Engine::encode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                id.owner_name.as_bytes(),
            ),
        ),
    ] {
        if value.is_empty() {
            continue;
        }
        if let Ok(v) = HeaderValue::from_str(&value) {
            headers.insert(name, v);
        }
    }

    let target = format!(
        "{}{}",
        id.upstream,
        parts.uri.path_and_query().map_or("/", |p| p.as_str())
    );
    if plan != Plan::Direct {
        // the message may have changed (the name of the agent is gone from it)
        parts.headers.remove(header::CONTENT_LENGTH);
        let bytes = mcp_bytes.unwrap_or_default();
        return shared_forward(
            &gw,
            &id,
            plan,
            parts.headers,
            &target,
            bytes,
            pending,
            browser,
        )
        .await;
    }
    let mut rb = gw
        .http
        .request(parts.method.clone(), &target)
        .headers(parts.headers);
    if let Some(b) = body {
        rb = rb.body(b);
    }
    let res = match rb.send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(team = %id.team, "the team's machine does not answer: {e}");
            let words = "The team's machine does not answer now (it may be starting). Try again in a moment.";
            pending.finish(502, "error", Some(words.into()));
            return say(StatusCode::BAD_GATEWAY, "upstream_down", words, browser);
        }
    };

    let status = res.status();
    let mut out = Response::builder().status(status.as_u16());
    for (k, v) in res.headers() {
        if !HOP.contains(&k.as_str()) {
            out = out.header(k, v);
        }
    }
    let event_stream = res
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.starts_with("text/event-stream"));
    let stream = res.bytes_stream();
    let body = if pending.log == Log::No {
        Body::from_stream(stream)
    } else {
        let mut tap = Tap {
            pending: Some(pending),
            status: status.as_u16(),
            event_stream,
            buf: Vec::new(),
            whole: true,
        };
        Body::from_stream(stream.map(move |chunk| {
            if let Ok(b) = &chunk {
                tap.see(b);
            }
            chunk
        }))
    };
    out.body(body).unwrap_or_else(|e| {
        say(
            StatusCode::BAD_GATEWAY,
            "bad_answer",
            &format!("The team machine's answer could not be passed on: {e}"),
            browser,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_class_of_a_request_keeps_the_log_about_work() {
        assert_eq!(class(&Method::GET, "/static/app.js"), Log::No);
        assert_eq!(class(&Method::GET, "/tabs/t1/api/records/part"), Log::No);
        assert_eq!(
            class(&Method::POST, "/tabs/t1/api/actions/move"),
            Log::Write("POST /tabs/t1/api/actions/move".into())
        );
        assert_eq!(
            class(&Method::PUT, "/mcp/files/secret"),
            Log::Write("PUT /mcp/files/…".into())
        );
        assert_eq!(class(&Method::DELETE, "/mcp"), Log::No);
        assert_eq!(
            mcp_class(br#"{"jsonrpc":"2.0","id":0,"method":"server/discover"}"#),
            Log::No
        );
        assert_eq!(class(&Method::POST, "/tabs/t5/api/query"), Log::No);
        assert_eq!(
            class(&Method::POST, "/tabs/t5/api/collections/parts/query"),
            Log::No
        );
        assert_eq!(
            mcp_class(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"site_query"}}"#
            ),
            Log::Tools("site_query".into())
        );
        assert_eq!(
            mcp_class(br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
            Log::Mcp("POST /mcp tools/list".into())
        );
        // a call names what it is on, never a value of it
        assert_eq!(
            mcp_class(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"site_call_action","arguments":{"tab":"t4","name":"approve_price","params":{"id":"deal_1","price":"secret"}}}}"#
            ),
            Log::Tools("site_call_action t4 approve_price".into())
        );
        assert_eq!(
            mcp_class(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"site_write_file","arguments":{"tab":"Deals","files":[{"path":"pages/index.jsx","content":"words"},{"path":"actions/new_deal.js","content":"x"}]}}}"#
            ),
            Log::Tools("site_write_file Deals pages/index.jsx actions/new_deal.js".into())
        );
        assert_eq!(
            mcp_class(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"site_render_check","arguments":{"tab":"t4","page":"deal.jsx?id=deal_1"}}}"#
            ),
            Log::Tools("site_render_check t4 deal.jsx".into())
        );
        // the page of new_tab is the source of a page, not a name
        assert_eq!(
            mcp_class(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"new_tab","arguments":{"title":"Deals","page":"export default function App() { return <main>secret</main> }"}}}"#
            ),
            Log::Tools("new_tab".into())
        );
    }

    #[test]
    fn an_answer_is_judged_by_its_error_or_its_refusal() {
        let t = Log::Tools("x".into());
        assert_eq!(
            judge(
                &t,
                200,
                false,
                br#"{"jsonrpc":"2.0","id":1,"result":{"content":[{"type":"text","text":"done"}]}}"#,
                true
            ),
            ("ok", None)
        );
        assert_eq!(judge(&t, 200, false, br#"{"jsonrpc":"2.0","id":1,"result":{"isError":true,"content":[{"type":"text","text":"No: too heavy"}]}}"#, true), ("refused", Some("No: too heavy".into())));
        // the first call of a session: the start text, then the answer
        assert_eq!(judge(&t, 200, false, br#"{"jsonrpc":"2.0","id":1,"result":{"isError":true,"content":[{"type":"text","text":"The start context ..."},{"type":"text","text":"No: too heavy"}]}}"#, true), ("refused", Some("No: too heavy".into())));
        assert_eq!(judge(&t, 200, true, b"event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32601,\"message\":\"no tool\"}}\n\n", true), ("error", Some("no tool".into())));
        let w = Log::Write("POST /api/x".into());
        assert_eq!(
            judge(&w, 409, false, br#"{"error":"the rule says no"}"#, true),
            ("refused", Some("the rule says no".into()))
        );
        assert_eq!(
            judge(
                &w,
                200,
                false,
                br#"{"ok":false,"error":"the rule says no"}"#,
                true
            ),
            ("refused", Some("the rule says no".into()))
        );
        assert_eq!(
            judge(&w, 502, false, b"down", true),
            ("error", Some("down".into()))
        );
    }

    #[test]
    fn https_is_decided_by_the_public_address_or_the_proxy_never_the_listen_address() {
        let h = |pairs: &[(&'static str, &'static str)]| {
            let mut m = HeaderMap::new();
            for (k, v) in pairs {
                m.insert(*k, HeaderValue::from_static(v));
            }
            m
        };
        // Fly: the gateway hears plain HTTP on 0.0.0.0:8090; the proxy says https
        let fly = h(&[
            ("host", "gateway.example.com"),
            ("x-forwarded-proto", "https"),
        ]);
        assert!(https(None, &fly));
        assert!(https(Some("https://gateway.example.com"), &fly));
        assert!(https(
            Some("https://gateway.example.com"),
            &h(&[("host", "127.0.0.1:8090")])
        ));
        assert!(!https(Some("http://127.0.0.1:8090"), &fly));
        assert!(!https(
            None,
            &h(&[("host", "10.0.0.5:8090"), ("x-forwarded-proto", "http")])
        ));
        assert!(!https(None, &h(&[("host", "127.0.0.1:8090")])));
        assert!(https(None, &h(&[("host", "dolton.example.com")])));
    }

    #[test]
    fn hosts_and_cookies_are_read_as_written() {
        assert_eq!(host_name("127.0.0.1:8090"), "127.0.0.1");
        assert_eq!(host_name("[::1]:8090"), "[::1]");
        assert_eq!(host_name("dolton.example.com"), "dolton.example.com");
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("a=1; dolton_session=dolton_x; b=2"),
        );
        assert_eq!(credential(&h, false), Some(("dolton_x".into(), true)));
        // over HTTPS a page of an application could set the plain name: it is no session
        assert_eq!(credential(&h, true), None);
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("dolton_session=dolton_bad; __Host-dolton_session=dolton_z"),
        );
        assert_eq!(credential(&h, true), Some(("dolton_z".into(), true)));
        h.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer dolton_y"),
        );
        assert_eq!(credential(&h, true), Some(("dolton_y".into(), false)));
    }
}
