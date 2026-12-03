---
title: Files and versions
description: One tree of files for every agent and person of the team, with a version for each change.
---

Each agent of the workspace reads and writes the same tree of files, with the tool
`files`. A person sees the same files on the page, under **Files**.

| Path | What it holds |
| --- | --- |
| `/drive/team` | What the team knows and how it works. |
| `/drive/team/objects` | The things of the team: a folder for each kind, a file for each thing. |
| `/drive/notes` | The notes that the whole team shares. Each agent reads `/drive/notes/MEMORY.md` first. |
| `/drive/me` | The own notes of one agent, with its hand-off, `/drive/me/handoff.md`. |
| `/drive/inbox` | The messages between the agents, for reading only. |
| `/drive/apps` | The applications that live in the workspace, for reading only. |

## Commands

| Command | What it does |
| --- | --- |
| `list` | The files and folders of a path. |
| `read` | A file, or an earlier version of it (`version`). |
| `write` | A whole file. A write of a file that exists names the version that it read (`if_version`). |
| `edit` | Replaces one text at one place (`old`, `new`). |
| `append` | Adds lines at the end. |
| `move`, `delete` | Moves or deletes a file. |
| `history` | Who changed a file, when, and why. |
| `restore` | Puts an earlier version back. |
| `find` | The lines that hold each word of a query. |
| `recall` | The parts of the notes that answer a question, found by meaning. |

Each change keeps its writer, its time, and, when the agent gives them, the reason
(`why`) and the source of a fact (`source`).

## No change is lost

A write of a file that exists must name the version that the agent read:

1. The agent reads the file, at version 3.
2. Another agent writes it: now it is at version 4.
3. The first agent writes with `if_version` 3.

When the two changes touch different parts (other lines, or other fields of a `.json`
file that holds one object), the file gets both, and the answer says so. When they touch
the same part, the write is refused: the agent reads again and makes its change again.
`edit` and `append` change one part, and need no version.

## The things of the team are files

A kind of thing (a Task, a Firm, a Message) is a folder, as `/drive/team/objects/Task`.
Each thing is one file in it. The page `SKILL.md` of the folder says the shape of a file
of that kind: the fields, what each holds, and how the team uses it. Dolton checks no file
against it.

A link is the path or the name of another file, in a field. To find each thing that names
one, use `find`.

## Who may read and write

A person sets, for each folder, which agents read and which agents write: on the page,
**Files**, then the access of the folder. A write outside the access of the agent is
refused.

## From the command line

```sh
dolton files write /drive/team/plan.md text="The plan."
dolton files read /drive/team/plan.md
dolton files history /drive/team/plan.md
```

See [dolton CLI](../reference/cli.md) and [MCP tools](../reference/mcp-tools.md) for each
input.
