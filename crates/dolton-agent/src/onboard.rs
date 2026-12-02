//! Onboarding in one command (24 Nov 2026): a firm's folder is read once, and the team
//! starts with what the firm has already written down.
//!
//! `dolton-agent onboard <folder>` reads the folder of the firm's code and documents on
//! the person's computer and writes one page into the drive of the team
//! (`/drive/team/onboarding/scan.md`): the tools that the firm's agents use already (MCP
//! servers in the settings of Claude Code, Cursor and VS Code), the systems that the code
//! names (by its packages and by the names of its settings), the documents that say how
//! the work is done (runbooks, procedures, policies), and the instructions that the firm
//! wrote for agents. Then it prints one prompt. The person gives that prompt to an agent
//! of the team, and the agent does the rest with the tool `setup` (`steps`): it reads the
//! documents, writes how the firm works into the drive, each fact with its source, and
//! connects the tools.
//!
//! The scan reads names and headings. It never reads a file of secrets (`.env`, a key
//! file), never copies a value of a setting, and takes no token out of an address. Only
//! a person starts it: no agent can make the service read a folder of the computer.

use anyhow::{bail, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const SKIP: [&str; 14] = [
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".venv",
    "venv",
    "vendor",
    "__pycache__",
    ".next",
    ".cache",
    "coverage",
    "Pods",
];
const FILES_MOST: usize = 30_000;
const DEPTH_MOST: usize = 7;
const LIST_MOST: usize = 60;

/// What a setting name or a package name says about a system that the firm uses.
const SYSTEMS: [(&str, &str); 40] = [
    ("stripe", "Stripe (payments)"),
    ("plaid", "Plaid (bank accounts)"),
    ("twilio", "Twilio (messages and calls)"),
    ("sendgrid", "SendGrid (mail)"),
    ("postmark", "Postmark (mail)"),
    ("slack", "Slack"),
    ("linear", "Linear (issues)"),
    ("jira", "Jira (issues)"),
    ("notion", "Notion"),
    ("salesforce", "Salesforce (CRM)"),
    ("hubspot", "HubSpot (CRM)"),
    ("zendesk", "Zendesk (support)"),
    ("intercom", "Intercom (support)"),
    ("snowflake", "Snowflake (data)"),
    ("bigquery", "BigQuery (data)"),
    ("postgres", "PostgreSQL (database)"),
    ("supabase", "Supabase (database)"),
    ("mongodb", "MongoDB (database)"),
    ("redis", "Redis"),
    ("kafka", "Kafka"),
    ("s3", "Amazon S3 (files)"),
    ("sentry", "Sentry (errors)"),
    ("datadog", "Datadog (monitoring)"),
    ("pagerduty", "PagerDuty (on call)"),
    ("openai", "OpenAI"),
    ("anthropic", "Anthropic"),
    ("github", "GitHub"),
    ("gitlab", "GitLab"),
    ("circle", "Circle (stablecoin)"),
    ("fireblocks", "Fireblocks (custody)"),
    ("bridge", "Bridge (stablecoin payments)"),
    ("chainalysis", "Chainalysis (monitoring of transactions)"),
    ("elliptic", "Elliptic (monitoring of transactions)"),
    ("sardine", "Sardine (fraud)"),
    ("persona", "Persona (identity checks)"),
    ("alloy", "Alloy (identity checks)"),
    ("sumsub", "Sumsub (identity checks)"),
    ("modern_treasury", "Modern Treasury (payment operations)"),
    ("quickbooks", "QuickBooks (accounts)"),
    ("netsuite", "NetSuite (accounts)"),
];

/// What the scan of a folder found.
#[derive(Debug, Default)]
pub struct Scan {
    pub folder: String,
    pub files: usize,
    /// (the name of the server, its address or its command, the file that names it)
    pub servers: Vec<(String, String, String)>,
    pub systems: BTreeSet<String>,
    /// (path, first heading, size)
    pub procedures: Vec<(String, String, u64)>,
    pub documents: Vec<(String, String, u64)>,
    pub instructions: Vec<(String, String, u64)>,
    pub stack: BTreeSet<String>,
}

fn first_heading(path: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let mut lines = text.lines().map(str::trim).peekable();
    // a block of settings at the top of a document is not its heading
    if lines.peek() == Some(&"---") {
        lines.next();
        for l in lines.by_ref() {
            if l == "---" {
                break;
            }
        }
    }
    lines
        .find(|l| !l.is_empty() && !l.starts_with("<!--"))
        .map(|l| l.trim_start_matches('#').trim().chars().take(100).collect())
        .unwrap_or_default()
}

/// An address with no sign-in in it, no query and no fragment.
fn clean_address(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.set_query(None);
            u.set_fragment(None);
            u.to_string()
        }
        Err(_) => String::new(),
    }
}

fn servers_of(v: &Value, file: &str, out: &mut Vec<(String, String, String)>) {
    let Some(map) = v["mcpServers"].as_object().or(v["servers"].as_object()) else {
        return;
    };
    for (name, s) in map {
        let how = match (s["url"].as_str(), s["command"].as_str()) {
            (Some(u), _) => clean_address(u),
            // the program only: its arguments can hold a key
            (None, Some(c)) => format!(
                "a program on this computer: {}",
                c.split('/').next_back().unwrap_or(c)
            ),
            _ => String::new(),
        };
        if !how.is_empty() {
            out.push((name.clone(), how, file.to_string()));
        }
    }
}

fn note_systems(words: &str, out: &mut BTreeSet<String>) {
    let low = words.to_lowercase();
    for (mark, system) in SYSTEMS {
        if low
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == mark)
            || low.contains(&format!("{mark}_"))
            || low.contains(&format!("{mark}-"))
        {
            out.insert(system.to_string());
        }
    }
}

fn walk(root: &Path, dir: &Path, depth: usize, scan: &mut Scan) {
    if depth > DEPTH_MOST || scan.files > FILES_MOST {
        return;
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    entries.sort();
    for path in entries {
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        let low = name.to_lowercase();
        if path.is_dir() {
            if SKIP.contains(&name.as_str()) || path.is_symlink() {
                continue;
            }
            walk(root, &path, depth + 1, scan);
            continue;
        }
        scan.files += 1;
        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
        // the tools that the firm's agents use already
        if matches!(low.as_str(), ".mcp.json" | "mcp.json") && size < 1 << 20 {
            if let Some(v) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            {
                servers_of(&v, &rel, &mut scan.servers);
            }
            continue;
        }
        // the names of the settings, never their values; a file of secrets is not opened
        if low == ".env.example" || low == ".env.sample" || low == ".env.template" {
            for line in std::fs::read_to_string(&path).unwrap_or_default().lines() {
                if let Some((key, _)) = line.split_once('=') {
                    note_systems(key, &mut scan.systems);
                }
            }
            continue;
        }
        if low.starts_with(".env")
            || low.ends_with(".pem")
            || low.ends_with(".key")
            || low.contains("secret")
            || low.contains("credential")
        {
            continue;
        }
        match low.as_str() {
            "package.json" if size < 1 << 20 => {
                scan.stack
                    .insert("JavaScript or TypeScript (package.json)".into());
                if let Some(v) = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                {
                    for part in ["dependencies", "devDependencies"] {
                        for dep in v[part].as_object().into_iter().flatten().map(|(k, _)| k) {
                            note_systems(dep, &mut scan.systems);
                        }
                    }
                }
            }
            "cargo.toml" => {
                scan.stack.insert("Rust (Cargo.toml)".into());
            }
            "pyproject.toml" | "requirements.txt" => {
                scan.stack.insert("Python".into());
                if size < 1 << 20 {
                    note_systems(
                        &std::fs::read_to_string(&path).unwrap_or_default(),
                        &mut scan.systems,
                    );
                }
            }
            "go.mod" => {
                scan.stack.insert("Go (go.mod)".into());
            }
            "dockerfile" | "docker-compose.yml" | "docker-compose.yaml" => {
                scan.stack.insert("Docker".into());
            }
            _ => {}
        }
        if rel.starts_with(".github/workflows/") {
            scan.stack.insert("GitHub Actions".into());
        }
        // the instructions that the firm wrote for agents
        let for_agents = matches!(
            low.as_str(),
            "claude.md" | "agents.md" | ".cursorrules" | "skill.md" | "gemini.md"
        ) || rel.contains(".cursor/rules/")
            || rel.contains(".claude/agents/")
            || rel.contains(".claude/commands/");
        if for_agents {
            scan.instructions.push((rel, first_heading(&path), size));
            continue;
        }
        if !(low.ends_with(".md")
            || low.ends_with(".mdx")
            || low.ends_with(".txt")
            || low.ends_with(".rst"))
            || size > 2 << 20
        {
            continue;
        }
        // the documents that say how the work is done
        let low_rel = rel.to_lowercase();
        let is_procedure = [
            "runbook",
            "playbook",
            "procedure",
            "process",
            "policy",
            "policies",
            "sop",
            "handbook",
            "how-to",
            "howto",
            "checklist",
            "escalation",
            "incident",
            "onboarding",
            "compliance",
            "operations",
            "guide",
        ]
        .iter()
        .any(|w| low_rel.contains(w));
        let entry = (rel, first_heading(&path), size);
        if is_procedure {
            scan.procedures.push(entry);
        } else if low.starts_with("readme")
            || low_rel.starts_with("docs/")
            || low_rel.contains("/docs/")
        {
            scan.documents.push(entry);
        }
    }
}

/// Read the folder of a firm.
pub fn scan(folder: &Path) -> Result<Scan> {
    if !folder.is_dir() {
        bail!("{} is no folder.", folder.display());
    }
    let root = std::fs::canonicalize(folder)?;
    let mut scan = Scan {
        folder: root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("the folder")
            .to_string(),
        ..Default::default()
    };
    walk(&root, &root, 0, &mut scan);
    Ok(scan)
}

fn list(out: &mut String, head: &str, none: &str, items: &[(String, String, u64)]) {
    out.push_str(&format!("\n## {head}\n\n"));
    if items.is_empty() {
        out.push_str(&format!("{none}\n"));
    }
    for (path, title, size) in items.iter().take(LIST_MOST) {
        out.push_str(&format!(
            "- `{path}`{} ({} KB)\n",
            if title.is_empty() {
                String::new()
            } else {
                format!(": {title}")
            },
            size.div_ceil(1024)
        ));
    }
    if items.len() > LIST_MOST {
        out.push_str(&format!("- and {} more\n", items.len() - LIST_MOST));
    }
}

/// The page of a scan, for the drive of the team.
pub fn page(s: &Scan, today: &str) -> String {
    let mut out = format!(
        "# The scan of {}\n\nMade on {today} by `dolton-agent onboard`, from {} files of the folder {}. It holds names and headings only: no content of a file, no value of a setting. An agent of the team reads the documents that it names and writes how the firm works into this drive.\n",
        s.folder, s.files, s.folder
    );
    out.push_str("\n## The tools that the firm's agents use already (MCP servers)\n\n");
    if s.servers.is_empty() {
        out.push_str("None was found in the settings of the folder.\n");
    }
    for (name, how, file) in &s.servers {
        out.push_str(&format!("- {name}: {how} (named in `{file}`)\n"));
    }
    out.push_str("\n## The systems that the code names\n\n");
    if s.systems.is_empty() {
        out.push_str("None was found by the names of the packages and of the settings.\n");
    }
    for sys in &s.systems {
        out.push_str(&format!("- {sys}\n"));
    }
    list(
        &mut out,
        "The documents that say how the work is done",
        "None was found by name (runbook, procedure, policy, checklist, guide).",
        &s.procedures,
    );
    list(
        &mut out,
        "The instructions that the firm wrote for agents",
        "None was found.",
        &s.instructions,
    );
    list(&mut out, "Other documents", "None was found.", &s.documents);
    out.push_str("\n## What the code is built with\n\n");
    if s.stack.is_empty() {
        out.push_str("Nothing was found.\n");
    }
    for st in &s.stack {
        out.push_str(&format!("- {st}\n"));
    }
    out
}

/// Where the page of the scan is in the drive.
pub const SCAN_PATH: &str = "/drive/team/onboarding/scan.md";

/// The one prompt that the person gives to an agent of the team after the scan.
pub const PROMPT: &str =
    "Set this firm up in Dolton: call the tool setup with onboard true, and do its steps.";

/// The steps of the onboarding, for the agent that does it (`setup` with `onboard`).
pub fn steps(has_scan: bool) -> String {
    let scan = if has_scan {
        format!("A scan of the firm's folder is in the drive: read {SCAN_PATH} first (the tool files). It names the documents, the tools and the systems; it holds no content.")
    } else {
        "No scan of the firm's folder is in the drive. Look for yourself, with your own tools, in the repository or the folder that your person gave you: the documents that say how the work is done (runbooks, procedures, policies), the instructions for agents, and the tools that the firm's agents use.".to_string()
    };
    format!(
        "You set this firm up in Dolton, so that each agent that joins later can work from the first minute with no person who writes instructions for it. {scan}\n\n\
Do these steps, in this order. Write with the tool files, and give source with each write: the file or the person that the fact comes from.\n\
1. Read the documents that say how the work is done. Read them with your own tools, where the folder is.\n\
2. Write {root}/README.md: what the firm does, for whom, and what its agents are for, in 20 lines at most. It is the first file that a new agent reads.\n\
3. Write {root}/systems.md: each system of the firm (a product, a database, an internal tool): what it is for, how an agent reaches it (through Dolton, or not yet), and who owns it.\n\
4. Write one file for each procedure, as {root}/procedures/<name>.md: when it starts, its steps, its rules (the limits, who must say yes), and what done means. Keep the firm's own words for its rules.\n\
5. Write {root}/glossary.md (the firm's own words and what they mean) and {root}/people.md (who decides what; names only as the documents give them).\n\
6. Connect the tools: for each product that the scan or the documents name and that has an MCP server or a link, call setup with connect. A sign-in stays with the person: say which sign-ins wait.\n\
7. Write {root}/open-questions.md: what the documents do not say and an agent must know (a limit with no number, a step with no owner). Ask your person only these.\n\
8. Set your card (agents with card), and tell your person in a few lines: what is in the drive now, which sign-ins wait, and the open questions.\n\n\
Do not copy a secret, a key or a password into the drive. Do not invent a rule: a thing that no document and no person said goes into open-questions.md.",
        root = "/drive/team"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scan_finds_the_tools_the_systems_and_the_procedures_and_no_secret() {
        let tmp = tempfile::tempdir().unwrap();
        let w = |rel: &str, text: &str| {
            let p = tmp.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        w(
            ".mcp.json",
            r#"{"mcpServers": {"linear": {"url": "https://user:pw@mcp.linear.example/mcp?token=sk_live_abc"}, "db": {"command": "/usr/local/bin/db-mcp", "args": ["--key", "sk_live_zzz"], "env": {"KEY": "sk_live_env"}}}}"#,
        );
        w(".env", "STRIPE_SECRET_KEY=sk_live_really_secret\n");
        w(
            ".env.example",
            "STRIPE_SECRET_KEY=\nCHAINALYSIS_API_KEY=\nPORT=3000\n",
        );
        w(
            "package.json",
            r#"{"dependencies": {"@slack/web-api": "1", "pg": "8", "plaid": "2"}}"#,
        );
        w(
            "docs/runbooks/bank-requests.md",
            "---\ntitle: x\n---\n# Answer a request of the partner bank\n\nStep 1.\n",
        );
        w("docs/architecture.md", "# How the ledger is built\n");
        w("ops/refund-policy.md", "Refund policy\n");
        w("CLAUDE.md", "# Rules for agents\n");
        w("node_modules/x/README.md", "# not ours\n");
        w("config/secrets.md", "# never read\n");
        let s = scan(tmp.path()).unwrap();
        let p = page(&s, "2026-11-24");
        assert!(
            p.contains("- linear: https://mcp.linear.example/mcp (named in `.mcp.json`)"),
            "{p}"
        );
        assert!(
            p.contains("- db: a program on this computer: db-mcp"),
            "{p}"
        );
        for system in ["Stripe (payments)", "Chainalysis", "Plaid", "Slack"] {
            assert!(p.contains(system), "{system}: {p}");
        }
        assert!(
            p.contains("`docs/runbooks/bank-requests.md`: Answer a request of the partner bank"),
            "{p}"
        );
        assert!(p.contains("`ops/refund-policy.md`: Refund policy"), "{p}");
        assert!(p.contains("`CLAUDE.md`: Rules for agents"), "{p}");
        assert!(
            p.contains("`docs/architecture.md`: How the ledger is built"),
            "{p}"
        );
        // no key, no sign-in of an address, nothing of a folder of packages or of secrets
        for secret in [
            "sk_live",
            "user:pw",
            "token=",
            "not ours",
            "never read",
            "really_secret",
        ] {
            assert!(!p.contains(secret), "{secret}: {p}");
        }
    }
}
