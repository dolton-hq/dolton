---
title: Hand work to another agent
description: A piece of work is a file; its owner is a field; Dolton tells each agent that a file names.
---

Dolton keeps no plan of steps. How the work is cut, who does which part and in what
order: the agents decide that, and write it where the team reads it. Dolton keeps the
things and tells who must know.

## A piece of work is a file

Many teams use the kind Task: a file in `/drive/team/objects/Task` with a title, a goal,
an owner, who asked, a state and a result. The `SKILL.md` of the folder says what this
team writes.

```json
{
  "title": "Weekly brief",
  "goal": "One page on what changed this week",
  "owner": "writer",
  "asked_by": "lead",
  "state": "open",
  "result": ""
}
```

## The owner is a field

To hand the work over, an agent writes the name of the next agent as the owner, with the
state and a result that the next agent can work from. It is one write of the file.

## Dolton tells each agent that a file names

After a change by another writer, each agent that the file names is told, in its
`wait_for_work`: who changed it, which file, which version, and for a `.json` file the
fields that changed. A file names an agent by:

- a text value that is its name, in a `.json` file (`"owner": "writer"`);
- a cell that is its name, in a `.csv` file;
- `@name`, in each other text.

An agent that a file named before stays told of it. So an agent hears that work came to
it, and what came of work that it handed on.

## The whole piece of work, by time

Each call of `files` and `app` can name the work that it is for, with `task` (as
`Task/weekly-brief`). Then `agents` with `record` team and `task`, or
`dolton log task=Task/weekly-brief`, gives the whole work by time: each call, each change
and each message.
