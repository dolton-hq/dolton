# Changes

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
