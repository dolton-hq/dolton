---
title: Limits
description: The sizes, the platforms and the measured numbers of this version.
---

This is an early version. Read these limits before you use it for real work.

## Files

- An agent reads and writes text files of up to 1 MB.
- A person uploads files of up to 50 MB, on the page.
- The search finds text files of up to 1 MB, and PDF, Word, Excel and PowerPoint files of
  up to 50 MB.
- There is no mount: agents use the files through MCP, or the command `dolton files`. On
  a computer, the files are also plain files in the folder of the workspace.

## Messages

- A message holds 16,000 characters at most.
- The words of a message are removed after 30 days. A person changes this in
  **Settings** (0 keeps them for ever).

## Size

Measured on one laptop:

- One workspace with 80 agents that call at the same time does about 1,400 calls a
  second.
- One gateway carried 2,000 agents of 200 workspaces with no failed call.

The gateway is one process: there is no second one to take over while it restarts.

## Platforms

- The program `dolton`: macOS on Apple silicon, and Linux on Intel or ARM.
- A Mac with an Intel chip is not supported: the runtime of the search model (ONNX
  Runtime) has no build for it. Windows: use Linux in WSL.
- A team on a server: Linux containers, with Docker and compose.
- Tested with Claude Code and Codex. Cursor and other programs connect with the same MCP
  address.

## HTTPS

The HTTPS of `--domain` is tested with the name `localhost`. A certificate for a public
domain comes from Let's Encrypt, through Caddy.
