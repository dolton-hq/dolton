#!/bin/sh
# The whole start of a team on a server of its own, as the docs give it (https://www.usedolton.com/docs/team/host-for-a-team/), on this
# computer: the team starts, the owner signs in with the one-time link, the page opens in
# a browser, an agent is connected and calls the team, a second person joins as a member,
# the data stays after a stop and a start, and the team answers over HTTPS.
# It uses a project, ports and a settings folder of its own, and removes them at the end,
# so a team that already runs here is not touched.
#
#   sh scripts/self-host-check.sh                         # the images are built from this code
#   DOLTON_CHECK_RELEASE=1 sh scripts/self-host-check.sh  # the images of the latest release, taken
#                                                         # with no sign-in to the registry, as a stranger takes them
#   DOLTON_CHECK_UPGRADE=1 sh scripts/self-host-check.sh  # the team starts with the images of the latest release
#                                                         # and goes on with this code: a later version keeps the data
#
# It needs Docker with compose, and curl; the step of the page needs Node 22 and Chrome
# (with neither, the step fails; DOLTON_CHECK_ALLOW_SKIP=1 makes it a skip that is printed).
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
port=${DOLTON_CHECK_PORT:-8097}
url=http://127.0.0.1:$port
export COMPOSE_PROJECT_NAME=dolton-selfhost-check
export DOLTON_SELFHOST_DIR="$work/settings"
host() { sh "$here/scripts/self-host.sh" "$@"; }
fail() { echo "self-host-check: $*" >&2; exit 1; }
end() {
  if [ -f "$DOLTON_SELFHOST_DIR/env" ]; then
    docker compose -f "$here/docker-compose.team.yml" --env-file "$DOLTON_SELFHOST_DIR/env" --profile https down -v >/dev/null 2>&1 || true
  fi
  rm -rf "$work"
}
trap end EXIT
if [ "${DOLTON_CHECK_RELEASE:-0}" = 1 ] || [ "${DOLTON_CHECK_UPGRADE:-0}" = 1 ]; then
  # a settings folder of Docker with no sign-in in it: the registry sees a stranger
  real=${DOCKER_CONFIG:-$HOME/.docker}
  export DOCKER_CONFIG="$work/docker"
  mkdir -p "$DOCKER_CONFIG"
  docker compose version >/dev/null 2>&1 || ln -s "$real/cli-plugins" "$DOCKER_CONFIG/cli-plugins"
  unset DOLTON_BUILD
  echo "0. the images of the release come with no sign-in"
  for image in $(sed -n 's/.*image: *\${DOLTON_[A-Z]*_IMAGE:-\(.*\)}.*/\1/p' "$here/docker-compose.team.yml" | sort -u); do
    docker pull -q "$image" >/dev/null 2>"$work/pull.err" || fail "the image $image did not come: $(tail -1 "$work/pull.err")"
  done
else
  # this code, not the images of the last release
  export DOLTON_BUILD=1
fi
field() { # name: the value of a text field in the JSON on stdin
  sed -n "s/.*\"$1\":\"\\([^\"]*\\)\".*/\\1/p" | head -1
}
link_of() { grep -o 'http[^ ]*enter?code=[^ ]*' | tail -1; }

echo "1. the start"
host up --owner ana --owner-name "Ana Reyes" --name "Northwind Studio" --port "$port" > "$work/up.txt" 2>"$work/up.err" \
  || { tail -40 "$work/up.err" >&2; fail "the start failed"; }
[ "$(curl -s -o /dev/null -w '%{http_code}' "$url/health")" = 200 ] || fail "the gateway does not answer at $url/health"
[ -n "${DOLTON_BUILD:-}" ] || ! grep -q "building the images" "$work/up.txt" || fail "the start built the images: it did not take the images of the release"

echo "1b. a visitor with no sign-in gets a page that says what to do, and no data"
page() { # the options of page-check.mjs: 0 when the page is clean; a skip is printed or fails
  code=0
  if command -v node >/dev/null 2>&1; then node "$here/scripts/page-check.mjs" "$@" > "$work/page.txt" 2>&1 || code=$?; else code=3; echo "no node" > "$work/page.txt"; fi
  case $code in
    0) ;;
    3) [ "${DOLTON_CHECK_ALLOW_SKIP:-}" = 1 ] && echo "SKIPPED the page in a browser: $(tail -1 "$work/page.txt")" || fail "the page was not checked in a browser: $(tail -1 "$work/page.txt")" ;;
    *) cat "$work/page.txt" >&2; fail "the page has a finding" ;;
  esac
}
# (with DOLTON_CHECK_UPGRADE the pages of the release are not judged here: step 5 judges
# the pages of this code, after the later version)
[ "${DOLTON_CHECK_UPGRADE:-0}" = 1 ] || page "$url/" --plain --has "one-time link"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$url/api/workspace")" = 401 ] || fail "a visitor with no sign-in reads the workspace"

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

echo "2b. the page of the team in a browser"
[ "${DOLTON_CHECK_UPGRADE:-0}" = 1 ] || page "$url/home" --enter "$(host link ana)" --has "Northwind Studio" --has "Ana Reyes"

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
for tool in agents setup app; do
  grep -q "\"name\":\"$tool\"" "$work/tools" || fail "the agent has no tool $tool: $(head -c 300 "$work/tools")"
done
# the agent makes an application, writes a record of it and reads it back: the store works on the server
call '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"setup","arguments":{"make":"Hello"}}}' -H "Mcp-Session-Id: $session" > "$work/make"
grep -q 'Hello' "$work/make" || fail "the agent could not make an application: $(head -c 300 "$work/make")"
call '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"app","arguments":{"tab":"Hello","tool":"put_record","why":"the self-host check","arguments":{"collection":"items","key":"hello","value":{"text":"The self-host check wrote this."}}}}}' -H "Mcp-Session-Id: $session" > "$work/write"
grep -q 'is set' "$work/write" || fail "the agent could not write a record: $(head -c 300 "$work/write")"
read_rec='{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"app","arguments":{"tab":"Hello","tool":"records","why":"the self-host check","arguments":{"collection":"items"}}}}'
call "$read_rec" -H "Mcp-Session-Id: $session" > "$work/read"
grep -q 'The self-host check wrote this' "$work/read" || fail "the agent could not read its record: $(head -c 300 "$work/read")"
[ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Authorization: Bearer dolton_wrong' -H 'content-type: application/json' -d '{}' "$url/mcp")" = 401 ] \
  || fail "a wrong key was not refused"

echo "4. a second person joins as a member"
host person ben "Ben Okafor" > "$work/ben.txt" 2>&1 || { cat "$work/ben.txt" >&2; fail "the second person was not added"; }
grep -q 'as member' "$work/ben.txt" || fail "the second person is not a member: $(cat "$work/ben.txt")"
link=$(link_of < "$work/ben.txt")
[ "$(curl -s -c "$work/ben" -o /dev/null -w '%{http_code}' "$link")" = 303 ] || fail "the link of the second person did not sign in"
curl -s -b "$work/ben" "$url/_frame/team" | grep -q '"owner":false' || fail "the second person is an owner"

if [ "${DOLTON_CHECK_UPGRADE:-0}" = 1 ]; then
  echo "5. a later version (this code) keeps the data and the sign-ins"
  export DOLTON_BUILD=1
else
  echo "5. the data stays after a stop and a start"
fi
host down >/dev/null 2>&1
host up --port "$port" > "$work/up2.txt" 2>&1 || { tail -40 "$work/up2.txt" >&2; fail "the second start failed"; }
curl -s -b "$work/ana" "$url/_frame/agents" | grep -q '"name":"codex"' || fail "the agent is gone after a stop and a start"
call '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"self-host-check","version":"1"}}}' -D "$work/head2" > /dev/null
session=$(tr -d '\r' < "$work/head2" | sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: //p' | head -1)
call "$read_rec" -H "Mcp-Session-Id: $session" > "$work/read2"
grep -q 'The self-host check wrote this' "$work/read2" || fail "the record is gone after a stop and a start: $(head -c 300 "$work/read2")"
if [ "${DOLTON_CHECK_UPGRADE:-0}" = 1 ]; then
  page "$url/" --plain --has "one-time link"
  page "$url/home" --enter "$(host link ana)" --has "Northwind Studio" --has "Ana Reyes" --has "codex"
  curl -s -b "$work/ana" "$url/_frame/team" | grep -q '"owner":true' || fail "the sign-in of the owner is gone after the later version"
fi

echo "5b. a copy of the data, and the way back (the commands of the docs, Keep the data)"
copy="$work/copy"; mkdir -p "$copy"
vol=${COMPOSE_PROJECT_NAME}
host down >/dev/null 2>&1
for v in team_data frame_data; do
  docker run --rm -v "${vol}_$v":/data -v "$copy":/out debian:trixie-slim tar czf /out/$v.tgz -C /data . >/dev/null 2>"$work/copy.err" || fail "no copy of $v: $(tail -1 "$work/copy.err")"
done
# the data is lost: the record of the agent is gone
host up --port "$port" >/dev/null 2>&1
call '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"self-host-check","version":"1"}}}' -D "$work/head3" > /dev/null
session=$(tr -d '\r' < "$work/head3" | sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: //p' | head -1)
call '{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"app","arguments":{"tab":"Hello","tool":"remove_record","why":"the self-host check","person_said_yes":true,"arguments":{"collection":"items","key":"hello"}}}}' -H "Mcp-Session-Id: $session" > "$work/del"
host down >/dev/null 2>&1
for v in team_data frame_data; do
  docker run --rm -v "${vol}_$v":/data -v "$copy":/out debian:trixie-slim sh -c "rm -rf /data/* && tar xzf /out/$v.tgz -C /data" >/dev/null 2>"$work/copy.err" || fail "the copy of $v did not go back: $(tail -1 "$work/copy.err")"
done
host up --port "$port" > "$work/up4.txt" 2>&1 || { tail -40 "$work/up4.txt" >&2; fail "the start after the copy went back failed"; }
call '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"self-host-check","version":"1"}}}' -D "$work/head4" > /dev/null
session=$(tr -d '\r' < "$work/head4" | sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: //p' | head -1)
[ -n "$session" ] || fail "the key of the agent does not work after the copy went back"
call "$read_rec" -H "Mcp-Session-Id: $session" > "$work/read3"
grep -q 'The self-host check wrote this' "$work/read3" || fail "the record is not back after the copy went back: $(head -c 300 "$work/read3")"

echo "6. HTTPS with --domain (the name localhost, and a certificate of Caddy's own)"
export DOLTON_HTTPS_BIND=127.0.0.1 DOLTON_HTTP_PORT=$((port + 1)) DOLTON_HTTPS_PORT=$((port + 2))
host up --port "$port" --domain localhost > "$work/up3.txt" 2>&1 || { tail -40 "$work/up3.txt" >&2; fail "the start with --domain failed"; }
secure=https://localhost:$DOLTON_HTTPS_PORT
i=0
until [ "$(curl -sk -o /dev/null -w '%{http_code}' "$secure/health")" = 200 ]; do
  i=$((i + 1)); [ "$i" -lt 30 ] || fail "the team does not answer over HTTPS at $secure/health"
  sleep 1
done
link=$(link_of < "$work/up3.txt")
case "$link" in https://localhost/enter*) ;; *) fail "the link of a team with a domain is not an HTTPS link: $link" ;; esac
[ "$(curl -sk -o /dev/null -w '%{http_code}' "$secure/enter?${link#*\?}")" = 303 ] || fail "the one-time link did not sign in over HTTPS"

echo "self-host-check: ok"
