#!/bin/sh
# The start of a team's machine (the CMD of the Dockerfile). It gives the
# team's volume to the user `dolton`, and runs `dolton-agent team` as that
# user. The team, its owner, its address and the gateway's key come from the
# environment (DOLTON_TEAM, DOLTON_OWNER, DOLTON_PUBLIC_URL, DALTON_PASS_KEY).
set -eu
data=${DOLTON_DATA:-/data}
mkdir -p "$data"
# A restore: a tgz of a team volume's root (`tar czf … -C /data .`) put at
# $data/restore.tgz (for example with `fly ssh sftp put`) replaces the data
# at the next start, before the service reads it. The old data stays beside
# it as <name>.before-restore-<time>; the tgz becomes restore.done-<time>.tgz.
if [ -f "$data/restore.tgz" ]; then
  at=$(date -u +%Y%m%dT%H%M%SZ)
  tar tzf "$data/restore.tgz" >/dev/null
  for d in "$data"/*; do
    case "$d" in
      "$data/restore.tgz" | "$data/lost+found" | *.before-restore-* | *restore.done-*) ;;
      *) [ -e "$d" ] && mv "$d" "$d.before-restore-$at" ;;
    esac
  done
  tar xzf "$data/restore.tgz" -C "$data"
  mv "$data/restore.tgz" "$data/restore.done-$at.tgz"
  [ "$(id -u)" = 0 ] && chown -R dolton:dolton "$data"
  echo "team-start: restored $data from restore.tgz (the old data: *.before-restore-$at)"
fi
if [ "$(id -u)" = 0 ]; then
  chown dolton:dolton "$data"
  exec setpriv --reuid=dolton --regid=dolton --init-groups env HOME=/home/dolton dolton-agent team "$@"
fi
exec dolton-agent team "$@"
