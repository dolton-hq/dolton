//! The pass: who a request to a team's machine is for. The gateway signs a
//! short claim for each request it lets through and puts it in
//! `X-Dalton-Pass`; the team's machine checks it (`Gate::check`) and
//! refuses every request without a valid one: the gateway's signature,
//! this team, not expired. The machine keeps no secret for this: it holds
//! the gateway's public key only.
//!
//! A pass is `<claim>.<signature>`, both base64url with no padding. The
//! claim is JSON: `{"v": 1, "ws": "acme", "kind": "agent", "sub": "sales",
//! "role": "Sales", "iat": 1761580000, "exp": 1761580120}`. The signature is
//! Ed25519 over the bytes of the encoded claim. A person's pass names the
//! person (`sub`, with the name people read in `name`); an agent's pass
//! names the agent and its role.
//!
//! The signing side (`Signer`) is shared by the gateway (`dolton-gateway`)
//! and the test stand-ins (`dolton-agent pass make`, `pass gateway`).

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;

/// The name on the pass of the gateway's runner. It is no person of a team: the
/// team's service takes this pass at `/api/runner/tick` only, and lists it nowhere.
pub const RUNNER: &str = "dolton-runner";

/// The header of the pass.
pub const HEADER: &str = "x-dalton-pass";
/// How far the clocks of the gateway and the team's machine may differ.
pub const SKEW_S: u64 = 30;

/// Who a request is for, as its pass says.
#[derive(Clone, Debug, PartialEq)]
pub struct Who {
    /// `person` or `agent`.
    pub kind: String,
    pub name: String,
    pub role: String,
    /// The name people read (`name` of the claim); the id when the claim has none.
    pub display: String,
}

/// An id of a person or an agent: 1 to 40 of letters, digits, '-', '_' and
/// '.', starting with a letter or a digit. `what` names it in the error.
pub fn check_id(what: &str, id: &str) -> Result<(), String> {
    let ok = (1..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric());
    if ok {
        Ok(())
    } else {
        Err(format!("the {what} {id:?} must be 1 to 40 of letters, digits, '-', '_' and '.', and start with a letter or a digit"))
    }
}

/// The files of the engine that every site page loads (`/static/`,
/// `/components/`, `/runtime/`): the same for every team of a build, with
/// no data in them. They need no pass, and the gateway passes them on with
/// no identity: a site's page runs in a sandboxed frame (an opaque origin),
/// whose requests carry no cookie of the person.
pub fn is_shared_file(method: &str, path: &str) -> bool {
    matches!(method, "GET" | "HEAD")
        && ["/static/", "/components/", "/runtime/"]
            .iter()
            .any(|p| path.starts_with(p))
        && !path.contains("..")
}

pub fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The check of a team's machine: the gateway's public key and the id of
/// this team (the workspace).
#[derive(Clone)]
pub struct Gate {
    key: Arc<Vec<u8>>,
    workspace: Arc<str>,
}

impl Gate {
    /// `key`: the gateway's public key, 32 bytes as base64url.
    pub fn new(key: &str, workspace: &str) -> Result<Gate, String> {
        let raw = B64
            .decode(key.trim())
            .map_err(|_| "the door's key is not base64url".to_string())?;
        if raw.len() != 32 {
            return Err(format!(
                "the door's key is an Ed25519 public key of 32 bytes, not {}",
                raw.len()
            ));
        }
        if workspace.trim().is_empty() {
            return Err("a gate needs the id of its workspace".into());
        }
        Ok(Gate {
            key: Arc::new(raw),
            workspace: workspace.trim().into(),
        })
    }

    /// The person or agent of a valid pass, or why it is not valid.
    pub fn check(&self, pass: &str, now_s: u64) -> Result<Who, String> {
        let (claim, sig) = pass
            .trim()
            .split_once('.')
            .ok_or("a pass is <claim>.<signature>")?;
        let sig = B64
            .decode(sig)
            .map_err(|_| "the signature of the pass is not base64url")?;
        UnparsedPublicKey::new(&ED25519, self.key.as_slice())
            .verify(claim.as_bytes(), &sig)
            .map_err(|_| "the pass is not signed by the door")?;
        let bytes = B64
            .decode(claim)
            .map_err(|_| "the claim of the pass is not base64url")?;
        let v: Value =
            serde_json::from_slice(&bytes).map_err(|_| "the claim of the pass is not JSON")?;
        if v["v"] != 1 {
            return Err("a pass of another version".into());
        }
        if v["ws"].as_str() != Some(&*self.workspace) {
            return Err("the pass is for another workspace".into());
        }
        let exp = v["exp"].as_u64().ok_or("the pass has no end")?;
        if exp + SKEW_S < now_s {
            return Err("the pass is out of date".into());
        }
        if v["iat"].as_u64().is_some_and(|iat| iat > now_s + SKEW_S) {
            return Err("the pass is from the future".into());
        }
        let kind = v["kind"]
            .as_str()
            .filter(|k| matches!(*k, "person" | "agent"))
            .ok_or("the pass is of no person and no agent")?;
        let name = v["sub"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or("the pass names no one")?;
        check_id(
            if kind == "agent" {
                "agent name"
            } else {
                "person id"
            },
            name,
        )?;
        let display = v["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(80).collect())
            .unwrap_or_else(|| name.to_string());
        Ok(Who {
            kind: kind.into(),
            name: name.into(),
            role: v["role"].as_str().unwrap_or("").into(),
            display,
        })
    }
}

/// The private key of the gateway, which signs the passes.
pub struct Signer {
    pair: Ed25519KeyPair,
}

impl Signer {
    /// From the key as `pass keygen` writes it: PKCS#8 as base64url.
    pub fn from_b64(key: &str) -> Result<Signer, String> {
        let doc = B64
            .decode(key.trim())
            .map_err(|_| "the signing key is not base64url (the door.pk8 of `pass keygen`)")?;
        let pair = Ed25519KeyPair::from_pkcs8(&doc)
            .map_err(|_| "the signing key is no Ed25519 key of `pass keygen` (PKCS#8)")?;
        Ok(Signer { pair })
    }

    /// From a file of `pass keygen` (`door.pk8`).
    pub fn from_file(path: &Path) -> Result<Signer, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("reading the signing key {}: {e}", path.display()))?;
        Signer::from_b64(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The public key, base64url: what the team's machine takes as its pass key.
    pub fn public(&self) -> String {
        B64.encode(self.pair.public_key().as_ref())
    }

    /// A secret of 32 bytes that only the holder of this key can make, the
    /// same each time for the same `label`: the SHA-256 of the key's
    /// signature of the label (an Ed25519 signature is deterministic). The
    /// gateway seals what it keeps for later (a webhook's key) with it.
    pub fn derive(&self, label: &str) -> [u8; 32] {
        let sig = self.pair.sign(label.as_bytes());
        let d = ring::digest::digest(&ring::digest::SHA256, sig.as_ref());
        let mut out = [0u8; 32];
        out.copy_from_slice(d.as_ref());
        out
    }

    /// A pass for `minutes` from now. `display`: the name people read, or empty.
    pub fn pass(
        &self,
        workspace: &str,
        kind: &str,
        name: &str,
        role: &str,
        display: &str,
        minutes: u64,
    ) -> Result<String, String> {
        if !matches!(kind, "person" | "agent") {
            return Err("the kind of a pass is person or agent".into());
        }
        let now = now_s();
        let mut claim = json!({"v": 1, "ws": workspace, "kind": kind, "sub": name, "role": role, "iat": now, "exp": now + minutes.max(1) * 60});
        if !display.trim().is_empty() {
            claim["name"] = json!(display.trim());
        }
        let claim = B64.encode(claim.to_string());
        let sig = B64.encode(self.pair.sign(claim.as_bytes()).as_ref());
        Ok(format!("{claim}.{sig}"))
    }
}

/// A test key of a gateway, in `dir`: the private key (`door.pk8`, PKCS#8
/// as base64url) and the public key (`door.pub`, base64url). Returns the
/// public key.
pub fn keygen(dir: &Path) -> Result<String, String> {
    let rng = ring::rand::SystemRandom::new();
    let doc = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| "no key could be made")?;
    let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref()).map_err(|_| "the new key does not read")?;
    let public = B64.encode(pair.public_key().as_ref());
    let write = |name: &str, text: &str| {
        std::fs::write(dir.join(name), text)
            .map_err(|e| format!("writing {}: {e}", dir.join(name).display()))
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("making {}: {e}", dir.display()))?;
    write("door.pk8", &B64.encode(doc.as_ref()))?;
    write("door.pub", &public)?;
    Ok(public)
}

/// A pass signed with the key of `key_file` (`door.pk8` of `keygen`).
pub fn make(
    key_file: &Path,
    workspace: &str,
    kind: &str,
    name: &str,
    role: &str,
    display: &str,
    minutes: u64,
) -> Result<String, String> {
    if !matches!(kind, "person" | "agent") {
        return Err("--kind is person or agent".into());
    }
    Signer::from_file(key_file)?.pass(workspace, kind, name, role, display, minutes)
}
