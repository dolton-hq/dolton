//! dolton-agent: the service of one team. It is the gateway of the team's agents to the
//! applications of the team. The agents are outside programs (a Claude Code session, a
//! Codex session, a bot in a cloud) that connect to the team; the service has no model of
//! its own.
//!
//! `workspace` reads `workspace.json` (the team: its agents, people and applications).
//! `http` is the interface of the service, for the page of the workspace and for the
//! sessions of the agents, and `mcp` with `mcp_http` the team as one MCP server at
//! `/mcp`. `applications` is the applications of the team: a product that a person
//! connects by a link (`connector`, `signin`, `own_tool`), an application that lives in
//! the workspace (`inapp`, `kit`, `create`), and an application that Dolton installs from
//! a repository and runs in a container (`recipe`, `study`, `install`, `door`).
//! `app_rules`, `consent` and `access` are what an agent may do in an application, and
//! `record` is what was done. `roster` is who is in the team. `drive` with `kept` is the
//! store of the applications that live in the workspace: their records and pages, with a
//! version for each change. `journal` is `log.md`, `trash` the agents that a person
//! removed, `copies` the copy of each day, `service` the roster at the start, `open` the
//! start of a team on a person's computer, `hosted` what a team on its own machine says
//! of itself, `pass` the check of the gateway's pass, and `guard` the check of the
//! service's own port.

/// What one agent reaches: its level in each application, the paths of the drive, the kinds.
pub mod access;
/// The rules of one application: what a call of one of its tools must be like.
pub mod app_rules;
pub mod applications;
pub mod bridge;
pub mod connector;
/// What an agent reaches, set on one page, and the mark on a tool that deletes.
pub mod consent;
pub mod containers;
pub mod copies;
pub mod create;
/// The drive of a team: one tree of files, each change with a version and a history.
pub mod door;
pub mod drive;
/// Which requests the service's own port answers: this computer only.
pub mod guard;
pub mod hosted;
pub mod http;
pub mod inapp;
pub mod install;
pub mod installs;
pub mod journal;
pub mod kept;
pub mod kit;
pub mod mcp;
pub mod mcp_http;
pub mod memory;
pub mod open;
/// A tool of the person's own that has an MCP server: the agents act in it through Dolton.
pub mod own_tool;
pub mod pass;
/// The one record of a team: calls, messages, file changes and steps of work, by time.
pub mod recipe;
pub mod record;
/// The rules of a team at the door to its tools: a call against one is refused.
pub mod roster;
pub mod rules;
pub mod server;
pub mod service;
pub mod signin;
pub mod study;
pub mod trash;
pub mod update;
pub mod workspace;
