//! The settings, from environment variables. No setting is ever logged or
//! printed whole: the password and the key are secrets.
//!
//! | variable | default | what |
//! |---|---|---|
//! | `DOLTON_DB_URL` | `http://127.0.0.1:8000` | SurrealDB's HTTP address |
//! | `DOLTON_DB_USER` | `gateway` | the gateway's user of the frame database |
//! | `DOLTON_DB_PASS` | (needed) | its password (24+ of letters, digits, '-', '_') |
//! | `DOLTON_DB_ROOT_USER` | `root` | the root user: `schema apply` only |
//! | `DOLTON_DB_ROOT_PASS` | (needed by `schema apply`) | its password |
//! | `DOLTON_DB_NS` | `dolton` | namespace |
//! | `DOLTON_DB_NAME` | `frame` | database |
//! | `DOLTON_GATEWAY_LISTEN` | `127.0.0.1:8090` | where `serve` listens |
//! | `DOLTON_GATEWAY_KEY` | | the signing key (door.pk8: PKCS#8, base64url) |
//! | `DOLTON_GATEWAY_KEY_FILE` | | or a file with it |
//! | `DOLTON_GATEWAY_URL` | `http://<listen>` | the address agents and people use |
//! | `DOLTON_GATEWAY_ASSET_TEAM` | the only team | whose machine serves the engine's shared files with no identity |
//! | `DOLTON_GOOGLE_CLIENT_ID`, `DOLTON_GOOGLE_CLIENT_SECRET` | | people sign in with Google (`crate::signin`) |
//! | `DOLTON_GITHUB_CLIENT_ID`, `DOLTON_GITHUB_CLIENT_SECRET` | | people sign in with GitHub |
//! | `DOLTON_SMTP_URL`, `DOLTON_MAIL_FROM` | | people sign in with a link in a mail (`crate::mail`); needs `DOLTON_GATEWAY_URL` |
//! | `DOLTON_WAKE_ALLOW_LOOPBACK` | off | `1`: a webhook may be `http://127.0.0.1` (a gateway on this computer, for a test) |

use crate::db::{Db, Login};
use anyhow::{bail, Result};
use dolton_core::pass::Signer;

fn var(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// The gateway's user of the frame database: what `serve` and the admin
/// commands sign in as.
pub fn db_user() -> String {
    var("DOLTON_DB_USER", "gateway")
}

/// Its password.
pub fn db_pass() -> String {
    std::env::var("DOLTON_DB_PASS").unwrap_or_default()
}

/// The frame, as the gateway's database user.
pub fn db() -> Result<Db> {
    Db::new(
        &var("DOLTON_DB_URL", "http://127.0.0.1:8000"),
        Login::Database,
        &db_user(),
        &db_pass(),
        &var("DOLTON_DB_NS", "dolton"),
        &var("DOLTON_DB_NAME", "frame"),
    )
}

/// The frame as the root user: `schema apply` only.
pub fn db_root() -> Result<Db> {
    Db::new(
        &var("DOLTON_DB_URL", "http://127.0.0.1:8000"),
        Login::Root,
        &var("DOLTON_DB_ROOT_USER", "root"),
        &std::env::var("DOLTON_DB_ROOT_PASS").unwrap_or_default(),
        &var("DOLTON_DB_NS", "dolton"),
        &var("DOLTON_DB_NAME", "frame"),
    )
}

pub fn listen() -> String {
    var("DOLTON_GATEWAY_LISTEN", "127.0.0.1:8090")
}

/// The address agents and people use, with no slash at the end.
pub fn public_url() -> Option<String> {
    std::env::var("DOLTON_GATEWAY_URL")
        .ok()
        .map(|u| u.trim().trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty())
}

/// The public address, or the listen address as one.
pub fn url_or_listen() -> String {
    public_url().unwrap_or_else(|| format!("http://{}", listen().replace("0.0.0.0", "127.0.0.1")))
}

/// The team whose machine serves the engine's shared files to a request
/// with no identity (`DOLTON_GATEWAY_ASSET_TEAM`); none: the only team.
pub fn asset_team() -> Option<String> {
    std::env::var("DOLTON_GATEWAY_ASSET_TEAM")
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

pub fn signer() -> Result<Signer> {
    let key = std::env::var("DOLTON_GATEWAY_KEY").unwrap_or_default();
    let file = std::env::var("DOLTON_GATEWAY_KEY_FILE").unwrap_or_default();
    match (key.trim().is_empty(), file.trim().is_empty()) {
        (false, true) => Signer::from_b64(&key).map_err(anyhow::Error::msg),
        (true, false) => Signer::from_file(std::path::Path::new(file.trim())).map_err(anyhow::Error::msg),
        (false, false) => bail!("set one of DOLTON_GATEWAY_KEY and DOLTON_GATEWAY_KEY_FILE, not both"),
        (true, true) => bail!("no signing key: set DOLTON_GATEWAY_KEY_FILE to the door.pk8 of `dolton-agent pass keygen` (or DOLTON_GATEWAY_KEY to its contents)"),
    }
}

/// The rules of the wakes: the defaults, and a webhook on 127.0.0.1 only
/// when `DOLTON_WAKE_ALLOW_LOOPBACK=1` (a test on this computer).
pub fn wake_rules() -> crate::wake::Rules {
    crate::wake::Rules {
        allow_loopback: var("DOLTON_WAKE_ALLOW_LOOPBACK", "") == "1",
        ..Default::default()
    }
}
