//! The web form of Dolton: the same screens as the desktop app, built once and served by the
//! gateway at `/app/`, so that a person of a team needs a browser only. The files hold no
//! secret and need no session: what they show comes from the gateway's own routes, which ask
//! for the person's session as before.
//!
//! The built files are in one folder (`DOLTON_WEB_DIR`; in the image
//! `/usr/local/share/dolton-web`). A gateway with no such folder serves no web form and says so.

use crate::serve::Gateway;
use axum::extract::Path;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;
use std::path::{Component, PathBuf};
use std::sync::Arc;

/// Where the web form starts.
pub const START: &str = "/app/";

fn dir() -> PathBuf {
    std::env::var("DOLTON_WEB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/usr/local/share/dolton-web"))
}

/// Whether this gateway has the web form to serve.
pub fn present() -> bool {
    dir().join("index.html").is_file()
}

/// The file of a path under `/app/`, when the path names a file inside the folder: no step
/// up, no path from the root, nothing that starts with a dot.
fn inside(path: &str) -> Option<PathBuf> {
    let rel = PathBuf::from(path);
    let plain = rel.components().all(|c| match c {
        Component::Normal(part) => !part.to_string_lossy().starts_with('.'),
        _ => false,
    });
    (plain && !path.is_empty()).then(|| dir().join(rel))
}

fn kind(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

async fn give(file: PathBuf, keep: &'static str) -> Response {
    match tokio::fs::read(&file).await {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static(kind(&file))),
                (header::CACHE_CONTROL, HeaderValue::from_static(keep)),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => (
            StatusCode::NOT_FOUND,
            "This gateway has no such file of the web form.\n",
        )
            .into_response(),
    }
}

async fn index() -> Response {
    if !present() {
        return (
            StatusCode::NOT_FOUND,
            "This gateway does not serve the web form of Dolton: it was built without it.\n",
        )
            .into_response();
    }
    // the page names its scripts by their content: it is read again each time, they are kept
    give(dir().join("index.html"), "no-cache").await
}

async fn file(Path(path): Path<String>) -> Response {
    match inside(&path) {
        Some(file) => give(file, "public, max-age=31536000, immutable").await,
        None => (StatusCode::NOT_FOUND, "This is no file of the web form.\n").into_response(),
    }
}

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .route("/app", get(|| async { Redirect::permanent(START) }))
        .route(START, get(index))
        .route("/app/{*path}", get(file))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_stays_inside_the_folder() {
        assert!(inside("assets/index-abc.js").is_some());
        assert!(inside("../secret").is_none());
        assert!(inside("assets/../../secret").is_none());
        assert!(inside("/etc/passwd").is_none());
        assert!(inside(".env").is_none());
        assert!(inside("").is_none());
    }

    #[test]
    fn a_file_has_the_kind_that_a_browser_needs() {
        assert_eq!(
            kind(std::path::Path::new("a/index.html")),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            kind(std::path::Path::new("a/x.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(kind(std::path::Path::new("a/x.woff2")), "font/woff2");
    }
}
