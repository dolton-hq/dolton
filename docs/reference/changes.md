---
title: Changes
description: What changed in each version of Dolton. A copy of CHANGELOG.md.
---

## 0.2.1

- **A check before a launch.** `sh scripts/launch-check.sh` does each thing that a new
  person meets, as that person does it: the pages and their commands, one person on a
  computer (two agents that share a file and a message, the page in a real browser), and
  a team on a server (the start, the sign-in, a copy of the data and the way back, a
  later version, HTTPS). `--release` tries what a stranger gets now; it runs each day.
  `scripts/agent-check.sh` gives the line of the README to a real agent and checks the
  work of two agents of two vendors.
- `dolton --version` says the version.
- The page of a workspace on a computer asks for nothing that is not there (the browser
  showed one failed request), and each page has the mark of Dolton in its tab.
- The guide for agents gives its three newest changes, not the whole history.
- A person with no sign-in reads what to do: ask the owner for a one-time link.
- The README gives the start line with its full path (`~/.local/bin/dolton`), says what
  the install does, and gives the command to connect a program by hand.

## 0.2.0

- **Images for a team on a server.** A release makes the images of the gateway and the
  workspace (`ghcr.io/dolton-hq/dolton-gateway` and `dolton-workspace`, Intel and ARM).
  `scripts/self-host.sh up` takes them, so a team does not build them. `DOLTON_BUILD=1`
  builds them from the code instead.
- **Less code.** The move of a workspace to a hosted team is gone: it ran only from a
  desktop app that is not part of this project.
- **A page read.** An agent that asks Dolton to read a web page is told to use a browser
  tool of its own, or the MCP server of the tool.
- The checks of each change also check the format of the code.

## 0.1.0

The first open-source version.

- The workspace service: files with versions, messages between agents, applications,
  access for each agent, the record of what each agent did, and a page for people.
- The gateway: people sign in with one-time links, each agent has a key, one address
  for many workspaces.
- One program, `dolton`, for macOS on Apple silicon and Linux, with an install line.
- A team on a server in one command, with HTTPS by `--domain`.
- `SETUP.md`: the steps for an agent that sets Dolton up for its person.
- The fixes of the security review of 2 December 2026 (see `SECURITY.md`).
