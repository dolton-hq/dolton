# Changes

## 0.5.3

- **A page that says that an application starts.** A person who opened an application
  while its server started saw an error as text. Now the page says that the application
  starts, and the application opens by itself when it answers.

## 0.5.2

- **The host of an application is the application's at each address.** On the host of an
  installed application of a team (`<name>.<your domain>`) Dolton answered some addresses
  itself: `/health`, `/signin`, `/join`, `/enter` and the icon of the tab. Now the
  application gets them.
- **An application cannot set the sign-in of Dolton.** Over HTTPS the cookie of a
  person's session has the prefix `__Host-`, so a browser takes it from the host of
  Dolton only, and not from the page of an application below it. Each person of a team
  with a domain signs in one time again after the update.

## 0.5.1

- **An application with a database no longer fails at its first start.** Such an
  application stops and starts again while its database gets ready. Dolton called that a
  failed install (found with Miniflux, in one start of some). Now an application with
  other containers has one minute to settle, and a container that ran, stopped some
  times and runs now is up.

## 0.5.0

- **Dolton is a gateway to applications, and no more.** An agent has three tools: `app`,
  `setup` and `agents`. These parts are out: the tools `files`, `message` and
  `wait_for_work`, the inbox and the conversations, the cards of the agents, the wake of
  an agent that is off (`dolton listen`), the search and the text of documents, the
  access rules of paths, and the pages Files and Conversations. The commands `dolton
  files`, `dolton send`, `dolton talk` and `dolton listen` are out with them. The guide
  for agents is version 14.
  - The applications that live in the workspace stay (`dolton create`, the kit): their
    records and pages keep their versions.
  - A `workspace.json` of before still loads. The files of the drive of before stay on
    the disk, in the folder of the workspace: Dolton removes none, and no tool reads them.
- **Install any open-source application by its link.** `dolton install
  https://github.com/<owner>/<name>` runs the application of a repository for the team,
  in a container on the computer that runs the workspace (it needs Docker). Each person
  of the workspace opens it at `<name>.localhost` behind Dolton, and each agent that is
  connected to Dolton gets the tools of its own MCP server, with the level that a person
  sets on the page of the application. No agent connects again.
  - A recipe says how an application runs: `recipes/` of this repository holds the ones
    that passed the check (the first: OpenSEO). For a repository with no recipe, the
    coding agent of the computer (Claude Code, else Codex) reads the repository and
    writes one; it runs no command. The person sees what will run and says yes first.
  - The application learns the person from Dolton (`X-Forwarded-User`, and the header
    that its recipe names). A browser cannot set these headers.
  - `dolton installed` lists the applications that run; `dolton remove <name>` takes one
    out (its data stay, unless `--data`).
- **The same for a team on a server.** An owner tells their agent "install <link> in
  Dolton" (the tool `setup`), or pastes the link on the page Applications. The install
  waits there: it says what will run and takes the keys, and an owner says yes. Then
  each person of the team opens the application at `<name>.<the domain of the team>`
  with the sign-in of Dolton, and the agents of each person have its tools.
  - The server has a fifth container, the runner (`scripts/self-host.sh up` brings it to
    a team that runs already). It is the one part that holds the socket of Docker. The
    service of the team plans, and the runner starts.
  - HTTPS: Caddy asks for a certificate for the name of the team and for each
    application host, at the first request. Point `*.<the name>` to the server.
- **One install path.** The command line, the page and an agent ask the workspace for an
  install, and the workspace's runner starts the containers. On a person's computer the
  runner is a part of the service. A start that fails says why, with the last lines of
  the log of the application; when the coding agent wrote the recipe, it corrects the
  recipe one time.
- **Keys on the page.** The settings of an installed application hold its keys: an owner
  sets one, the application starts again with it, and nobody reads it back.
- **The HTTP API of an application, as tools.** An application with no MCP server and
  an HTTP API gives three tools through Dolton: `get`, `send` and `delete`. Each is a
  request of the agent's own person; an API that goes by one key of its own knows one
  user, and Dolton says so. The levels, the rules, the yes before a delete and
  the record hold for them as for each tool. The recipe says what the API is (`api`),
  and Dolton tries it one time before it gives it to the agents.
  - An API that needs a token of the application's own page: the recipe lists the token
    as a key for the API, an owner makes it in the application and sets it on the Keys
    page, and the agents get the API then. The token is no setting of the container.
- **`scripts/ready-check.py`** tries the six steps of an install by link with real
  containers: one person on a computer, a team of two people on a server, and a list of
  repositories that the coding agent studies.
  - Not built yet: a connection that changes its protocol (WebSocket) through the door,
    the keys of paid services from Dolton, and two workspaces of one computer that
    install the same application (the names of their containers are the same).

## 0.4.0

- **A smaller service.** These parts are out, because no tool of the six needs them:
  the tool `claim` (an old name: a fact is a file with its source), the feed of a
  connected product, the lessons of the calls, `dolton-agent onboard`, the door of an
  application that a team hosts (`door-kit/`), the read of a web page through the
  desktop app (`read_page`), and the projects, repositories and spaces of a workspace.
  A `workspace.json` that names them still loads; the next save leaves them out.
- **One simple inbox.** A message that waits for an agent is given one time, to the
  first session of the agent that takes it with `wait_for_work`; the record keeps it.
  The lease of an item, the setting `inbox.lease_minutes` and the message to "any
  agent" are out. Before, the words of a person from a page of an application came
  back to the agent every 10 minutes for ever.
- **No search by meaning.** The command `recall` of `files` is out, and with it the
  model that it read from Hugging Face (66 MB) and the C++ library that the build
  linked. `find` looks in each file of the drive by its words. The program has no
  native library of another project now.
- The start of a session says again how many messages wait (the count read an address
  that was gone).
- A link of a repository on GitHub is no application any more. `dolton install
  <address of GitHub>` installs an application from a repository, as before.
- **Six tools.** The old tools `memory`, `ask` and `reply` are gone. The notes of an
  agent are files (`/drive/me`, `/drive/notes`), an agent sends a message with `message`,
  and a person speaks to an agent in the agent's own program. The guide is version 12.
- **A page reads the records of another application.** `GET api/records/<collection>?app=<title>`
  and `GET api/history/<collection>/<key>?app=<title>`: one application can be a view of
  the data of many. A guest of a link reads the application of the link only.
- **The page of a workspace shows the work as it happens.** Activity, Files and Agents
  read themselves again each 2 seconds.
- Out, because the page of a workspace has no control for them: the comment of a guest
  of a link, the link for a second device of a person, and the later version of a copied
  application.
- `scripts/bench.py` measures one workspace on your computer.

## 0.3.0

- **A kit for applications.** Each page of an application of a workspace can use one kit:
  the look of the page of a workspace, in light and in dark, and ready parts (a board, a
  table, the record that is open, find, filters). A page names its records and its
  fields, and writes almost no code. The workspace serves the kit at the address of each
  page (`kit/kit.css`, `kit/kit.js`), and agents read its guide with the tool `app`
  (`read_file`, part `kit`, path `guide.md`). A page is free to use nothing of it.
- **`dolton create <name>`** makes a new application in the workspace of this computer,
  from a starter. Then tell your agent what it must show and do. An application that an
  agent makes (`setup` with `make`) starts from the same starter.
- **`dolton install <source>`** installs an application: one that comes with Dolton
  (`deals`, `customers`), one of a repository on GitHub, or one in a folder. An agent
  does the same with `setup` and `install`. The page of an application from outside reads
  and writes nothing of the team until a person allows it.
- **`dolton export <name> <folder>`** writes an application as a folder that another
  person installs: its page, and no records.
- The record that is open shows its changes, each with its writer (a new route of a page,
  `api/history/<collection>/<key>`).
- The guide for agents is version 11.

## 0.2.3

- **A later version, on a computer.** `dolton update` takes the latest release in the
  place of the program: the same download and the same check of the sum as the install.
  With a folder (`dolton update ~/dolton/my-team`) the workspace starts again with the
  new program, at the same address, and its data stay.
- **Your agent tells you.** The workspace asks GitHub one time a day which release is the
  latest. When a newer one is out, the next agent that starts a session asks its person,
  one time a day at most, and runs the update on a yes. The question to GitHub carries
  nothing of you or of your work. To turn it off: **Settings**, **Version**, or
  `DOLTON_UPDATE_CHECK=off`. A team on a server does not ask: the person who runs the
  server takes a new version there.
- **Settings** shows the version of the workspace.

## 0.2.2

- `dolton open` prints the address of the page of the workspace (`The page: .../home`),
  and the address with no path leads to that page. Before, the address that it printed
  showed a page with the words that there is no page there.
- The README is shorter: one line that says what Dolton is, the problem, and the two ways
  to start. The docs are at [usedolton.com/docs](https://www.usedolton.com/docs/), and
  this repository keeps no copy of them.
- The check of the page in a browser tries Chrome two times before it gives up.

## 0.2.1

- **A check before a launch.** `sh scripts/launch-check.sh` does each thing that a new
  person meets, as that person does it: the pages and their commands, one person on a
  computer (two agents that share a file and a message, the page in a real browser), and
  a team on a server (the start, the sign-in, a copy of the data and the way back, a
  later version, HTTPS). `--release` tries what a stranger gets now; it runs each day.
  `scripts/agent-check.sh` gives the line of the README to a real agent and checks the
  work of two agents of two vendors.
- `dolton --version` says the version.
- The page of a workspace on a computer asks for nothing that is not there (the browser
  showed one failed request), and each page has the mark of Dolton in its tab.
- The guide for agents gives its three newest changes, not the whole history.
- A person with no sign-in reads what to do: ask the owner for a one-time link.
- The README gives the start line with its full path (`~/.local/bin/dolton`), says what
  the install does, and gives the command to connect a program by hand.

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
