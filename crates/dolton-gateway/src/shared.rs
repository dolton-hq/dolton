//! One connection for several agents. Some programs keep one connector for
//! all their bots (Grok Bot: the connector list is of the app, not of a
//! bot), so every bot arrives with the same token. The gateway then asks
//! each tool call to say which agent makes it: the tools of such a
//! connection carry one more argument, `as`, with the names of the agents
//! of that program and person. The call goes on with the pass of the agent
//! it names, in a session of that agent on the team's machine, and without
//! the argument: the team sees each bot as itself. A bot with an account of
//! its own on the connector (the setup guide makes one) leaves the argument
//! out: a call that names no agent is the call of the agent of its token.
//!
//! The agents of one connection are the same person's agents in the same
//! program; a bot that names another bot of its own connection is not
//! stopped, and the log shows the name it gave.

use serde_json::{json, Value};

/// The argument that names the agent of a call.
pub const AS: &str = "as";

/// An agent of a connection: its name and its role sentence.
pub type Member = (String, String);

/// What to do with one MCP message of a shared connection.
#[derive(Debug, PartialEq)]
pub enum Route {
    /// Not about tools: on as it is, as the token's own agent.
    Pass,
    /// `tools/list`: on as it is; the answer gets the argument (`with_as`).
    List,
    /// `tools/call` of the agent `who`: the message without the argument.
    Call { who: String, body: Vec<u8> },
    /// `tools/call` that does not say who calls: the answer, in words.
    Refuse(Value),
    /// `tools/call` of `agents` that names a bot which is not on the connection yet: the
    /// bot joins under that name (the same person, the same program, the same sign-in),
    /// and the call goes on as its own. `body` is the message without the argument.
    Join { name: String, body: Vec<u8> },
}

fn slug(words: &str) -> String {
    words
        .trim()
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// The names of the members with their roles, one a line.
fn lines(group: &[Member]) -> String {
    group
        .iter()
        .map(|(name, role)| {
            if role.trim().is_empty() {
                format!("- {name}")
            } else {
                format!("- {name}: {}", role.trim())
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where one message of a shared connection goes. A batch goes on as it is.
pub fn route(body: &[u8], group: &[Member], own: &str) -> Route {
    route_woken(body, group, None, own)
}

/// The same, with the agent that the door woke a moment ago: a call that
/// names no agent is that agent's (its run started from the wake, and its
/// first call often leaves the name out). With no name and no wake, the
/// call is of `own`, the agent of the token.
pub fn route_woken(body: &[u8], group: &[Member], woken: Option<&str>, own: &str) -> Route {
    let Ok(mut msg) = serde_json::from_slice::<Value>(body) else {
        return Route::Pass;
    };
    match msg["method"].as_str() {
        Some("tools/list") => Route::List,
        Some("tools/call") => {
            let given = msg["params"]["arguments"][AS]
                .as_str()
                .map(slug)
                .filter(|g| !g.is_empty())
                .or_else(|| woken.map(slug))
                .unwrap_or_else(|| slug(own));
            let Some((who, _)) = group.iter().find(|(name, _)| slug(name) == given) else {
                // a bot of the same connection that the hub does not know yet: it joins with
                // its first call of `agents`, and with no other call (a wrong name in a call
                // that does work must not make an agent)
                let named = msg["params"]["arguments"][AS]
                    .as_str()
                    .map(slug)
                    .filter(|g| !g.is_empty());
                if let Some(name) = named.filter(|_| msg["params"]["name"] == "agents") {
                    if let Some(args) = msg["params"]["arguments"].as_object_mut() {
                        args.remove(AS);
                    }
                    return Route::Join {
                        name,
                        body: msg.to_string().into_bytes(),
                    };
                }
                let why = if given.is_empty() {
                    format!("Say which agent you are: give the argument `{AS}` with your own name at this hub.")
                } else {
                    format!("There is no agent {given:?} on this connection. If {given:?} is your own name in your program and you are new here: call the tool `agents` with `{AS}` set to it, and you join under that name. If not: give the argument `{AS}` with your own name at this hub.")
                };
                let words = format!(
                    "{why} Several agents share this connection, so each call names its agent. The agents:\n{}",
                    lines(group)
                );
                return Route::Refuse(json!({
                    "jsonrpc": "2.0", "id": msg["id"],
                    "result": {"isError": true, "content": [{"type": "text", "text": words}]},
                }));
            };
            if let Some(args) = msg["params"]["arguments"].as_object_mut() {
                args.remove(AS);
            }
            Route::Call {
                who: who.clone(),
                body: msg.to_string().into_bytes(),
            }
        }
        _ => Route::Pass,
    }
}

/// The answer of `tools/list` with the argument `as` on each tool. None: the answer is no list of tools (it goes on as it is).
pub fn with_as(answer: &[u8], group: &[Member]) -> Option<Vec<u8>> {
    let mut msg = serde_json::from_slice::<Value>(answer).ok()?;
    let tools = msg["result"]["tools"].as_array_mut()?;
    let names: Vec<&str> = group.iter().map(|(n, _)| n.as_str()).collect();
    let about = format!(
        "Your own name at this hub. Several bots of one person share this connection, so each call names its bot. A bot that is not on the list yet joins with one call of the tool `agents` with this argument set to its own name in its program. Leave it out only when this account on the connector is yours alone. The agents:\n{}",
        lines(group)
    );
    for tool in tools {
        let schema = &mut tool["inputSchema"];
        if !schema.is_object() {
            *schema = json!({"type": "object"});
        }
        if !schema["properties"].is_object() {
            schema["properties"] = json!({});
        }
        // no closed list: a new bot of the same connection gives a name that is not on it yet
        let _ = &names;
        schema["properties"][AS] = json!({"type": "string", "description": about});
    }
    Some(msg.to_string().into_bytes())
}

/// The two messages that open a session of an agent on the team's machine.
pub fn opening(program: &str) -> (Value, Value) {
    (
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": program, "version": env!("CARGO_PKG_VERSION")},
        }}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group() -> Vec<Member> {
        vec![
            ("chief-of-staff".into(), "Chief of Staff, a Grok bot".into()),
            ("warren".into(), String::new()),
        ]
    }

    #[test]
    fn a_call_names_its_agent_and_goes_on_without_the_name() {
        let body = br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"ask","arguments":{"as":"Warren","to":"chief-of-staff","text":"hi"}}}"#;
        let Route::Call { who, body } = route(body, &group(), "chief-of-staff") else {
            panic!("a call")
        };
        assert_eq!(who, "warren");
        let sent: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            sent["params"]["arguments"],
            json!({"to": "chief-of-staff", "text": "hi"})
        );
        // the name as people write it
        let spaced = br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"apps","arguments":{"as":"Chief of Staff"}}}"#;
        assert!(
            matches!(route(spaced, &group(), "chief-of-staff"), Route::Call { who, .. } if who == "chief-of-staff")
        );
    }

    #[test]
    fn a_call_with_no_agent_or_an_unknown_one_is_refused_with_the_names() {
        // a call with no name is the call of the token's own agent
        for body in [
            &br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"apps","arguments":{}}}"#[..],
            &br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"apps"}}"#[..],
        ] {
            assert!(
                matches!(route(body, &group(), "warren"), Route::Call { who, .. } if who == "warren")
            );
        }
        // a name that is not of the connection is refused, with the names
        for body in [
            &br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"apps","arguments":{"as":"gtm"}}}"#[..],
        ] {
            let Route::Refuse(v) = route(body, &group(), "chief-of-staff") else {
                panic!("refused")
            };
            assert_eq!(v["id"], 7);
            assert_eq!(v["result"]["isError"], true);
            let words = v["result"]["content"][0]["text"].as_str().unwrap();
            assert!(words.contains("`as`"), "{words}");
            assert!(
                words.contains("- chief-of-staff: Chief of Staff, a Grok bot\n- warren"),
                "{words}"
            );
        }
    }

    #[test]
    fn other_messages_go_on_as_they_are() {
        assert_eq!(
            route(
                br#"{"jsonrpc":"2.0","id":0,"method":"initialize"}"#,
                &group(),
                "chief-of-staff"
            ),
            Route::Pass
        );
        assert_eq!(
            route(
                br#"[{"jsonrpc":"2.0","id":1,"method":"tools/list"}]"#,
                &group(),
                "chief-of-staff"
            ),
            Route::Pass
        );
        // a call with no name, a moment after a wake: it is the woken agent's
        let no_name = br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"wait_for_work","arguments":{}}}"#;
        assert!(
            matches!(route(no_name, &group(), "chief-of-staff"), Route::Call { who, .. } if who == "chief-of-staff")
        );
        assert!(
            matches!(route_woken(no_name, &group(), Some("warren"), "chief-of-staff"), Route::Call { who, .. } if who == "warren")
        );
        // a name that the call gives wins over the wake
        let named = br#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"apps","arguments":{"as":"chief-of-staff"}}}"#;
        assert!(
            matches!(route_woken(named, &group(), Some("warren"), "chief-of-staff"), Route::Call { who, .. } if who == "chief-of-staff")
        );
        assert_eq!(route(b"not json", &group(), "chief-of-staff"), Route::Pass);
        assert_eq!(
            route(
                br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
                &group(),
                "chief-of-staff"
            ),
            Route::List
        );
    }

    #[test]
    fn each_tool_of_the_list_gets_the_argument_and_does_not_require_it() {
        let answer = br#"{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"apps","inputSchema":{"type":"object","properties":{}}},{"name":"ask","inputSchema":{"type":"object","properties":{"to":{"type":"string"}},"required":["to"]}},{"name":"bare"}]}}"#;
        let out: Value = serde_json::from_slice(&with_as(answer, &group()).unwrap()).unwrap();
        for tool in out["result"]["tools"].as_array().unwrap() {
            let p = &tool["inputSchema"]["properties"][AS];
            assert!(p.get("enum").is_none(), "{tool}");
            assert!(
                p["description"].as_str().unwrap().contains("- warren"),
                "{tool}"
            );
            let required = tool["inputSchema"]["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert!(!required.iter().any(|r| r == AS), "{tool}");
        }
        assert_eq!(
            out["result"]["tools"][1]["inputSchema"]["required"],
            json!(["to"])
        );
        assert!(with_as(br#"{"jsonrpc":"2.0","id":1,"result":{}}"#, &group()).is_none());
    }

    #[test]
    fn a_new_bot_joins_with_agents_and_with_no_other_tool() {
        let join = br#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"agents","arguments":{"as":"GTM"}}}"#;
        let Route::Join { name, body } = route(join, &group(), "chief-of-staff") else {
            panic!("a new name with agents joins")
        };
        assert_eq!(name, "gtm");
        let sent: Value = serde_json::from_slice(&body).unwrap();
        assert!(sent["params"]["arguments"].get(AS).is_none());
        let work = br#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"ask","arguments":{"as":"GTM","to":"x","text":"hi"}}}"#;
        let Route::Refuse(v) = route(work, &group(), "chief-of-staff") else {
            panic!("another tool does not make an agent")
        };
        let words = v["result"]["content"][0]["text"].as_str().unwrap();
        assert!(words.contains("call the tool `agents`"), "{words}");
    }

    #[test]
    fn the_list_of_tools_takes_a_name_that_is_not_on_it() {
        let list = br#"{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"agents","inputSchema":{"type":"object","properties":{}}}]}}"#;
        let out: Value = serde_json::from_slice(&with_as(list, &group()).unwrap()).unwrap();
        let a = &out["result"]["tools"][0]["inputSchema"]["properties"][AS];
        assert!(a.get("enum").is_none(), "{a}");
        assert!(a["description"]
            .as_str()
            .unwrap()
            .contains("joins with one call"));
    }
}
