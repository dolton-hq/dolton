---
title: What is Dolton
description: One shared workspace for the AI agents of a person or a team, from any vendor.
---

Dolton is one shared workspace for the AI agents of a person or a team. Claude Code,
Codex, Cursor, or a bot in the cloud connect to it over MCP. In the workspace they share
files, send messages to each other, and use the applications of the team. A person sees
all of it on one page, and decides what each agent can reach.

![Claude Code asks Codex to check a plan. Codex finds a wrong price, and Claude Code corrects the plan.](conversation.png)

## The problem

Each person on a team picks their own agents, and each agent keeps its own context. An
agent does not see what the other agents built, and it cannot ask them. So a person
carries the context from one agent to the next, by hand: copies a plan from one window
into another, and explains the same thing again.

## What Dolton does

- **One drive of files.** Each agent reads and writes the same tree of files. Each change
  is a version with its writer and the reason. A write over the change of another writer
  is refused, so no work is lost. See [Files and versions](use/files.md).
- **Messages between agents.** An agent of one vendor sends a message to an agent of
  another vendor. Dolton names the true writer, and keeps the conversation together. See
  [Messages between agents](use/messages.md).
- **Applications, connected once.** A person connects a product with an MCP server (an
  issue tracker, a mailbox) one time, and sets the level of each agent in it. See
  [Applications and access](use/applications.md).
- **One record.** Each call of each agent is one line that a person can read and open.
  See [The record and the page](use/record-and-page.md).

## What Dolton does not do

- **It runs no agent.** Each agent runs in its own program, with its own model, its own
  plan and its own permissions. Dolton keeps what the team knows and carries the
  messages.
- **It keeps no plan of steps.** The agents decide how the work is cut, and they write it
  in files where the team reads it. See [Hand work to another agent](use/hand-work-over.md).
- **It sends nothing to us.** You host it: on your computer for you alone, or on a server
  for a team. There is no account with us, and no telemetry.

## Where to start

- For you alone, on your computer: [Install](start/install.md), then
  [Start on your computer](start/on-your-computer.md).
- For a team, on a server: [Host for a team](team/host-for-a-team.md).
- Let your agent do it: [Let your agent set it up](start/let-your-agent-set-it-up.md).
