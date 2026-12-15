//! The applications of a team: the places where its work is done and its facts are (a
//! CRM, a page that another tool made, a product with an MCP server, the code of an app in
//! a repository). A person connects one by its link alone (15 Nov 2026). Dolton does not
//! make an application and the person does not use one in Dolton: Dolton only knows that
//! it is there, so that the agents know it and the team can see what was done in it.
//!
//! How an agent works in an application is not Dolton's business: the agent uses its own
//! tools. When it does a thing of meaning there, it states a claim and names the
//! application as its source (`crate::claims`).
//!
//! An application is a tab of the workspace file (`Tab`), as before: a website (`web`), a
//! product's MCP server (`connector`, which a person can sign in to), or a repository
//! (`web` and `repo` are its address at GitHub).
//!
//! Access (15 Nov 2026): each agent of the team can use an application through Dolton,
//! until a person turns that agent off for it (`Tab::off`). Dolton can hold this only
//! where the calls go through it: a product with an MCP server, and an app of the team
//! that gives its own tools. An agent works in a plain website or a repository with its
//! own tools, so Dolton has no say there and shows no switch.
//!
//! Levels (18 Nov 2026): an agent is off, reads, or reads and changes (`Tab::level`). A
//! tool changes a thing unless the product says that it only reads. In a connected
//! product an agent that joins the team later starts at the level that a person chose for
//! new agents, and at read when no person chose (`Tab::start`).

use crate::http::{Http, NewTab};
use crate::workspace::{Tab, Workspace};
use anyhow::{bail, Result};
use serde_json::{json, Value};

/// What a link is: a repository, the MCP server of a product, or a website.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Mcp,
    Web,
    /// It lives in the workspace (`crate::inapp`).
    Hosted,
    /// Dolton installed it from a repository, and it has no tools for agents. (One that
    /// has its own MCP server is `Mcp`: its tools go the way of a connected product.)
    Installed,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Mcp => "mcp",
            Kind::Web => "web",
            Kind::Hosted => "hosted",
            Kind::Installed => "installed",
        }
    }
}

/// The integrations: the products that a person or an agent connects by name. Each one
/// has its own MCP server, and the first steps of Dolton's sign-in work at it (read on
/// 15 Nov 2026). The app of the person shows the same list (`products.ts`): a test of the
/// app compares the two.
pub const INTEGRATIONS: &[(&str, &str)] = &[
    ("Granola", "https://mcp.granola.ai/mcp"),
    ("Notion", "https://mcp.notion.com/mcp"),
    ("Linear", "https://mcp.linear.app/mcp"),
    ("Atlassian", "https://mcp.atlassian.com/v2/mcp"),
    ("monday.com", "https://mcp.monday.com/mcp"),
    ("ClickUp", "https://mcp.clickup.com/mcp"),
    ("Airtable", "https://mcp.airtable.com/mcp"),
    (
        "Supabase",
        "https://mcp.supabase.com/mcp?read_only=true&features=account,database",
    ),
    ("Neon", "https://mcp.neon.tech/mcp"),
    ("Vercel", "https://mcp.vercel.com/"),
    ("Netlify", "https://mcp.netlify.com/mcp"),
    ("Cloudflare", "https://bindings.mcp.cloudflare.com/mcp"),
    ("Sentry", "https://mcp.sentry.dev/mcp"),
    ("PostHog", "https://mcp.posthog.com/mcp"),
    ("Mixpanel", "https://mcp.mixpanel.com/mcp"),
    ("Attio", "https://mcp.attio.com/mcp"),
    ("Intercom", "https://mcp.intercom.com/mcp"),
    ("Apollo.io", "https://mcp.apollo.io/mcp"),
    ("AgentMail", "https://mcp.agentmail.to/mcp"),
    ("Canva", "https://mcp.canva.com/mcp"),
    ("Webflow", "https://mcp.webflow.com/mcp"),
];

/// The product of the list that these words name ("linear", "Linear"): its name and the
/// address of its MCP server.
pub fn integration(words: &str) -> Option<(&'static str, &'static str)> {
    let want = words.trim();
    INTEGRATIONS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(want))
        .copied()
}

/// A link as the hub keeps it: its kind, its whole address, and a name from it.
#[derive(Debug, PartialEq)]
pub struct Link {
    pub kind: Kind,
    pub address: String,
    pub name: String,
}

fn capital(word: &str) -> String {
    let mut c = word.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The name of a website from its host: "app.acme-crm.com" is "Acme crm".
fn name_of_host(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').collect();
    // the label before the ending, with no "www", "app" or "mcp" in front
    let main = labels
        .iter()
        .rev()
        .skip(1)
        .find(|l| !matches!(**l, "www" | "app" | "mcp" | "api" | "co" | "com"))
        .or(labels.first())
        .copied()
        .unwrap_or(host);
    capital(&main.replace(['-', '_'], " "))
}

/// What the person gave: a repository at GitHub (its link, `owner/name`, or the address
/// of a clone), the address of an MCP server (its path ends with `/mcp` or `/sse`, or its
/// host starts with `mcp.`), or the address of a website. A link with no `https://` gets
/// it.
pub fn read(words: &str) -> Result<Link> {
    let w = words.trim();
    if w.is_empty() {
        bail!("Give the link of the application: its web address, its GitHub repository, or the address of its MCP server.");
    }
    let whole = if w.contains("://") {
        w.to_string()
    } else {
        format!("https://{w}")
    };
    let url = url::Url::parse(&whole).map_err(|_| {
        anyhow::anyhow!("{w:?} is no link: give it whole, such as https://app.example.com")
    })?;
    let host = url.host_str().unwrap_or("").to_lowercase();
    let path = url.path().trim_end_matches('/').to_lowercase();
    if host.starts_with("mcp.") || path.ends_with("/mcp") || path.ends_with("/sse") {
        return Ok(Link {
            kind: Kind::Mcp,
            address: crate::connector::address(&whole)?,
            name: name_of_host(&host),
        });
    }
    Ok(Link {
        kind: Kind::Web,
        address: crate::connector::web_address(&whole)?,
        name: name_of_host(&host),
    })
}

/// The kind of an application of the workspace file.
pub fn kind_of(tab: &Tab) -> Option<Kind> {
    if tab.hosted {
        Some(Kind::Hosted)
    } else if !tab.connector.is_empty() {
        Some(Kind::Mcp)
    } else if !tab.web.is_empty() {
        Some(Kind::Web)
    } else if tab.installed.is_some() {
        Some(Kind::Installed)
    } else {
        // an app that was made in Dolton before: it is no connected application
        None
    }
}

/// The address of an application for people and agents.
pub fn address_of(tab: &Tab) -> &str {
    if tab.connector.is_empty() {
        tab.web.trim_end_matches('/')
    } else {
        &tab.connector
    }
}

/// A person connects an application by its link. `title`: its own name, when the person's
/// app read one from its page or the list of integrations names it; else the name comes
/// from the link. `code`: for a website that the team built, the repository of its code
/// (empty: none). An application that the team has already is given back as it is.
pub fn connect(h: &Http, link: &str, title: &str) -> Result<Tab> {
    // the link for everybody of an application of another workspace: the person takes a
    // copy of it, which lives here
    if crate::inapp::is_share_link(link) {
        return crate::inapp::copy_in(h, link, title);
    }
    let link = read(link)?;
    let ws = h.load()?;
    if let Some(have) = ws.tabs.iter().find(|t| {
        kind_of(t).is_some()
            && address_of(t).eq_ignore_ascii_case(link.address.trim_end_matches('/'))
    }) {
        return Ok(have.clone());
    }
    let title = match title.trim() {
        "" => link.name.clone(),
        t => t.chars().take(60).collect(),
    };
    h.add_tab(&NewTab {
        title,
        connector: (link.kind == Kind::Mcp).then(|| link.address.clone()),
        web: (link.kind != Kind::Mcp).then(|| link.address.clone()),
        app: link.kind == Kind::Web,
        hosted: false,
        installed: None,
    })
}

/// Where the container of an installed application answers: plain HTTP, a host and a
/// port, and nothing more. On a person's computer the host is this computer. On the
/// machine of a team it is the name of the container in the network of the team, never a
/// host of the internet: the door would send the requests of the people there.
fn container_address(address: &str, local: bool) -> Result<String> {
    let no = || anyhow::anyhow!("{address:?} is no address of a container of this machine");
    let u = url::Url::parse(address.trim()).map_err(|_| no())?;
    let host = u.host_str().unwrap_or("");
    let plain = u.scheme() == "http"
        && u.username().is_empty()
        && u.password().is_none()
        && matches!(u.path(), "" | "/")
        && u.query().is_none()
        && u.fragment().is_none();
    let here = if local {
        host == "127.0.0.1"
    } else {
        crate::recipe::is_name(host)
    };
    match (plain && here, u.port()) {
        (true, Some(port)) => Ok(format!("http://{host}:{port}")),
        _ => Err(no()),
    }
}

/// An installed application answers (`crate::installs`): the workspace keeps it, opens
/// its door for people, and gives its tools to the agents.
pub fn keep_installed(h: &Http, new: &Value, by: &str) -> Result<Tab> {
    let tab = install(h, new, by)?;
    crate::door::forget(h);
    // its own MCP server asks for no sign-in: only Dolton reaches it
    if let (Some(signins), false) = (&h.signins, tab.connector.is_empty()) {
        let name = tab.installed.as_ref().map_or("", |i| i.name.as_str());
        if crate::bridge::is_address(&tab.connector, name) {
            signins.allow_bridge(&tab.connector);
        } else {
            signins.allow_inside(&tab.connector, &crate::installs::host_for(h, name));
        }
        signins.remove_all(&tab.id);
        let _ = signins.open_to(&tab.id, &tab.connector, by);
    }
    Ok(tab)
}

/// The runner started the containers of an application from a repository
/// (`crate::containers`), and the application answers. The workspace keeps it: `new` holds its `name`, its
/// `source`, its `title`, the `address` of its container, the path of its own MCP server
/// (`tools`, empty: none), and how it knows a person (`people`, `person_header`). An
/// application of the same repository that the workspace has already is changed, and
/// keeps its id and the levels of the agents.
fn install(h: &Http, new: &Value, by: &str) -> Result<Tab> {
    let word = |k: &str| new[k].as_str().unwrap_or("").trim().to_string();
    let (name, source) = (word("name"), word("source"));
    if !crate::recipe::is_name(&name) {
        bail!("{name:?} is no name of an application: small letters, digits and -");
    }
    if crate::recipe::source_of(&source).as_deref() != Some(source.as_str()) {
        bail!("{source:?} is no repository of the form github.com/<owner>/<name>");
    }
    let address = container_address(&word("address"), crate::hosted::get().is_none())?;
    let tools = word("tools");
    if !(tools.is_empty() || tools.starts_with('/')) {
        bail!("{tools:?} is no path of an MCP server");
    }
    let people = match word("people").as_str() {
        "" => "one".to_string(),
        p @ ("one" | "header" | "own") => p.to_string(),
        p => bail!("`people` is one, header or own, not {p:?}"),
    };
    let person_header = word("person_header");
    if (people == "header") == person_header.is_empty() {
        bail!("the header of the person goes with `people` = `header`, and only with it");
    }
    // an application with an HTTP API and no MCP server: the bridge of Dolton on this
    // machine is its MCP server (`crate::bridge`)
    let bridge = word("bridge");
    let connector = if !bridge.is_empty() {
        if !crate::bridge::is_address(&bridge, &name) {
            bail!("{bridge:?} is no address of the bridge of {name}");
        }
        bridge
    } else if tools.is_empty() {
        String::new()
    } else {
        // the address of a container that the runner started: the check above took it,
        // and it is no address of the internet
        format!("{address}{tools}")
    };
    let installed = crate::workspace::Installed {
        name: name.clone(),
        source: source.clone(),
        address,
        people,
        person_header,
        by: by.to_string(),
        at: crate::pass::now_s(),
    };
    let ws = h.load()?;
    let same = |t: &&Tab| t.installed.as_ref().is_some_and(|i| i.source == source);
    if let Some(have) = ws.tabs.iter().find(same) {
        let id = have.id.clone();
        return h.change_tab(&id, move |t| {
            t.installed = Some(installed);
            t.connector = connector;
            Ok(())
        });
    }
    if ws
        .tabs
        .iter()
        .any(|t| t.installed.as_ref().is_some_and(|i| i.name == name))
    {
        bail!("the workspace has another application with the name {name:?}");
    }
    let title: String = match word("title").as_str() {
        "" => name.clone(),
        t => t.chars().take(60).collect(),
    };
    h.add_tab(&NewTab {
        title,
        connector: (!connector.is_empty()).then_some(connector),
        installed: Some(installed),
        ..Default::default()
    })
}

/// A new application that lives in the workspace, with this name. `by_agent`: the agent
/// that made it with the tool `setup`; empty: a person made it.
pub fn make(h: &Http, title: &str, by_agent: &str) -> Result<Tab> {
    let title: String = title.trim().chars().take(60).collect();
    if title.is_empty() {
        bail!("Give the name of the application.");
    }
    let tab = h.add_tab(&NewTab {
        title,
        hosted: true,
        ..Default::default()
    })?;
    if by_agent.is_empty() {
        return Ok(tab);
    }
    let by = by_agent.to_string();
    h.change_tab(&tab.id, move |t| {
        t.by_agent = by;
        Ok(())
    })
}

/// The applications of the team as its owner reads them (`list_for`).
pub fn list(h: &Http) -> Result<Vec<Value>> {
    let owner = h.load()?.person();
    list_for(h, &owner)
}

/// The applications of the team for the screen of one person: each with its kind, its
/// address, and for a product with an MCP server if this person is signed in to it.
pub fn list_for(h: &Http, reader: &str) -> Result<Vec<Value>> {
    let ws = h.load()?;
    Ok(ws
        .tabs
        .iter()
        .filter_map(|t| {
            let kind = kind_of(t)?;
            // a tool of the person's own with an MCP server has a sign-in as a product has
            let own = crate::own_tool::is_own_tool(t);
            let signed_in = (kind == Kind::Mcp || (own && !t.mcp.is_empty())).then(|| {
                h.signins
                    .as_ref()
                    .and_then(|s| s.get(&t.id, reader))
                    .is_some_and(|k| crate::signin::public(&t.id, &k)["signed_in"] == true)
            });
            // the address of a container is for Dolton only: people read the repository
            let address = match &t.installed {
                Some(i) => i.source.as_str(),
                None => address_of(t),
            };
            Some(json!({
                "id": t.id, "title": t.title, "kind": kind.as_str(),
                "address": address, "signed_in": signed_in,
                // an application that Dolton installed: its name in its address for
                // people, its repository, and how it knows a person
                "installed": t.installed.as_ref().map(|i| json!({"name": i.name, "source": i.source, "people": i.people})),
                // a product that asks for no sign-in
                "open": h.signins.as_ref().and_then(|s| s.get(&t.id, reader)).is_some_and(|k| k.is_open()),
                "gateway": through_dolton(h, t), "off": t.off, "read": t.read, "daily": t.daily, "by_agent": t.by_agent,
                // for a tool of the person's own: the address of its MCP server (empty: none)
                "mcp": own.then_some(&t.mcp), "mcp_named": t.mcp_named,
                // for a connected product: the level of an agent that joins later
                "new_agents": (kind == Kind::Mcp).then(|| t.level_of_new()),
            }))
        })
        .collect())
}

/// A person turns their sign-in on for a page that an agent connected.
pub fn use_sign_in(h: &Http, id: &str) -> Result<Tab> {
    let ws = h.load()?;
    let known = ws
        .tabs
        .iter()
        .any(|t| t.id == id && kind_of(t) == Some(Kind::Web));
    if !known {
        bail!("no page {id:?} in the team");
    }
    h.change_tab(id, |t| {
        t.by_agent.clear();
        Ok(())
    })
}

/// If the agents use this application through Dolton: a product with an MCP server, or a
/// website (Dolton reads its page for them; an app of the team gives its own tools too).
/// Only there can a person turn an agent off.
pub fn through_dolton(_h: &Http, tab: &Tab) -> bool {
    matches!(
        kind_of(tab),
        Some(Kind::Mcp) | Some(Kind::Web) | Some(Kind::Hosted)
    )
}

/// A person turns an agent on or off for an application.
pub fn set_access(h: &Http, id: &str, agent: &str, on: bool) -> Result<Tab> {
    let agent = agent.trim();
    if agent.is_empty() {
        bail!("Give the agent.");
    }
    h.change_tab(id, |tab| {
        if kind_of(tab).is_none() {
            bail!("no application {id:?} in the team");
        }
        tab.off.retain(|a| !a.eq_ignore_ascii_case(agent));
        if !on {
            tab.off.push(agent.to_string());
        }
        Ok(())
    })
}

/// A person sets the level of an agent for an application: off (no tool), read (the
/// tools that only read) or write (each tool).
pub fn set_level(h: &Http, id: &str, agent: &str, level: &str) -> Result<Tab> {
    let agent = agent.trim();
    if agent.is_empty() {
        bail!("Give the agent.");
    }
    if !matches!(level, "off" | "read" | "write") {
        bail!("A level is off, read or write.");
    }
    h.change_tab(id, |tab| {
        if kind_of(tab).is_none() {
            bail!("no application {id:?} in the team");
        }
        tab.off.retain(|a| !a.eq_ignore_ascii_case(agent));
        tab.read.retain(|a| !a.eq_ignore_ascii_case(agent));
        match level {
            "off" => tab.off.push(agent.to_string()),
            "read" => tab.read.push(agent.to_string()),
            _ => {}
        }
        Ok(())
    })
}

/// A person chooses the level of the agents that join the team later, for a connected
/// product. The agents of the team keep their level.
pub fn set_new_level(h: &Http, id: &str, level: &str) -> Result<Tab> {
    if !matches!(level, "off" | "read" | "write") {
        bail!("A level is off, read or write.");
    }
    h.change_tab(id, |tab| {
        if kind_of(tab) != Some(Kind::Mcp) {
            bail!("no connected product {id:?} in the team");
        }
        tab.new_agents = level.to_string();
        Ok(())
    })
}

/// A person sets the most calls that one agent makes in an application in one day
/// (0: no limit).
pub fn set_daily(h: &Http, id: &str, daily: u32) -> Result<Tab> {
    h.change_tab(id, |tab| {
        if kind_of(tab).is_none() {
            bail!("no application {id:?} in the team");
        }
        tab.daily = daily;
        Ok(())
    })
}

/// The applications in one line for an agent's start, or nothing when the team has none
/// for it. An application that a person turned off for this agent is not named.
pub fn start_line(ws: &Workspace, agent: &str) -> Option<String> {
    let names: Vec<String> = ws
        .tabs
        .iter()
        .filter(|t| kind_of(t).is_some() && t.open_to(agent))
        .map(|t| {
            if t.hosted {
                format!("{} (lives in the workspace)", t.title)
            } else if let Some(i) = &t.installed {
                // the address of its container is for Dolton only
                format!("{} (installed from {})", t.title, i.source)
            } else {
                format!("{} ({})", t.title, address_of(t))
            }
        })
        .collect();
    (!names.is_empty()).then(|| {
        format!(
            "The applications of the team: {}. Use an application through Dolton: app with tab (its name) lists its tools, and app with tab and tool runs one. Dolton keeps what you did there. For an application with no tools here, use your own tools.",
            names.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_a_repository_an_mcp_server_or_a_website() {
        let mcp = read("https://mcp.linear.app/mcp").unwrap();
        assert_eq!((mcp.kind, mcp.name.as_str()), (Kind::Mcp, "Linear"));
        assert_eq!(
            read("https://tools.example.com/api/sse").unwrap().kind,
            Kind::Mcp
        );
        let web = read("app.acme-crm.com/deals").unwrap();
        assert_eq!(
            (web.kind, web.address.as_str(), web.name.as_str()),
            (Kind::Web, "https://app.acme-crm.com/deals", "Acme crm")
        );
        assert_eq!(
            read("https://claude.ai/public/artifacts/abc").unwrap().name,
            "Claude"
        );
        // no link, and a link that is no address
        assert!(read("  ").is_err());
        assert!(read("http://plain.example.com").is_err());
        assert!(read("https://user:pw@app.example.com").is_err());
    }

    #[test]
    fn a_product_of_the_list_is_found_by_its_name_and_each_address_is_an_mcp_server() {
        assert_eq!(
            integration(" linear "),
            Some(("Linear", "https://mcp.linear.app/mcp"))
        );
        assert_eq!(integration("Calendly"), None);
        for (name, address) in INTEGRATIONS {
            // (Supabase has a query in its address: only its path counts)
            let link = read(address).unwrap();
            assert_eq!(link.kind, Kind::Mcp, "{name}");
        }
    }

    #[test]
    fn an_agent_that_a_person_turned_off_is_not_told_of_the_application() {
        let ws: Workspace = serde_json::from_value(serde_json::json!({
            "name": "Lakeside", "person": "pat", "agents": [], "tabs": [
                {"id": "t1", "kind": "site", "title": "Linear", "url": "http://127.0.0.1:1/",
                 "connector": "https://mcp.linear.app/mcp", "off": ["Warren"]},
                {"id": "t2", "kind": "site", "title": "Customers", "url": "http://127.0.0.1:2/",
                 "web": "https://app.acme-crm.com"},
            ]
        }))
        .unwrap();
        let all = start_line(&ws, "builder").unwrap();
        assert!(
            all.contains("Linear (https://mcp.linear.app/mcp), Customers ("),
            "{all}"
        );
        let less = start_line(&ws, "warren").unwrap();
        assert!(
            !less.contains("Linear") && less.contains("Customers"),
            "{less}"
        );
        assert!(ws.tabs[0].open_to("builder") && !ws.tabs[0].open_to("warren"));
    }
}
