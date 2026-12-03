//! The commands that run a workspace, in the program `dolton` (and in `dolton-agent`, the
//! same commands under the name of before). `open <folder>` starts the service of a
//! workspace on this computer; `run --workspace <dir>` serves it in the foreground;
//! `team` is a workspace on its own machine, behind the gateway. The agents connect from
//! outside, to `/mcp` of the service.

use crate::service;
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Set by Ctrl-C and SIGTERM; the service loop reads it.
static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// The first words of the commands that run a workspace. Each other word is a command
/// of an agent (`src/bin/dolton.rs`).
pub const SERVICE: &[&str] = &[
    "run", "open", "stop", "update", "create", "install", "export", "team", "check", "onboard",
    "copies", "restore", "pass",
];

#[derive(Parser)]
#[command(
    name = "dolton",
    about = "Run a workspace of Dolton: the files, the messages and the applications of the agents of a team"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the service of the workspace in a folder, in the foreground, on this computer's
    /// port: the page of the workspace (/home) and `/mcp` for the agents. Ctrl-C stops it.
    Run {
        /// The folder of the team, which holds workspace.json
        #[arg(long)]
        workspace: PathBuf,
        /// The port of the service on this computer
        #[arg(long, default_value_t = 7790)]
        port: u16,
        /// The public port of a hosted team (0.0.0.0:8080), for the requests that carry
        /// a pass of the door. It needs --pass-key
        #[arg(long, env = "DALTON_PUBLIC", value_name = "ADDR:PORT")]
        public: Option<String>,
        /// The door's public key (Ed25519, base64url): the passes it signs open the public port
        #[arg(long = "pass-key", env = "DALTON_PASS_KEY")]
        pass_key: Option<String>,
        /// The id of this team in the passes of the door. The default is the name of its folder
        #[arg(long = "workspace-id", env = "DALTON_WORKSPACE_ID")]
        workspace_id: Option<String>,
    },
    /// A team on its own machine (a Fly Machine): one machine for each team. The folder
    /// of the team is <data>/<team>, made on the first start with its owner. The public
    /// port answers the passes of the gateway only. Ctrl-C or SIGTERM stops it
    Team {
        /// The team's id: its folder under --data, and the workspace id in the passes
        #[arg(long, env = "DOLTON_TEAM")]
        team: String,
        /// The folder of the team's volume
        #[arg(long, env = "DOLTON_DATA", default_value = "/data")]
        data: PathBuf,
        /// The person id of the owner, for a new team: an agent's question with no addressee goes to the owner
        #[arg(long, env = "DOLTON_OWNER", default_value = "")]
        owner: String,
        /// The name of a new team, as people read it (the default is its id)
        #[arg(long = "team-name", env = "DOLTON_TEAM_NAME", default_value = "")]
        team_name: String,
        /// The address of the team's door (https://dolton.example.com), for the texts that the people and the agents read
        #[arg(long, env = "DOLTON_PUBLIC_URL", default_value = "")]
        url: String,
        /// The gateway's public key (Ed25519, base64url): only the passes it signs open the team
        #[arg(long = "pass-key", env = "DALTON_PASS_KEY", default_value = "")]
        pass_key: String,
        /// The public port, on every address of the machine
        #[arg(long, env = "PORT", default_value_t = 8080)]
        port: u16,
        /// The port of the service on the machine's loopback, for its own sessions
        #[arg(long = "local-port", default_value_t = 7790)]
        local_port: u16,
        /// The gateway's address as this machine reaches it, for the reports
        /// of work that let the gateway wake an agent (with DOLTON_WORK_SECRET)
        #[arg(long = "gateway-url", env = "DOLTON_GATEWAY_URL", default_value = "")]
        gateway_url: String,
    },
    /// The passes of the door: `keygen` makes the key of a door, `make` signs a pass
    /// with it for a test on this computer
    Pass {
        #[command(subcommand)]
        cmd: PassCmd,
    },
    /// Ask the service that runs on this machine to prove that it works with its data
    /// (`GET /api/check`). It prints each step and ends with 1 when one is not well: a
    /// deploy runs it in each team's machine before it goes on to the next team
    Check {
        /// The port of the service on this machine's loopback
        #[arg(long, default_value_t = 7790)]
        port: u16,
    },
    /// Start the service of the workspace in a folder, or find the one that runs. The folder
    /// is made a workspace when it is not one. It prints the address of the service; its
    /// page is that address with /home
    Open {
        /// The folder of the team
        folder: PathBuf,
    },
    /// Set a firm up in one command: read the folder of its code and documents, write
    /// what was found into the drive of the team, and print the one prompt for an agent
    Onboard {
        /// The folder of the firm's code and documents
        folder: PathBuf,
        /// The folder of the team (the current folder by default)
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Stop the service of a team (the current folder by default)
    Stop { folder: Option<PathBuf> },
    /// Make a new application in a workspace on this computer, from the starter of the kit
    /// of Dolton. Then tell your agent what the application must show and do
    Create {
        /// The name of the application
        name: String,
        /// The folder of the workspace (the default: the current folder when it is a
        /// workspace, else the workspace that `dolton open` opened last)
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Install an application in a workspace on this computer: one that comes with Dolton
    /// (its name), one of a repository on GitHub (its address), or one in a folder of this
    /// computer. With no source: the applications that come with Dolton
    Install {
        /// A name, an address of GitHub (https://github.com/owner/name), or a folder
        source: Option<String>,
        /// The name of the application in the workspace (the default: its own name)
        #[arg(long)]
        title: Option<String>,
        /// The folder of the workspace
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Allow the page of an application from outside now, with no question
        #[arg(long)]
        yes: bool,
    },
    /// Write an application of a workspace as a folder that another person installs: its
    /// page, and no records
    Export {
        /// The name of the application in the workspace
        name: String,
        /// The new folder
        folder: PathBuf,
        /// The folder of the workspace
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Take the latest release of Dolton in the place of this program: the same download
    /// and the same check of the sum as install.sh. With a folder, the workspace in it
    /// starts again with the new program; its data stay
    Update { folder: Option<PathBuf> },
    /// The days that a workspace on this computer has a copy of
    Copies {
        /// The folder of the workspace
        folder: PathBuf,
    },
    /// Put a workspace on this computer back as it was on a day. What is there now is
    /// kept beside the copies, not deleted
    Restore {
        /// The folder of the workspace
        folder: PathBuf,
        /// The day, as `copies` prints it (the last copy when not given)
        #[arg(long)]
        day: Option<String>,
    },
}

fn on_signals() {
    unsafe {
        libc::signal(
            libc::SIGINT,
            on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t,
        );
    }
}

#[derive(Subcommand)]
enum PassCmd {
    /// A test key of a door in DIR: door.pk8 (private) and door.pub (the --pass-key of the service)
    Keygen {
        #[arg(long)]
        out: PathBuf,
    },
    /// A pass signed with the test key
    Make {
        /// door.pk8 of `pass keygen`
        #[arg(long)]
        key: PathBuf,
        /// The id of the workspace (its --workspace-id)
        #[arg(long)]
        workspace: String,
        /// person or agent
        #[arg(long, default_value = "agent")]
        kind: String,
        /// The agent's name, or the person's id
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        role: String,
        /// The name people read (a person's full name)
        #[arg(long = "display-name", default_value = "")]
        display_name: String,
        /// How long it holds; the door's own passes hold 2 minutes
        #[arg(long, default_value_t = 2)]
        minutes: u64,
    },
}

/// What `run` and `team` start: the service of a team, and the public port when there
/// is one.
struct Serve {
    workspace: PathBuf,
    port: u16,
    public: Option<String>,
    pass_key: Option<String>,
    workspace_id: Option<String>,
}

fn serve(
    Serve {
        workspace,
        port,
        public,
        pass_key,
        workspace_id,
    }: Serve,
) -> Result<()> {
    // a relative folder is made whole: the service needs the folder wherever it runs
    let workspace = std::path::absolute(&workspace).unwrap_or(workspace);
    on_signals();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || loop {
        if STOP.load(Ordering::Relaxed) {
            flag.store(true, Ordering::Relaxed);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    });
    let http = crate::http::Http::new(&workspace);
    // the public port of a hosted team: through the door only
    let gate = match (&public, &pass_key) {
        (Some(_), Some(k)) => {
            let id = workspace_id.clone().unwrap_or_else(|| {
                workspace
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
            Some(crate::pass::Gate::new(k, &id).map_err(anyhow::Error::msg)?)
        }
        (Some(_), None) => anyhow::bail!(
            "--public needs --pass-key: the public port answers the passes of the door only"
        ),
        _ => None,
    };
    let trash = http.trash.clone();
    let public_http = http.clone();
    let keeper = http.clone();
    let bound = crate::http::serve(port, http)?;
    eprintln!("dolton-agent ready: {bound}/");
    if let (Some(addr), Some(gate)) = (&public, gate) {
        let open = crate::http::serve_public(addr, public_http, gate)?;
        eprintln!("the public port (passes of the door only): {open}/");
    }
    crate::open::remember_port(&workspace, &bound);
    // a session and `open` find the service here
    if let Err(e) = service::write_service_file(&workspace, &bound) {
        tracing::warn!("{} could not be written: {e:#}", service::SERVICE_FILE);
    }
    // at the start and each hour: the messages between agents that are older than the
    // workspace keeps them leave it
    std::thread::spawn(move || loop {
        if let Err(e) = crate::http::forget_old_messages(&keeper) {
            tracing::warn!("old messages could not be removed: {e:#}");
        }
        std::thread::sleep(service::PURGE_EVERY);
    });
    // at the start and each day: is a newer release of Dolton out (`update`)
    let home = workspace.clone();
    std::thread::spawn(move || loop {
        crate::update::look(&home);
        std::thread::sleep(crate::update::LOOK_EVERY);
    });
    service::run(&workspace, &trash, &stop);
    Ok(())
}

/// The commands that run a workspace (`SERVICE`), from the words of the command line
/// (the first word is the name of the program).
pub fn main_from<I, T>(args: I) -> Result<()>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    match Cli::parse_from(args).cmd {
        Cmd::Pass {
            cmd: PassCmd::Keygen { out },
        } => {
            println!("{}", crate::pass::keygen(&out)?);
            Ok(())
        }
        Cmd::Pass {
            cmd:
                PassCmd::Make {
                    key,
                    workspace,
                    kind,
                    name,
                    role,
                    display_name,
                    minutes,
                },
        } => {
            println!(
                "{}",
                crate::pass::make(
                    &key,
                    &workspace,
                    &kind,
                    &name,
                    &role,
                    &display_name,
                    minutes
                )?
            );
            Ok(())
        }
        Cmd::Run {
            workspace,
            port,
            public,
            pass_key,
            workspace_id,
        } => serve(Serve {
            workspace,
            port,
            public,
            pass_key,
            workspace_id,
        }),
        Cmd::Team {
            team,
            data,
            owner,
            team_name,
            url,
            pass_key,
            port,
            local_port,
            gateway_url,
        } => {
            if pass_key.trim().is_empty() {
                anyhow::bail!("a team's machine needs the gateway's public key (--pass-key, DALTON_PASS_KEY): only the passes it signs open the team");
            }
            let workspace = crate::hosted::prepare(&data, &team, &owner, &team_name)?;
            // the work secret only from the environment: never in an argument
            let secret = std::env::var("DOLTON_WORK_SECRET").unwrap_or_default();
            let gateway_url = gateway_url.trim().trim_end_matches('/').to_string();
            let work = match (gateway_url.is_empty(), secret.trim().is_empty()) {
                (false, false) => Some(crate::hosted::WorkDoor {
                    url: gateway_url,
                    secret: secret.trim().to_string(),
                }),
                (true, true) => None,
                _ => anyhow::bail!("set both DOLTON_GATEWAY_URL and DOLTON_WORK_SECRET (the gateway wakes agents), or neither"),
            };
            if work.is_none() {
                eprintln!("team {team}: no DOLTON_GATEWAY_URL and DOLTON_WORK_SECRET: the gateway wakes no agent of this team");
            }
            crate::hosted::set(crate::hosted::Hosted {
                team: team.clone(),
                url: url.trim().trim_end_matches('/').to_string(),
                work,
            });
            eprintln!("team {team}: {}", workspace.display());
            serve(Serve {
                workspace,
                port: local_port,
                public: Some(format!("0.0.0.0:{port}")),
                pass_key: Some(pass_key),
                workspace_id: Some(team),
            })
        }
        Cmd::Open { folder } => crate::open::run(&folder),
        Cmd::Onboard { folder, workspace } => {
            let dir = std::path::absolute(workspace.unwrap_or_else(|| PathBuf::from(".")))?;
            crate::open::ensure_workspace(&dir)?;
            let ws = crate::workspace::Workspace::load(&dir)?;
            let scan = crate::onboard::scan(&folder)?;
            let today = crate::journal::local_text(crate::journal::now_ms());
            let page = crate::onboard::page(&scan, &today[..10]);
            let said = crate::drive::Drive::new(&dir).write_as_person(
                &ws,
                &ws.person(),
                crate::onboard::SCAN_PATH,
                &page,
                "the scan of the firm's folder",
                &format!("dolton-agent onboard, the folder {}", scan.folder),
            )?;
            println!(
                "Read {} files of {}: {} tools of agents, {} systems, {} documents on how the work is done, {} instructions for agents.",
                scan.files, scan.folder, scan.servers.len(), scan.systems.len(), scan.procedures.len(), scan.instructions.len()
            );
            println!("{said}");
            println!(
                "\nNow give this prompt to an agent of the team:\n\n  {}\n",
                crate::onboard::PROMPT
            );
            Ok(())
        }
        Cmd::Check { port } => {
            let url = format!("http://127.0.0.1:{port}/api/check");
            let answer = match ureq::get(&url)
                .timeout(std::time::Duration::from_secs(60))
                .call()
            {
                Ok(r) => r,
                Err(ureq::Error::Status(_, r)) => r,
                Err(e) => anyhow::bail!("the service does not answer at {url}: {e}"),
            };
            let v: serde_json::Value = answer.into_json()?;
            for s in v["steps"].as_array().into_iter().flatten() {
                println!(
                    "{} {}: {}",
                    if s["ok"] == true { "ok " } else { "NOT" },
                    s["what"].as_str().unwrap_or(""),
                    s["said"].as_str().unwrap_or("")
                );
            }
            if v["ok"] != true {
                anyhow::bail!("the check of the service failed");
            }
            println!(
                "the service works with its data (version {})",
                v["version"].as_str().unwrap_or("?")
            );
            Ok(())
        }
        Cmd::Stop { folder } => crate::open::stop(folder).map(|_| ()),
        Cmd::Update { folder } => crate::update::run(folder),
        Cmd::Create { name, workspace } => crate::create::create(&name, workspace),
        Cmd::Install {
            source,
            title,
            workspace,
            yes,
        } => crate::create::install(source, title, workspace, yes),
        Cmd::Export {
            name,
            folder,
            workspace,
        } => crate::create::export(&name, &folder, workspace),
        Cmd::Copies { folder } => crate::open::copies(&folder),
        Cmd::Restore { folder, day } => crate::open::restore(&folder, day.as_deref()),
    }
}
