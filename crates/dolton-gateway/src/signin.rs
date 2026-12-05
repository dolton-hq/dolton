//! A person signs in to the door with a link in a mail, or with Google or
//! GitHub. Each way says which e-mail address is theirs; the door lets in the
//! person of a team who has that address (`dolton-gateway person email`).
//!
//! A sign-in is also the sign-up: a person whom no team knows gets a spare
//! team (`dolton-gateway team spare`) and is its owner. With no spare team
//! left, their address goes on the list (`dolton-gateway requests list`).
//!
//! | Route | For |
//! |---|---|
//! | `GET /signin` | the page: a field for the address when the mail is set, one button for each provider that is set |
//! | `POST /signin/email` | a mail with a link to the address (`crate::mail`) |
//! | `GET /signin/email/callback` | the link of the mail: a one-time code, then `/enter` |
//! | `GET /signin/{provider}` | to the provider, with a signed state |
//! | `GET /signin/{provider}/callback` | back from the provider: a one-time code, then `/enter` |
//!
//! The link of a mail holds for 15 minutes and is signed by the door: it names
//! the address, and nothing is kept for it. It opens in any browser, so a
//! person can ask on one device and open the mail on another. One address
//! gets at most 3 links in 15 minutes, and the door sends at most 200.
//!
//! `?back=<request>` on the first two: the person came from the page of an agent's
//! request to join (`crate::oauth`). The browser keeps the request for 10 minutes, and
//! `/enter` sends the person back to that page, where they press Allow.
//!
//! `?app=1` on the first two: the Dolton app asked, so the last step opens
//! `dolton://enter?code=…` and the app keeps the session, not the browser.
//! A provider is set by `DOLTON_GOOGLE_CLIENT_ID` + `DOLTON_GOOGLE_CLIENT_SECRET`
//! or `DOLTON_GITHUB_CLIENT_ID` + `DOLTON_GITHUB_CLIENT_SECRET`; the mail by
//! `DOLTON_SMTP_URL` + `DOLTON_MAIL_FROM`.

use crate::frame;
use crate::mail::{self, Mailer};
use crate::oauth::{escape, no_store, origin, page, random, with_query};
use crate::serve::{https, Gateway};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Form, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The label of the secret that signs the state of a sign-in.
pub const LABEL: &str = "dolton-gateway: the sign-in of a person, v1";
const STATE_LIFE_S: u64 = 600;
const STATE_COOKIE: &str = "dolton_signin";
/// How long the link of a mail holds.
const LINK_LIFE_S: u64 = 900;
/// The links that one address gets, and that the door sends, in the life of one link.
const LINKS_FOR_ONE: usize = 3;
const LINKS_FOR_ALL: usize = 200;
/// The cookie that keeps the request of an agent that the person came from. Only `/enter`
/// reads it.
pub const BACK_COOKIE: &str = "dolton_back";

/// The id of a request to join, when the text is one: the letters of an id only, so the
/// way back is always a page of this door.
pub fn request_id(text: &str) -> Option<&str> {
    let ok = !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then_some(text)
}

/// One provider and the addresses of its sign-in.
#[derive(Clone, Debug)]
pub struct Provider {
    /// `google` or `github`: its name in the routes.
    pub name: String,
    /// Its name for people.
    pub title: String,
    pub client_id: String,
    pub client_secret: String,
    pub authorize: String,
    pub token: String,
    /// Where the provider says who signed in.
    pub who: String,
    pub scope: String,
}

impl Provider {
    pub fn google(id: &str, secret: &str) -> Provider {
        Provider {
            name: "google".into(),
            title: "Google".into(),
            client_id: id.into(),
            client_secret: secret.into(),
            authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            who: "https://openidconnect.googleapis.com/v1/userinfo".into(),
            scope: "openid email".into(),
        }
    }

    pub fn github(id: &str, secret: &str) -> Provider {
        Provider {
            name: "github".into(),
            title: "GitHub".into(),
            client_id: id.into(),
            client_secret: secret.into(),
            authorize: "https://github.com/login/oauth/authorize".into(),
            token: "https://github.com/login/oauth/access_token".into(),
            who: "https://api.github.com/user/emails".into(),
            scope: "user:email".into(),
        }
    }
}

/// The providers that the environment sets.
pub fn providers_from_env() -> Vec<Provider> {
    let pair = |p: &str| {
        let v = |n: &str| {
            std::env::var(format!("DOLTON_{p}_CLIENT_{n}"))
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        Some((v("ID")?, v("SECRET")?))
    };
    let mut out = Vec::new();
    if let Some((id, secret)) = pair("GOOGLE") {
        out.push(Provider::google(&id, &secret));
    }
    if let Some((id, secret)) = pair("GITHUB") {
        out.push(Provider::github(&id, &secret));
    }
    out
}

pub struct SignIn {
    key: ring::hmac::Key,
    providers: Vec<Provider>,
    http: reqwest::Client,
    /// The mail of the sign-in by e-mail; none: that way is off.
    mail: Option<Mailer>,
    /// When a link was asked for: by address, and under "" for all addresses.
    asked: Mutex<HashMap<String, Vec<Instant>>>,
}

/// What the link of a mail names.
#[derive(Debug, PartialEq)]
pub struct Link {
    pub email: String,
    /// The Dolton app asked.
    pub app: bool,
    /// The request of an agent that the person came from.
    pub back: Option<String>,
}

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The verified addresses in a provider's answer, in lower case. Google
/// gives one object, GitHub a list; an address that is not verified is not
/// the person's.
pub fn verified_emails(answer: &Value) -> Vec<String> {
    let one = |v: &Value| -> Option<String> {
        let ok = v["email_verified"].as_bool().unwrap_or(false)
            || v["verified"].as_bool().unwrap_or(false);
        let email = v["email"].as_str()?.trim().to_lowercase();
        (ok && email.contains('@')).then_some(email)
    };
    match answer {
        Value::Array(list) => list.iter().filter_map(one).collect(),
        v => one(v).into_iter().collect(),
    }
}

impl SignIn {
    pub fn new(
        signer: &dolton_core::pass::Signer,
        providers: Vec<Provider>,
        mail: Option<Mailer>,
    ) -> SignIn {
        SignIn {
            key: ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &signer.derive(LABEL)),
            providers,
            mail,
            asked: Mutex::new(HashMap::new()),
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent("dolton-gateway")
                .build()
                .expect("an HTTP client"),
        }
    }

    fn provider(&self, name: &str) -> Option<&Provider> {
        self.providers.iter().find(|p| p.name == name)
    }

    /// The state of one sign-in: the browser's own value, when it ends and
    /// whether the app asked, signed.
    fn state(&self, nonce: &str, app: bool) -> String {
        let body = format!("{nonce}.{}.{}", now_s() + STATE_LIFE_S, u8::from(app));
        let tag = ring::hmac::sign(&self.key, body.as_bytes());
        format!("{body}.{}", B64.encode(tag.as_ref()))
    }

    /// Whether the app asked, when the state is ours, in time and of this browser.
    fn read_state(&self, state: &str, nonce: &str) -> Option<bool> {
        let (body, tag) = state.rsplit_once('.')?;
        ring::hmac::verify(&self.key, body.as_bytes(), &B64.decode(tag).ok()?).ok()?;
        let mut parts = body.split('.');
        let (n, ends, app) = (parts.next()?, parts.next()?, parts.next()?);
        (!nonce.is_empty() && n == nonce && ends.parse::<u64>().ok()? > now_s())
            .then_some(app == "1")
    }

    /// The signed text of a link: the address, when the link ends, whether the app
    /// asked and the request of an agent. The signature covers `mail:` and the text, so
    /// a state of a provider is never a link.
    fn link(&self, l: &Link) -> String {
        let body = B64.encode(
            serde_json::json!({"e": l.email, "x": now_s() + LINK_LIFE_S, "a": l.app, "b": l.back})
                .to_string(),
        );
        let tag = ring::hmac::sign(&self.key, format!("mail:{body}").as_bytes());
        format!("{body}.{}", B64.encode(tag.as_ref()))
    }

    /// What a link names, when it is ours and in time.
    fn read_link(&self, text: &str) -> Option<Link> {
        let (body, tag) = text.split_once('.')?;
        ring::hmac::verify(
            &self.key,
            format!("mail:{body}").as_bytes(),
            &B64.decode(tag).ok()?,
        )
        .ok()?;
        let v: Value = serde_json::from_slice(&B64.decode(body).ok()?).ok()?;
        (v["x"].as_u64()? > now_s()).then_some(())?;
        Some(Link {
            email: mail::address(v["e"].as_str()?)?,
            app: v["a"].as_bool()?,
            back: v["b"].as_str().and_then(request_id).map(str::to_string),
        })
    }

    /// Whether one more link may go to this address now; it counts the link when it may.
    fn may_send(&self, email: &str) -> bool {
        let life = Duration::from_secs(LINK_LIFE_S);
        let mut asked = self.asked.lock().unwrap();
        asked.retain(|_, at| {
            at.retain(|t| t.elapsed() < life);
            !at.is_empty()
        });
        let count = |k: &str| asked.get(k).map_or(0, Vec::len);
        if count(email) >= LINKS_FOR_ONE || count("") >= LINKS_FOR_ALL {
            return false;
        }
        for k in [email, ""] {
            asked.entry(k.to_string()).or_default().push(Instant::now());
        }
        true
    }

    /// The verified addresses of the person that the provider's code is for.
    async fn emails(&self, p: &Provider, code: &str, back: &str) -> anyhow::Result<Vec<String>> {
        let t: Value = self
            .http
            .post(&p.token)
            .header("accept", "application/json")
            .form(&[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("client_id", &p.client_id),
                ("client_secret", &p.client_secret),
                ("redirect_uri", back),
            ])
            .send()
            .await?
            .json()
            .await?;
        let Some(access) = t["access_token"].as_str() else {
            anyhow::bail!(
                "{} gave no access: {}",
                p.title,
                t["error"].as_str().unwrap_or("no reason")
            );
        };
        let who: Value = self
            .http
            .get(&p.who)
            .bearer_auth(access)
            .header("accept", "application/json")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(verified_emails(&who))
    }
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

fn redirect(to: &str) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(to) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    no_store(r)
}

async fn choose(
    State(gw): State<Arc<Gateway>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let app = match (
        q.get("app").is_some_and(|a| a == "1"),
        q.get("back").and_then(|b| request_id(b)),
    ) {
        (true, _) => "?app=1".to_string(),
        (false, Some(back)) => format!("?back={back}"),
        (false, None) => String::new(),
    };
    if gw.signin.providers.is_empty() && gw.signin.mail.is_none() {
        return page(
            "Sign in with a link",
            "<p>You sign in to this workspace with a one-time link. Ask the owner of your workspace for one.</p>",
        );
    }
    // one button of the page is the main one: the mail when it is set, else each provider
    let (form, class) = if gw.signin.mail.is_some() {
        (
            format!(
                r#"<form method="post" action="/signin/email{app}"><input type="email" name="email" placeholder="you@company.com" aria-label="Your e-mail address" autocomplete="email" maxlength="200" required autofocus><button class="go wide">Continue with e-mail</button></form>"#
            ),
            "quiet wide",
        )
    } else {
        (String::new(), "go")
    };
    let buttons: String = gw
        .signin
        .providers
        .iter()
        .map(|p| {
            format!(
                r#"<p><a class="{class}" href="/signin/{}{app}">Continue with {}</a></p>"#,
                p.name,
                escape(&p.title)
            )
        })
        .collect();
    page("Sign in or sign up", &format!("{form}{buttons}"))
}

/// A person asks for a link: the mail goes to the address, and the page says so.
async fn ask(
    State(gw): State<Arc<Gateway>>,
    Query(q): Query<HashMap<String, String>>,
    Form(f): Form<HashMap<String, String>>,
) -> Response {
    let Some(mailer) = &gw.signin.mail else {
        return redirect("/signin");
    };
    let typed = f.get("email").map(String::as_str).unwrap_or("");
    let Some(email) = mail::address(typed) else {
        return again(
            "This is not an e-mail address",
            "Write your address as name@company.com.",
        );
    };
    if !gw.signin.may_send(&email) {
        return again(
            "Too many links",
            "Dolton sent the links that it may send now. Open the last mail, or ask again in 15 minutes.",
        );
    }
    let link = gw.signin.link(&Link {
        email: email.clone(),
        app: q.get("app").is_some_and(|a| a == "1"),
        back: q
            .get("back")
            .and_then(|b| request_id(b))
            .map(str::to_string),
    });
    let text = format!(
        "Open this link to sign in to Dolton:\n\n{}/signin/email/callback?t={link}\n\nThe link holds for 15 minutes. If you did not ask for it, do nothing: nobody gets in without the link.\n",
        mailer.base()
    );
    if let Err(e) = mailer
        .send(&email, "Your sign-in link for Dolton", &text)
        .await
    {
        tracing::warn!("sign-in: the mail was not sent: {e:#}");
        return again(
            "The mail was not sent",
            "Dolton cannot send mail now. Try again in a moment.",
        );
    }
    page(
        "Look at your mail",
        &format!(
            "<p>{}</p>",
            escape_long(&format!(
                "A sign-in link is on its way to {email}. It holds for 15 minutes."
            ))
        ),
    )
}

/// The link of a mail: the person has the address that it names.
async fn link_callback(
    State(gw): State<Arc<Gateway>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(l) = q.get("t").and_then(|t| gw.signin.read_link(t)) else {
        return again(
            "This link is too old",
            "A sign-in link holds for 15 minutes. Ask for a new one.",
        );
    };
    let mut r = finish(&gw, &headers, &[l.email], "email", l.app).await;
    // the request of an agent that the person came from: `/enter` sends them back to it
    if let Some(back) = l.back.filter(|_| r.status() == StatusCode::SEE_OTHER) {
        let secure = if https(gw.public_url(), &headers) {
            "; Secure"
        } else {
            ""
        };
        if let Ok(v) = HeaderValue::from_str(&format!(
            "{BACK_COOKIE}={back}; Path=/enter; HttpOnly; SameSite=Lax; Max-Age={STATE_LIFE_S}{secure}"
        )) {
            r.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    r
}

async fn start(
    State(gw): State<Arc<Gateway>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(p) = gw.signin.provider(&name) else {
        return redirect("/signin");
    };
    let nonce = random(18);
    let state = gw
        .signin
        .state(&nonce, q.get("app").is_some_and(|a| a == "1"));
    let back = format!("{}/signin/{}/callback", origin(&gw, &headers), p.name);
    let to = with_query(
        &p.authorize,
        &[
            ("response_type", "code"),
            ("client_id", &p.client_id),
            ("redirect_uri", &back),
            ("scope", &p.scope),
            ("state", &state),
        ],
    );
    let secure = if https(gw.public_url(), &headers) {
        "; Secure"
    } else {
        ""
    };
    let mut r = redirect(&to);
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{STATE_COOKIE}={nonce}; Path=/signin; HttpOnly; SameSite=Lax; Max-Age={STATE_LIFE_S}{secure}"
    )) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
    // the request of an agent that the person came from: `/enter` sends them back to it
    if let Some(back) = q.get("back").and_then(|b| request_id(b)) {
        if let Ok(v) = HeaderValue::from_str(&format!(
            "{BACK_COOKIE}={back}; Path=/enter; HttpOnly; SameSite=Lax; Max-Age={STATE_LIFE_S}{secure}"
        )) {
            r.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    r
}

fn again(title: &str, words: &str) -> Response {
    page(
        title,
        &format!(
            r#"<p>{}</p><a class="go" href="/signin">Try again</a>"#,
            escape_long(words)
        ),
    )
}

fn escape_long(s: &str) -> String {
    s.split(' ').map(escape).collect::<Vec<_>>().join(" ")
}

async fn callback(
    State(gw): State<Arc<Gateway>>,
    Path(name): Path<String>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    let Some(p) = gw.signin.provider(&name) else {
        return redirect("/signin");
    };
    let Some(app) = gw
        .signin
        .read_state(get("state"), &cookie_of(&headers, STATE_COOKIE))
    else {
        return again(
            "This sign-in is too old",
            "The sign-in did not start in this browser, or it started more than 10 minutes ago.",
        );
    };
    if get("code").is_empty() {
        return again(
            "You are not signed in",
            &format!("{} did not let Dolton read your address.", p.title),
        );
    }
    let back = format!("{}/signin/{}/callback", origin(&gw, &headers), p.name);
    let emails = match gw.signin.emails(p, get("code"), &back).await {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(provider = %p.name, "sign-in: {e:#}");
            return again(
                "The sign-in did not finish",
                &format!(
                    "{} did not answer as expected. Try again in a moment.",
                    p.title
                ),
            );
        }
    };
    if emails.is_empty() {
        return again(
            "No verified address",
            &format!("Your {} account has no verified e-mail address. Verify one there, then sign in again.", p.title),
        );
    }
    finish(&gw, &headers, &emails, &p.name, app).await
}

/// The last step of each way: the person who has these addresses goes in. A person
/// whom no team knows gets a spare team, or their address goes on the list.
async fn finish(
    gw: &Gateway,
    headers: &HeaderMap,
    emails: &[String],
    how: &str,
    app: bool,
) -> Response {
    let mut known = frame::enter_code_for_email(&gw.db, emails).await;
    if matches!(known, Ok(None)) {
        // a person whom no team knows gets a spare team when one is ready
        match frame::claim_spare(&gw.db, &emails[0]).await {
            Ok(Some(team)) => {
                tracing::info!(team = %team, "a new person got a spare team");
                known = frame::enter_code_for_email(&gw.db, emails).await;
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("sign-in: no spare team was given: {e:#}"),
        }
    }
    let code = match known {
        Ok(Some(code)) => code,
        Ok(None) => {
            // a person whom no team knows asks for a team; the list is read by the owner of the service
            return match frame::request_add(&gw.db, &emails[0], how).await {
                Ok(_) => page(
                    "You are on the list",
                    &format!(
                        "<p>{}</p>",
                        escape_long(&format!(
                            "Dolton in the cloud is open to a few workspaces now. {} is on the list. When your workspace is ready, this sign-in opens it. A person of a team that exists: ask its owner to add your address.",
                            emails[0]
                        ))
                    ),
                ),
                Err(e) => {
                    tracing::warn!("sign-in: the request was not kept: {e:#}");
                    again(
                        "No workspace knows this address",
                        &format!(
                            "{} is not the address of a person of a team. Ask the owner of your workspace to add it, then sign in again.",
                            emails[0]
                        ),
                    )
                }
            };
        }
        Err(e) => {
            tracing::warn!("sign-in: {e:#}");
            return again(
                "The sign-in did not finish",
                "The door cannot read its database now. Try again in a moment.",
            );
        }
    };
    tracing::info!(provider = %how, "a person signed in");
    if !app {
        return redirect(&format!("/enter?code={code}"));
    }
    let link = with_query(
        "dolton://enter",
        &[("code", &code), ("door", &origin(gw, headers))],
    );
    page(
        "You are signed in",
        &format!(
            r#"<p>Go back to the Dolton app.</p><a class="go" href="{link}">Open Dolton</a><script>location.href={link:?}</script>"#
        ),
    )
}

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .route("/signin", get(choose))
        .route(
            "/signin/email",
            get(|| async { redirect("/signin") }).post(ask),
        )
        .route("/signin/email/callback", get(link_callback))
        .route("/signin/{provider}", get(start))
        .route("/signin/{provider}/callback", get(callback))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn signin() -> SignIn {
        let dir = tempfile::tempdir().unwrap();
        dolton_core::pass::keygen(dir.path()).unwrap();
        let signer = dolton_core::pass::Signer::from_file(&dir.path().join("door.pk8")).unwrap();
        SignIn::new(&signer, vec![], None)
    }

    #[test]
    fn a_link_names_its_address_and_only_the_door_makes_one() {
        let s = signin();
        let l = Link {
            email: "zed@example.com".into(),
            app: true,
            back: Some("req-1".into()),
        };
        let text = s.link(&l);
        assert_eq!(s.read_link(&text), Some(l));
        // another door, a changed address and a state of a provider are no link
        assert_eq!(signin().read_link(&text), None);
        let (body, tag) = text.split_once('.').unwrap();
        let other = B64.encode(
            String::from_utf8(B64.decode(body).unwrap())
                .unwrap()
                .replace("zed@", "eve@"),
        );
        assert_eq!(s.read_link(&format!("{other}.{tag}")), None);
        assert_eq!(s.read_link(&s.state("n1", false)), None);
        assert_eq!(s.read_link(""), None);
    }

    #[test]
    fn one_address_gets_three_links_and_the_others_still_get_theirs() {
        let s = signin();
        for _ in 0..LINKS_FOR_ONE {
            assert!(s.may_send("zed@example.com"));
        }
        assert!(!s.may_send("zed@example.com"));
        assert!(s.may_send("yara@example.com"));
        // the door stops at its own number
        for i in 0..LINKS_FOR_ALL {
            s.may_send(&format!("p{i}@example.com"));
        }
        assert!(!s.may_send("new@example.com"));
    }

    #[test]
    fn only_a_verified_address_is_the_persons() {
        assert_eq!(
            verified_emails(&json!({"email": "Zed@Example.com", "email_verified": true})),
            ["zed@example.com"]
        );
        assert!(
            verified_emails(&json!({"email": "zed@example.com", "email_verified": false}))
                .is_empty()
        );
        assert_eq!(
            verified_emails(&json!([
                {"email": "a@example.com", "verified": false, "primary": true},
                {"email": "b@example.com", "verified": true}
            ])),
            ["b@example.com"]
        );
        assert!(verified_emails(&json!({"message": "Bad credentials"})).is_empty());
    }

    #[test]
    fn a_state_holds_for_its_own_browser_only() {
        let s = signin();
        let state = s.state("n1", true);
        assert_eq!(s.read_state(&state, "n1"), Some(true));
        assert_eq!(s.read_state(&s.state("n1", false), "n1"), Some(false));
        assert_eq!(s.read_state(&state, "n2"), None);
        assert_eq!(s.read_state(&state, ""), None);
        assert_eq!(s.read_state(&state.replace(".1.", ".0."), "n1"), None);
        assert_eq!(signin().read_state(&state, "n1"), None);
    }
}
