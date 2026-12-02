//! dolton-core: what the team's service (`dolton-agent`) and the gateway
//! (`dolton-gateway`) share.
//!
//! * `collab`: ids that sort by time, and times as RFC 3339 text
//! * `guide`: the public page that an agent reads to join by itself, with its version
//! * `outbound`: the rule for an address that the service connects to for an agent
//! * `pass`: the signed pass of the gateway, which a team's machine checks

pub mod collab;
pub mod guide;
pub mod outbound;
pub mod pass;
