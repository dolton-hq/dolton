---
title: dolton CLI
description: Each command of the program dolton. Made from dolton --help by scripts/docs-reference.sh.
---

This page is made from the program itself (`scripts/docs-reference.sh`).

## dolton

```text
dolton: the workspace of your firm at the command line.

  dolton open <folder>                     start a workspace on this computer (made when the folder is none), and print its address
  dolton stop [<folder>]                   stop it
  dolton run --help                        the other commands that run a workspace: run, team, check, onboard, copies, restore, pass

  dolton whoami                            who you are here, and what you reach
  dolton files ls|read|write|find|history … the drive of the team; a kind of thing is a folder with a SKILL.md
  dolton apps ls|tools|call|connect|new …  the applications, through Dolton
  dolton listen [--exec "<command>"]      take each event as it comes; with --exec your command runs for it
  dolton listen --once                     one wait of 50 seconds at most, for one event
  dolton send <agent> text=…               a message to an agent (answers=<id> for an answer)
  dolton talk <agent>                      your conversation with an agent
  dolton access                            what you reach (a person sets it, on the pages)
  dolton log [task=… agent=… day=…]        what was done in the team, by whom and when
  dolton agents [card=…]                   the agents of the team, and your own card

  dolton tools                             each tool of the workspace
  dolton help <tool>                       one tool with its inputs
  dolton <tool> [command] name=value …     a call of a tool
  dolton call <tool> '<json>'              a call with its input as JSON
  dolton start                             the start text of the workspace
  dolton guide                             the guide to work in a workspace

Each command takes --json. The workspace: DOLTON_URL with the token in DOLTON_AGENT; or --workspace <folder> with --agent <name>. An agent joins a workspace with the MCP client of its own program, not with this command.
```

## dolton open

```text
Start the service of the workspace in a folder, or find the one that runs. The folder is made a workspace when it is not one. It prints the address of the service; its page is that address with /home

Usage: dolton open <FOLDER>

Arguments:
  <FOLDER>  The folder of the team

Options:
  -h, --help  Print help
```

## dolton stop

```text
Stop the service of a team (the current folder by default)

Usage: dolton stop [FOLDER]

Arguments:
  [FOLDER]  

Options:
  -h, --help  Print help
```

## dolton run

```text
Run the service of the workspace in a folder, in the foreground, on this computer's port: the page of the workspace (/home) and `/mcp` for the agents. Ctrl-C stops it

Usage: dolton run [OPTIONS] --workspace <WORKSPACE>

Options:
      --workspace <WORKSPACE>        The folder of the team, which holds workspace.json
      --port <PORT>                  The port of the service on this computer [default: 7790]
      --public <ADDR:PORT>           The public port of a hosted team (0.0.0.0:8080), for the requests that carry a pass of the door. It needs --pass-key [env: DALTON_PUBLIC=]
      --pass-key <PASS_KEY>          The door's public key (Ed25519, base64url): the passes it signs open the public port [env: DALTON_PASS_KEY=]
      --workspace-id <WORKSPACE_ID>  The id of this team in the passes of the door. The default is the name of its folder [env: DALTON_WORKSPACE_ID=]
  -h, --help                         Print help
```

## dolton team

```text
A team on its own machine (a Fly Machine): one machine for each team. The folder of the team is <data>/<team>, made on the first start with its owner. The public port answers the passes of the gateway only. Ctrl-C or SIGTERM stops it

Usage: dolton team [OPTIONS] --team <TEAM>

Options:
      --team <TEAM>                The team's id: its folder under --data, and the workspace id in the passes [env: DOLTON_TEAM=]
      --data <DATA>                The folder of the team's volume [env: DOLTON_DATA=] [default: /data]
      --owner <OWNER>              The person id of the owner, for a new team: an agent's question with no addressee goes to the owner [env: DOLTON_OWNER=] [default: ""]
      --team-name <TEAM_NAME>      The name of a new team, as people read it (the default is its id) [env: DOLTON_TEAM_NAME=] [default: ""]
      --url <URL>                  The address of the team's door (https://dolton.example.com), for the texts that the people and the agents read [env: DOLTON_PUBLIC_URL=] [default: ""]
      --pass-key <PASS_KEY>        The gateway's public key (Ed25519, base64url): only the passes it signs open the team [env: DALTON_PASS_KEY=] [default: ""]
      --port <PORT>                The public port, on every address of the machine [env: PORT=] [default: 8080]
      --local-port <LOCAL_PORT>    The port of the service on the machine's loopback, for its own sessions [default: 7790]
      --gateway-url <GATEWAY_URL>  The gateway's address as this machine reaches it, for the reports of work that let the gateway wake an agent (with DOLTON_WORK_SECRET) [env: DOLTON_GATEWAY_URL=] [default: ""]
  -h, --help                       Print help
```

## dolton check

```text
Ask the service that runs on this machine to prove that it works with its data (`GET /api/check`). It prints each step and ends with 1 when one is not well: a deploy runs it in each team's machine before it goes on to the next team

Usage: dolton check [OPTIONS]

Options:
      --port <PORT>  The port of the service on this machine's loopback [default: 7790]
  -h, --help         Print help
```
