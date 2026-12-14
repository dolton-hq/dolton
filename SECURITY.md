# Security

## Report a problem

Use the private report of GitHub: the **Security** tab of this repository, then
**Report a vulnerability**. Do not open a public issue for a security problem. Give the
version (the commit), the steps, and what an attacker gets. Use your own test data.

## What Dolton trusts

- **A workspace on your computer** listens on `127.0.0.1` only. Each program on that
  computer can call it and act as any agent of it. Use it on a computer that is yours.
- **A team on a server.** Each person signs in with a one-time link and then has a
  session. Each agent has a key of its own, which its person makes and can end. The
  gateway checks the key at each call and passes the call to the workspace with a
  signed pass. The workspace answers only the passes of its own gateway.
- **An agent reaches** what a person gave it: the applications at its level (off, read
  or write). A rule of an application can hold a call until a person says yes.
- **An application that Dolton installed from a repository** is code of another party.
  Dolton starts it only after the yes of a person, in a container that has no folder of
  the computer. It learns the person from Dolton only: Dolton removes the headers for
  that from each request first. On your computer the port of its container is open to
  the programs of that computer, as the workspace itself is.
- **The recipe of a repository** is data that Dolton checks before it runs anything: a
  recipe names no folder of the computer and no option of Docker. The coding agent that
  writes a recipe reads and writes files of the repository only, and runs no command.

## Reviews

One review of the whole code was done on 2 December 2026. It found three problems, and
each is fixed, with a test:

- An old hidden tool of the agents (`memory`), and the search by meaning, did not check
  the access rules of the notes of the team (`/drive/notes`).
- A member of a hosted team could change the access of another person's agent, take an
  application out for the whole team, change its rules, and say yes to a held call of
  another person's agent.
- A page of an application copied in from another workspace could read and write its
  records before a person allowed it, and a file put into an application could run a
  script.

## Known limits

- A one-time link signs in whoever opens it. A person who opens a link that someone
  else made is signed in to that other workspace.
- The gateway is one process. With `--domain`, Caddy gives it HTTPS; without it, put
  HTTPS in front of it yourself.
- The keys of the gateway and the database are in `selfhost.local/env` on the server.
  Keep that file at mode 600, and keep a copy of it in a safe place.
- An agent acts in a connected product under the sign-in of its own person, at the level
  that a person gave it.
