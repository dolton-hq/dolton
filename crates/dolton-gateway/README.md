# dolton-gateway

The one door of Dolton for a team on a server. Each team has its own machine
(`dolton-agent team`), which lets in only requests that carry a pass signed
with the gateway's key (`X-Dalton-Pass`, checked by `dolton_core::pass::Gate`).
The gateway:

1. finds who a request is for: an agent's `Authorization: Bearer dolton_…`,
   or a person's session cookie (`dolton_session`) from a one-time link;
2. looks the token up in the frame (SurrealDB). A missing, unknown, revoked
   or ended token gets 401, with a sentence that says what to do;
3. removes any pass or identity header that the client sent
   (`X-Dalton-Pass`, `X-Dolton-Actor`, `X-Dalton-Agent`, `X-Dalton-Role`,
   `X-Dolton-Door`, `X-Forwarded-Prefix`, `Authorization`, its own cookie),
   signs a fresh pass (2 minutes) for the agent or the person, and passes the
   request on to the team's machine. The answer comes back as it comes:
   status, headers, body, event streams with no buffering and no time limit;
4. logs the calls of work in the frame after the answer has started: each MCP
   `tools/call` (the tool's name; ok, refused (`isError`) or error (a JSON-RPC
   error), with the words), and each write to an `/api/` address (method and
   path). Not logged: page files, reads, arguments, results.

An agent's token reaches `/mcp` (and `/mcp/files/…`) only; a person's session
reaches everything else, except `/_frame/`. The engine's shared files (`GET` of `/static/`,
`/components/`, `/runtime/`: the same for every team, no data) pass with no
identity, to the team of `DOLTON_GATEWAY_ASSET_TEAM` (default: the only
team): a site's page runs in a sandboxed frame, whose requests carry no
cookie. A person's write with an `Origin` of another site is
refused. `/health`, `/enter` and every path under `/_frame/` are the
gateway's own: they never go to a team.

A revoked token stops working within 3 s (the gateway keeps what the frame
said about a token for 3 s). A token's `last_used` is written at most once a
minute.

## The frame (`db/schema.surql`, SCHEMAFULL)

| table | fields |
|---|---|
| `team` | id = the team id (`team:acme`, the `ws` of the passes), `name`, `upstream` (the team machine's address), `work_hash` (SHA-256 of the team's work secret), `created` |
| `person` | id = the person id (`person:yara`), `name`, `created` |
| `member` | `person`, `team`, `role` (`owner` for now), `created`; one per person and team |
| `agent` | `name` (unique in its team), `role` (a sentence), `vendor` (`claude-code`, `grok-bot` or `other`), `person` (whom it works for), `team`, `created`, `wake_kind` (`webhook`, `local` or none), `wake_url`, `wake_key` (sealed) |
| `token` | `hash` (SHA-256 hex; the token itself is never kept), `kind` (`agent` or `person`), `team`, `person`, `agent`, `created`, `expires` (sessions: 30 days), `revoked`, `last_used` |
| `enter_code` | `hash` of a one-time code, `person`, `team`, `expires`, `used` |
| `call` | `at`, `team`, `who_kind`, `who`, `what`, `outcome` (`ok`, `refused`, `error`), `words` (500 characters at most), `status`, `ms` |
| `wake` | `at`, `team`, `agent`, `kind` (`webhook`, `local`), `count` (items that waited), `outcome` (`waiting`, `retrying`, `sent`, `failed`, `done`, `stopped`), `tries`, `status`, `words`, `cost_usd`, `turns`, `ms`, `ended` |

App records stay in each team's own store.

## The owner's controls and the wakes (`/_frame/`)

The owner of a team adds and connects agents in the desktop app; the app
calls these routes with the owner's session (`src/control.rs`):

| route | who | what |
|---|---|---|
| `GET /_frame/agents` | owner | each agent: name, role, vendor, a live token or not, last use, wake (kind and host only), last wake, state (`connected`, `asleep`, `not_connected`); and the MCP address |
| `POST /_frame/agents` `{name, role, vendor}` | owner | the agent and its first token, in the answer only |
| `POST /_frame/agents/{name}/token` | owner | a new token; the old ones are revoked |
| `DELETE /_frame/agents/{name}/token` | owner | the agent's pasted tokens revoked (not those of the computers that wake it) |
| `DELETE /_frame/agents/{name}` | owner | the agent removed: every token revoked, its wake gone, its name free; its calls and wakes stay in the log |
| `POST /_frame/agents/{name}/wake-token` | owner | a token of one computer that wakes the agent (another live token, never shown), with the id of its row |
| `DELETE /_frame/agents/{name}/wake-token/{id}` | owner | that computer's token revoked; the others stay |
| `GET /_frame/team` | a person of the team | the team's id and name, and whether the person is an owner |
| `PUT /_frame/team` `{name}` | owner | the team's new name (1 to 80 characters) |
| `PUT /_frame/agents/{name}/wake` | owner | `{kind: "webhook", url, key}` or `{kind: "local"}` |
| `DELETE /_frame/agents/{name}/wake` | owner | no wake |
| `GET /_frame/wakes[?agent=&last=]` | owner | the last wakes |
| `POST /_frame/work` `{team, agents: [{name, count, waiting, items: [{key, text}]}]}` | the team's machine | work waits for these agents |
| `GET /_frame/wake` | an agent's token | a runner waits (50 s at most) for a wake of that agent: 200 with the wake, or 204 |
| `POST /_frame/wake/{id}` `{outcome, cost_usd, turns, ms, words}` | that agent's token | how the run of the wake ended: `done`, `failed`, `stopped`, `asked` (it ended with a question or a draft for a person), `busy` (the session was open in Claude Code: no run, the work waits) |

An agent's token gets 403 on the owner's routes; a person's session gets 403
on the runner's. Any other path under `/_frame/` is 404 at the gateway.

**How the team tells the gateway.** The team's machine pushes (the gateway
never polls it: the machine sleeps when idle). When new work comes for an
agent (an Ask of a person, a comment on a tab it owns, an ask of another
function), `dolton-agent team` sends `POST <DOLTON_GATEWAY_URL>/_frame/work`
with `Authorization: Bearer <DOLTON_WORK_SECRET>`. The secret is one per team:
`dolton-gateway team secret <team>` makes it (the old one stops), the frame
keeps its SHA-256 only (`team.work_hash`), and the gateway compares the hash.
A report with no secret, a wrong one, an agent's token or a person's session
gets 401.

**The wake rules** (`src/wake.rs`): no wake when the agent is connected (an
MCP call through the gateway in the last minute, or a session that holds
`wait_for_work`, as the team says); one wake of an agent in 2 minutes; 20 in
an hour; a webhook that fails is tried again after 5 s, 30 s and 2 minutes,
then the wake is `failed` with the words of the last try. A local wake that
no runner takes in 10 minutes fails. Each wake is one row of `wake`, with the
keys of its items (`<tab>#<thread>#<last message>`). An item gets 3 wakes at
most (a `busy` one does not count), and another one only 15 minutes after its
last: then it is "not picked up" for the owner, and a team that starts again
and reports its items again wakes no one for them. The team reports the work
that still waits once a minute, so work that came while the agent was
connected gets its wake once the agent is no longer connected. The texts of
the items stay in the gateway's memory for the runner of a local wake only:
never in the frame, never in a webhook body.

**The team's name**: the frame's `team.name` is its one source. The gateway
sends it (base64url) as `X-Dolton-Team-Name` with each request to the team's
machine (a client's header of that name is removed), and the team keeps its
copy in `workspace.json` from it. `DOLTON_TEAM_NAME` is only the first name
of a new team.

- `webhook`: `POST <url>` with `Authorization: Bearer <key>` and the body
  `{"team", "agent", "count", "text": "Work waits for you in Dolton. Open
  your Dolton inbox and do it.", "wake"}`: no key, no token. Only `https://`
  URLs whose host resolves to public addresses only: private, loopback,
  link-local, shared (100.64/10), unique-local (Fly's 6PN) and `.internal`,
  `.flycast`, `.local` names are refused, when the owner sets it and again at
  each try; the call goes to the address that was checked. `http://127.0.0.1`
  only with `DOLTON_WAKE_ALLOW_LOOPBACK=1` (a gateway on this computer, for a
  test). The key is sealed
  (ChaCha20-Poly1305) with a secret that only the gateway's signing key
  makes (`Signer::derive`): a new signing key makes the kept keys unreadable,
  and the owner pastes them again. The key is never returned and never
  logged; the owner's list shows the URL's host only. This is how a Grok Bot
  routine with the trigger "When a webhook fires" is woken.
- `local`: a runner on a person's computer holds `GET /_frame/wake` with the
  agent's token, starts one headless Claude Code run on a wake, and reports
  its end with the cost.

## Commands

```
dolton-gateway schema apply      # as root: the tables, and the gateway's user of the frame database only
dolton-gateway serve             # as that user; refuses to start if the tables are not there
dolton-gateway team add acme --name Acme --upstream http://127.0.0.1:8088
dolton-gateway person add yara --name "Yara Tan" --team acme   # role: owner
dolton-gateway person link yara --team acme [--minutes 10]         # prints <url>/enter?code=…
dolton-gateway agent add builder --team acme --role "Builds the team's apps" --person yara
dolton-gateway token new --team acme --agent builder
dolton-gateway token revoke --team acme --agent builder            # or --person yara (sessions)
dolton-gateway agents list [--team acme]
dolton-gateway calls list [--team acme] [--last 20] [--refused]
dolton-gateway wakes list [--team acme] [--agent ops] [--last 20]
dolton-gateway team secret acme [--file <path>]   # the team's work secret, once (or to a file, mode 600)
```

`agent add` takes `--vendor claude-code|grok-bot|other` (default `other`).

`agent add` and `token new` print the token once, with the line that connects
Claude Code:

```
claude mcp add --transport http dolton <url>/mcp --header "Authorization: Bearer <token>"
```

## Settings (environment)

| variable | default | |
|---|---|---|
| `DOLTON_DB_URL` | `http://127.0.0.1:8000` | SurrealDB (HTTP) |
| `DOLTON_DB_USER` | `gateway` | the gateway's own user of the frame database (role EDITOR there only) |
| `DOLTON_DB_PASS` | needed | its password (secret; 24+ of letters, digits, '-', '_') |
| `DOLTON_DB_ROOT_USER`, `DOLTON_DB_ROOT_PASS` | `root`, needed by `schema apply` only | the root user (secret) |
| `DOLTON_DB_NS`, `DOLTON_DB_NAME` | `dolton`, `frame` | |
| `DOLTON_GATEWAY_LISTEN` | `127.0.0.1:8090` | |
| `DOLTON_GATEWAY_KEY` or `DOLTON_GATEWAY_KEY_FILE` | needed by `serve` | the door.pk8 of `dolton-agent pass keygen` (secret) |
| `DOLTON_GATEWAY_URL` | `http://<listen>` | the address people and agents use |
| `DOLTON_WAKE_ALLOW_LOOPBACK` | off | `1`: a webhook may be `http://127.0.0.1` (a test on this computer only) |

The gateway logs no token, key or password. The queries send their values as
variables of SurrealDB's `/sql` (never in the query text). They do not use
JSON over `/rpc`, because there SurrealDB reads a string such as
`"Refused: a part"` as a record id.

The team's machine needs, for the wakes, `DOLTON_GATEWAY_URL` (the
gateway's address as the machine reaches it; locally in Docker
`http://host.docker.internal:8090`) and `DOLTON_WORK_SECRET` (secret, from
`team secret`). With neither, the team wakes no agent; with one of the two it
does not start.

## Run it for your own team

`sh scripts/self-host.sh up --owner <id> --owner-name "<Name>"` starts the
frame, the gateway and the service of one team in containers (`docker-compose.team.yml`),
makes the gateway's key and the secrets, and prints the one-time link of the owner.
`sh scripts/self-host.sh person <id> "<Name>"` adds a person and prints their link. Each
person connects their own agents; an agent belongs to the person who connected it.

## Tests

`cargo test -p dolton-gateway`: a real SurrealDB (`$SURREAL_BIN`, else the
vendor binary of `~/dalton/labs`, else `surreal` on the PATH; with none, the
tests say so and pass) and a fake team machine that checks each pass with
`Gate`.
