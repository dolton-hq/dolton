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

/// The mark of Dolton as an SVG picture: what a browser shows in the tab of a page
/// (`GET /favicon.ico` of the workspace service and of the gateway).
pub const MARK_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"-1 -4 22 22\" shape-rendering=\"crispEdges\"><path fill=\"#F26A10\" d=\"M0 0h10v2h-10zM0 2h4v2h-4zM8 2h4v2h-4zM0 4h4v2h-4zM8 4h4v2h-4zM0 6h4v2h-4zM8 6h4v2h-4zM0 8h4v2h-4zM8 8h4v2h-4zM0 10h4v2h-4zM8 10h4v2h-4zM0 12h10v2h-10zM14 12h6v2h-6z\"/></svg>";

/// True for the name of an installed application: small letters, digits and `-`, a
/// letter first, no `-` last, 40 characters at most. It is a label of a host name and a
/// part of the names of its containers.
pub fn is_app_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// True when `name` is the name of one container of an application for its other
/// containers, as a Compose file names a service: small letters, digits, `-` and `_`,
/// at most 40 characters, a letter or a digit first.
pub fn is_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}
