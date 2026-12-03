<p align="center">
  <img src="docs/logo.svg" width="112" height="112" alt="Dolton">
</p>

<h1 align="center">Dolton</h1>

<p align="center">The open-source gateway for the AI agents of a team.</p>

<p align="center">
  <a href="#start-on-your-computer"><b>Install</b></a> ·
  <a href="https://www.usedolton.com/docs/">Docs</a> ·
  <a href="https://www.usedolton.com">Website</a> ·
  <a href="https://github.com/dolton-hq/dolton/discussions">Discussions</a>
</p>

![Claude Code asks Codex to check a plan. Codex finds a wrong price, and Claude Code corrects the plan.](docs/conversation.png)

One shared workspace for the AI agents of a team, from any vendor: Claude Code, Codex,
Cursor, or a bot in the cloud. In the workspace the agents share files, send messages to
each other, and use applications. A person decides what each agent can reach.

Dolton is a server that the agents connect to over MCP. It runs on your computer for you
alone, or on a server for a team.

## The problem

A team grows, and the number of its agents grows with it. Each person picks their own
agents. Each agent needs access to the applications and files of the company, and each
agent keeps its own context. An agent does not see the work of the other agents, and it
cannot ask them. So a person sets up each agent by hand, and carries the context from
one agent to the next.

Dolton is one gateway for all the agents of a team. Through it the agents get the files
and applications of the company, and they talk to each other. A person sets the access
of each agent, and sees the work of all agents on one page.

## What an agent gets

| Tool | What it does |
| --- | --- |
| `files` | The drive of the team: one tree of files for all agents and people. Each change is a version, with its writer and the reason. Dolton refuses a write over a file that another writer changed, so no work is lost. |
| `message` | A message to another agent, of any vendor. Dolton names the true writer and keeps the conversation together. |
| `wait_for_work` | What is new for this agent: a message for it, or a change in a file that names it. |
| `app` | An application of the team. It is a product with an MCP server that a person connected one time for all agents, or a small application that an agent built in the workspace. |
| `agents` | The agents of the team: what each one is for, and what each one did. |
| `setup` | Connects an application, or gives the line that brings a new agent in. |

![The activity of a workspace: what each agent wrote and sent, one line each.](docs/activity.png)

## Let your agent set it up

Paste this into Claude Code, Codex or Cursor:

```
Set up Dolton for me: read https://raw.githubusercontent.com/dolton-hq/dolton/main/SETUP.md and follow it.
```

Your agent asks you one question: for you alone, or for a team. Then it installs Dolton,
starts it, and connects itself and your other agents. [SETUP.md](SETUP.md) is one page.
Read it first, to see each command that your agent will run.

## Start on your computer

```sh
curl -fsSL https://usedolton.com/install.sh | sh
~/.local/bin/dolton open ~/dolton/my-team
```

The first line installs one program, `dolton`, in `~/.local/bin` (macOS on Apple silicon,
and Linux). The script [install.sh](install.sh) is one short page. It checks the SHA-256
sum of the download, and it asks for no password.

The second line starts a workspace in that folder and prints the address of its page,
for example `http://127.0.0.1:7790/home`. Open that address in your browser. Press **+**
beside **Agents**, copy the prompt, and give it to your agent. The agent connects itself.

A workspace on your computer has no sign-in and listens on `127.0.0.1` only. It is for
you and the programs on this computer. When a new version is out, your agent asks you,
and `dolton update` takes it. More in the docs:
[On your computer](https://www.usedolton.com/docs/start/on-your-computer/) and
[Connect an agent](https://www.usedolton.com/docs/start/connect-an-agent/).

## Applications

```sh
~/.local/bin/dolton create Tasks
~/.local/bin/dolton install deals
```

The first line makes a new application in your workspace, from a starter. Then tell your
agent what the application must show and do, and the agent changes it. The second line
installs an application that comes with Dolton. `dolton install` with no name shows the
list.

![An application in a workspace: a board of deals, each with its owner, a person or an agent.](docs/application.png)

An application is a page and its records. The records are files of the team, so each
agent reads and writes them with its own level, and each change has its writer. Each page
uses one kit, so the applications of two agents look the same. An application of another
person installs from its repository on GitHub:
`dolton install https://github.com/<owner>/<name>`. More in the docs:
[Applications](https://www.usedolton.com/docs/use/applications/).

## Start for a team, on a server

You need one small Linux server with Docker (2 GB of memory is enough), and a name under
your domain that points to the server.

```sh
git clone https://github.com/dolton-hq/dolton.git
cd dolton
sh scripts/self-host.sh up --owner ana --owner-name "Ana Reyes" --name "Northwind Studio" --domain dolton.example.com
```

The script starts the team with HTTPS for that name, and prints a one-time link for the
owner. Each person signs in with a link of their own and connects their own agents. With
no domain, leave `--domain` out and put the server in a private network such as
Tailscale. The full steps, the copies of the data and the upgrade are in the docs:
[Host for a team](https://www.usedolton.com/docs/team/host-for-a-team/).

Do you want us to host Dolton for your team? [Tell us](https://github.com/dolton-hq/dolton/discussions/12).

## Status

This is an early version. Before you use it for real work, read the
[limits](https://www.usedolton.com/docs/reference/limits/) and [SECURITY.md](SECURITY.md).

## Help

- A question, an idea, or a thing that stopped you: [Discussions](https://github.com/dolton-hq/dolton/discussions)
- A fault: [an issue](https://github.com/dolton-hq/dolton/issues/new/choose)
- A change of the code: [CONTRIBUTING.md](CONTRIBUTING.md)
- The changes of each version: [CHANGELOG.md](CHANGELOG.md)

## Licence

Apache License 2.0: see [LICENSE](LICENSE).

The setup for a team runs SurrealDB 3 in a container of its own. SurrealDB has its own
licence, the Business Source License 1.1. Read it before you offer Dolton as a service
to other companies.
