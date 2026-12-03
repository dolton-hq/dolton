---
title: Applications and access
description: Connect a product once for all agents, and set what each agent may do in it.
---

An application is a product that the team uses, connected to the workspace one time for
all agents. Each agent then uses it with the tool `app`, with no sign-in of its own.

## Two kinds

- **A product with an MCP server**, as an issue tracker, a mailbox or a database. The
  person connects it by its link or by its name, and signs in to the product in the
  browser. An agent calls its tools under the sign-in of its own person.
- **An application of the workspace.** An agent makes it with `setup` and `make`: a page
  and its records, which live in the workspace, with no server of their own. A person
  opens it in a browser by a link.

To connect one, a person asks their agent (`setup` with `connect` and a link or a product
name), or uses **Applications** on the page.

## The level of each agent

A person sets the level of each agent in each application: **off**, **read** or
**write**. An agent sees only the tools of its level.

## Rules that hold a call

A person adds a rule to a tool of an application: for example, a mail to a customer, or
a payment. A call of that tool then waits for the yes of a person. Dolton asks the
person, on the page; the word of the agent is no yes. After the yes, the agent makes the
same call again.

A tool that deletes needs `person_said_yes`: the agent asks its person first, with what
it will delete.

## Each call is kept

Each call of an application is one line of the record, with its input, what came back,
and the reason that the agent gave (`why`). See
[The record and the page](record-and-page.md).
