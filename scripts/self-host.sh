#!/bin/sh
# A team of several people on a server of its own, in containers (Docker with compose).
#
#   sh scripts/self-host.sh up --owner ana --owner-name "Ana Reyes" [--team northwind]
#        [--name "Northwind Studio"] [--domain dolton.example.com] [--url https://...] [--port 8090] [--bind 127.0.0.1]
#   sh scripts/self-host.sh person ben "Ben Okafor"   # a new person (a member): prints their one-time link
#   sh scripts/self-host.sh person ben "Ben Okafor" --owner   # a new person who is an owner too
#   sh scripts/self-host.sh link ben                  # a new one-time link for a person
#   sh scripts/self-host.sh admin <command ...>       # any command of dolton-gateway
#   sh scripts/self-host.sh down                      # stop; the data stays in its volumes
#
# The first `up` makes the gateway's key and the secrets and keeps them in
# selfhost.local/env (mode 600, not in git; DOLTON_SELFHOST_DIR names another folder). Each person opens their one-time link
# once in a browser. An agent
# is connected by its person, from the app or from the agent's program.
#
# The team has four containers: the frame, the gateway, the team's service and the runner.
# The runner starts the applications that the team installs from a repository (dolton
# install <GitHub link>): it is the one part that holds the socket of Docker.
#
# --domain <name> gives the team HTTPS at that name: Caddy (a fifth container) gets the
# certificate by itself. The name must point to this server, with ports 80 and 443 open.
# An installed application answers at <its name>.<name>: point *.<name> to this server too.
# --url is the address that people and agents use when you put your own HTTPS in front
# of the gateway's port instead (a reverse proxy, or a tunnel such as Tailscale). With
# neither, the address is this server only: http://127.0.0.1:8090.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
dir=${DOLTON_SELFHOST_DIR:-$here/selfhost.local}
env="$dir/env"
die() { echo "self-host: $*" >&2; exit 1; }
compose() { docker compose -f "$here/docker-compose.team.yml" --env-file "$env" "$@"; }
admin() { compose exec -T gateway dolton-gateway "$@"; }
secret() { head -c 32 /dev/urandom | base64 | tr -d '/+=\n'; }
set_var() { # name value: one line of the env file
  grep -v "^$1=" "$env" > "$env.new" || true
  echo "$1=$2" >> "$env.new"
  mv "$env.new" "$env"
  chmod 600 "$env"
}
get_var() { grep "^$1=" "$env" | head -1 | cut -d= -f2-; }

cmd=${1:-}
[ -n "$cmd" ] || die "usage: self-host.sh up|person|link|admin|down (see the head of this file)"
shift
command -v docker >/dev/null 2>&1 || die "Docker is needed (with the compose plugin)"

case "$cmd" in
  up)
    team=team; name=Team; owner=; owner_name=; url=; port=8090; bind=127.0.0.1; domain=
    while [ $# -gt 0 ]; do
      case "$1" in
        --team) team=$2 ;; --name) name=$2 ;; --owner) owner=$2 ;; --owner-name) owner_name=$2 ;;
        --url) url=$2 ;; --port) port=$2 ;; --bind) bind=$2 ;; --domain) domain=$2 ;;
        *) die "no option $1" ;;
      esac
      shift 2
    done
    if [ -n "$domain" ]; then
      echo "$domain" | grep -Eq '^[A-Za-z0-9.-]+$' || die "--domain is a name such as dolton.example.com, with no https:// and no path"
      url="https://$domain"
    fi
    umask 077
    mkdir -p "$dir"
    if [ ! -f "$env" ]; then
      [ -n "$owner" ] || die "the first start needs --owner <id> (letters, digits, dashes) and --owner-name \"<Name>\""
      : > "$env"
      set_var DOLTON_TEAM "$team"
      set_var DOLTON_TEAM_NAME "$name"
      set_var DOLTON_OWNER "$owner"
      set_var DOLTON_OWNER_NAME "${owner_name:-$owner}"
      set_var DOLTON_URL "${url:-http://127.0.0.1:$port}"
      set_var DOLTON_PORT "$port"
      set_var DOLTON_BIND "$bind"
      set_var DOLTON_DB_ROOT_PASS "$(secret)"
      set_var DOLTON_DB_PASS "$(secret)"
      # filled below, once the images exist
      set_var DOLTON_GATEWAY_KEY pending
      set_var DOLTON_PASS_KEY pending
      set_var DOLTON_WORK_SECRET pending
      echo "the settings are in $env (mode 600)"
    fi
    # the key of the runner (a team that started before the runner gets it now)
    [ -n "$(get_var DOLTON_RUNNER_KEY)" ] || set_var DOLTON_RUNNER_KEY "$(secret)$(secret)"
    # a domain given at a later start: HTTPS from now on
    if [ -n "$domain" ]; then
      set_var DOLTON_DOMAIN "$domain"
      set_var DOLTON_URL "$url"
    fi
    # the images of the release; built from this code when DOLTON_BUILD=1, or when the
    # registry has none
    if [ "${DOLTON_BUILD:-}" = 1 ] || ! compose pull frame-db gateway team >/dev/null 2>&1; then
      echo "building the images from the code (some minutes the first time)"
      compose build
    fi
    if [ "$(get_var DOLTON_GATEWAY_KEY)" = pending ]; then
      keys=$(compose run --rm --no-deps -T --entrypoint sh team -c 'dolton-agent pass keygen --out /tmp/k >/dev/null && cat /tmp/k/door.pk8 && echo && cat /tmp/k/door.pub')
      set_var DOLTON_GATEWAY_KEY "$(echo "$keys" | sed -n 1p)"
      set_var DOLTON_PASS_KEY "$(echo "$keys" | sed -n 2p)"
    fi
    compose up -d gateway
    team=$(get_var DOLTON_TEAM)
    i=0
    until admin agents list >/dev/null 2>&1; do
      i=$((i + 1)); [ "$i" -lt 60 ] || die "the gateway did not start: docker compose -f docker-compose.team.yml logs gateway"
      sleep 1
    done
    admin team add "$team" --name "$(get_var DOLTON_TEAM_NAME)" --upstream http://team:8080 >/dev/null 2>&1 || true
    admin person add "$(get_var DOLTON_OWNER)" --name "$(get_var DOLTON_OWNER_NAME)" --team "$team" >/dev/null 2>&1 || true
    if [ "$(get_var DOLTON_WORK_SECRET)" = pending ]; then
      admin team secret "$team" --file /tmp/work.secret >/dev/null
      set_var DOLTON_WORK_SECRET "$(compose exec -T gateway cat /tmp/work.secret)"
      compose exec -T gateway rm -f /tmp/work.secret
    fi
    compose up -d team runner
    if [ -n "$(get_var DOLTON_DOMAIN)" ]; then
      compose --profile https up -d https
      echo "HTTPS: Caddy asks for the certificate of $(get_var DOLTON_DOMAIN) at the first request. The name must point to this server, and ports 80 and 443 must be open."
      echo "An installed application answers at <its name>.$(get_var DOLTON_DOMAIN): point *.$(get_var DOLTON_DOMAIN) to this server too."
    fi
    echo "The team \"$(get_var DOLTON_TEAM_NAME)\" runs at $(get_var DOLTON_URL)."
    echo "The one-time link of $(get_var DOLTON_OWNER) (10 minutes):"
    admin person link "$(get_var DOLTON_OWNER)" --team "$team" | grep -o 'http[^ ]*enter?code=[^ ]*'
    ;;
  person)
    [ -f "$env" ] || die "run up first"
    [ $# -ge 2 ] || die "usage: self-host.sh person <id> \"<Name>\" [--owner]"
    team=$(get_var DOLTON_TEAM)
    # a member connects their own agents; only an owner invites people and changes the team
    role=member
    case "${3:-}" in --owner) role=owner ;; "") ;; *) die "no option $3" ;; esac
    admin person add "$1" --name "$2" --team "$team" --role "$role"
    echo "The one-time link of $1 (10 minutes):"
    admin person link "$1" --team "$team" | grep -o 'http[^ ]*enter?code=[^ ]*'
    ;;
  link)
    [ -f "$env" ] || die "run up first"
    [ $# -ge 1 ] || die "usage: self-host.sh link <id>"
    admin person link "$1" --team "$(get_var DOLTON_TEAM)" | grep -o 'http[^ ]*enter?code=[^ ]*'
    ;;
  admin)
    [ -f "$env" ] || die "run up first"
    admin "$@"
    ;;
  down)
    [ -f "$env" ] || die "nothing to stop"
    compose --profile https down
    ;;
  *) die "no command $cmd: up, person, link, admin or down" ;;
esac
