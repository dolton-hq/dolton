//! `dolton-gateway`: the server (`serve`) and the admin commands, which talk
//! to the frame in SurrealDB. Settings: environment variables (see
//! `settings.rs` or the README).

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use dolton_gateway::{frame, serve, settings};
use serde_json::Value;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "dolton-gateway",
    about = "The gateway of hosted Dolton, and its admin commands"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve: let known agents and people through to their team (after `schema apply`).
    Serve,
    /// The schema of the frame.
    Schema {
        #[command(subcommand)]
        cmd: SchemaCmd,
    },
    /// Teams.
    Team {
        #[command(subcommand)]
        cmd: TeamCmd,
    },
    /// People.
    Person {
        #[command(subcommand)]
        cmd: PersonCmd,
    },
    /// Agents.
    Agent {
        #[command(subcommand)]
        cmd: AgentCmd,
    },
    /// The list of agents.
    Agents {
        #[command(subcommand)]
        cmd: ListCmd,
    },
    /// Tokens.
    Token {
        #[command(subcommand)]
        cmd: TokenCmd,
    },
    /// The call log.
    Calls {
        #[command(subcommand)]
        cmd: CallsCmd,
    },
    /// The people who signed in and asked for a team.
    Requests {
        #[command(subcommand)]
        cmd: RequestsCmd,
    },
    /// The wakes of the agents.
    Wakes {
        #[command(subcommand)]
        cmd: WakesCmd,
    },
}

#[derive(Subcommand)]
enum RequestsCmd {
    /// Each address, when it asked, how many times, and its team when it has one.
    List,
    /// Give this address a spare team now: its next sign-in opens it.
    Give { email: String },
}

#[derive(Subcommand)]
enum WakesCmd {
    /// The last wakes, newest first.
    List {
        #[arg(long)]
        team: Option<String>,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long, default_value_t = 20)]
        last: u64,
    },
}

#[derive(Subcommand)]
enum SchemaCmd {
    /// As root: the namespace, the database, the tables and the gateway's database user (can run again).
    Apply,
}

#[derive(Subcommand)]
enum TeamCmd {
    /// A team and the address of its machine.
    Add {
        /// The team id (a-z, 0-9, '-'): the DOLTON_TEAM of its machine.
        id: String,
        #[arg(long)]
        name: String,
        /// The team machine's address, for example http://127.0.0.1:8088.
        #[arg(long)]
        upstream: String,
    },
    /// A spare team: its machine is ready and nobody owns it yet. The first sign-in of a
    /// new person takes it; its owner id is `owner-<id>` (the DOLTON_OWNER of the machine).
    Spare {
        id: String,
        #[arg(long)]
        upstream: String,
    },
    /// How many spare teams are left.
    Spares,
    /// A new work secret of the team (the old one stops working): the
    /// DOLTON_WORK_SECRET of the team's machine, with which it tells the
    /// gateway that work waits for an agent. Printed once, or written to --file.
    Secret {
        id: String,
        /// Write it to this file (mode 600) and print nothing of it.
        #[arg(long)]
        file: Option<std::path::PathBuf>,
    },
}

#[derive(Subcommand)]
enum PersonCmd {
    /// A person (made if new) in a team.
    Add {
        /// The person id: the `sub` of their pass.
        id: String,
        /// The name people read (needed for a new person).
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long)]
        team: String,
        #[arg(long, default_value = "owner")]
        role: String,
    },
    /// The person leaves a team: it is no longer one of their workspaces. The team and its
    /// data stay; `person add` brings it back.
    Leave {
        id: String,
        #[arg(long)]
        team: String,
    },
    /// The address the person signs in with (Google, GitHub); "" takes it away.
    Email { id: String, email: String },
    /// A one-time link that opens the team's pages in a browser as this person.
    Link {
        id: String,
        #[arg(long)]
        team: String,
        /// How long the link works, in minutes.
        #[arg(long, default_value_t = 10)]
        minutes: u64,
    },
}

#[derive(Subcommand)]
enum AgentCmd {
    /// An agent of a team; prints its token once.
    Add {
        /// The agent's name: the `sub` of its pass.
        name: String,
        #[arg(long)]
        team: String,
        /// The agent's role, in a sentence.
        #[arg(long)]
        role: String,
        /// The person of the team it works for.
        #[arg(long)]
        person: String,
        /// Its program: claude-code, grok-bot, codex, cursor or other.
        #[arg(long, default_value = "other")]
        vendor: String,
    },
}

#[derive(Subcommand)]
enum ListCmd {
    /// Each agent, whether it is connected, and its last call.
    List {
        #[arg(long)]
        team: Option<String>,
    },
}

#[derive(Subcommand)]
enum TokenCmd {
    /// A new token for an agent that exists; prints it once.
    New {
        #[arg(long)]
        team: String,
        #[arg(long)]
        agent: String,
    },
    /// Revoke every token of an agent, or every session of a person.
    Revoke {
        #[arg(long)]
        team: String,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        person: Option<String>,
    },
}

#[derive(Subcommand)]
enum CallsCmd {
    /// The last calls, newest first.
    List {
        #[arg(long)]
        team: Option<String>,
        /// Only the calls of this agent.
        #[arg(long)]
        agent: Option<String>,
        #[arg(long, default_value_t = 20)]
        last: u64,
        /// Only the refused ones.
        #[arg(long)]
        refused: bool,
    },
}

fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "-".into(),
        other => other.to_string(),
    }
}

/// A time of SurrealDB, to the second.
fn at(v: &Value) -> String {
    let t = s(v);
    match t.split_once('.') {
        Some((head, _)) => format!("{head}Z"),
        None => t,
    }
}

fn print_token(token: &str, team: &str, agent: &str) {
    let url = settings::url_or_listen();
    println!("the token of {agent} in {team} (shown once; the gateway keeps only its hash):");
    println!("{token}");
    println!();
    println!("connect Claude Code:");
    println!("claude mcp add --transport http dolton {url}/mcp --header \"Authorization: Bearer {token}\"");
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_target(false)
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    if let Cmd::Schema {
        cmd: SchemaCmd::Apply,
    } = cli.cmd
    {
        let root = settings::db_root()?;
        let user = settings::db_user();
        root.apply_schema(&user, &settings::db_pass()).await?;
        println!("the schema of the frame is applied, with its database user {user} (role EDITOR, this database only)");
        return Ok(());
    }
    let db = settings::db()?;
    match cli.cmd {
        Cmd::Serve => {
            let signer = settings::signer()?;
            // the database may start after the gateway (containers): try for a minute
            let mut tries = 0;
            while let Err(e) = frame::ready(&db).await {
                tries += 1;
                if tries == 30 || format!("{e:#}").contains("schema apply") {
                    return Err(e.context("the frame is not ready"));
                }
                tracing::warn!("the frame is not ready ({e:#}); again in 2 s");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            let listen = settings::listen();
            let listener = tokio::net::TcpListener::bind(&listen)
                .await
                .with_context(|| format!("binding {listen} (DOLTON_GATEWAY_LISTEN)"))?;
            tracing::info!(
                "the gateway listens on {listen}; its public key is {}",
                signer.public()
            );
            let gw = serve::Gateway::with_rules(
                db,
                signer,
                settings::public_url(),
                settings::asset_team(),
                settings::wake_rules(),
            )?;
            axum::serve(listener, serve::router(gw)).await?;
        }
        Cmd::Schema { .. } => unreachable!("handled above"),
        Cmd::Requests {
            cmd: RequestsCmd::List,
        } => {
            let rows = frame::requests_list(&db).await?;
            if rows.is_empty() {
                println!("nobody asked for a team");
            }
            for r in rows {
                let s = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
                let team = s(&r["team"]);
                println!(
                    "{}  {}  asked {} time(s), first {}  {}",
                    s(&r["email"]),
                    s(&r["provider"]),
                    r["asked"].as_i64().unwrap_or(1),
                    s(&r["at"]).chars().take(10).collect::<String>(),
                    if team.is_empty() {
                        "waits".to_string()
                    } else {
                        format!("in the team {team}")
                    }
                );
            }
        }
        Cmd::Team {
            cmd: TeamCmd::Add { id, name, upstream },
        } => {
            frame::team_add(&db, &id, &name, &upstream).await?;
            println!(
                "the team {id} ({name}) is at {}",
                upstream.trim_end_matches('/')
            );
        }
        Cmd::Requests {
            cmd: RequestsCmd::Give { email },
        } => match frame::claim_spare(&db, &email).await? {
            Some(team) => println!(
                "{email} owns the team {team} now, as {}",
                frame::spare_owner(&team)
            ),
            None => println!("no spare team is left: make one with scripts/team-new.sh --spare"),
        },
        Cmd::Team {
            cmd: TeamCmd::Spare { id, upstream },
        } => {
            frame::spare_add(&db, &id, &upstream).await?;
            println!(
                "the spare team {id} is at {}; its owner will be {}",
                upstream.trim_end_matches('/'),
                frame::spare_owner(&id)
            );
        }
        Cmd::Team {
            cmd: TeamCmd::Spares,
        } => {
            println!("{} spare team(s) left", frame::spares_left(&db).await?);
        }
        Cmd::Team {
            cmd: TeamCmd::Secret { id, file },
        } => {
            let secret = frame::team_secret(&db, &id).await?;
            match file {
                Some(f) => {
                    use std::io::Write;
                    use std::os::unix::fs::OpenOptionsExt;
                    let mut out = std::fs::OpenOptions::new()
                        .write(true)
                        .create(true)
                        .truncate(true)
                        .mode(0o600)
                        .open(&f)
                        .with_context(|| format!("writing {}", f.display()))?;
                    writeln!(out, "{secret}")?;
                    println!(
                        "the work secret of {id} is in {} (mode 600); the old one no longer works",
                        f.display()
                    );
                }
                None => {
                    println!("the work secret of {id} (shown once; the gateway keeps only its hash; the old one no longer works):");
                    println!("{secret}");
                    println!("give it to the team's machine as DOLTON_WORK_SECRET");
                }
            }
        }
        Cmd::Wakes {
            cmd: WakesCmd::List { team, agent, last },
        } => {
            let rows = frame::wakes_list(&db, team.as_deref(), agent.as_deref(), last).await?;
            if rows.is_empty() {
                println!("no wakes");
            }
            for r in rows {
                let words = match &r["words"] {
                    Value::String(w) => format!("  \"{w}\""),
                    _ => String::new(),
                };
                let cost = match r["cost_usd"].as_f64() {
                    Some(c) => format!("  {c:.4} USD"),
                    None => String::new(),
                };
                println!(
                    "{}  {}  {}  {}  {} items  {}  tries {}{}{}",
                    at(&r["at"]),
                    s(&r["team"]),
                    s(&r["agent"]),
                    s(&r["kind"]),
                    s(&r["count"]),
                    s(&r["outcome"]),
                    s(&r["tries"]),
                    cost,
                    words
                );
            }
        }
        Cmd::Person {
            cmd:
                PersonCmd::Add {
                    id,
                    name,
                    team,
                    role,
                },
        } => {
            frame::person_add(&db, &id, &name, &team, &role).await?;
            println!("{id} is in the team {team} as {role}");
        }
        Cmd::Person {
            cmd: PersonCmd::Leave { id, team },
        } => {
            frame::member_remove(&db, &id, &team).await?;
            println!("{id} is no longer in the team {team}; the team and its data stay");
        }
        Cmd::Person {
            cmd: PersonCmd::Email { id, email },
        } => {
            frame::person_email(&db, &id, &email).await?;
            if email.trim().is_empty() {
                println!("{id} has no sign-in address now");
            } else {
                println!(
                    "{id} signs in with Google or GitHub as {}",
                    email.trim().to_lowercase()
                );
            }
        }
        Cmd::Person {
            cmd: PersonCmd::Link { id, team, minutes },
        } => {
            let code = frame::person_link(&db, &team, &id, minutes).await?;
            println!("a link for {id} in {team}; it works once, for {minutes} minutes:");
            println!("{}/enter?code={code}", settings::url_or_listen());
        }
        Cmd::Agent {
            cmd:
                AgentCmd::Add {
                    name,
                    team,
                    role,
                    person,
                    vendor,
                },
        } => {
            let name = frame::agent_name_for(&db, &team, &name, &person).await?;
            let token = frame::agent_add(&db, &team, &name, &role, &person, &vendor).await?;
            print_token(&token, &team, &name);
        }
        Cmd::Token {
            cmd: TokenCmd::New { team, agent },
        } => {
            let token = frame::token_new(&db, &team, &agent).await?;
            print_token(&token, &team, &agent);
        }
        Cmd::Token {
            cmd:
                TokenCmd::Revoke {
                    team,
                    agent,
                    person,
                },
        } => {
            let n = frame::token_revoke(&db, &team, agent.as_deref(), person.as_deref()).await?;
            let who = agent.or(person).unwrap_or_default();
            println!(
                "{n} token(s) of {who} in {team} revoked; the gateway refuses them within {} s",
                serve::CACHE_TTL.as_secs()
            );
        }
        Cmd::Agents {
            cmd: ListCmd::List { team },
        } => {
            let rows = frame::agents_list(&db, team.as_deref()).await?;
            if rows.is_empty() {
                println!("no agents");
            }
            for r in rows {
                let call = &r["last_call"];
                let last_call = if call.is_object() {
                    format!(
                        "{} {} {}",
                        at(&call["at"]),
                        s(&call["what"]),
                        s(&call["outcome"])
                    )
                } else {
                    "-".into()
                };
                println!(
                    "{}  {} ({})  for {}  {}  tokens {}  last used {}  wake {}  last call {}  — {}",
                    s(&r["team"]),
                    s(&r["name"]),
                    s(&r["vendor"]),
                    s(&r["person"]),
                    if r["connected"] == true {
                        "connected"
                    } else {
                        "not connected"
                    },
                    s(&r["live_tokens"]),
                    at(&r["last_used"]),
                    s(&r["wake_kind"]),
                    last_call,
                    s(&r["role"]),
                );
            }
        }
        Cmd::Calls {
            cmd:
                CallsCmd::List {
                    team,
                    agent,
                    last,
                    refused,
                },
        } => {
            let rows =
                frame::calls_list(&db, team.as_deref(), agent.as_deref(), last, refused).await?;
            if rows.is_empty() {
                println!("no calls");
            }
            for r in rows {
                let words = match &r["words"] {
                    Value::String(w) => format!("  \"{w}\""),
                    _ => String::new(),
                };
                println!(
                    "{}  {}  {} {}  {}  {} ({}, {} ms){}",
                    at(&r["at"]),
                    s(&r["team"]),
                    s(&r["who_kind"]),
                    s(&r["who"]),
                    s(&r["what"]),
                    s(&r["outcome"]),
                    s(&r["status"]),
                    s(&r["ms"]),
                    words
                );
            }
        }
    }
    Ok(())
}
