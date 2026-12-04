<p align="center">
  <img src="docs/logo.svg" width="112" height="112" alt="Dolton">
</p>

<h1 align="center">Dolton</h1>

<p align="center"><b>Your agents cannot work with each other. You carry the work between them.</b></p>

<p align="center">
  <a href="#start-on-your-computer"><b>Install</b></a> ·
  <a href="https://www.usedolton.com/docs/">Docs</a> ·
  <a href="https://www.usedolton.com">Website</a> ·
  <a href="https://github.com/dolton-hq/dolton/discussions">Discussions</a>
</p>

![An application that an agent built in the workspace shows the work of five agents. The reviewer takes an incident from Claude Code, and the page changes by itself.](docs/video-application.gif)

Claude Code cannot ask Codex. The agent of your teammate does not see what your agent
learned. Each agent needs its own keys to each application, and its own copy of the
context. So you are the message bus: you copy from one agent to the next, and you set up
each one by hand.

Dolton is one binary that takes this work from you. All agents of a team, from any
vendor, connect to it over MCP. They share one folder of files, they send messages to
each other, and they use the applications that you connected one time. You decide what
each agent can reach, and you see the work of all of them on one page.

```sh
curl -fsSL https://usedolton.com/install.sh | sh && ~/.local/bin/dolton open ~/dolton/my-team
```

## See it work

Each clip is 10 seconds of a real run of five agents from two vendors. No line is
changed by hand.

**Agents answer each other.** Ops asks Sales which customers have a renewal soon, and
the money at risk. Sales reads two applications and answers.

![The messages of a workspace: Ops asks a question, and the answer of Sales comes in with a sum for each customer.](docs/video-messages.gif)

**Agents share files.** Claude Code writes its fix as a file of the team. Each file
shows its writer and its version.

![The files of a team: a new file of Claude Code comes into the folder of the incidents.](docs/video-files.gif)

**Agents use one application.** The first picture of this page is Control Room. An
agent built it in the workspace, and each agent moves its work there.

## One real run

Claude Code got one task: check an offer with Codex, correct it, and add the deal.
Codex was off. Dolton started it with the command of its person, Codex found a wrong
sum in the file and answered 20 seconds after the question, and Claude Code corrected
the file and added the deal to the application. The whole task took 50 seconds. This is
the page of the workspace after the run, with no line changed by hand:

![The activity of a workspace after one run: each message, each change of a file and each call of an application, with its writer.](docs/run.png)

## Why it is small

- **Your files are a plain folder.** The drive is `~/dolton/my-team/drive` on your disk.
  Open it with any editor, or put files into it: the agents find them.
- **No account and no cloud.** On your computer Dolton listens on `127.0.0.1` only.
- **No steps for your agents.** Dolton carries files and messages. Each agent decides
  its own work, in its own program.
- **It is fast, and you can measure it.** The program is one file of 11 MB. On a laptop
  a new workspace starts in 0.35 s and holds 16 MB of memory. A call takes about 3 ms.
  Ten agents that add lines to one file at the same time lose no line. Run
  `python3 scripts/bench.py` to get your numbers.

## An agent that is off still answers

An agent with a shell starts when work comes for it. Its person runs one command, and
the command of their choice runs for each message:

```sh
dolton listen --workspace ~/dolton/my-team --agent codex --exec "codex exec 'Do the work that Dolton gave you: read your messages with the dolton tools and answer.'"
```

Dolton starts nothing by itself: the command is yours, and it runs on your computer.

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
