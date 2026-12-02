-- The frame of hosted Dolton: who is in which team, which agents work for
-- them, the tokens that let them in, and the log of their calls.
-- The app records stay in each team's own store; they are not here.
--
-- `dolton-gateway schema apply` (and `serve`, at start) runs this file
-- after `DEFINE NAMESPACE / USE NS / DEFINE DATABASE / USE DB` of its
-- settings (DOLTON_DB_NS, DOLTON_DB_NAME). Every statement can run again.

-- A team: one team's machine, at its upstream address.
-- The record id is the team id (`team:acme`), the `ws` of the passes.
DEFINE TABLE IF NOT EXISTS team SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS name     ON team TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD IF NOT EXISTS upstream ON team TYPE string
  ASSERT string::starts_with($value, 'http://') OR string::starts_with($value, 'https://');
DEFINE FIELD IF NOT EXISTS created  ON team TYPE datetime DEFAULT time::now();
-- The SHA-256 of the team's work secret: the team's machine sends it when it
-- tells the gateway that work waits for an agent (`POST /_frame/work`).
DEFINE FIELD IF NOT EXISTS work_hash ON team TYPE option<string>;
-- The runner behind feeds and jobs (`runner.rs`): when the team is due next, in
-- milliseconds (0 or none: nothing is due), and what its machine answered last.
DEFINE FIELD IF NOT EXISTS due_at       ON team TYPE option<int>;
DEFINE FIELD IF NOT EXISTS runner_at    ON team TYPE option<int>;
DEFINE FIELD IF NOT EXISTS runner_ok    ON team TYPE option<bool>;
DEFINE FIELD IF NOT EXISTS runner_fails ON team TYPE option<int>;

-- A person. The record id is the person id (`person:yara`), the `sub` of a person's pass.
DEFINE TABLE IF NOT EXISTS person SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS name    ON person TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD IF NOT EXISTS created ON person TYPE datetime DEFAULT time::now();
-- The address a person signs in with (Google, GitHub), in lower case.
DEFINE FIELD IF NOT EXISTS email   ON person TYPE option<string>;
DEFINE INDEX IF NOT EXISTS person_email ON person FIELDS email;

-- A person in a team, with a role. An owner changes each agent of the team and its people;
-- a member (a person who came by an invite) changes their own agents only.
DEFINE TABLE IF NOT EXISTS member SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS person  ON member TYPE record<person>;
DEFINE FIELD IF NOT EXISTS team    ON member TYPE record<team>;
-- OVERWRITE: a frame of before knew the role owner only
DEFINE FIELD OVERWRITE role        ON member TYPE string ASSERT $value IN ['owner', 'member'];
DEFINE FIELD IF NOT EXISTS created ON member TYPE datetime DEFAULT time::now();
DEFINE INDEX IF NOT EXISTS member_once ON member FIELDS team, person UNIQUE;

-- An agent of a team: its name (the `sub` of its pass), its role sentence,
-- and the person it works for.
DEFINE TABLE IF NOT EXISTS agent SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS name    ON agent TYPE string ASSERT string::len($value) > 0;
DEFINE FIELD IF NOT EXISTS role    ON agent TYPE string;
DEFINE FIELD IF NOT EXISTS person  ON agent TYPE record<person>;
DEFINE FIELD IF NOT EXISTS team    ON agent TYPE record<team>;
DEFINE FIELD IF NOT EXISTS created ON agent TYPE datetime DEFAULT time::now();
-- The agent's program. OVERWRITE: the list grew (codex, cursor). 'gemini' stays allowed for a
-- row of an older version; the gateway makes none (`frame::VENDORS`), and the app shows such
-- an agent as another program.
DEFINE FIELD OVERWRITE vendor  ON agent TYPE string DEFAULT 'other'
  ASSERT $value IN ['claude-code', 'grok-bot', 'codex', 'cursor', 'gemini', 'other'];
-- How the gateway wakes the agent when work waits for it (none: it does not).
-- webhook: a POST to wake_url with `Authorization: Bearer <key>`; wake_key is
-- the key sealed with a secret of the gateway's signing key, never the key.
-- local: a runner on a person's computer holds a request (`GET /_frame/wake`).
DEFINE FIELD IF NOT EXISTS wake_kind ON agent TYPE option<string>
  ASSERT $value = NONE OR $value IN ['webhook', 'local'];
DEFINE FIELD IF NOT EXISTS wake_url  ON agent TYPE option<string>;
DEFINE FIELD IF NOT EXISTS wake_key  ON agent TYPE option<string>;
DEFINE INDEX IF NOT EXISTS agent_once ON agent FIELDS team, name UNIQUE;
-- the agents made before `vendor` was in the schema
UPDATE agent SET vendor = 'other' WHERE vendor = NONE RETURN NONE;

-- A token: the SHA-256 of it only (hex), never the token.
-- kind agent: an agent's token (`agent` set; `person` is the person it works for).
-- kind person: a person's browser session (`person` set; it ends at `expires`).
DEFINE TABLE IF NOT EXISTS token SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS hash      ON token TYPE string ASSERT string::len($value) = 64;
DEFINE FIELD IF NOT EXISTS kind      ON token TYPE string ASSERT $value IN ['agent', 'person'];
DEFINE FIELD IF NOT EXISTS team      ON token TYPE record<team>;
DEFINE FIELD IF NOT EXISTS person    ON token TYPE record<person>;
DEFINE FIELD IF NOT EXISTS agent     ON token TYPE option<record<agent>>;
DEFINE FIELD IF NOT EXISTS created   ON token TYPE datetime DEFAULT time::now();
DEFINE FIELD IF NOT EXISTS expires   ON token TYPE option<datetime>;
DEFINE FIELD IF NOT EXISTS revoked   ON token TYPE option<datetime>;
DEFINE FIELD IF NOT EXISTS last_used ON token TYPE option<datetime>;
-- An agent can have more than one live token: NONE is the token the owner
-- pasted where the agent runs; local is the token of one computer that wakes
-- the agent (the switch "Wake it on this Mac"), made and revoked by that app.
DEFINE FIELD IF NOT EXISTS purpose   ON token TYPE option<string>
  ASSERT $value = NONE OR $value IN ['local'];
DEFINE INDEX IF NOT EXISTS token_hash ON token FIELDS hash UNIQUE;

-- A one-time code of a person's link (`/enter?code=`): the SHA-256 of it
-- only; it works once (`used`), until `expires`.
DEFINE TABLE IF NOT EXISTS enter_code SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS hash    ON enter_code TYPE string ASSERT string::len($value) = 64;
DEFINE FIELD IF NOT EXISTS person  ON enter_code TYPE record<person>;
DEFINE FIELD IF NOT EXISTS team    ON enter_code TYPE record<team>;
DEFINE FIELD IF NOT EXISTS created ON enter_code TYPE datetime DEFAULT time::now();
DEFINE FIELD IF NOT EXISTS expires ON enter_code TYPE datetime;
DEFINE FIELD IF NOT EXISTS used    ON enter_code TYPE option<datetime>;
DEFINE INDEX IF NOT EXISTS enter_code_hash ON enter_code FIELDS hash UNIQUE;

-- A call of work through the gateway: an MCP `tools/call` (what = the tool
-- name), or a write to an `/api/` address (what = method and path). No
-- arguments and no results, only the words of a refusal or an error.
DEFINE TABLE IF NOT EXISTS call SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS at       ON call TYPE datetime DEFAULT time::now();
DEFINE FIELD IF NOT EXISTS team     ON call TYPE record<team>;
DEFINE FIELD IF NOT EXISTS who_kind ON call TYPE string ASSERT $value IN ['agent', 'person'];
DEFINE FIELD IF NOT EXISTS who      ON call TYPE string;
DEFINE FIELD IF NOT EXISTS what     ON call TYPE string;
DEFINE FIELD IF NOT EXISTS outcome  ON call TYPE string ASSERT $value IN ['ok', 'refused', 'error'];
DEFINE FIELD IF NOT EXISTS words    ON call TYPE option<string>;
DEFINE FIELD IF NOT EXISTS status   ON call TYPE int;
DEFINE FIELD IF NOT EXISTS ms       ON call TYPE int;
DEFINE INDEX IF NOT EXISTS call_at  ON call FIELDS at;
DEFINE INDEX IF NOT EXISTS call_who ON call FIELDS team, who_kind, who;

-- A wake of one agent: when, how (webhook or local), how many items waited,
-- and how it went. outcome: waiting (not yet delivered), retrying (a webhook
-- that failed and is tried again), sent (delivered), failed, and for a run
-- that a local runner reports: done or stopped (with its cost and turns).
-- No key and no token.
DEFINE TABLE IF NOT EXISTS wake SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS at       ON wake TYPE datetime DEFAULT time::now();
DEFINE FIELD IF NOT EXISTS team     ON wake TYPE record<team>;
DEFINE FIELD IF NOT EXISTS agent    ON wake TYPE string;
DEFINE FIELD IF NOT EXISTS kind     ON wake TYPE string ASSERT $value IN ['webhook', 'local'];
DEFINE FIELD IF NOT EXISTS count    ON wake TYPE int;
-- A run that a local runner reports: done, failed, stopped (a limit), asked
-- (it ended with a question to a person), busy (the session was open in
-- Claude Code on that computer: no run, the work waits). OVERWRITE: the list grew.
DEFINE FIELD OVERWRITE outcome  ON wake TYPE string
  ASSERT $value IN ['waiting', 'retrying', 'sent', 'failed', 'done', 'stopped', 'asked', 'busy'];
DEFINE FIELD IF NOT EXISTS tries    ON wake TYPE int DEFAULT 0;
DEFINE FIELD IF NOT EXISTS status   ON wake TYPE option<int>;
DEFINE FIELD IF NOT EXISTS words    ON wake TYPE option<string>;
DEFINE FIELD IF NOT EXISTS cost_usd ON wake TYPE option<float>;
DEFINE FIELD IF NOT EXISTS turns    ON wake TYPE option<int>;
DEFINE FIELD IF NOT EXISTS ms       ON wake TYPE option<int>;
DEFINE FIELD IF NOT EXISTS ended    ON wake TYPE option<datetime>;
-- The items the wake was for (`<tab>#<thread>#<last message>` of the team's
-- inbox): an item gets 3 wakes at most.
DEFINE FIELD IF NOT EXISTS items    ON wake TYPE option<array<string>>;
DEFINE INDEX IF NOT EXISTS wake_who ON wake FIELDS team, agent, at;

-- A person who signed in and whom no team knows: they ask for a team. The
-- owner of the service reads the list and makes the team (`scripts/team-new.sh`).
-- One row for each address; `asked` counts the sign-ins.
DEFINE TABLE IF NOT EXISTS request SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS email    ON request TYPE string;
DEFINE FIELD IF NOT EXISTS provider ON request TYPE string;
DEFINE FIELD IF NOT EXISTS at       ON request TYPE datetime DEFAULT time::now();
DEFINE FIELD IF NOT EXISTS last     ON request TYPE datetime DEFAULT time::now();
DEFINE FIELD IF NOT EXISTS asked    ON request TYPE int DEFAULT 1;
DEFINE INDEX IF NOT EXISTS request_email ON request FIELDS email UNIQUE;

-- A spare team: its machine is ready and nobody owns it yet. The first sign-in of a
-- person whom no team knows takes one (`frame::claim_spare`): the person becomes its
-- owner under the id that the machine has as its owner (`owner-<team>`).
DEFINE FIELD IF NOT EXISTS spare ON team TYPE option<bool>;

-- An agent that its person took out of every workspace: it stays connected to Dolton
-- (its tokens and its wake stay) and it works in no team until the person puts it in one.
DEFINE FIELD IF NOT EXISTS out ON agent TYPE option<bool>;

-- An invite to one workspace (`/_frame/invites`, `/join`): a link that the owner gives to
-- one person. It works one time; the person who uses it gives their name and is in the
-- workspace. `hash`: SHA-256 hex of the code (the code itself is never kept).
DEFINE TABLE IF NOT EXISTS invite SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS hash    ON invite TYPE string ASSERT string::len($value) = 64;
DEFINE FIELD IF NOT EXISTS team    ON invite TYPE record<team>;
DEFINE FIELD IF NOT EXISTS by      ON invite TYPE record<person>;
DEFINE FIELD IF NOT EXISTS created ON invite TYPE datetime DEFAULT time::now();
DEFINE FIELD IF NOT EXISTS expires ON invite TYPE datetime;
DEFINE FIELD IF NOT EXISTS used    ON invite TYPE option<datetime>;
DEFINE FIELD IF NOT EXISTS person  ON invite TYPE option<record<person>>;
DEFINE INDEX IF NOT EXISTS invite_hash ON invite FIELDS hash UNIQUE;
