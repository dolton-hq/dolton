//! A small SurrealDB client over HTTP (`POST /sql`): the schema script, and
//! each query with its values as variables (`$hash`, `$team`), never in the
//! query text.
//!
//! Two sign-ins. The gateway (`serve` and the admin commands) is a user of
//! the frame database only (`DEFINE USER … ON DATABASE`, role EDITOR): it
//! signs in at `/signin` and sends the token it gets. `schema apply` is the
//! admin step: it signs in as the root user, defines the tables and that
//! database user.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The schema of the frame (`db/schema.surql`).
pub const SCHEMA: &str = include_str!("../db/schema.surql");
/// A token of `/signin` lasts an hour (the user's DURATION); the gateway
/// signs in again before that.
const TOKEN_FOR: Duration = Duration::from_secs(45 * 60);

/// Who the client signs in as.
#[derive(Clone, Debug, PartialEq)]
pub enum Login {
    /// The root user (basic auth): only for `schema apply`.
    Root,
    /// A user of the frame database (`/signin`, then its token).
    Database,
}

/// Where the frame is, and the user the client signs in with.
#[derive(Clone)]
pub struct Db {
    http: reqwest::Client,
    base: String,
    login: Login,
    user: String,
    pass: String,
    ns: String,
    db: String,
    token: Arc<Mutex<Option<(String, Instant)>>>,
}

fn check_name(what: &str, name: &str) -> Result<()> {
    let ok = (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !ok {
        bail!("{what} {name:?} must be 1 to 64 of letters, digits and '_'");
    }
    Ok(())
}

/// The gateway user's password goes into `DEFINE USER` as text (SurrealDB
/// takes no variable there): so only letters, digits, '-' and '_', and long.
pub fn check_password(pass: &str) -> Result<()> {
    let ok = (24..=128).contains(&pass.len())
        && pass
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !ok {
        bail!("the gateway user's password (DOLTON_DB_PASS) must be 24 to 128 of letters, digits, '-' and '_': make one with `head -c 32 /dev/urandom | base64 | tr -d '/+='`");
    }
    Ok(())
}

impl Db {
    pub fn new(base: &str, login: Login, user: &str, pass: &str, ns: &str, db: &str) -> Result<Db> {
        check_name("the namespace (DOLTON_DB_NS)", ns)?;
        check_name("the database (DOLTON_DB_NAME)", db)?;
        check_name("the database user", user)?;
        let base = base.trim().trim_end_matches('/').to_string();
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            bail!(
                "the database address (DOLTON_DB_URL) {base:?} must start with http:// or https://"
            );
        }
        if pass.is_empty() {
            bail!(
                "no database password: set {}",
                if login == Login::Root {
                    "DOLTON_DB_ROOT_PASS"
                } else {
                    "DOLTON_DB_PASS"
                }
            );
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Db {
            http,
            base,
            login,
            user: user.into(),
            pass: pass.into(),
            ns: ns.into(),
            db: db.into(),
            token: Arc::new(Mutex::new(None)),
        })
    }

    fn unanswered(&self) -> String {
        format!(
            "SurrealDB does not answer at {}: start it, or set DOLTON_DB_URL",
            self.base
        )
    }

    /// The token of the database user, from `/signin` when it is old or none.
    async fn token(&self, fresh: bool) -> Result<String> {
        if !fresh {
            if let Some((t, at)) = self.token.lock().unwrap().clone() {
                if at.elapsed() < TOKEN_FOR {
                    return Ok(t);
                }
            }
        }
        let res = self
            .http
            .post(format!("{}/signin", self.base))
            .header("Accept", "application/json")
            .json(&json!({"ns": self.ns, "db": self.db, "user": self.user, "pass": self.pass}))
            .send()
            .await
            .with_context(|| self.unanswered())?;
        let status = res.status();
        let v: Value = res.json().await.unwrap_or(Value::Null);
        let Some(t) = v["token"].as_str().filter(|_| status.is_success()) else {
            bail!(
                "SurrealDB refused the user {:?} of the database {}/{} with the password of DOLTON_DB_PASS ({status}): run `dolton-gateway schema apply` (as root) with this password",
                self.user, self.ns, self.db
            );
        };
        *self.token.lock().unwrap() = Some((t.to_string(), Instant::now()));
        Ok(t.to_string())
    }

    async fn post(&self, path: &str, req: reqwest::RequestBuilder) -> Result<Value> {
        let mut fresh = false;
        loop {
            let r = req
                .try_clone()
                .context("a request to SurrealDB could not be repeated")?
                .header("Accept", "application/json");
            let r = match self.login {
                Login::Root => r.basic_auth(&self.user, Some(&self.pass)),
                Login::Database => r.bearer_auth(self.token(fresh).await?),
            };
            let res = r.send().await.with_context(|| self.unanswered())?;
            let status = res.status();
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                // an old token: sign in again, once
                if self.login == Login::Database && !fresh {
                    fresh = true;
                    continue;
                }
                bail!(
                    "SurrealDB refused the user {:?} ({status}): check {}",
                    self.user,
                    if self.login == Login::Root {
                        "DOLTON_DB_ROOT_USER and DOLTON_DB_ROOT_PASS"
                    } else {
                        "DOLTON_DB_USER and DOLTON_DB_PASS"
                    }
                );
            }
            let text = res.text().await.context("SurrealDB broke off its answer")?;
            if !status.is_success() {
                bail!(
                    "SurrealDB answered {status} to {path}: {}",
                    text.chars().take(300).collect::<String>()
                );
            }
            return serde_json::from_str(&text)
                .with_context(|| format!("SurrealDB's answer to {path} is not JSON"));
        }
    }

    /// The admin step (as root): the namespace, the database, the tables
    /// of `db/schema.surql`, and the gateway's user of this database only
    /// (`gateway_user` with `gateway_pass`, role EDITOR).
    pub async fn apply_schema(&self, gateway_user: &str, gateway_pass: &str) -> Result<()> {
        if self.login != Login::Root {
            bail!(
                "the schema is applied as the root user (DOLTON_DB_ROOT_USER, DOLTON_DB_ROOT_PASS)"
            );
        }
        check_name("the gateway's database user (DOLTON_DB_USER)", gateway_user)?;
        check_password(gateway_pass)?;
        let script = format!(
            "DEFINE NAMESPACE IF NOT EXISTS {ns}; USE NS {ns}; DEFINE DATABASE IF NOT EXISTS {db}; USE DB {db};\n{SCHEMA}\n\
             DEFINE USER OVERWRITE {gateway_user} ON DATABASE PASSWORD '{gateway_pass}' ROLES EDITOR DURATION FOR TOKEN 1h;",
            ns = self.ns,
            db = self.db
        );
        let answer = self
            .post(
                "/sql",
                self.http.post(format!("{}/sql", self.base)).body(script),
            )
            .await
            // an error may quote the script: never the password
            .map_err(|e| anyhow::anyhow!(format!("{e:#}").replace(gateway_pass, "<password>")))?;
        for statement in answer
            .as_array()
            .context("SurrealDB's answer to /sql is no list")?
        {
            if statement["status"] != "OK" {
                bail!(
                    "a statement of the schema failed: {}",
                    statement["result"]
                        .to_string()
                        .replace(gateway_pass, "<password>")
                );
            }
        }
        Ok(())
    }

    /// Run one query (one or more statements) with its variables. The
    /// result of each statement, in order; the first that failed is the error.
    pub async fn query(&self, sql: &str, vars: Value) -> Result<Vec<Value>> {
        // two writes at the same time can conflict: SurrealDB says to try again
        let mut tries = 0;
        loop {
            match self.query_once(sql, &vars).await {
                Err(e) if tries < 5 && format!("{e:#}").contains("can be retried") => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(20 * tries)).await;
                }
                other => return other,
            }
        }
    }

    async fn query_once(&self, sql: &str, vars: &Value) -> Result<Vec<Value>> {
        // The variables go as the query string of `/sql`, where SurrealDB
        // keeps each one a string. (Over `/rpc` with JSON, SurrealDB reads a
        // string such as "Refused: a part" as a record id and cuts it.) A
        // number goes as its digits: the query casts it (`<int> $n`).
        let mut pairs: Vec<(&str, String)> = Vec::new();
        for (k, v) in vars.as_object().into_iter().flatten() {
            match v {
                Value::Null => {}
                Value::String(s) => pairs.push((k, s.clone())),
                Value::Number(n) => pairs.push((k, n.to_string())),
                Value::Bool(b) => pairs.push((k, b.to_string())),
                other => bail!("the variable ${k} is no string or number: {other}"),
            }
        }
        let req = self
            .http
            .post(format!("{}/sql", self.base))
            .header("Surreal-NS", &self.ns)
            .header("Surreal-DB", &self.db)
            .query(&pairs)
            .body(sql.to_string());
        let answer = self.post("/sql", req).await?;
        let mut out = Vec::new();
        for statement in answer
            .as_array()
            .context("SurrealDB's answer has no results")?
        {
            if statement["status"] != "OK" {
                bail!(
                    "SurrealDB: {}",
                    statement["result"]
                        .as_str()
                        .unwrap_or(&statement["result"].to_string())
                );
            }
            out.push(statement["result"].clone());
        }
        Ok(out)
    }

    /// The result of the last statement of a query.
    pub async fn last(&self, sql: &str, vars: Value) -> Result<Value> {
        Ok(self.query(sql, vars).await?.pop().unwrap_or(Value::Null))
    }
}
