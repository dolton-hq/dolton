//! dolton-gateway: the one door of hosted Dolton. It knows the teams, their
//! people and agents and their tokens from the frame in SurrealDB, signs a
//! pass (`dolton_core::pass`) for each request it lets through, passes the
//! request on to the team's machine, and logs the calls of work.
//!
//! * `db`: the SurrealDB client (HTTP)
//! * `frame`: the tables of the frame, the admin commands and the lookups
//! * `serve`: the server
//! * `control`: the gateway's own routes under `/_frame/` (the owner's controls, wakes)
//! * `wake`: the wakes of the agents
//! * `shared`: one connection for several agents of one program
//! * `oauth`: sign-in by approval for an agent's program
//! * `setup`: the set-up of a Grok bot by one link
//! * `settings`: the settings from the environment
//! * `web`: the web form of Dolton, served at `/app/`

pub mod apphost;
pub mod control;
pub mod db;
pub mod frame;
pub mod oauth;
/// The runner behind feeds and jobs: a team that is due is asked, also when its machine sleeps.
pub mod runner;
pub mod serve;
pub mod settings;
pub mod setup;
pub mod shared;
pub mod signin;
pub mod wake;
pub mod web;
