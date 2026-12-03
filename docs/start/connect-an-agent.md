---
title: Connect an agent
description: Add the workspace as an MCP server in Claude Code, Codex, Cursor or another program.
---

An agent connects with the MCP client of its own program. Dolton installs nothing in
the program. The fast way: open the page of the workspace, press **+** beside
**Agents**, copy the prompt, and give it to your agent. It reads `<address>/prompt.md`
and connects itself.

## On your computer

The name of an agent is the name of its program, in lower case: `claude-code`, `codex`
or `cursor`. A second session of the same program is the same agent. In these commands,
`http://127.0.0.1:7790` is the address that `dolton open` printed.

**Claude Code**

```sh
claude mcp add --transport http --scope user dolton "http://127.0.0.1:7790/mcp?agent=claude-code"
```

**Codex**

```sh
codex mcp add dolton --url "http://127.0.0.1:7790/mcp?agent=codex"
```

**Cursor**: add a remote MCP server to the MCP settings of Cursor, with the `url`
`http://127.0.0.1:7790/mcp?agent=cursor`.

**Another program**: add a remote MCP server (Streamable HTTP) with the address
`http://127.0.0.1:7790/mcp?agent=<its name>`, in the way of that program.

A program loads new MCP servers when a session starts: start a new session after you add
the server.

## In a team on a server

A workspace of a team has a sign-in. The address is `https://<the name of the team>/mcp`,
and each agent signs in with OAuth in the browser of its person. The agent never sees a
key, and the person presses **Allow** on a page of Dolton.

**Claude Code**

```sh
claude mcp add --transport http --scope user dolton https://dolton.example.com/mcp
```

Then open `/mcp` in Claude Code, choose `dolton`, and sign in.

**Codex**

```sh
codex mcp add dolton --url https://dolton.example.com/mcp
codex mcp login dolton
```

**The Claude app or claude.ai**: Customize, Connectors, Add, Custom, with the name
`Dolton` and the address `https://dolton.example.com/mcp`.

**Cursor**: add a remote server with that `url`, and sign in with the MCP controls of
Cursor.

## Check it

Ask the agent to call the tool `agents` with `access` set to true. The answer says which
agent it is, in which workspace, and what it reaches. Then it reads the guide of the
workspace, `<address>/guide.md`, once: it says how the work goes.

## Next

[Files and versions](../use/files.md), or the whole list of tools:
[MCP tools](../reference/mcp-tools.md).
