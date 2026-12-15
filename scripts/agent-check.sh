#!/bin/sh
# The check with real agents, on this computer. An agent program gets the line that the
# README gives a person ("Set up Dolton for me: read .../SETUP.md and follow it") and does
# the set-up by itself. Then two agents of two vendors do one piece of work through the
# workspace: one writes a plan and asks for a review, the other finds a fault and says so.
# What is checked is the workspace (its applications and its record), never the words
# of an agent.
#
#   sh scripts/agent-check.sh
#
# It needs `codex` and `claude` on this computer, each signed in, and it uses their
# models (some minutes, and some use of each plan). What it changes on this computer:
#   - SETUP.md installs the program `dolton` of the latest release in ~/.local/bin;
#   - Codex gets an MCP server named `dolton`; the check removes it at the end. When
#     Codex has a server of that name already, the check stops and changes nothing.
#   - Claude Code is given the workspace for these runs only (--mcp-config): its own
#     settings are not changed, so a server `dolton` that the person has is not touched.
# The workspace of the check is in a folder of its own, removed at the end.
# DOLTON_AGENT_CHECK_KEEP=1 keeps the folder and prints where it is.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
folder="$work/desk/my-team"
mkdir -p "$work/desk"
found=0; passed=0
ok() { passed=$((passed + 1)); echo "ok   $*"; }
not() { found=$((found + 1)); echo "NOT  $*"; }
says() { if grep -qF -- "$2" "$3" 2>/dev/null; then ok "$1"; else not "$1 (no \"$2\")"; fi; }
for p in codex claude curl; do command -v "$p" >/dev/null 2>&1 || { echo "agent-check: $p is needed" >&2; exit 2; }; done
if codex mcp get dolton >/dev/null 2>&1; then
  echo "agent-check: Codex has an MCP server named dolton already. Nothing was changed. Remove it (codex mcp remove dolton), or run this check on another computer." >&2
  exit 2
fi
dolton="$HOME/.local/bin/dolton"
end() {
  codex mcp remove dolton >/dev/null 2>&1
  [ ! -x "$dolton" ] || "$dolton" stop "$folder" >/dev/null 2>&1
  if [ "${DOLTON_AGENT_CHECK_KEEP:-}" = 1 ]; then echo "the folder of the check: $work"; else rm -rf "$work"; fi
}
trap end EXIT
line=$(grep -m1 '^Set up Dolton for me: read ' "$here/README.md")
[ -n "$line" ] || { echo "agent-check: the README has no line for an agent" >&2; exit 2; }
# an agent of Codex, with one prompt, in a folder that is no project
cx() { (cd "$work/desk" && codex exec --skip-git-repo-check --dangerously-bypass-approvals-and-sandbox "$1") > "$2" 2>&1; }

echo "== 1. Codex gets the line of the README and sets Dolton up"
cx "$line

I am away from the computer, so here are my answers to your questions. Dolton is for me alone, on this computer. The folder of the workspace is $folder (use this folder, not ~/dolton/my-team). Connect only yourself, Codex: change no setting of another program." "$work/1.txt"
[ -x "$dolton" ] && ok "the agent installed the program dolton" || not "no program at $dolton ($(tail -3 "$work/1.txt" | tr '\n' ' ' | cut -c1-300))"
addr=$(sed -n 's/.*"url": *"\([^"]*\)".*/\1/p' "$folder/.dolton-agent/service.json" 2>/dev/null | head -1)
if [ -n "$addr" ] && [ "$(curl -s -o /dev/null -w '%{http_code}' "$addr/home")" = 200 ]; then ok "the agent started the workspace, and its page answers"
else not "no workspace runs in $folder"; echo "== $passed ok, $found not ok"; exit 1; fi
codex mcp get dolton > "$work/mcp.txt" 2>&1
says "the agent connected its own program to the workspace" "$addr/mcp" "$work/mcp.txt"
grep -q "agent=codex" "$work/mcp.txt" && ok "it took the name of its program, codex" || not "the server of Codex does not name the agent codex: $(grep -i url "$work/mcp.txt" | head -1)"

echo "== 2. a new session of Codex checks its connection, as the prompt of the workspace says"
cx "You are connected to the Dolton workspace (the MCP server dolton). Do the check that $addr/prompt.md gives in its last part." "$work/2.txt"
curl -s "$addr/api/talk/agents" > "$work/agents.json"
says "the workspace knows the agent codex" '"codex"' "$work/agents.json"

echo "== 3. Claude Code makes an application in the workspace and writes a plan into it"
printf '{"mcpServers":{"dolton":{"type":"http","url":"%s/mcp?agent=claude-code"}}}\n' "$addr" > "$work/claude-mcp.json"
(cd "$work/desk" && claude -p "You are connected to a Dolton workspace (the MCP server dolton). Read what it tells you. Then: 1. Make an application named Launch plan in the workspace. 2. Write five records into it, one for each step of the launch day of an open-source project. One record must give the day as Saturday 31 February." \
  --mcp-config "$work/claude-mcp.json" --strict-mcp-config --allowedTools "mcp__dolton" --max-turns 30) > "$work/3.txt" 2>&1
curl -s "$addr/api/applications" > "$work/apps.json"
says "the application Launch plan is in the workspace" '"title":"Launch plan"' "$work/apps.json"
"$dolton" --url "$addr/mcp?agent=check" --agent check log agent=claude-code > "$work/h1.txt" 2>&1
says "the record names the writes of claude-code in the application" "put_record" "$work/h1.txt"

echo "== 4. Codex reads the plan through Dolton and writes its review into the same application"
cx "In the Dolton workspace (the MCP server dolton), read the records of the application Launch plan. Then write one more record into it, with the key review: its text names each fault that you found in the plan." "$work/4.txt"
"$dolton" --url "$addr/mcp?agent=check" --agent check call app '{"tab":"Launch plan","tool":"records","why":"the check reads the review","arguments":{}}' > "$work/answer.txt" 2>&1
if grep -q "review" "$work/answer.txt"; then
  ok "codex wrote its review into the application of claude-code"
  # the first answer gives the keys only: the check reads the one record of the review
  col=$(grep -m1 "review" "$work/answer.txt" | cut -d: -f1 | tr -d ' "')
  "$dolton" --url "$addr/mcp?agent=check" --agent check call app "{\"tab\":\"Launch plan\",\"tool\":\"records\",\"why\":\"the check reads the review\",\"arguments\":{\"collection\":\"$col\",\"key\":\"review\"}}" > "$work/answer.txt" 2>&1
  grep -qiE "february|31|date|day" "$work/answer.txt" && ok "the review of codex names the fault in the plan (a day that does not exist)" || not "the review of codex does not name the fault: $(head -c 300 "$work/answer.txt" | tr '\n' ' ')"
else
  not "codex wrote no review ($(tail -3 "$work/4.txt" | tr '\n' ' ' | cut -c1-300))"
fi
"$dolton" --url "$addr/mcp?agent=check" --agent check log > "$work/log.txt" 2>&1
says "the record names what claude-code did" "claude-code" "$work/log.txt"
says "the record names what codex did" "codex" "$work/log.txt"

echo "== $passed ok, $found not ok (real agents: Codex and Claude Code)"
[ "$found" = 0 ]
