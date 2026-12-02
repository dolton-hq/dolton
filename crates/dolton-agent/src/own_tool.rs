//! A tool of the person's own that has an MCP server (18 Nov 2026).
//!
//! A person connects a website of their own by its link (a web tool, a page that a bot
//! made). Dolton reads its page for the agents (`crate::connector`), and a read cannot act.
//! When the tool has an MCP server, the agents act in it through Dolton as in a connected
//! product: a person signs in one time (`crate::signin`), and each call is kept.
//!
//! Dolton looks on the act of a person only: when the person connected the tool, and when
//! the person opens its page. No call of an agent makes Dolton send a request to a site.
//!
//! Dolton looks for the server at the standard places of the tool's own site: the data of
//! a protected resource (RFC 9728, `/.well-known/oauth-protected-resource`), and the path
//! `/mcp`. A place counts when it answers a call that has no token with 401 and a `Bearer`
//! challenge, as the MCP authorization rules say.
//!
//! The server is on the same site as the tool (the same scheme, host and port). A site can
//! name a server at another site: Dolton sends nothing there, keeps the address
//! (`Tab::mcp_named`), and uses it only after a person confirms it. So a page cannot point
//! Dolton to a server of a stranger.
//!
//! An app that the team built (it has a repository) gives its tools through its door
//! (`crate::door`), not this way.

use crate::http::Http;
use crate::workspace::Tab;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

/// How long one place of a site has to answer: a person waits for it when they connect.
const FIND_TIME: Duration = Duration::from_secs(5);
const ANSWER_MOST: u64 = 1 << 20;
const PROTOCOL: &str = "2025-06-18";

/// Where the data of a protected resource is, on the site of a tool.
const WELL_KNOWN: [&str; 2] = [
    "/.well-known/oauth-protected-resource/mcp",
    "/.well-known/oauth-protected-resource",
];

/// What Dolton found at the site of a tool. An empty address: none.
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    /// The MCP server on the tool's own site.
    pub server: String,
    /// A server that the site names at another site. Nothing was sent to it.
    pub named: String,
}

/// A team on a person's computer may reach a tool on that computer.
fn local() -> bool {
    crate::hosted::get().is_none()
}

fn parsed(url: &str, local: bool) -> Result<url::Url> {
    let u = url::Url::parse(url.trim()).map_err(|_| anyhow!("{url:?} is no address"))?;
    let here = matches!(u.host_str(), Some("127.0.0.1") | Some("localhost"));
    match u.scheme() {
        "https" => {}
        "http" if local && here => {}
        _ => bail!("{url:?} is not an https address"),
    }
    if !u.username().is_empty() || u.password().is_some() {
        bail!("{url:?} holds a name or a password");
    }
    Ok(u)
}

/// One request to the site of a tool, with no redirect followed: its status, its
/// `WWW-Authenticate` header and its body.
fn request(
    method: &str,
    url: &url::Url,
    body: Option<&Value>,
    local: bool,
) -> Result<(u16, String, Vec<u8>)> {
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .user_agent("Dolton")
        .resolver(move |n: &str| dolton_core::outbound::resolve(n, local))
        .build();
    let r = agent
        .request(method, url.as_str())
        .timeout(FIND_TIME)
        .set("Accept", "application/json, text/event-stream")
        .set("MCP-Protocol-Version", PROTOCOL);
    let sent = match body {
        Some(v) => r
            .set("Content-Type", "application/json")
            .send_bytes(&serde_json::to_vec(v)?),
        None => r.call(),
    };
    let resp = match sent {
        Ok(r) => r,
        Err(ureq::Error::Status(_, r)) => r,
        Err(ureq::Error::Transport(t)) => bail!("no answer: {t}"),
    };
    let status = resp.status();
    let challenge = resp.header("www-authenticate").unwrap_or("").to_string();
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(ANSWER_MOST)
        .read_to_end(&mut bytes)
        .map_err(|e| anyhow!("the answer broke off: {e}"))?;
    Ok((status, challenge, bytes))
}

/// If `url` is an MCP server that asks for a sign-in: it answers the start of a session
/// that has no token with 401 and a `Bearer` challenge.
fn asks_sign_in(url: &url::Url, local: bool) -> bool {
    let start = json!({
        "jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "Dolton", "version": env!("CARGO_PKG_VERSION")}},
    });
    request("POST", url, Some(&start), local).is_ok_and(|(status, challenge, _)| {
        status == 401
            && challenge
                .get(..6)
                .is_some_and(|w| w.eq_ignore_ascii_case("bearer"))
    })
}

/// Looks for the MCP server of the tool at `web`, on the tool's own site only.
pub fn find(web: &str, local: bool) -> Found {
    let Ok(site) = parsed(web, local) else {
        return Found::default();
    };
    let origin = site.origin();
    let at = origin.ascii_serialization();
    let mut own: Vec<url::Url> = Vec::new();
    let mut named = String::new();
    for place in WELL_KNOWN {
        let Ok(place) = url::Url::parse(&format!("{at}{place}")) else {
            continue;
        };
        let resource = request("GET", &place, None, local)
            .ok()
            .filter(|(status, _, _)| *status == 200)
            .and_then(|(_, _, body)| serde_json::from_slice::<Value>(&body).ok())
            .and_then(|v| v["resource"].as_str().map(str::to_string));
        // (an address of another kind, or one with a name in it, is no server)
        let Some(resource) = resource.and_then(|r| parsed(&r, local).ok()) else {
            continue;
        };
        if resource.origin() == origin {
            if !own.contains(&resource) {
                own.push(resource);
            }
        } else if named.is_empty() && resource.as_str().len() <= 2000 {
            named = resource.to_string();
        }
    }
    if let Ok(usual) = url::Url::parse(&format!("{at}/mcp")) {
        if !own.contains(&usual) {
            own.push(usual);
        }
    }
    match own.into_iter().find(|u| asks_sign_in(u, local)) {
        Some(server) => Found {
            server: server.to_string(),
            named: String::new(),
        },
        None => Found {
            server: String::new(),
            named,
        },
    }
}

/// If the tab is a tool of the person's own: a website with no repository of the team.
pub fn is_own_tool(tab: &Tab) -> bool {
    // a page that an agent put in is read as a visitor sees it: Dolton looks for no server
    // of it, and no person is sent to a sign-in that an agent chose
    crate::applications::kind_of(tab) == Some(crate::applications::Kind::Web)
        && tab.repo.is_empty()
        && tab.by_agent.trim().is_empty()
}

/// Looks for the MCP server of a tool that has none yet, and keeps what it found. A
/// server that Dolton found or a person confirmed stays until the tool is disconnected.
pub fn look(h: &Http, tab: &Tab) -> Result<Tab> {
    if !is_own_tool(tab) || !tab.mcp.is_empty() {
        return Ok(tab.clone());
    }
    let found = find(&tab.web, local());
    if found.server == tab.mcp && found.named == tab.mcp_named {
        return Ok(tab.clone());
    }
    h.change_tab(&tab.id, |t| {
        t.mcp = found.server;
        t.mcp_named = found.named;
        Ok(())
    })
}

fn own_tool(h: &Http, id: &str) -> Result<Tab> {
    h.load()?
        .tabs
        .iter()
        .find(|t| t.id == id && is_own_tool(t))
        .cloned()
        .ok_or_else(|| {
            anyhow!("no application {id:?} in the team that is a website of the person's own")
        })
}

/// A person opens the page of a tool: Dolton looks again when it has no server yet.
pub fn look_for(h: &Http, id: &str) -> Result<Tab> {
    look(h, &own_tool(h, id)?)
}

/// A person confirms the server that the site of a tool names at another site. Only now
/// does Dolton send a request there.
pub fn confirm(h: &Http, id: &str) -> Result<Tab> {
    let tab = own_tool(h, id)?;
    if tab.mcp_named.is_empty() {
        bail!(
            "The site of \"{}\" names no MCP server at another site.",
            tab.title
        );
    }
    let server = parsed(&tab.mcp_named, local())?;
    if !asks_sign_in(&server, local()) {
        bail!(
            "{} did not answer as an MCP server that asks for a sign-in.",
            server.host_str().unwrap_or("")
        );
    }
    h.change_tab(id, |t| {
        t.mcp = server.to_string();
        t.mcp_named.clear();
        Ok(())
    })
}

/// The application that a person signs in to, and the address of its MCP server: a
/// connected product, or a tool of the person's own that has a server.
pub fn sign_in_at(h: &Http, id: &str) -> Result<(Tab, String)> {
    let ws = h.load()?;
    let tab = ws
        .tabs
        .iter()
        .find(|t| t.id == id)
        .ok_or_else(|| anyhow!("no app {id:?}"))?;
    let server = if tab.connector.is_empty() {
        &tab.mcp
    } else {
        &tab.connector
    };
    if server.is_empty() {
        bail!("\"{}\" has no MCP server to sign in to", tab.title);
    }
    Ok((tab.clone(), server.clone()))
}

/// What is missing, for an agent, when a tool has no MCP server.
fn missing(tab: &Tab) -> String {
    let at = crate::door::origin(&tab.web).unwrap_or_default();
    format!(
        "\"{}\" has no MCP server, so Dolton reads its page for you (read_page) and cannot act in it. To act in it, the tool needs an MCP server at {at}/mcp that asks for a sign-in, as the MCP authorization rules say. Tell your person: the page of \"{}\" under Applications gives the words for the agent that built the tool.",
        tab.title, tab.title
    )
}

/// An agent acts in a tool under the sign-in of its own person, as in a connected product.
fn person_of(h: &Http, agent: &str) -> String {
    h.load()
        .map(|ws| ws.person_of_agent(agent))
        .unwrap_or_default()
}

/// What is missing, for an agent, when no person signed in to the server of a tool.
fn not_signed_in(tab: &Tab) -> String {
    format!(
        "\"{}\" has an MCP server, and no person signed in to it for the team yet. A person opens \"{}\" under Applications and presses Sign in. Until then, Dolton reads its page for you (read_page) and cannot act in it.",
        tab.title, tab.title
    )
}

/// Adds the tools of the tool's own MCP server to the list for an agent, or the note that
/// says why the agent can read the page and cannot act.
pub fn add_tools(h: &Http, tab: &Tab, agent: &str, tools: &mut Value) {
    if !is_own_tool(tab) {
        return;
    }
    if tab.mcp.is_empty() {
        tools["note"] = json!(missing(tab));
        return;
    }
    match crate::http::signed_in_call(
        h,
        &tab.id,
        &tab.title,
        &person_of(h, agent),
        &json!({"tools": true}),
    ) {
        Ok(Some(own)) => {
            let own = own["server"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|t| t["name"] != crate::connector::READ_PAGE);
            if let Some(list) = tools["server"].as_array_mut() {
                list.extend(own);
            }
        }
        Ok(None) => tools["note"] = json!(not_signed_in(tab)),
        Err(e) => {
            tools["note"] = json!(format!(
                "The tools of the MCP server of \"{}\" could not be read now: {e:#}",
                tab.title
            ));
        }
    }
}

/// One call of an agent to act in a tool of the person's own: it runs at the tool's MCP
/// server with the sign-in of the team, or it is refused with what is missing.
pub fn call(h: &Http, tab: &Tab, agent: &str, op: &Value) -> Result<Value> {
    if tab.mcp.is_empty() {
        bail!("Nothing ran: {}", missing(tab));
    }
    crate::http::signed_in_call(h, &tab.id, &tab.title, &person_of(h, agent), op)?
        .ok_or_else(|| anyhow!("Nothing ran: {}", not_signed_in(tab)))
}
