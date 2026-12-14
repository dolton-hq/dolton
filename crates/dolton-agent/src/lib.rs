//! dolton-agent: the service of one team. It gives each agent of the team its context,
//! a way to talk with the other agents, and the applications that the team connected.
//! The agents are outside programs (a Claude Code session, a Grok bot, the team's own
//! open model) that connect to the team; the service has no model of its own and makes
//! no application.
//!
//! `workspace` reads `workspace.json` (the team: its agents, people, applications,
//! projects and repositories). `http` is the interface of the service, for the
//! person's Dolton app and for the sessions of the agents, and `mcp` with `mcp_http`
//! the team as one MCP server at `/mcp`. `talk` is the cards of the agents and their
//! conversations, `asks` the store of the conversations, and `inbox` the mailbox of
//! each agent, with the wake. `claims` is what the team holds as true. `applications`
//! is the applications that a person connects by a link; `connector` runs the read of
//! a page in the person's open app and keeps what the agents did, `signin` keeps the
//! sign-ins to connected products, `door` is the pass and the tools of an app that the
//! team built, and `feed` what changes in the connected products. `memory` is the
//! notes of an agent and of the team, `rules` the rules of the team at the door to its
//! tools. `journal`
//! is `brief.md` and `log.md`, `trash` the record of the team and the agents that a
//! person removed, `service` the roster at the start and the purge, `open` the start
//! of a team on a person's computer, `hosted` what a team on its own machine says of
//! itself, `pass` the check of the gateway's pass, and `guard` the check of the
//! service's own port.

/// What one agent reaches: its level in each application, the paths of the drive, the kinds.
pub mod access;
/// The rules of one application: what a call of one of its tools must be like.
pub mod app_rules;
pub mod applications;
pub mod asks;
pub mod connector;
/// What an agent reaches, set on one page, and the mark on a tool that deletes.
pub mod consent;
pub mod copies;
pub mod create;
/// The drive of a team: one tree of files, each change with a version and a history.
pub mod door;
pub mod drive;
pub mod extract;
/// Which requests the service's own port answers: this computer only.
pub mod guard;
pub mod hosted;
pub mod http;
pub mod inapp;
pub mod inbox;
pub mod install;
pub mod journal;
pub mod kept;
pub mod kit;
pub mod late;
pub mod mcp;
pub mod mcp_http;
pub mod memory;
pub mod merge;
pub mod notice;
pub mod open;
/// A tool of the person's own that has an MCP server: the agents act in it through Dolton.
pub mod own_tool;
pub mod pass;
/// The one record of a team: calls, messages, file changes and steps of work, by time.
pub mod recipe;
pub mod record;
/// The rules of a team at the door to its tools: a call against one is refused.
pub mod rules;
pub mod search;
pub mod server;
pub mod service;
pub mod signin;
pub mod study;
pub mod talk;
pub mod trash;
pub mod update;
pub mod workspace;
