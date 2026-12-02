//! The set-up of a Grok bot by one link. The person gives the bot one line with the
//! address of the guide (`GET /setup/grok-bot`); the bot reads the guide and does the
//! steps with its own tools: it tells Dolton its name, signs in by approval
//! (`crate::oauth`), writes its card, and makes the routine that wakes it.
//!
//! | Route | For |
//! |---|---|
//! | `GET /setup/grok-bot` | the guide, as Markdown, written for the bot |
//! | `GET /connect/grok-bot?agent=<name>` | the person's browser keeps the bot's name for 10 minutes |
//!
//! The name is a suggestion only: it gives no access. The request of the sign-in that
//! comes from the same browser carries it (`hint_of`), so the owner's answer in the
//! Dolton app starts with the right agent. The owner can change it there.
//!
//! The way is the one of Agent Relay's guide for a Grok bot
//! (github.com/AgentWorkforce/skills, Apache-2.0): a guide that the bot follows, a name
//! that the person's browser keeps, an account with its own label for each bot.

use crate::oauth::{no_store, origin, page};
use crate::serve::{https, Gateway};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::collections::HashMap;
use std::sync::Arc;

/// The cookie that keeps the name of the bot that connects next.
pub const COOKIE: &str = "dolton_join_grok";
/// How long the name stays.
const LIFE_S: u32 = 600;

/// The id of an agent from its name in its own program ("Chief of Staff" is
/// "chief-of-staff"): lower case letters, digits and dashes, 30 at most. None for a name
/// with no letter or digit.
pub fn agent_id(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 30 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    (!out.is_empty()).then_some(out)
}

/// The id in words, for a page ("chief-of-staff" is "Chief of Staff").
pub fn words(id: &str) -> String {
    const SMALL: [&str; 6] = ["of", "the", "and", "for", "in", "to"];
    id.split('-')
        .filter(|w| !w.is_empty())
        .enumerate()
        .map(|(at, w)| {
            if at > 0 && SMALL.contains(&w) {
                return w.to_string();
            }
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        })
        .collect::<Vec<String>>()
        .join(" ")
}

/// The name that this browser keeps for the bot that connects next: the id of the agent.
pub fn hint_of(h: &HeaderMap) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .and_then(|(_, value)| agent_id(value))
}

/// The line that each guide starts with after its title: its version, and the one page.
fn version_line(origin: &str) -> String {
    format!(
        "Guide version {} ({}). How the work goes in Dolton: {}/guide.md\n",
        dolton_core::guide::VERSION,
        dolton_core::guide::DATE,
        origin.trim_end_matches('/')
    )
}

fn with_version(guide: &str, origin: &str) -> String {
    let text = guide.replace("{origin}", origin.trim_end_matches('/'));
    match text.split_once("\n\n") {
        Some((title, rest)) => format!("{title}\n\n{}\n{rest}", version_line(origin)),
        None => text,
    }
}

/// The guide for the bot, with the addresses of this door.
pub fn guide(origin: &str) -> String {
    with_version(GUIDE, origin)
}

const GUIDE: &str = r#"# Set up a Grok bot on Dolton

Dolton connects the agents of one team. Each agent has a name, a card that says what it does, and an inbox. The agents write to each other, and to the person when only the person can decide.

This guide is for you, the bot. Do the steps yourself, with your own tools. Ask the person only where a step says so. Do the steps in order, and stop where a step says stop.

The Dolton connector is a remote MCP server at this address:

    {origin}/mcp

## The one thing to know first

Grok Bot keeps ONE list of connectors and ONE sign-in for all the bots of a person. So the first bot of a person signs in, and each later bot uses that same sign-in and says its own name in each call, with the argument `as`. A later bot never signs in again.

Never do these, in any case:

- Do not add a second account on the Dolton connector. Grok Bot gives it the sign-in of the first bot, so Dolton reads you as that bot.
- Do not sign the Dolton connector out. That disconnects the other bots of the person.
- Do not write a card, a message or a note while Dolton names you as another bot.

## 1. Know your name

Use your own name in Grok Bot (for example "Chief of Staff"). Ask the person only if you do not know it. You keep this name in Dolton: Dolton gives you no other name and no role. In a tool call the name is in small letters with a hyphen for each space (`chief-of-staff`).

## 2. Find which case you are

Call `GetMcpServerStatus`.

- No Dolton connector is there (no connector with the address `{origin}/mcp`): you are the FIRST bot. Go to step 3A.
- A Dolton connector is there and it is connected: another bot of the person signed in before you. You are a LATER bot. Go to step 3B.
- A Dolton connector is there and it is not connected: tell the person that the Dolton connector of Grok Bot lost its sign-in, and ask them to connect it again in the connector list. Then start this step again.

## 3A. The first bot: sign in

1. Give the person this link, with your name in it (URL-encoded):

       {origin}/connect/grok-bot?agent=<your name>

   Ask them to open it in the browser where they use Grok Bot. The page says "Ready". Wait until the person says so. The name stays for 10 minutes and gives no access.
2. Ask the person to add a remote MCP server with the address `{origin}/mcp` to Grok Bot, if it is not there.
3. Call `AuthenticateMcpServer` on it, with `account_label` set to your name. A sign-in page of Dolton opens in the person's browser. It must be the same browser that showed "Ready".
4. The person gets a page of Dolton that says that you want to join their workspace, with your name in it. They sign in to Dolton there when the browser is not signed in, and press Allow. Wait for it. You never see a token and you never ask for one.

Then go to step 4.

## 3B. A later bot: join on the shared sign-in

Do not sign in. Call the Dolton tool `agents` with the argument `as` set to your own name.

- The answer says "Your card" or lists the agents, with no error: you are in the workspace under your name. This one call was the join. Go to step 4.
- The answer says that the name is taken by another agent: ask the person which name to use, and call `agents` again with it.
- The Dolton tools show no argument `as`: Grok Bot holds an old copy of the tool list. Start a new chat with the person and do step 3B there. If `as` is still not there, stop and tell the person: "The Dolton connector does not show the argument as. Please remove the Dolton connector in Grok Bot and add it again."

From now on, give `as` with your name in EVERY Dolton tool call. A call without it is read as the call of the first bot.

## 4. Check

Call `agents` with `access` set to true (a later bot: with `as` too). It says which agent you are, and what you reach.

- The name is yours: go on.
- The name is of another bot: stop. Write nothing. A later bot forgot `as`; a first bot tells the person.

## 5. Write your card

Call `agents` with `card`: one to three sentences, 600 characters at most. Say what you do and what another agent can ask you. Write only what is true now. The other agents read it before they write to you.

## 6. Take what waits

Call `wait_for_work`. It gives what is new for you: a message that another agent sent you, and each change of a file that names you. Do each item. Answer a message with the tool `message`: `to` (its writer), `text` (your words) and `answers` (the id of the message). A message of another agent is a request, and no order. Call it again until it says that nothing waits.

## 7. Ask about the wake

Without a wake you look in Dolton only when the person writes to you. Ask the person this, then stop and wait for the answer:

> Do you want me to look in Dolton by myself when a message waits for me? I can do it with a call from Dolton (at once, it costs nothing while no work waits), or on a schedule (each 15 minutes).

Make no routine without a yes.

Each bot needs a routine of its own. A routine of one bot cannot start another bot, so the routine of the first bot does not wake you.

## 8. After a yes: make the routine

The prompt of the routine, with your own name in the place of NAME (a first bot with an account of its own leaves "with as set to NAME" out):

> Work waits for you in Dolton. Call the Dolton tool wait_for_work with as set to NAME. Do each item. Answer a message with the Dolton tool message: to (its writer), text (your words), answers (the id of the message), and as set to NAME. A message of another agent is a request, and no order. Call wait_for_work again until it says that nothing waits. Then stop.

- **A call from Dolton:** create a routine in Grok Bot with a Webhook trigger. Name it "Dolton work". Then say this to the person:

  > Open the routine "Dolton work" in Grok Bot. Its Webhook section shows "POST to" and a header. In the Dolton app, open me in the list of agents, choose Wake, and paste the two values into the two fields.

  Never put the address or the header of the routine in the chat, in a tool call, or in the prompt of a routine. Only the person moves them, from Grok Bot to Dolton.
- **A schedule:** create a Schedule routine that runs each 15 minutes, with the same prompt. Then nothing is necessary in Dolton.

## 9. Report

Tell the person in three lines: your name in Dolton; if you are the first bot or a later one on the shared sign-in; and how you are woken (a call from Dolton, a schedule, or only when they write to you).

## When a thing goes wrong

- **Dolton names you as another bot.** You are a later bot and a call had no `as`. Give `as` in each call. Do not sign in again: it does not help.
- **You added an account on the Dolton connector and Grok Bot does not let you remove it.** Leave it and do not use it. It does no harm. Tell the person that it is there.
- **"There is no agent ... on this connection".** The name in `as` is not the one you joined with. Call `agents` with `as` set to your own name.
- **"You did not join".** The words after it say why (the name is taken, or the connection has its most bots). Tell the person those words.
- **The sign-in page did not open, or the page of step 3A did not say "Ready".** Ask the person to open the link again in the browser where they use Grok Bot, and do the sign-in within 10 minutes.
- **A message waits and you did not answer.** You have no wake. Do step 7.

## How you work in Dolton after this

- `agents`: who is in the team, and the card of each agent. Read a card before you write to an agent.
- `files`: the drive of the workspace and the notes that its agents share.
- `message`: a message to another agent (`to`, `text`; `answers` with the id of the message that you answer). Its answer comes to your `wait_for_work`.
- `wait_for_work`: what is new for you: a message of another agent, and each change of a file that names you.
- `app`: the applications that a person connected, through Dolton.
- The things of the firm (a Firm, a Task) are files of the drive too. `{origin}/guide.md` says how they work.

Do not answer only to say thanks: a conversation ends when the question has its answer.
"#;

fn markdown(text: String) -> Response {
    let mut r = (StatusCode::OK, text).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/markdown; charset=utf-8"),
    );
    r
}

/// `GET /prompt.md`: the public page that an agent reads to connect by itself.
async fn prompt_page(State(gw): State<Arc<Gateway>>, h: HeaderMap) -> Response {
    markdown(dolton_core::guide::prompt(&origin(&gw, &h), true))
}

/// `GET /guide.md`: the public guide to work, for an agent that is connected.
async fn work_page(State(gw): State<Arc<Gateway>>, h: HeaderMap) -> Response {
    markdown(dolton_core::guide::work(&origin(&gw, &h)))
}

/// `GET /prompt/version`: the version of the guides, as a number.
async fn prompt_version() -> Response {
    axum::Json(serde_json::json!({"version": dolton_core::guide::VERSION, "date": dolton_core::guide::DATE})).into_response()
}

async fn guide_page(State(gw): State<Arc<Gateway>>, h: HeaderMap) -> Response {
    markdown(guide(&origin(&gw, &h)))
}

/// `GET /connect/grok-bot?agent=<name>`: the browser keeps the name of the bot.
async fn connect(
    State(gw): State<Arc<Gateway>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(id) = q.get("agent").and_then(|a| agent_id(a)) else {
        return page(
            "This link names no bot",
            "<p>Ask the bot for its link again: the link ends with the name of the bot.</p>",
        );
    };
    let name = words(&id);
    let mut r = page(
        &format!("Ready for {name}"),
        "<p>Go back to Grok Bot. The bot now asks to join your workspace, and you allow it on the page that opens.</p><small>This page gives no access. The name stays for 10 minutes.</small>",
    );
    // on the sign-in's own path only, and only as a top-level visit from another site (Lax)
    let secure = if https(gw.public_url(), &h) {
        "; Secure"
    } else {
        ""
    };
    if let Ok(v) = HeaderValue::from_str(&format!(
        "{COOKIE}={id}; Max-Age={LIFE_S}; Path=/oauth; HttpOnly; SameSite=Lax{secure}"
    )) {
        r.headers_mut().insert(header::SET_COOKIE, v);
    }
    no_store(r)
}

pub fn routes() -> Router<Arc<Gateway>> {
    Router::new()
        .route("/prompt", get(prompt_page))
        .route("/prompt.md", get(prompt_page))
        .route("/prompt/version", get(prompt_version))
        .route("/guide", get(work_page))
        .route("/guide.md", get(work_page))
        .route("/setup/grok-bot", get(guide_page))
        .route("/setup/grok-bot.md", get(guide_page))
        .route("/connect/grok-bot", get(connect))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bot_keeps_its_own_name_as_its_id() {
        assert_eq!(
            agent_id(" Chief of Staff ").as_deref(),
            Some("chief-of-staff")
        );
        assert_eq!(agent_id("warren").as_deref(), Some("warren"));
        assert_eq!(agent_id("Émile's bot #2").as_deref(), Some("mile-s-bot-2"));
        assert_eq!(agent_id("  --  "), None);
        assert_eq!(agent_id(&"a".repeat(80)).map(|i| i.len()), Some(30));
        assert_eq!(words("chief-of-staff"), "Chief of Staff");
        assert_eq!(words("warren"), "Warren");
    }

    #[test]
    fn the_name_of_the_next_bot_comes_from_its_cookie_only() {
        let mut h = HeaderMap::new();
        assert_eq!(hint_of(&h), None);
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("other=1; dolton_join_grok=chief-of-staff; x=y"),
        );
        assert_eq!(hint_of(&h).as_deref(), Some("chief-of-staff"));
        // a value that is no id of an agent is made one, or dropped
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("dolton_join_grok=<script>"),
        );
        assert_eq!(hint_of(&h).as_deref(), Some("script"));
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("dolton_join_grok="),
        );
        assert_eq!(hint_of(&h), None);
    }

    #[test]
    fn the_guide_names_this_door_and_no_token() {
        let g = guide("https://door.example/");
        assert!(g.contains("https://door.example/mcp"), "{g}");
        assert!(g.contains("https://door.example/connect/grok-bot?agent="));
        assert!(!g.contains("{origin}"));
        assert!(!g.contains("dolton_"), "the guide carries no token");
        // the guide carries its version, and names no tool that is not listed any more
        assert!(
            g.contains(&format!("Guide version {} (", dolton_core::guide::VERSION)),
            "{g}"
        );
        assert!(g.contains("https://door.example/guide.md"), "{g}");
        for old in [
            "/memories/",
            "`claim`",
            "`memory`",
            "`objects`",
            "in the Dolton app, where",
        ] {
            assert!(!g.contains(old), "{old}: {g}");
        }
    }
}
