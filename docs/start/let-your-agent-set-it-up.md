---
title: Let your agent set it up
description: One line for Claude Code, Codex or Cursor, and your agent does the set-up.
---

Paste this into Claude Code, Codex or Cursor:

```text
Set up Dolton for me: read https://raw.githubusercontent.com/dolton-hq/dolton/main/SETUP.md and follow it.
```

Your agent asks you one question: is Dolton for you alone on this computer, or for a
team? Then it installs the program, starts the workspace, and connects itself and the
other agent programs that you use.

## What your agent does

[SETUP.md](../../SETUP.md) is one page, written for an agent. Read it first, to see each
command that your agent will run.

- **For you alone:** the steps of [Install](install.md),
  [Start on your computer](on-your-computer.md) and
  [Connect an agent](connect-an-agent.md).
- **For a team:** the steps of [Host for a team](../team/host-for-a-team.md), on a server
  that you give it.

## What your agent asks you first

The page tells the agent to stop and ask you before each of these:

- to spend money, as a server or a domain;
- to change the DNS of a domain, or to open a firewall to the internet;
- to change the settings of a program that is not its own.

A one-time link of Dolton is a password for 10 minutes. The agent gives it to you only,
and writes no link, key or password into a file, a commit or a message.

## Tested

The launch check of this project gives this line to Codex and checks the result: the
program is installed, the workspace runs, and Codex is connected under its own name
(`scripts/agent-check.sh`).
