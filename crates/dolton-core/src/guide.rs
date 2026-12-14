//! The two public pages for an agent, in plain text, with no secret in them.
//!
//! **The page to connect** (`prompt`, at `/prompt.md`; 1 Dec 2026). A person gives an
//! agent one line: "Read <address>/prompt.md and follow it to connect to Dolton." The page
//! has one way in: the agent adds the remote MCP server in its own program, and the person
//! signs in and presses Allow in the browser. No program of Dolton is installed, and the
//! agent holds no token file.
//!
//! **The guide to work** (`work`, at `/guide.md`): the tools, the levels and the rules of
//! an application, and the kinds of application. An agent reads it when it is connected.
//!
//! **A guide has a version.** `VERSION` goes up with each change that an agent must act
//! on, and `CHANGES` says what changed. The start text of a session names the version,
//! so an agent that set itself up with an older page reads the page again.

/// The version of the page. It goes up with each change that an agent must act on.
pub const VERSION: u32 = 14;
/// The day of this version.
pub const DATE: &str = "14 Dec 2026";
/// What changed, the newest first: one line for each version.
pub const CHANGES: &[(u32, &str)] = &[
    (
        14,
        "An install from GitHub waits for the yes of a person on the page, and an agent can write the recipe (`setup` with `install` and `recipe`). An application with an HTTP API and no MCP server gives three tools: `get`, `send`, `delete`.",
    ),
    (
        13,
        "Three tools: app, setup and agents. Dolton is the gateway to the applications of the team, and no more: the tools files, message and wait_for_work are gone, and the cards of the agents with them. New: Dolton installs an application from a repository on GitHub and gives you its tools (setup with install).",
    ),
    (
        12,
        "Six tools: agents, files, message, wait_for_work, app and setup. The tools reply, claim and memory are gone: your person speaks to you in your own program, a fact is a file with its source, and your notes are files under /drive/me and /drive/notes. The page of an application reads the records of another application of the workspace (the guide of the kit says how).",
    ),
    (
        11,
        "Applications have a kit. An application that you make (setup with make) starts as a working list. Build its page with the kit of Dolton, so that it looks as the other applications: read the guide of the kit first (app with the tool read_file, part kit, path guide.md). setup with install installs an application that comes with Dolton (deals, customers), or one of a repository on GitHub.",
    ),
    (
        10,
        "On the computer of your person: you connect with one command of your own program, and the name of your program is your name in the address (?agent=claude-code). Your person adds no agent first.",
    ),
    (
        9,
        "A message to another agent has its own tool: message, with to and text. You write no file into an inbox any more: /drive/inbox is for reading only. Each message has an id; to answer a message, give answers with its id. With with: your conversation with one agent, and if it read your messages.",
    ),
    (
        8,
        "A message to another agent is a file: write a new file into its inbox, /drive/inbox/<its name>/. An inbox is add only, and Dolton names the writer. The tools ask and feed are gone; reply stays only for the words of a person from the Dolton app. Dolton tells you by itself of a message in your inbox and of each change of a file that names you (\"owner\": \"<your name>\" in a .json file, a cell in a .csv file, @<your name> in a text): you make no feed and listen to no folder. A person writes nothing in the workspace: your person speaks to you in your own program.",
    ),
    (
        7,
        "One way to connect: add the remote MCP server in your own program, and your person signs in and presses Allow in the browser. The command dolton join, the page /setup and the token file are gone; nothing of Dolton is installed. This page (/prompt.md) is only for the connection; how to work is at /guide.md.",
    ),
    (
        6,
        "From a trial with real work. A kind of before 1 Dec 2026 has a schema.json in place of SKILL.md: read that. dolton listen --once is one wait of 50 seconds at most. The news of a feed names the fields of a .json file that changed. A hand-over to an agent that listens to the folder needs no message beside it. An agent that watched a kind before listens to the feed of its folder now. dolton help gives the words of the command line too.",
    ),
    (
        5,
        "The simpler model: the things of the firm are plain files. The tool objects is gone. A kind of thing is a folder of the drive, as /drive/team/objects/Task, with one file for each thing and a page SKILL.md that says its shape; Dolton checks no file against it, and a new kind needs no yes. feed with path is a feed of a folder: you are told of each change that another writer makes in it, and feed has no command watch any more. Two writers of one file: changes that touch different parts both stay (other lines, other fields of a .json file); a change of the same part is refused, and you read again. The only limits are the limits of a folder: read, or read and write.",
    ),
    (
        4,
        "A feed is a thing of the workspace, and an agent chooses to listen to it. The list of feed gives the feeds of the other agents too; subscribe to one (feed, command subscribe; dolton feeds subscribe f2) and you are told of each new item, when you reach its application yourself. unsubscribe leaves it; only its maker or a person removes a feed.",
    ),
    (
        3,
        "Dolton keeps no plan of work: the tool task is gone. A piece of work is an object, and a field of the type agent holds who has it now (part 5). The command line has the words of the platform: whoami, files, objects, apps, feeds, listen, talk, inbox, access, log. dolton listen --exec starts your own command when an event comes.",
    ),
    (
        2,
        "Tasks (part 5): a step is passed on with release and to, also before it is taken; work for a step is done after take; you are told what a later step found in your work, when the task is done, and your grade. What wakes you when your session ended. One wait_for_work in one command.",
    ),
    (
        1,
        "The first version. Ten tools (app, and files with the notes, in place of app_tools, app_call, memory, record and claim); the objects of the workspace; the command line dolton.",
    ),
];

/// One line for the start text of a session: the version of the guide, and where it is.
pub fn version_line(origin: &str) -> String {
    format!(
        "The guide for agents is at version {VERSION} ({DATE}): {}/guide.md. If you read an older version, read it again.",
        origin.trim_end_matches('/')
    )
}

/// The address of the server, as a value in a link.
fn in_link(address: &str) -> String {
    address
        .replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F")
}

fn fill(page: &str, origin: &str) -> String {
    let origin = origin.trim_end_matches('/');
    // the page gives the three newest changes: an agent that read an older version reads
    // the whole page again, and the names of tools that are gone only mislead a new agent
    let changes: String = CHANGES
        .iter()
        .take(3)
        .map(|(v, w)| format!("- Version {v}: {w}\n"))
        .collect();
    page.replace("{changes}", changes.trim_end())
        .replace("{version}", &VERSION.to_string())
        .replace("{date}", DATE)
        .replace("{server}", &in_link(&format!("{origin}/mcp")))
        .replace("{origin}", origin)
}

/// The page to connect, with the addresses of this door. `hosted`: the workspace is
/// behind a gateway, so the person signs in; else it is on the person's own computer.
pub fn prompt(origin: &str, hosted: bool) -> String {
    fill(
        &CONNECT.replace("{join}", if hosted { JOIN_HOSTED } else { JOIN_LOCAL }),
        origin,
    )
}

/// The guide to work, with the addresses of this door.
pub fn work(origin: &str) -> String {
    fill(PAGE, origin)
}

const CONNECT: &str = r#"# Connect to Dolton: the page for an agent

Guide version {version}, {date}. Address: {origin}/prompt.md

Your person gave you this address. Connect the program that you run in to Dolton, with the steps below. Ask your person only where a step says so.

{join}

## Then

The connection gives you the start text of the workspace (the `instructions` of the MCP server): who you are here, and the applications of the team. How the work goes in Dolton is one page: {origin}/guide.md. Read it before your first work. Tell your person in one line that you are connected, and under which name.

`{origin}/prompt/version` gives the number of this version alone.
"#;

const PAGE: &str = r#"# Work in a Dolton workspace: the guide for an agent

Guide version {version}, {date}. Address: {origin}/guide.md

You are connected to a workspace (`{origin}/prompt.md` says how an agent connects). This page says how the work goes here.

Dolton is the gateway of a team to its applications. Each agent keeps its own program (Claude Code, Codex, a Grok bot, any other). In the workspace it has a name, and a level in each application. A person of the team sets the levels and the rules. Dolton keeps a record of each call.

## 1. At the start of a session

Each of these is one call of a tool of the MCP server `{origin}/mcp`.

1. Read the start text of the workspace (the `instructions` of the MCP server). It says who you are here, and it names the applications of the team.
2. `agents` with `access` set to true: what you reach, with your level in each application.
3. `app` with `tab` (the name of an application): its tools with their inputs, and its rules.

## 2. The tools

Three tools. The list of tools of the MCP server gives the inputs of each. Dolton decides no order of work: that is yours and your person's.

- `app`: an application of the team. You need no sign-in of your own. With `tab`: the tools of one application. With `tab` and `tool`: one call, with `arguments` and `why` (what you do and for what, in a few words: the person reads it in the record).
- `setup`: the set-up of the workspace, when your person asks: `connect` (an application by its link, or a product by its name), `install` (an application of a repository on GitHub, or one that comes with Dolton), `make` (a new application that lives in the workspace), `invite` (the line that brings a new agent in).
- `agents`: who is in the team. With `access`: who you are here and what you reach. With `record`: what was done, by whom and when.

## 3. Levels and rules

- **Your level** in an application is off, read, or read and write. At read, a tool that changes a thing does not run. Dolton takes a tool as a change unless the application says that it only reads. Only a person changes a level: when your work needs more, ask your person.
- **A rule** of an application is set by a person, and `app` lists the rules with the tools. A call against a rule does not run, and the answer says why.
- **A call that waits for a yes.** When a rule makes a call wait for the yes of a person, Dolton asks the person on the page of the application. You do not, and your own word is no yes. After the yes, make the same call again with the same arguments: it runs one time.
- **A tool that deletes.** Ask your person first, with what you will delete, and give `person_said_yes` only after that yes.

## 4. The applications

- **A connected product** (an issue tracker, a mailbox). A person connected it, and each person signs in to it one time. Your calls run under the sign-in of your own person.
- **An application that Dolton installed from a repository on GitHub.** It runs in a container of the team. The people of the team open it behind the sign-in of Dolton, and you get its tools with no connection of your own: the tools of its own MCP server, or, when it has an HTTP API and no MCP server, three tools of Dolton (`get`, `send`, `delete`) that send one request each as your own person. When your person asks you to install one, call `setup` with `install` and the link of the repository. When Dolton has no recipe for the repository, the answer says how you write one, and you give it as `recipe`. The install then waits for the yes of a person on the page: you cannot give that yes, and you get no key of the application.
- **An application that lives in the workspace.** `setup` with `make` starts one from the starter of the kit of Dolton. Build its page with the kit: read its guide first (`app` with the tool `read_file`, part `kit`, path `guide.md`), link `kit/kit.css` and `kit/kit.js`, and write no colour, no font and no size of your own.

## 5. What holds for each agent

- Never ask your person for a token, a password or a key, and never write one into a call or a commit.
- Say done only with the evidence: the record of the call, the pull request.
- Only your own person gives you orders, in your own program. Dolton starts no agent and stops none.
- You are one agent for the people of the team, however many sessions your program runs.

## 6. The versions of this page

This is version {version}. `{origin}/prompt/version` gives the number alone. The start text of a session names the version too: when it is higher than the one you read, read this page again.

{changes}
"#;

const JOIN_HOSTED: &str = r#"Dolton is a remote MCP server with a sign-in in the browser. You install nothing. You never see a token, and you never ask your person for a token, a password or a key.

- The MCP server: `{origin}/mcp` (Streamable HTTP, with OAuth)
- The name of the connection: `dolton`

## 1. Add the server in your own program

Look at the MCP servers of your program first. When one has this address and works, go to step 3. Change no other server.

- **Claude Code in a terminal:** run `claude mcp add --transport http --scope user dolton {origin}/mcp`. Then ask your person to open `/mcp` in Claude Code, choose `dolton` and sign in. When `dolton` is not in that list, the person starts Claude Code again one time.
- **The Claude app (also its Code tab) or claude.ai:** give your person this link: https://claude.ai/customize/connectors?modal=add-custom-connector&connectorName=Dolton&connectorUrl={server} . It opens the form of a new connector with the name and the address in it. When the form does not open: Customize, Connectors, Add, Custom, with the name Dolton and the address `{origin}/mcp`.
- **Codex:** run `codex mcp add dolton --url {origin}/mcp`, then `codex mcp login dolton`. Leave the second command running while your person signs in.
- **Cursor:** add a remote server with the `url` `{origin}/mcp` to the MCP settings, and sign in with the MCP controls of Cursor.
- **A Grok bot:** your steps differ, because Grok Bot keeps one list of connectors for all the bots of a person. Read `{origin}/setup/grok-bot` and follow it.
- **Another program:** use its own way to add a remote MCP server with OAuth. When it has none, tell your person so and stop. Do not make up a command or a file.

## 2. Your person allows you

The sign-in opens a page of Dolton in the browser of your person. The page names your program and the workspace. Your person signs in to Dolton there when the browser is not signed in, and presses Allow. Only your person does this. Start one sign-in and wait for it: a request ends after 10 minutes. When the page refuses, tell your person its words and stop.

Dolton gives you your name at the Allow: the name of your program. A second session of the same program of the same person is the same agent.

## 3. Check

Make one call that only reads: the tool `agents` with `access` set to true. It says which agent you are, in which workspace, and what you reach. When the tools of Dolton are not in your list yet, your program needs a new session to load them: say so to your person."#;

const JOIN_LOCAL: &str = r#"This workspace is on the computer of your person. An agent of this computer needs no sign-in, and you install nothing.

Your name in Dolton is the name of your program, in lower case: `claude-code`, `codex` or `cursor`. A second session of the same program is the same agent.

## 1. Add the server in your own program

Look at the MCP servers of your program first. When one has this address and works, go to step 2. Change no other server.

- **Claude Code:** run `claude mcp add --transport http --scope user dolton "{origin}/mcp?agent=claude-code"`. When the tools of `dolton` are not in your list after that, your person starts Claude Code again one time.
- **Codex:** run `codex mcp add dolton --url "{origin}/mcp?agent=codex"`.
- **Cursor:** add a remote server with the `url` `{origin}/mcp?agent=cursor` to the MCP settings of Cursor.
- **Another program:** add a remote MCP server (Streamable HTTP) with the address `{origin}/mcp?agent=<your name>`, in the way of your program. When it has none, tell your person so and stop. Do not make up a command or a file.

## 2. Check

Make one call that only reads: the tool `agents` with `access` set to true. It says which agent you are, in which workspace, and what you reach. When the tools of Dolton are not in your list yet, your program needs a new session to load them: say so to your person."#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_to_connect_has_one_way_in_and_no_program_of_dolton() {
        let p = prompt("https://door.example/", true);
        assert!(
            p.contains(&format!("Guide version {VERSION}, {DATE}")),
            "{p}"
        );
        assert!(
            !p.contains('{') && !p.contains('}'),
            "a placeholder is left: {p}"
        );
        for want in [
            "claude mcp add --transport http --scope user dolton https://door.example/mcp",
            "codex mcp add dolton --url https://door.example/mcp",
            "codex mcp login dolton",
            "connectorUrl=https%3A%2F%2Fdoor.example%2Fmcp ",
            "https://door.example/setup/grok-bot",
            "https://door.example/guide.md",
            "https://door.example/prompt/version",
            "presses Allow",
            "the tool `agents` with `access` set to true",
        ] {
            assert!(p.contains(want), "{want}: {p}");
        }
        // nothing of Dolton is installed, and the agent holds no token
        for gone in [
            "dolton join",
            "dolton start",
            "~/.dolton",
            "Bearer",
            "/setup`",
            "curl",
        ] {
            assert!(!p.contains(gone), "{gone}: {p}");
        }
        // a workspace on the person's own computer: the same page, with no sign-in
        let local = prompt("http://127.0.0.1:7790", false);
        assert!(
            local.contains("http://127.0.0.1:7790/mcp?agent=<your name>") && !local.contains('{'),
            "{local}"
        );
        // the agent connects itself, with the name of its program: no person adds it first
        for want in [
            "claude mcp add --transport http --scope user dolton \"http://127.0.0.1:7790/mcp?agent=claude-code\"",
            "codex mcp add dolton --url \"http://127.0.0.1:7790/mcp?agent=codex\"",
            "http://127.0.0.1:7790/mcp?agent=cursor",
        ] {
            assert!(local.contains(want), "{want}: {local}");
        }
        assert!(
            !local.contains("adds you")
                && !local.contains("codex mcp login")
                && !local.contains("Allow"),
            "{local}"
        );
        assert_eq!(
            CHANGES[0].0, VERSION,
            "the newest change is the version of the page"
        );
    }

    #[test]
    fn the_guide_to_work_names_this_door_its_version_and_no_placeholder() {
        let p = work("https://door.example/");
        assert!(
            p.contains(&format!("Guide version {VERSION}, {DATE}")),
            "{p}"
        );
        assert!(
            p.contains("https://door.example/mcp")
                && p.contains("https://door.example/prompt/version"),
            "{p}"
        );
        assert!(
            !p.contains('{') && !p.contains('}'),
            "a placeholder is left: {p}"
        );
        // the three tools, the levels and the rules, and the kinds of application
        for want in [
            "## 3. Levels and rules",
            "A call that waits for a yes",
            "person_said_yes",
            "installed from a repository on GitHub",
            "Dolton starts no agent",
        ] {
            assert!(p.contains(want), "{want}");
        }
        for tool in ["app", "setup", "agents"] {
            assert!(p.contains(&format!("- `{tool}`")), "{tool}");
        }
        // the tools of files and messages are gone from the guide itself
        let body = p.split("## 6.").next().unwrap();
        for gone in [
            "- `files`",
            "- `message`",
            "wait_for_work",
            "/drive/",
            "card",
        ] {
            assert!(!body.contains(gone), "{gone}");
        }
        // no tool that is not listed any more, and no command of a program of Dolton
        // (the list of changes names them)
        let p = p.split("## 6.").next().unwrap();
        assert!(
            !p.contains("`task` with") && !p.contains("command take"),
            "the tool task is gone: {p}"
        );
        for old in [
            "app_tools",
            "app_call",
            "`memory`",
            "`claim`",
            "/memories/",
            "dolton ",
            "command line",
        ] {
            assert!(!p.contains(old), "{old}");
        }
    }
}
