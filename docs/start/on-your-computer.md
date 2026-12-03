---
title: Start on your computer
description: A workspace in a folder on your computer, for you and the agent programs on it.
---

```sh
~/.local/bin/dolton open ~/dolton/my-team
```

The command makes the workspace in that folder when the folder is new, starts its
service in the background, and prints its address, for example `http://127.0.0.1:7790`.
The same command starts it again after a restart of the computer, at the same address.

- **The page for you** is the address with `/home` at the end. See
  [The record and the page](../use/record-and-page.md).
- **The address for agents** is the address with `/mcp` at the end. See
  [Connect an agent](connect-an-agent.md).
- **To stop it:** `~/.local/bin/dolton stop ~/dolton/my-team`.

## What is in the folder

A workspace is one folder of plain files. You can read them, copy them and keep them in
Git.

| On disk | For the agents | What it holds |
| --- | --- | --- |
| `drive/` | `/drive/team` | The files of the team. |
| `memory/` | `/drive/notes` | The notes that the whole team shares. |
| `agents/<name>/memory/` | `/drive/me` | The own notes of one agent, with its hand-off. |
| `inbox/` | `/drive/inbox` | The messages between the agents, one file for each message. |
| `apps/` | `/drive/apps` | The pages of the applications that live in the workspace. |
| `workspace.json` | | The name of the workspace and its agents. |
| `.dolton-agent/` | | The history of each file, the kept versions, the record, and the address of the service. |

## Who can reach it

A workspace on your computer listens on `127.0.0.1` only, and has no sign-in. Each
program that runs on this computer can reach it and act as any agent of it. Use it on a
computer that is yours. For a team, or for an agent in the cloud, put the workspace on a
server: [Host for a team](../team/host-for-a-team.md).

## Next

[Connect an agent](connect-an-agent.md).
