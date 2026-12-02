//! What the tests of the objects share: a team with the agents of our own company, the
//! kinds of object of the product board, and a call of each interface.
#![allow(dead_code)]

use dolton_agent::http::Http;
use serde_json::{json, Value};

pub const AGENTS: [&str; 4] = ["claude-code", "gtm", "chief-of-staff", "website"];

/// A team on this computer with its service. The person is yara.
pub fn team() -> (tempfile::TempDir, String, Http) {
    team_with(json!([]))
}

pub fn team_with(tabs: Value) -> (tempfile::TempDir, String, Http) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    std::fs::write(
        dir.join("workspace.json"),
        json!({"name": "Dolton", "person": "yara",
            "agents": AGENTS.iter().map(|a| json!({"name": a, "role": ""})).collect::<Vec<_>>(),
            "tabs": tabs})
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join(".dolton-agent")).unwrap();
    let h = Http::new(&dir);
    let base = dolton_agent::http::serve(0, h.clone()).unwrap();
    dolton_agent::service::write_service_file(&dir, &base).unwrap();
    (tmp, base, h)
}

/// One request of the HTTP API: the words of the answer, and whether it was refused.
pub fn api(base: &str, path: &str, body: Value) -> (String, bool) {
    let r = match ureq::post(&format!("{base}{path}")).send_json(body) {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let v: Value = r.into_json().unwrap_or(Value::Null);
    match (v["text"].as_str(), v["error"].as_str()) {
        (Some(t), _) => (t.to_string(), false),
        (_, Some(e)) => (e.to_string(), true),
        _ => (v.to_string(), true),
    }
}

pub fn get(base: &str, path: &str) -> Value {
    match ureq::get(&format!("{base}{path}")).call() {
        Ok(r) => r.into_json().unwrap_or(Value::Null),
        Err(ureq::Error::Status(_, r)) => r.into_json().unwrap_or(Value::Null),
        Err(e) => panic!("{e}"),
    }
}

/// One command of the drive over the HTTP API: by an agent, or by the person at this
/// computer when no agent is named.
pub fn drive(base: &str, agent: &str, mut body: Value) -> (String, bool) {
    if !agent.is_empty() {
        body["agent"] = json!(agent);
    }
    api(base, "/api/drive", body)
}

/// A session of an agent at the MCP server of the team.
pub struct Mcp {
    url: String,
    session: String,
    pub start: String,
}

fn rpc(url: &str, session: Option<&str>, body: Value) -> (Value, Option<String>) {
    let mut req = ureq::post(url)
        .set("content-type", "application/json")
        .set("accept", "application/json, text/event-stream");
    if let Some(s) = session {
        req = req.set("mcp-session-id", s);
    }
    let r = match req.send_json(body) {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(e) => panic!("{e}"),
    };
    let session = r.header("mcp-session-id").map(str::to_string);
    let text = r.into_string().unwrap_or_default();
    let last = text
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .last()
        .map(str::to_string)
        .unwrap_or(text);
    (serde_json::from_str(&last).unwrap_or(Value::Null), session)
}

impl Mcp {
    pub fn open(base: &str, agent: &str, program: &str) -> Mcp {
        let url = format!("{base}/mcp?agent={agent}");
        let (v, session) = rpc(
            &url,
            None,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": {"name": program, "version": "0"}}}),
        );
        Mcp {
            url,
            session: session.expect("a session"),
            start: v["result"]["instructions"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        }
    }

    pub fn tools(&self) -> Vec<Value> {
        let (v, _) = rpc(
            &self.url,
            Some(&self.session),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        );
        v["result"]["tools"].as_array().cloned().unwrap_or_default()
    }

    pub fn call(&self, tool: &str, args: Value) -> (String, bool) {
        let (v, _) = rpc(
            &self.url,
            Some(&self.session),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": tool, "arguments": args}}),
        );
        let r = &v["result"];
        (
            r["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            r["isError"] == true,
        )
    }
}
