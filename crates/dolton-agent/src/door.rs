//! The door of an installed application for people (13 Dec 2026).
//!
//! An application that Dolton installed from a repository (`crate::recipe`) runs in a
//! container that only this service reaches. A person opens it at a host name of its own,
//! `<name>.<the host of the workspace>` (on a person's computer: `<name>.localhost`), and
//! this door sends the request on to the container. An application needs a host of its
//! own, because its page asks for its files from the root of its address.
//!
//! Who gets through:
//!
//! - On a person's computer the port is for that computer only, and the person of the
//!   workspace is the one who asks. A page of another website gets nothing: the checks of
//!   `crate::guard` hold here too, with one exception. A link from another site may open
//!   the application as a whole page (a GET that the browser calls a navigation).
//! - On the public port of a team, the pass of the gateway says who asks
//!   (`crate::pass`). A pass of a person gets through; a pass of an agent does not: an
//!   agent uses the application by its tools, where its level and the rules hold.
//!
//! What the application learns of the person: the headers `X-Forwarded-User` (the id of
//! the person in Dolton) and `X-Forwarded-Email` (when the id is a mail address), and the
//! header that its recipe names. Dolton removes these headers from each request first, so
//! that no browser can set them.
//!
//! Not built: a connection that changes its protocol (WebSocket). Such a request gets
//! the answer 501.

use crate::http::Http;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The host name of this computer under which each application has its own name.
pub const LOCAL: &str = "localhost";

/// The headers that stay with one hop.
const HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];
/// The headers that say who asks: only Dolton sets them.
const WHO: [&str; 8] = [
    "x-forwarded-user",
    "x-forwarded-email",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-dolton-person",
    "x-dalton-pass",
    "forwarded",
];
/// The cookie of a person's session at the gateway: it never reaches an application.
const SESSION: &str = "dolton_session";
/// How long the door keeps what it read of the workspace file.
const KEPT_FOR: Duration = Duration::from_secs(2);

/// One installed application as the door needs it.
#[derive(Clone)]
struct App {
    title: String,
    address: String,
    person_header: String,
}

type Kept = HashMap<std::path::PathBuf, (Instant, HashMap<String, App>)>;

fn kept() -> &'static Mutex<Kept> {
    static KEPT: OnceLock<Mutex<Kept>> = OnceLock::new();
    KEPT.get_or_init(Default::default)
}

/// The installed applications of the workspace, by their name. The file of the workspace
/// is read at most once in `KEPT_FOR`: one page of an application asks for many files.
fn apps(h: &Http) -> HashMap<String, App> {
    if let Some((at, apps)) = kept().lock().unwrap().get(&h.dir) {
        if at.elapsed() < KEPT_FOR {
            return apps.clone();
        }
    }
    let apps: HashMap<String, App> = h
        .load()
        .map(|ws| {
            ws.tabs
                .iter()
                .filter_map(|t| {
                    let i = t.installed.as_ref()?;
                    Some((
                        i.name.clone(),
                        App {
                            title: t.title.clone(),
                            address: i.address.clone(),
                            person_header: i.person_header.clone(),
                        },
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    kept()
        .lock()
        .unwrap()
        .insert(h.dir.clone(), (Instant::now(), apps.clone()));
    apps
}

/// The door forgets what it read: the next request reads the workspace file again.
pub fn forget(h: &Http) {
    kept().lock().unwrap().remove(&h.dir);
}

/// The host of a `Host` header with no port, in small letters.
fn host_of(value: &str) -> String {
    let v = value.trim();
    let host = match v.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => v,
    };
    host.to_ascii_lowercase()
}

/// The name of the application that a host names: the first label of the host. On a
/// person's computer the rest of the host is `localhost`; on the public port of a team it
/// is the host of the team, which the gateway knows.
pub fn name_in(host: &str, local: bool) -> Option<String> {
    let host = host_of(host);
    let (name, rest) = host.split_once('.')?;
    if local && rest != LOCAL {
        return None;
    }
    crate::recipe::is_name(name).then(|| name.to_string())
}

/// The address of an application for people, from the address of the workspace:
/// `http://127.0.0.1:4100` and `open-seo` give `http://open-seo.localhost:4100`.
pub fn address_for(workspace_url: &str, name: &str) -> String {
    let u = workspace_url.trim_end_matches('/');
    let (scheme, rest) = u.split_once("://").unwrap_or(("http", u));
    let host = rest.split('/').next().unwrap_or(rest);
    let (h, port) = match host.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h, format!(":{p}")),
        _ => (host, String::new()),
    };
    let base = if matches!(h, "127.0.0.1" | "localhost" | "[::1]") {
        LOCAL
    } else {
        h
    };
    format!("{scheme}://{name}.{base}{port}")
}

fn refused(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"error": message}))).into_response()
}

/// How long an application that does not answer is one that starts. After that the page
/// says that it does not answer.
const STARTS: Duration = Duration::from_secs(180);

/// For each address of an application that does not answer: since when, and when a person
/// asked last.
fn silent_for(address: &str) -> Duration {
    static SINCE: OnceLock<Mutex<HashMap<String, (Instant, Instant)>>> = OnceLock::new();
    let mut since = SINCE.get_or_init(Default::default).lock().unwrap();
    let now = Instant::now();
    let one = since.entry(address.to_string()).or_insert((now, now));
    // nobody asked for a minute: this is a new start
    if one.1.elapsed() > Duration::from_secs(60) {
        one.0 = now;
    }
    one.1 = now;
    one.0.elapsed()
}

/// What a person sees in a browser while an application starts (its server starts again,
/// or wakes up): the page asks again by itself, and the application opens when it answers.
fn starts(title: &str, workspace: &str, silent: Duration) -> Response {
    let plain = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let title = plain(title);
    let (words, again) = if silent < STARTS {
        (format!("{title} starts"), 2)
    } else {
        (format!("{title} does not answer"), 15)
    };
    let page = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="refresh" content="{again}"><title>{title}</title>
<style>:root{{color-scheme:light dark}}body{{font:15px -apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;background:light-dark(#fff,#0e0f11);color:light-dark(#1a1a1c,#e8e8ea)}}main{{text-align:center}}p{{margin:0 0 10px;font-weight:600}}a{{color:light-dark(#6b6b72,#a0a0a8)}}</style>
<main><p>{words}</p><a href="{}">Dolton</a></main></html>"#,
        plain(workspace)
    );
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        page,
    )
        .into_response()
}

fn text(h: &HeaderMap, name: &str) -> Option<String> {
    h.get(name)?.to_str().ok().map(|s| s.trim().to_string())
}

/// True when a request to the local port may reach an application: it comes from the
/// page of the application itself, from a program with no browser, or it is a link that
/// opens the application as a whole page.
fn from_own_page(method: &Method, headers: &HeaderMap, host: &str) -> bool {
    if let Some(origin) = text(headers, "origin") {
        let own = origin
            .strip_prefix("http://")
            .or_else(|| origin.strip_prefix("https://"))
            .is_some_and(|rest| rest.eq_ignore_ascii_case(host.trim()));
        if !own {
            return false;
        }
    }
    match text(headers, "sec-fetch-site").as_deref() {
        None | Some("same-origin") | Some("none") => true,
        _ => {
            method == Method::GET
                && text(headers, "sec-fetch-mode").as_deref() == Some("navigate")
                && text(headers, "sec-fetch-dest").as_deref() == Some("document")
        }
    }
}

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .no_proxy()
            .build()
            .expect("the client of the door")
    })
}

/// The cookies of a request without the session of Dolton.
fn cookies_for_app(value: &str) -> Option<String> {
    let rest: Vec<&str> = value
        .split(';')
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.split('=').next().map(str::trim) != Some(SESSION))
        .collect();
    (!rest.is_empty()).then(|| rest.join("; "))
}

/// The request on to the application, and its answer back as it comes.
async fn forward(app: &App, person: &str, proto: &str, host: &str, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if parts.headers.contains_key(header::UPGRADE) {
        return refused(
            StatusCode::NOT_IMPLEMENTED,
            "The door of Dolton does not carry a connection that changes its protocol (WebSocket) yet.",
        );
    }
    let path = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/");
    let url = format!("{}{path}", app.address.trim_end_matches('/'));
    // a person opens a page (and not a script of the application, which wants its data)
    let page = parts.method == Method::GET
        && text(&parts.headers, "accept").is_some_and(|a| a.contains("text/html"));
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in &parts.headers {
        let n = name.as_str();
        if HOP.contains(&n)
            || WHO.contains(&n)
            || n == "host"
            || n == "content-length"
            || (!app.person_header.is_empty() && n.eq_ignore_ascii_case(&app.person_header))
        {
            continue;
        }
        if n == "cookie" {
            if let Some(c) = value.to_str().ok().and_then(cookies_for_app) {
                if let Ok(v) = HeaderValue::from_str(&c) {
                    headers.append(header::COOKIE, v);
                }
            }
            continue;
        }
        headers.append(name.clone(), value.clone());
    }
    let mut set = |name: &str, value: &str| {
        if let (Ok(n), Ok(v)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            headers.insert(n, v);
        }
    };
    // the application sees the host that the person typed: its links and its own check of
    // the host (`ALLOWED_HOST`) go by it
    set("host", host);
    set("x-forwarded-host", host);
    set("x-forwarded-proto", proto);
    set("x-forwarded-user", person);
    if person.contains('@') {
        set("x-forwarded-email", person);
    }
    if !app.person_header.is_empty() {
        set(&app.person_header, person);
    }
    let has_body = !matches!(parts.method, Method::GET | Method::HEAD);
    let mut rb = client()
        .request(parts.method.clone(), &url)
        .headers(headers);
    if has_body {
        rb = rb.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let res = match rb.send().await {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!("the door: {url}: {e}");
            if page && e.is_connect() {
                let workspace = host.split_once('.').map_or(host, |(_, rest)| rest);
                return starts(
                    &app.title,
                    &format!("{proto}://{workspace}/home"),
                    silent_for(&app.address),
                );
            }
            let why = if e.is_connect() {
                "The application does not answer: it starts, or its container stopped."
            } else {
                "The application did not answer the request."
            };
            return refused(StatusCode::BAD_GATEWAY, why);
        }
    };
    let mut out = Response::builder().status(res.status());
    for (name, value) in res.headers() {
        if HOP.contains(&name.as_str()) {
            continue;
        }
        out = out.header(name, value);
    }
    out.body(Body::from_stream(res.bytes_stream()))
        .unwrap_or_else(|_| {
            refused(
                StatusCode::BAD_GATEWAY,
                "The answer of the application was not valid.",
            )
        })
}

/// The door on a person's computer.
async fn local(State(h): State<Http>, req: Request, next: Next) -> Response {
    let host = text(req.headers(), "host").unwrap_or_default();
    let Some(name) = name_in(&host, true) else {
        return next.run(req).await;
    };
    let Some(app) = apps(&h).get(&name).cloned() else {
        return refused(
            StatusCode::NOT_FOUND,
            &format!("This workspace has no application {name:?}."),
        );
    };
    if !from_own_page(req.method(), req.headers(), &host) {
        return refused(
            StatusCode::FORBIDDEN,
            "a page of another website may not use this application",
        );
    }
    let h2 = h.clone();
    let person = tokio::task::spawn_blocking(move || h2.load().map(|ws| ws.person()))
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or_default();
    forward(&app, &person, "http", &host, req).await
}

/// The door on the public port of a team: behind the check of the pass.
async fn public(State(h): State<Http>, req: Request, next: Next) -> Response {
    let host = text(req.headers(), "x-forwarded-host")
        .or_else(|| text(req.headers(), "host"))
        .unwrap_or_default();
    let Some(name) = name_in(&host, false) else {
        return next.run(req).await;
    };
    let Some(app) = apps(&h).get(&name).cloned() else {
        return next.run(req).await;
    };
    let who = req.extensions().get::<crate::pass::Who>().cloned();
    let Some(who) = who.filter(|w| w.kind == "person") else {
        return refused(
            StatusCode::FORBIDDEN,
            "An application opens for a person of the team. An agent uses it by its tools, through Dolton.",
        );
    };
    // the gateway says the host that the person typed and how the request came (the
    // headers of the request itself name the machine of the team)
    let proto = match text(req.headers(), "x-forwarded-proto").as_deref() {
        Some("http") => "http",
        _ => "https",
    };
    forward(&app, &who.name, proto, &host, req).await
}

/// The router with the door for people in front, on a person's computer. It stands
/// before the check of the host name: the host of an application is not the host of the
/// workspace.
pub fn local_layer(router: Router, h: Http) -> Router {
    router.layer(axum::middleware::from_fn_with_state(h, local))
}

/// The router with the door for people in front, for the public port of a team. Put the
/// check of the pass around it.
pub fn public_layer(router: Router, h: Http) -> Router {
    router.layer(axum::middleware::from_fn_with_state(h, public))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_person_sees_that_an_application_starts_and_a_script_gets_an_error() {
        // a port of this computer that nobody listens on
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let app = App {
            title: "Notes <b>".into(),
            address: format!("http://127.0.0.1:{port}"),
            person_header: String::new(),
        };
        let ask = |accept: &str| {
            Request::builder()
                .uri("/x")
                .header("accept", accept)
                .body(Body::empty())
                .unwrap()
        };
        let host = "notes.team.example.com";
        let r = forward(&app, "yara", "https", host, ask("text/html,*/*")).await;
        assert_eq!(r.status(), 503);
        let body = axum::body::to_bytes(r.into_body(), 100_000).await.unwrap();
        let page = String::from_utf8_lossy(&body);
        assert!(page.contains("Notes &lt;b&gt; starts"), "{page}");
        assert!(
            page.contains(r#"http-equiv="refresh" content="2""#),
            "{page}"
        );
        assert!(page.contains("https://team.example.com/home"), "{page}");
        let r = forward(&app, "yara", "https", host, ask("application/json")).await;
        assert_eq!(r.status(), 502);
        // after some minutes it is no start any more
        let r = starts("Notes", "/home", STARTS);
        let body = axum::body::to_bytes(r.into_body(), 100_000).await.unwrap();
        assert!(String::from_utf8_lossy(&body).contains("Notes does not answer"));
    }

    #[test]
    fn a_host_names_an_application_by_its_first_label() {
        assert_eq!(
            name_in("open-seo.localhost:4100", true).as_deref(),
            Some("open-seo")
        );
        assert_eq!(
            name_in("Open-SEO.LOCALHOST", true).as_deref(),
            Some("open-seo")
        );
        // the host of the workspace itself, and a name that an attacker points here
        assert_eq!(name_in("127.0.0.1:4100", true), None);
        assert_eq!(name_in("localhost:4100", true), None);
        assert_eq!(name_in("open-seo.evil.example:4100", true), None);
        assert_eq!(name_in("-x.localhost", true), None);
        // on the public port the rest of the host is the team's own
        assert_eq!(
            name_in("open-seo.team.example.com", false).as_deref(),
            Some("open-seo")
        );
    }

    #[test]
    fn the_address_for_people_comes_from_the_address_of_the_workspace() {
        assert_eq!(
            address_for("http://127.0.0.1:4100", "open-seo"),
            "http://open-seo.localhost:4100"
        );
        assert_eq!(
            address_for("https://team.example.com/", "crm"),
            "https://crm.team.example.com"
        );
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(
                HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        h
    }

    #[test]
    fn a_page_of_another_website_does_not_reach_an_application() {
        let host = "open-seo.localhost:4100";
        let ok = |m: Method, pairs: &[(&str, &str)]| from_own_page(&m, &headers(pairs), host);
        // a program with no browser, and the page of the application itself
        assert!(ok(Method::POST, &[]));
        assert!(ok(
            Method::POST,
            &[
                ("origin", "http://open-seo.localhost:4100"),
                ("sec-fetch-site", "same-origin")
            ]
        ));
        // a link from the page of the workspace opens the application
        assert!(ok(
            Method::GET,
            &[
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document")
            ]
        ));
        // a page of another website: no write, no read by a script, no frame
        assert!(!ok(Method::POST, &[("origin", "https://evil.example")]));
        assert!(!ok(Method::POST, &[("sec-fetch-site", "cross-site")]));
        assert!(!ok(
            Method::GET,
            &[
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "cors"),
                ("sec-fetch-dest", "empty")
            ]
        ));
        assert!(!ok(
            Method::GET,
            &[
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "iframe")
            ]
        ));
        assert!(!ok(
            Method::POST,
            &[
                ("sec-fetch-site", "cross-site"),
                ("sec-fetch-mode", "navigate"),
                ("sec-fetch-dest", "document")
            ]
        ));
    }

    #[test]
    fn the_session_of_dolton_stays_out_of_the_cookies_of_an_application() {
        assert_eq!(
            cookies_for_app("a=1; dolton_session=secret; b=2").as_deref(),
            Some("a=1; b=2")
        );
        assert_eq!(cookies_for_app("dolton_session=secret"), None);
    }
}
