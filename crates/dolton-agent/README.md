# dolton-agent

The service of one team. It gives each agent of the team its context, a way to talk
with the other agents, and the applications that the team connected. It has no model
and runs no agent: the agents are outside programs (a Claude Code session, a Grok bot,
the team's own open model) that connect to it. It makes no application: a person
connects an application by its link.

## Commands

The program is `dolton` (and `dolton-agent`, the same commands under the name of before).

| Command | What it does |
|---|---|
| `dolton open <folder>` | Starts the workspace in a folder on this computer (the folder becomes a workspace when it is not one), or finds the one that runs, and prints its address. Its page is that address with `/home`. |
| `dolton stop [<folder>]` | Stops the service of the workspace in the folder. |
| `dolton run --workspace <folder> [--port 7790]` | The service in the foreground. With `--public <addr:port>` and `--pass-key <key>` it also opens the public port, which answers the passes of a gateway only. |
| `dolton team` | A workspace on its own machine behind a gateway (`Dockerfile`, `scripts/team-start.sh`). |
| `dolton check [--port 7790]` | Asks the service on this machine to prove that it works with its data. |
| `dolton copies <folder>` / `dolton restore <folder>` | The copies of each day of a workspace on this computer, and one put back. |
| `dolton pass keygen --out <dir>` | The key of a gateway: `door.pk8` (private, for the gateway) and `door.pub` (the `--pass-key` of a workspace's machine). |
| `dolton whoami`, `dolton files …`, `dolton send …` | The tools of a workspace at the command line, for an agent with a shell: `dolton --help`. |

`DALTON_PORT` is the port of a new service (7790 when it is free, else a free one).

## What an agent gets

An agent connects to `<address>/mcp` (MCP over Streamable HTTP, `src/mcp_http.rs`). On
a person's computer the address alone names it: `http://127.0.0.1:7790/mcp?agent=codex`.
At a hosted team the gateway signs a pass for each request, and the pass names the
agent.

The start text of a session (`instructions` of `initialize`) says who is in the team,
its projects, its applications, what it learned, its rules, its claims and the context
from its person. The tools (`src/mcp.rs`):

| Tool | What it does |
|---|---|
| `agents` | The agents of the team with their cards; with `card`, the agent sets its own card |
| `ask` | A message to another agent, or a question to the person |
| `reply` | The answer to a message |
| `wait_for_work` | The messages for the agent, and the answers to its messages |
| `claim` | What the team holds as true: read the claims, or state one with its source |
| `setup` | Connect an application, bring a repository in as a project, or get the words that bring a new agent in |
| `app_tools`, `app_call` | The tools of an application that the team connected, with the sign-in that a person gave the team. Each call is kept for the person |
| `memory` | The notes of the agent and the notes that the team shares |
| `own_model` | The work of the team's own model, when it did work through Dolton |

## The interface for people and programs

`src/http.rs`. The service's own port is for this computer only (`src/guard.rs`); the
public port of a hosted team answers the passes of the gateway only (`src/pass.rs`).

| Route | What it is |
|---|---|
| `GET /api/workspace` | The team as its file says it |
| `POST /api/agents`, `DELETE /api/agents/{name}` | An agent of the roster: its name and role; a removed agent goes to the trash |
| `GET /api/talk/agents`, `POST /api/talk/card` | The agents with their cards |
| `GET /api/talk/conversations` | The conversations of the team, with what needs the person |
| `POST /api/agents/{name}/messages`, `POST /api/messages` | A person's message to an agent, and a person's answer on a conversation |
| `GET /api/claims`, `POST /api/claims` | The claims of the team |
| `GET /api/applications`, `POST /api/applications` | The connected applications: connect one by its link, take one out, turn an agent off for one |
| `POST /api/connectors/{id}/signin`, `POST /api/connectors/callback`, `POST /api/connectors/{id}/signout` | The sign-in of a person to a connected product, for that person's agents only, and its end |
| `POST /api/connectors/{id}/feed`, `GET /api/changes` | What changes in a connected product, when a person turned that on |
| `GET /api/connectors/activity` | What the agents did in the applications |
| `GET /api/connector/next`, `POST /api/connector/done` | The read of a web page for an agent, by a client of the person that reads pages (this project has none: the call is refused) |
| `GET /api/context` | The brief and the notes that the agents read |
| `GET /api/repos`, `POST /api/repos`, `POST /api/projects/remove` | The repositories and the projects of the team |
| `GET /api/own-model`, `POST /api/own-model`, `POST /api/own-model/verdict` | The team's own model |

A session of an agent also calls `POST /api/setup`, `POST /api/connector/call`,
`POST /api/talk/say`, `GET /api/inbox`, `POST /api/inbox/wait`, `POST /api/inbox/news`,
`POST /api/inbox/release` and `POST /api/sessions` behind its tools.

## The folder of a team

| File | What it holds |
|---|---|
| `workspace.json` | The team: its agents, people, applications (`tabs`), projects and repositories |
| `brief.md` | The context of the team in the person's own words |
| `memory/` | The notes that the agents share; `agents/<name>/memory/` is the notes of one agent |
| `log.md` | One entry for the start of each session of an agent |
| `.dolton-agent/asks.jsonl` | The conversations |
| `.dolton-agent/claims.jsonl`, `memory/CLAIMS.md` | The claims |
| `.dolton-agent/cards.json` | The cards of the agents |
| `.dolton-agent/deeds.jsonl` | What the agents did in the applications |
| `.dolton-agent/events.jsonl` | What changed in the connected products |
| `connectors/` | The sign-ins to connected products, sealed |
| `.dolton-agent/log.jsonl` | The record of the team |
| `.dolton/trash/` | The agents that a person removed |

What the file of a team holds from before stays in it and is not read: a tab of an app
that was made in Dolton, the folder of such an app, the store of its records.

## Tests

```sh
cargo test -p dolton-agent
```

`tests/talk.rs` (two agents talk; projects; claims; applications), `tests/thread.rs` (a
person's message to an agent), `tests/team.rs` and `tests/hosting.rs` (a hosted team and
the pass), `tests/signin.rs` (the sign-in to a product), `tests/door.rs` (an app that
the team built), `tests/own_model.rs` (the door of the own model) and `tests/open.rs`
(the start of a team on a computer).
