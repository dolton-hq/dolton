//! The pass of the door: who a request of a hosted team is for. The door (the gateway
//! in front of all teams) signs a short claim for each request it lets through and puts
//! it in `X-Dalton-Pass`; the team's machine checks it on its public port and refuses
//! every request without a valid one: the door's signature, this team, not expired. The
//! team keeps no secret of its own for this: it holds the door's public key only.
//!
//! A pass is `<claim>.<signature>`, both base64url with no padding. The claim is JSON:
//! `{"v": 1, "ws": "acme", "kind": "agent", "sub": "sales", "role": "Sales", "iat":
//! 1761580000, "exp": 1761580120}`. The signature is Ed25519 over the bytes of the
//! encoded claim. A person's pass reaches what the person's Dolton app reads and writes,
//! as that person (`sub`, with the name people read in `name`): each teammate of a team
//! acts under their own id. An agent's pass reaches `/mcp` only, as that agent.
//!
//! The pass itself is `dolton_core::pass`, shared with the gateway (`dolton-gateway`).
//! `dolton-agent pass keygen` makes the key of a door and `dolton-agent pass make` signs
//! a pass with it, for a test on this computer.

use anyhow::Result;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
#[cfg(test)]
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde_json::json;
#[cfg(test)]
use serde_json::Value;
use std::path::Path;

// The pass itself (its claim, the check, the signature) is shared with the
// gateway: `dolton_core::pass`.
pub use dolton_core::pass::{now_s, Gate, Who, HEADER, SKEW_S};

/// The person or agent of a valid pass for this service: the shared check,
/// and no agent of the name kept for "any connected agent".
fn who_of(gate: &Gate, pass: &str) -> Result<Who, String> {
    let who = gate.check(pass, now_s())?;
    if who.kind == "agent" {
        crate::workspace::check_agent_name(&who.name).map_err(|e| format!("{e:#}"))?;
    }
    Ok(who)
}

fn refused(status: StatusCode, message: &str, code: &str) -> Response {
    (status, Json(json!({"error": message, "code": code}))).into_response()
}

/// The router with the pass check in front of every route.
pub fn layer(router: Router, gate: Gate) -> Router {
    router.layer(axum::middleware::from_fn_with_state(gate, check))
}

async fn check(State(gate): State<Gate>, mut req: Request, next: Next) -> Response {
    let Some(pass) = req
        .headers()
        .get(HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
    else {
        let no = refused(
            StatusCode::UNAUTHORIZED,
            "this team answers through its door only: the request has no pass",
            "no_pass",
        );
        return crate::guard::after_body(req, no).await;
    };
    let who = match who_of(&gate, &pass) {
        Ok(w) => w,
        Err(why) => {
            let no = refused(
                StatusCode::UNAUTHORIZED,
                &format!("the pass of the request is not valid: {why}"),
                "bad_pass",
            );
            return crate::guard::after_body(req, no).await;
        }
    };
    // an agent works through /mcp only
    let mcp = req.uri().path() == "/mcp";
    let no = if mcp && who.kind != "agent" {
        Some(refused(
            StatusCode::FORBIDDEN,
            "the MCP door is for agents: this pass is of a person",
            "person_pass",
        ))
    } else if !mcp && who.kind != "person" {
        Some(refused(
            StatusCode::FORBIDDEN,
            "an agent works through /mcp: this pass is of an agent",
            "agent_pass",
        ))
    } else {
        None
    };
    if let Some(no) = no {
        return crate::guard::after_body(req, no).await;
    }
    req.headers_mut().remove(HEADER);
    req.extensions_mut().insert(who);
    next.run(req).await
}

/// `dolton-agent pass keygen`: a test key of a door, in `dir`: the private
/// key (`door.pk8`, PKCS#8 as base64url) and the public key
/// (`door.pub`, base64url), which the service takes as `--pass-key`.
pub fn keygen(dir: &Path) -> Result<String> {
    dolton_core::pass::keygen(dir).map_err(anyhow::Error::msg)
}

/// `dolton-agent pass make`: a pass signed with the test key of `key_file`.
/// `display`: the name people read, or empty.
pub fn make(
    key_file: &Path,
    workspace: &str,
    kind: &str,
    name: &str,
    role: &str,
    display: &str,
    minutes: u64,
) -> Result<String> {
    dolton_core::pass::make(key_file, workspace, kind, name, role, display, minutes)
        .map_err(anyhow::Error::msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_of_the_door_names_who_and_a_pass_of_anyone_else_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let public = keygen(tmp.path()).unwrap();
        let gate = Gate::new(&public, "acme").unwrap();
        let key = tmp.path().join("door.pk8");
        let pass = make(&key, "acme", "agent", "sales", "Sales", "", 2).unwrap();
        assert_eq!(
            gate.check(&pass, now_s()).unwrap(),
            Who {
                kind: "agent".into(),
                name: "sales".into(),
                role: "Sales".into(),
                display: "sales".into()
            }
        );
        // another workspace, out of date, another door, a changed claim
        assert!(gate
            .check(
                &make(&key, "globex", "agent", "sales", "", "", 2).unwrap(),
                now_s()
            )
            .unwrap_err()
            .contains("another workspace"));
        assert!(gate
            .check(&pass, now_s() + 3 * 60 + SKEW_S)
            .unwrap_err()
            .contains("out of date"));
        let other = tempfile::tempdir().unwrap();
        keygen(other.path()).unwrap();
        assert!(gate
            .check(
                &make(
                    &other.path().join("door.pk8"),
                    "acme",
                    "agent",
                    "sales",
                    "",
                    "",
                    2
                )
                .unwrap(),
                now_s()
            )
            .unwrap_err()
            .contains("not signed by the door"));
        let (claim, sig) = pass.split_once('.').unwrap();
        let mut v: Value = serde_json::from_slice(&B64.decode(claim).unwrap()).unwrap();
        v["sub"] = json!("finance");
        assert!(gate
            .check(&format!("{}.{sig}", B64.encode(v.to_string())), now_s())
            .unwrap_err()
            .contains("not signed by the door"));
        assert!(gate.check("nonsense", now_s()).is_err());
        assert!(Gate::new("short", "acme").is_err());
        // a person of the team, by id and the name people read; an id that is no actor id is refused
        let maya = gate
            .check(
                &make(&key, "acme", "person", "maya", "", "Maya Lee", 2).unwrap(),
                now_s(),
            )
            .unwrap();
        assert_eq!(
            (
                maya.kind.as_str(),
                maya.name.as_str(),
                maya.display.as_str()
            ),
            ("person", "maya", "Maya Lee")
        );
        assert!(gate
            .check(
                &make(&key, "acme", "person", "maya lee@x", "", "", 2).unwrap(),
                now_s()
            )
            .unwrap_err()
            .contains("person id"));
    }
}
