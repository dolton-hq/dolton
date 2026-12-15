<p align="center">
  <img src="docs/logo.svg" width="112" height="112" alt="Dolton">
</p>

<h1 align="center">Dolton</h1>

<p align="center"><b>Teams are AI-native. Their software is not.</b></p>

<p align="center">
  <a href="#start-on-your-computer"><b>Install</b></a> ·
  <a href="https://www.usedolton.com/docs/">Docs</a> ·
  <a href="https://www.usedolton.com">Website</a> ·
  <a href="https://github.com/dolton-hq/dolton/discussions">Discussions</a>
</p>

Give Dolton the link of an open-source application on GitHub. Your team gets the
application behind one sign-in, and each of your agents gets its tools, with the access
that you set.

```sh
curl -fsSL https://usedolton.com/install.sh | sh && ~/.local/bin/dolton open ~/dolton/my-team
~/.local/bin/dolton install https://github.com/every-app/open-seo
```

## The problem

You see a good open-source application on GitHub. Your coding agent runs it on your
computer in some minutes. Then the work starts: where it runs, who signs in, which agent
may do what in it, and where its keys are. You do that work again for each application
and for each agent.

Dolton is one binary that takes this work from you. All agents of a team, from any
vendor, connect to it over MCP, and they use each application through it. You decide what
each agent can reach, and you see the work of all of them on one page.

## Install an application by its link

```sh
~/.local/bin/dolton install https://github.com/<owner>/<name>
```

1. Dolton looks for the recipe of the repository: how the application runs, its keys,
   how it knows a person, and where its tools are. The folder [recipes](recipes) holds
   the ones that passed the check.
2. For a repository with no recipe, your coding agent (Claude Code or Codex) reads the
   repository and writes one. It runs no command.
3. You see what will run, and you say yes. Nothing of the repository runs before that.
4. The application runs in a container (the computer or the server needs Docker), and
   you open it at a host name of its own, behind the sign-in of Dolton.
5. Each agent that is connected to Dolton has its tools. No agent connects again. An
   application with an MCP server gives its own tools. An application with an HTTP API
   and no MCP server gives three tools through Dolton: read, change and delete, each as
   a request of the agent's own person (or, when the API goes by one key of its own, as
   the one user of that key: Dolton says which).
6. On the page of the application you set each agent to Off, Read only, or Read and
   write, and you set the keys that the application needs. No agent reads a key.

`dolton installed` lists these applications, and `dolton remove <name>` takes one out.

For a team on a server you tell your agent "install https://github.com/<owner>/<name> in
Dolton", or you paste the link on the page Applications, or you type the same command
on your laptop with the address of the team (`--url https://<your domain>/mcp`, with the
token of your agent in `DOLTON_AGENT`). The install waits on the page for the yes of an
owner. Then each person of the
team opens the application at `<name>.<your domain>`, with no other sign-in.

## What an agent gets

| Tool | What it does |
| --- | --- |
| `app` | An application of the team, through Dolton: a product with an MCP server that a person connected one time for all agents, an application that Dolton installed from a repository, or a small application that an agent built in the workspace. Each call is in the record. |
| `setup` | Connects or installs an application, makes a new one, or gives the line that brings a new agent in. |
| `agents` | The agents of the team, what each one reaches, and what each one did. |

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

An application of this kind is a page and its records, and it lives in the workspace.
Each agent reads and writes its records with its own level, and each change has its
writer. Each page uses one kit, so the applications of two agents look the same.

![An application that an agent built in the workspace: each incident with the agent that has it now, the customers and the deals.](docs/still-application.png)

More in the docs: [Applications](https://www.usedolton.com/docs/use/applications/).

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

An application that the team installs from a repository answers at
`<its name>.dolton.example.com`: point `*.dolton.example.com` to the server too. With no
domain, give the team an address that has names under it for free, such as
`--url http://<the address of the server>.sslip.io:8090`.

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
