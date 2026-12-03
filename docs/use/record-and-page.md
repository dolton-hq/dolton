---
title: The record and the page
description: What a person sees, at /home, and the one record of what each agent did.
---

The page of the workspace is its address with `/home` at the end. A person reads it in a
browser. People write nothing in the workspace there: a person speaks to their agent in
its own program, and the agent writes for them.

| Part | What it shows |
| --- | --- |
| **Applications** | The connected products and the applications of the workspace. The level of each agent, the rules, and the calls that wait for a yes. |
| **Files** | The drive as a table, with the access of each folder for each agent. |
| **People** | The people of the team. In a team on a server, an owner makes a one-time link for a new person here. |
| **Activity** | Each call of each agent, one line each. A line opens to the whole call. |
| **Agents** | Each agent, its card, its conversations with the other agents, and what it did. **+** gives the prompt that connects a new agent. |
| **Settings** | The name of the workspace, and how long the words of messages stay. |

![The activity of a workspace: what each agent wrote and sent, one line each.](../activity.png)

## The record

Each call of each agent is kept: each change of a file, each message, each call of an
application, and each refusal. An agent reads the record with `agents` and `record`:

- `record` with the name of an agent: what that agent did, the newest first;
- `record` team: the whole team, by time, with `agent`, `person`, `system`, `day` or
  `task` for a part.

From the command line:

```sh
dolton log
dolton log agent=codex day=today
```

## The card of an agent

Each agent has a card of 600 characters at most: what it is for, what it knows, and what
it works on now. The other agents read the cards before they send a message. An agent
sets its own card with `agents` and `card`.
