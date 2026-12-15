//! The host of an installed application (13 Dec 2026).
//!
//! A team installs an application from a repository, and its machine runs it. People
//! open it at a host name of its own: `<name>.<the host of the gateway>` (on a server
//! with no domain: `<name>.localhost`). The gateway takes such a request, finds the
//! person, and sends the request to the machine of the person's team with a pass and the
//! host. The machine sends it on to the container of the application (its door).
//!
//! The session of a person is a cookie of the gateway's own host, and a browser does not
//! send it to another host. So the host of an application has a sign-in of its own, with
//! no step for the person:
//!
//! 1. A request at the host of an application with no session there goes to
//!    `/_frame/app?to=<the address>` on the gateway's own host.
//! 2. That page has the person's session. It makes a code that works one time, for one
//!    minute and for this application, and sends the browser back to
//!    `/_dolton/enter?code=…` at the host of the application.
//! 3. The host of the application swaps the code for a cookie of its own
//!    (`dolton_app`). The cookie is good for this application only and ends with the
//!    session of the person.
//!
//! So the session of the gateway never reaches the host of an application, and the page
//! of one application cannot act in another one or in the workspace.
//!
//! An agent's token opens no application: an agent uses an application by its tools,
//! through `/mcp`, where its level and the rules hold.

use crate::frame::Lookup;
use crate::serve::{
    credential, header_str, https, say, Gateway, COOKIE as SESSION, HOP,
    HOST_COOKIE as HOST_SESSION, STRIP,
};
use axum::body::Body;
use axum::extract::{Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use dolton_core::pass::HEADER as PASS_HEADER;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The cookie of a person's session at the host of one application.
pub const COOKIE: &str = "dolton_app";
/// The path at the host of an application that swaps a code for the cookie.
pub const ENTER: &str = "/_dolton/enter";
/// How long a code of step 2 works.
const CODE_LIFE: Duration = Duration::from_secs(60);
/// How long the cookie of an application lasts. After it, the browser goes through the
/// three steps again, with no step for the person.
const SESSION_LIFE: Duration = Duration::from_secs(12 * 3600);
/// A pass to the team's machine is checked once, when the request lands.
const PASS_MINUTES: u64 = 2;
/// The most codes and sessions that the gateway keeps: the oldest go first.
const MOST: usize = 50_000;

struct Kept {
    /// The token of the person's session at the gateway.
    session: String,
    app: String,
    at: Instant,
}

/// The codes and the sessions of the hosts of applications, in memory: after a start of
/// the gateway each browser goes through the three steps again.
#[derive(Default)]
pub struct AppHosts {
    codes: Mutex<HashMap<String, Kept>>,
    sessions: Mutex<HashMap<String, Kept>>,
}

fn random() -> String {
    let mut b = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b)
        .expect("random bytes from the system");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn keep(map: &Mutex<HashMap<String, Kept>>, life: Duration, session: &str, app: &str) -> String {
    let key = random();
    let mut m = map.lock().unwrap();
    m.retain(|_, k| k.at.elapsed() < life);
    if m.len() >= MOST {
        if let Some(oldest) = m
            .iter()
            .min_by_key(|(_, k)| k.at)
            .map(|(key, _)| key.clone())
        {
            m.remove(&oldest);
        }
    }
    m.insert(
        key.clone(),
        Kept {
            session: session.to_string(),
            app: app.to_string(),
            at: Instant::now(),
        },
    );
    key
}

impl AppHosts {
    fn new_code(&self, session: &str, app: &str) -> String {
        keep(&self.codes, CODE_LIFE, session, app)
    }

    /// The session of the gateway that a code was made for, when the code is for this
    /// application and still works. A code works one time.
    fn take_code(&self, code: &str, app: &str) -> Option<String> {
        let k = self.codes.lock().unwrap().remove(code)?;
        (k.app == app && k.at.elapsed() < CODE_LIFE).then_some(k.session)
    }

    fn new_session(&self, session: &str, app: &str) -> String {
        keep(&self.sessions, SESSION_LIFE, session, app)
    }

    /// The session of the gateway behind the cookie of an application.
    fn session(&self, cookie: &str, app: &str) -> Option<String> {
        let m = self.sessions.lock().unwrap();
        let k = m.get(cookie)?;
        (k.app == app && k.at.elapsed() < SESSION_LIFE).then(|| k.session.clone())
    }
}

/// `host:port` of an address, in small letters.
fn netloc(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn split_port(host: &str) -> (&str, &str) {
    let Some(i) = host.rfind(':') else {
        return (host, "");
    };
    let (h, p) = (&host[..i], &host[i + 1..]);
    let digits = !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
    // an IPv6 address has colons of its own: it is in brackets when a port follows
    let whole = !h.contains(':') || (h.starts_with('[') && h.ends_with(']'));
    if digits && whole {
        (h, &host[i..])
    } else {
        (host, "")
    }
}

/// The host under which the applications of this gateway have their names: the
/// gateway's own host, or `localhost` when the gateway is at an address of this computer
/// (a browser gives each name under `localhost` to this computer).
fn base_of(own: &str) -> String {
    let (h, port) = split_port(own);
    if matches!(h, "127.0.0.1" | "localhost" | "[::1]") {
        format!("localhost{port}")
    } else {
        own.to_string()
    }
}

/// The name of the application that `host` names at this gateway; none: `host` is the
/// gateway's own, or of nobody here.
pub fn name_in(gw: &Gateway, host: &str) -> Option<String> {
    let host = host.trim().to_ascii_lowercase();
    let (name, rest) = host.split_once('.')?;
    if !dolton_core::is_app_name(name) {
        return None;
    }
    let ours = match gw.public_url() {
        Some(u) => rest == base_of(&netloc(u)),
        // no address set (a test, a first try on this computer): names under localhost
        None => split_port(rest).0 == "localhost",
    };
    ours.then(|| name.to_string())
}

/// The gateway's own address, as people type it.
fn own_address(gw: &Gateway, headers: &HeaderMap) -> String {
    if let Some(u) = gw.public_url() {
        return u.to_string();
    }
    let host = header_str(headers, "host").unwrap_or("localhost");
    let rest = host.split_once('.').map_or(host, |(_, r)| r);
    format!(
        "{}://{rest}",
        if https(None, headers) {
            "https"
        } else {
            "http"
        }
    )
}

fn scheme(gw: &Gateway, headers: &HeaderMap) -> &'static str {
    if https(gw.public_url(), headers) {
        "https"
    } else {
        "http"
    }
}

/// A value of a query, with each character that is no letter, digit, `-`, `.`, `_` or
/// `~` as `%XX`.
pub fn encoded(value: &str) -> String {
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn go(to: &str) -> Response {
    match HeaderValue::from_str(to) {
        Ok(v) => (StatusCode::SEE_OTHER, [(header::LOCATION, v)]).into_response(),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

fn cookie_of(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.trim().to_string())
}

/// A path inside one site: it starts with one `/`, and names no other host.
fn inside(path: &str) -> &str {
    if path.starts_with('/') && !path.starts_with("//") && !path.contains('\\') {
        path
    } else {
        "/"
    }
}

/// `GET /_frame/app?to=<address at the host of an application>`, on the gateway's own
/// host: step 2. A person with no session signs in first.
async fn open(
    State(gw): State<Arc<Gateway>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let browser = true;
    let to = q.get("to").map(String::as_str).unwrap_or("");
    let Some((to_scheme, rest)) = to.split_once("://") else {
        return say(
            StatusCode::BAD_REQUEST,
            "no_address",
            "This link names no application.",
            browser,
        );
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let path = &rest[host.len()..];
    let Some(app) = name_in(&gw, host) else {
        return say(
            StatusCode::BAD_REQUEST,
            "no_application",
            "This address is no application of this Dolton.",
            browser,
        );
    };
    if to_scheme != scheme(&gw, &headers) {
        return say(
            StatusCode::BAD_REQUEST,
            "no_application",
            "This address is no application of this Dolton.",
            browser,
        );
    }
    let session = match credential(&headers, scheme(&gw, &headers) == "https") {
        Some((token, true)) => token,
        _ => return go("/signin"),
    };
    match gw.identify(&session).await {
        Ok(Lookup::Found(id)) if id.kind == "person" => {
            let code = gw.apps.new_code(&session, &app);
            go(&format!(
                "{to_scheme}://{host}{ENTER}?code={code}&to={}",
                encoded(inside(path))
            ))
        }
        Ok(_) => go("/signin"),
        Err(e) => {
            tracing::warn!("identify: {e:#}");
            say(
                StatusCode::SERVICE_UNAVAILABLE,
                "frame_down",
                "The gateway cannot read its database now. Try again in a moment.",
                browser,
            )
        }
    }
}

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .route("/_frame/app", get(open))
        .route("/_frame/host", get(host_is_ours))
}

/// `GET /_frame/host?domain=<host>`: the question of the HTTPS server of a team's server
/// (Caddy, before it asks for a certificate): is this host name one of this gateway? It
/// is, when it is the gateway's own host or the host of an application
/// (`<name>.<the host of the gateway>`). The answer says nothing of which applications
/// a team has.
async fn host_is_ours(
    State(gw): State<Arc<Gateway>>,
    Query(q): Query<HashMap<String, String>>,
) -> StatusCode {
    let host = q
        .get("domain")
        .map(|d| d.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let own = gw
        .public_url()
        .map(|u| split_port(&netloc(u)).0.to_string())
        .unwrap_or_else(|| "localhost".into());
    let app = host
        .split_once('.')
        .is_some_and(|(name, rest)| dolton_core::is_app_name(name) && rest == base_of(&own));
    if !host.is_empty() && (host == own || app) {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}

/// A request at the host of the application `app`.
pub async fn serve(gw: Arc<Gateway>, req: Request, app: String) -> Response {
    let headers = req.headers().clone();
    let browser = header_str(&headers, "accept").is_some_and(|a| a.contains("text/html"));
    let path = req.uri().path().to_string();
    let secure = if scheme(&gw, &headers) == "https" {
        "; Secure"
    } else {
        ""
    };

    // step 3: the code for the cookie of this application
    if req.method() == Method::GET && path == ENTER {
        let q: HashMap<String, String> = Query::try_from_uri(req.uri())
            .map(|Query(q)| q)
            .unwrap_or_default();
        let code = q.get("code").map(String::as_str).unwrap_or("");
        let Some(session) = gw.apps.take_code(code, &app) else {
            return say(StatusCode::FORBIDDEN, "no_code", "This link does not work any more. Open the application again from the page of your workspace.", browser);
        };
        let token = gw.apps.new_session(&session, &app);
        let mut res = go(inside(q.get("to").map(String::as_str).unwrap_or("/")));
        if let Ok(v) = HeaderValue::from_str(&format!(
            "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{secure}",
            SESSION_LIFE.as_secs()
        )) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
        return res;
    }

    if header_str(&headers, "authorization").is_some() {
        return say(StatusCode::FORBIDDEN, "agent_token", "An application opens for a person of the team. An agent uses it by its tools, through <this gateway>/mcp.", browser);
    }
    let session = cookie_of(&headers, COOKIE).and_then(|c| gw.apps.session(&c, &app));
    let id = match &session {
        Some(s) => match gw.identify(s).await {
            Ok(Lookup::Found(id)) if id.kind == "person" => Some(id),
            Ok(_) => None,
            Err(e) => {
                tracing::warn!("identify: {e:#}");
                return say(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "frame_down",
                    "The gateway cannot read its database now. Try again in a moment.",
                    browser,
                );
            }
        },
        None => None,
    };
    let Some(id) = id else {
        // step 1: a page goes to the gateway's own host for the code; a request of a
        // script gets a plain refusal
        if browser && req.method() == Method::GET {
            let host = header_str(&headers, "host").unwrap_or("");
            let here = format!(
                "{}://{host}{}",
                scheme(&gw, &headers),
                req.uri().path_and_query().map_or("/", |p| p.as_str())
            );
            return go(&format!(
                "{}/_frame/app?to={}",
                own_address(&gw, &headers),
                encoded(&here)
            ));
        }
        return say(StatusCode::UNAUTHORIZED, "no_session", "Open this application from the page of your workspace: it needs your sign-in to Dolton.", browser);
    };

    // a write comes from the page of this application, and from no other site
    let host = header_str(&headers, "host").unwrap_or("").to_string();
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        if let Some(origin) = header_str(&headers, "origin") {
            if origin.split_once("://").map(|(_, h)| h) != Some(host.as_str()) {
                return say(StatusCode::FORBIDDEN, "other_origin", "This write comes from another site: an application takes writes from its own pages only.", browser);
            }
        }
    }

    let (mut parts, body) = req.into_parts();
    let cookies: Vec<String> = parts
        .headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .map(str::trim)
        .filter(|c| {
            let name = c.split('=').next().unwrap_or("");
            !c.is_empty() && ![COOKIE, SESSION, HOST_SESSION].contains(&name)
        })
        .map(str::to_string)
        .collect();
    for name in HOP.iter().chain(STRIP.iter()).chain([&"cookie"]) {
        parts.headers.remove(*name);
    }
    if !cookies.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&cookies.join("; ")) {
            parts.headers.insert(header::COOKIE, v);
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
            return say(
                StatusCode::INTERNAL_SERVER_ERROR,
                "no_pass",
                "The gateway could not sign a pass for this request.",
                browser,
            );
        }
    };
    for (name, value) in [
        (PASS_HEADER, pass),
        ("x-dolton-door", own_address(&gw, &headers)),
        // the host that the person typed: the team's machine finds the application by it
        ("x-forwarded-host", host),
        ("x-forwarded-proto", scheme(&gw, &headers).to_string()),
    ] {
        if let Ok(v) = HeaderValue::from_str(&value) {
            parts.headers.insert(name, v);
        }
    }
    let target = format!(
        "{}{}",
        id.upstream,
        parts.uri.path_and_query().map_or("/", |p| p.as_str())
    );
    let mut rb = gw
        .http
        .request(parts.method.clone(), &target)
        .headers(parts.headers);
    if !matches!(parts.method, Method::GET | Method::HEAD) {
        rb = rb.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let res = match rb.send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(team = %id.team, "the team's machine does not answer: {e}");
            return say(StatusCode::BAD_GATEWAY, "upstream_down", "The team's machine does not answer now (it may be starting). Try again in a moment.", browser);
        }
    };
    let mut out = Response::builder().status(res.status().as_u16());
    for (k, v) in res.headers() {
        if !HOP.contains(&k.as_str()) {
            out = out.header(k, v);
        }
    }
    out.body(Body::from_stream(res.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_applications_are_under_the_own_host_of_the_gateway() {
        assert_eq!(base_of("127.0.0.1:8090"), "localhost:8090");
        assert_eq!(base_of("localhost:8090"), "localhost:8090");
        assert_eq!(base_of("dolton.example.com"), "dolton.example.com");
        assert_eq!(
            base_of("dolton.example.com:8443"),
            "dolton.example.com:8443"
        );
        assert_eq!(
            netloc("https://Dolton.Example.com/x?y"),
            "dolton.example.com"
        );
        assert_eq!(split_port("a.localhost:8090"), ("a.localhost", ":8090"));
        assert_eq!(split_port("a.example.com"), ("a.example.com", ""));
    }

    #[test]
    fn a_code_works_one_time_and_for_its_application_only() {
        let a = AppHosts::default();
        let code = a.new_code("session-1", "crm");
        assert_eq!(a.take_code(&code, "wiki"), None, "another application");
        // (a wrong try uses the code up: it does not work for its own application after)
        assert_eq!(a.take_code(&code, "crm"), None);
        let code = a.new_code("session-1", "crm");
        assert_eq!(a.take_code(&code, "crm").as_deref(), Some("session-1"));
        assert_eq!(a.take_code(&code, "crm"), None, "one time");
        let cookie = a.new_session("session-1", "crm");
        assert_eq!(a.session(&cookie, "crm").as_deref(), Some("session-1"));
        assert_eq!(a.session(&cookie, "wiki"), None);
        assert_eq!(a.session("not-a-cookie", "crm"), None);
    }

    #[test]
    fn a_way_back_stays_inside_the_site() {
        assert_eq!(inside("/deals?x=1"), "/deals?x=1");
        assert_eq!(inside("//evil.example/x"), "/");
        assert_eq!(inside("https://evil.example"), "/");
        assert_eq!(inside("/\\evil.example"), "/");
        assert_eq!(
            encoded("http://a.b:1/x y?z=1&w"),
            "http%3A%2F%2Fa.b%3A1%2Fx%20y%3Fz%3D1%26w"
        );
    }
}
