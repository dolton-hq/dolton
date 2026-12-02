#!/bin/sh
# The whole start of a team on a server of its own, as docs/details.md gives it, on this
# computer: the images are built, the team starts, the owner signs in with the one-time
# link, an agent is connected and calls the team, and a second person joins as a member.
# It uses a project, a port and a settings folder of its own, and removes them at the end,
# so a team that already runs here is not touched.
#
#   sh scripts/self-host-check.sh          # in apps/; needs Docker with compose, and curl
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
port=${DOLTON_CHECK_PORT:-8097}
url=http://127.0.0.1:$port
export COMPOSE_PROJECT_NAME=dolton-selfhost-check
# this code, not the images of the last release
export DOLTON_BUILD=1
export DOLTON_SELFHOST_DIR="$work/settings"
host() { sh "$here/scripts/self-host.sh" "$@"; }
fail() { echo "self-host-check: $*" >&2; exit 1; }
end() {
  if [ -f "$DOLTON_SELFHOST_DIR/env" ]; then
    docker compose -f "$here/docker-compose.team.yml" --env-file "$DOLTON_SELFHOST_DIR/env" down -v >/dev/null 2>&1 || true
  fi
  rm -rf "$work"
}
trap end EXIT
field() { # name: the value of a text field in the JSON on stdin
  sed -n "s/.*\"$1\":\"\\([^\"]*\\)\".*/\\1/p" | head -1
}
link_of() { grep -o 'http[^ ]*enter?code=[^ ]*' | tail -1; }

echo "1. the start"
host up --owner ana --owner-name "Ana Reyes" --name "Northwind Studio" --port "$port" > "$work/up.txt" 2>"$work/up.err" \
  || { tail -40 "$work/up.err" >&2; fail "the start failed"; }
[ "$(curl -s -o /dev/null -w '%{http_code}' "$url/health")" = 200 ] || fail "the gateway does not answer at $url/health"

echo "2. the owner signs in with the one-time link"
link=$(link_of < "$work/up.txt"); [ -n "$link" ] || fail "the start printed no one-time link"
[ "$(curl -s -c "$work/ana" -o /dev/null -w '%{http_code}' "$link")" = 303 ] || fail "the one-time link did not sign in"
team=$(curl -s -b "$work/ana" "$url/_frame/team")
echo "$team" | grep -q '"owner":true' || fail "the first person is not an owner: $team"
echo "$team" | grep -q 'Northwind Studio' || fail "the team has not its name: $team"
# (the gateway sends a signed-in person from / to the page of their workspace, /home)
[ "$(curl -s -L -b "$work/ana" -o "$work/home.html" -w '%{http_code}' "$url/")" = 200 ] || fail "the page of the team did not load"
grep -q "Dolton" "$work/home.html" || fail "the page of the team is not the page of a workspace"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$link")" != 303 ] || fail "a one-time link worked a second time"

echo "3. the owner connects an agent, and the agent calls the team"
made=$(curl -s -b "$work/ana" -H 'content-type: application/json' -H "Origin: $url" \
  -d '{"name":"codex","role":"reviews code","vendor":"other"}' "$url/_frame/agents")
token=$(echo "$made" | field token); [ -n "$token" ] || fail "no key for the agent"
call() { # the JSON of a request, and more options of curl
  body=$1; shift
  curl -s -H "Authorization: Bearer $token" -H 'content-type: application/json' \
    -H 'accept: application/json, text/event-stream' "$@" -d "$body" "$url/mcp"
}
call '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"self-host-check","version":"1"}}}' \
  -D "$work/head" > "$work/init"
grep -q 'You are the agent codex' "$work/init" || fail "the agent got no words of the team: $(head -c 300 "$work/init")"
grep -q 'Ana Reyes' "$work/init" || fail "the agent does not know its person"
session=$(tr -d '\r' < "$work/head" | sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: //p' | head -1)
[ -n "$session" ] || fail "no session for the agent"
call '{"jsonrpc":"2.0","method":"notifications/initialized"}' -H "Mcp-Session-Id: $session" >/dev/null
call '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' -H "Mcp-Session-Id: $session" > "$work/tools"
for tool in agents message wait_for_work files app; do
  grep -q "\"name\":\"$tool\"" "$work/tools" || fail "the agent has no tool $tool: $(head -c 300 "$work/tools")"
done
# the agent writes a file of the team and reads it back: the drive works on the server
call '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"files","arguments":{"command":"write","path":"/drive/team/hello.md","text":"The self-host check wrote this."}}}' -H "Mcp-Session-Id: $session" > "$work/write"
grep -q 'version 1' "$work/write" || fail "the agent could not write a file: $(head -c 300 "$work/write")"
call '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"files","arguments":{"command":"read","path":"/drive/team/hello.md"}}}' -H "Mcp-Session-Id: $session" > "$work/read"
grep -q 'The self-host check wrote this' "$work/read" || fail "the agent could not read its file: $(head -c 300 "$work/read")"
[ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Authorization: Bearer dolton_wrong' -H 'content-type: application/json' -d '{}' "$url/mcp")" = 401 ] \
  || fail "a wrong key was not refused"

echo "4. a second person joins as a member"
host person ben "Ben Okafor" > "$work/ben.txt" 2>&1 || { cat "$work/ben.txt" >&2; fail "the second person was not added"; }
grep -q 'as member' "$work/ben.txt" || fail "the second person is not a member: $(cat "$work/ben.txt")"
link=$(link_of < "$work/ben.txt")
[ "$(curl -s -c "$work/ben" -o /dev/null -w '%{http_code}' "$link")" = 303 ] || fail "the link of the second person did not sign in"
curl -s -b "$work/ben" "$url/_frame/team" | grep -q '"owner":false' || fail "the second person is an owner"

echo "5. the data stays after a stop and a start"
host down >/dev/null 2>&1
host up --port "$port" > "$work/up2.txt" 2>&1 || { tail -40 "$work/up2.txt" >&2; fail "the second start failed"; }
curl -s -b "$work/ana" "$url/_frame/agents" | grep -q '"name":"codex"' || fail "the agent is gone after a stop and a start"
call '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"self-host-check","version":"1"}}}' -D "$work/head2" > /dev/null
session=$(tr -d '\r' < "$work/head2" | sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: //p' | head -1)
call '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"files","arguments":{"command":"read","path":"/drive/team/hello.md"}}}' -H "Mcp-Session-Id: $session" > "$work/read2"
grep -q 'The self-host check wrote this' "$work/read2" || fail "the file is gone after a stop and a start: $(head -c 300 "$work/read2")"

echo "self-host-check: ok"
