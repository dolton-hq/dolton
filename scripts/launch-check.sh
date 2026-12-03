#!/bin/sh
# The check before a launch: each thing that a new person meets, done as that person does
# it, and each thing that the README says, tried. It goes on after a finding and prints
# each one, so one run gives the whole list.
#
#   sh scripts/launch-check.sh                    # all parts, with this code (the program and the images are built)
#   sh scripts/launch-check.sh --release          # all parts, as a stranger gets them now: the install line, the
#                                                 # latest release, the images of the registry with no sign-in
#   sh scripts/launch-check.sh [--release] repo one team    # some parts only
#
# The parts:
#   repo   the files of the project: the licence, the version, each link and each path
#          that a page names, each command that a page gives; with --release also the
#          release, its files and the images
#   one    one person on this computer: the install, the start, the page in a browser,
#          two agents that share a file and a message, a stop and a second start
#   team   a team on a server (Docker): scripts/self-host-check.sh, with the page in a
#          browser and HTTPS
# A real agent that follows SETUP.md is a check of its own: scripts/agent-check.sh.
#
# It needs curl; `one` needs cargo (or --release) and, for the page, Node 22 and Chrome;
# `team` needs Docker with compose. A part that cannot run here is a finding, not a
# skip: DOLTON_CHECK_ALLOW_SKIP=1 makes it a skip that is printed.
set -u
here=$(cd "$(dirname "$0")/.." && pwd)
repo=${DOLTON_REPO:-dolton-hq/dolton}
release=0; parts=""
for a in "$@"; do
  case "$a" in
    --release) release=1 ;;
    repo | one | team) parts="$parts $a" ;;
    *) echo "launch-check: no part $a: repo, one or team" >&2; exit 2 ;;
  esac
done
[ -n "$parts" ] || parts="repo one team"
work=$(mktemp -d)
found=0; passed=0; skipped=0
ok() { passed=$((passed + 1)); echo "ok   $*"; }
not() { found=$((found + 1)); echo "NOT  $*"; }
# A question to the API of GitHub. GitHub limits the questions that one address asks with
# no sign-in, and its own runners share their addresses: a run there gives its token
# (GITHUB_TOKEN). A stranger asks with no sign-in, as before.
api() {
  if [ -n "${GITHUB_TOKEN:-}" ]; then curl -s -m 20 -H "Authorization: Bearer $GITHUB_TOKEN" "https://api.github.com/$1"
  else curl -s -m 20 "https://api.github.com/$1"; fi
}
skip() {
  if [ "${DOLTON_CHECK_ALLOW_SKIP:-}" = 1 ]; then skipped=$((skipped + 1)); echo "SKIPPED  $*"; else not "$* (cannot run here)"; fi
}
# is <what> <command...>: ok when the command passes
is() { what=$1; shift; if "$@" >/dev/null 2>&1; then ok "$what"; else not "$what"; fi; }
# says <what> <text> <file>: ok when the file has the text
says() { if grep -qF -- "$2" "$3" 2>/dev/null; then ok "$1"; else not "$1 (no \"$2\": $(head -c 200 "$3" 2>/dev/null | tr '\n' ' '))"; fi; }
status() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml" | head -1)
stop_one=""
end() { [ -z "$stop_one" ] || sh -c "$stop_one" >/dev/null 2>&1; rm -rf "$work"; }
trap end EXIT

part_repo() {
  echo "== repo: the files of the project"
  says "the licence is Apache 2.0" "Apache License" "$here/LICENSE"
  says "the version $version is the first of CHANGELOG.md" "## $version" "$here/CHANGELOG.md"
  [ "$(grep -m1 '^## ' "$here/CHANGELOG.md")" = "## $version" ] || not "CHANGELOG.md starts with $(grep -m1 '^## ' "$here/CHANGELOG.md"), and the code is $version"
  # each link of a page to a file of the project, and each path that a page, a script or
  # a workflow names
  # (not this file: it holds the patterns of the search, which are no paths)
  (cd "$here" && git ls-files '*.md' '*.sh' '*.yml' '*.mjs' 'install.sh' | grep -v '^scripts/launch-check.sh$') > "$work/texts"
  bad=""
  while read -r f; do
    for l in $(grep -o '\]([^)#: ]*[)#]' "$here/$f" 2>/dev/null | sed 's/^](//; s/[)#]$//'); do
      [ -z "$l" ] || [ -e "$here/$(dirname "$f")/$l" ] || bad="$bad $f->$l"
    done
    for p in $(grep -oE '(^|[^A-Za-z0-9_./-])(scripts|docs|crates)/[A-Za-z0-9_./-]+' "$here/$f" 2>/dev/null | sed -E 's/^[^sdc]*//; s/[.,:;]+$//'); do
      [ -e "$here/$p" ] || bad="$bad $f->$p"
    done
  done < "$work/texts"
  if [ -z "$bad" ]; then ok "each link and each path that a page names exists"; else not "a page names a file that is not there:$bad"; fi
  # words of the private repository that this code came from
  stale=$(cd "$here" && git grep -nE 'in apps/|apps/selfhost|apps/scripts|docs/details\.md|open/files' -- . ':!scripts/launch-check.sh' | head -5)
  if [ -z "$stale" ]; then ok "no path of another repository in a page or a script"; else not "a path of another repository: $(echo "$stale" | tr '\n' ' ')"; fi
  # each address of the web that a page for people gives (not an example, not this computer)
  if [ "$release" = 1 ]; then
    dead=""
    for u in $(cat "$here/README.md" "$here/SETUP.md" "$here/CONTRIBUTING.md" "$here/SECURITY.md" | grep -oE 'https://[A-Za-z0-9./_?=&%#-]+' | sed -E 's/[.,)]+$//' | grep -vE 'example\.com|<|localhost|127\.0\.0\.1|https://\.\.\.' | sort -u); do
      c=$(status -L -m 20 "$u"); [ "$c" -lt 400 ] 2>/dev/null && [ "$c" != 000 ] || dead="$dead $u($c)"
    done
    if [ -z "$dead" ]; then ok "each web address in the pages answers"; else not "a web address does not answer:$dead"; fi
    # the release that the install line takes
    api "repos/$repo/releases/latest" > "$work/release.json"
    tag=$(sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' "$work/release.json" | head -1)
    if [ "$tag" = "v$version" ]; then ok "the latest release is v$version, the version of the code"; else not "the latest release is ${tag:-none}, and the code is $version"; fi
    for t in aarch64-apple-darwin x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
      says "the release has the program for $t, with its sum" "dolton-$t.tar.gz.sha256" "$work/release.json"
    done
    api "repos/$repo" > "$work/repo.json"
    says "GitHub reads the licence as Apache-2.0" '"spdx_id": "Apache-2.0"' "$work/repo.json"
    grep -q '"description": *"[^"]' "$work/repo.json" && ok "the repository has a description" || not "the repository has no description"
    grep -A3 '"topics"' "$work/repo.json" | grep -q '"[a-z]' && ok "the repository has topics, so a search finds it" || not "the repository has no topics"
    # the images of a team, with no sign-in, for Intel and ARM
    for img in dolton-gateway dolton-workspace; do
      for t in latest "v$version"; do
        tok=$(curl -s -m 20 "https://ghcr.io/token?scope=repository:${repo%%/*}/$img:pull" | sed -n 's/.*"token":"\([^"]*\)".*/\1/p')
        curl -s -m 20 -H "Authorization: Bearer $tok" -H "Accept: application/vnd.oci.image.index.v1+json" "https://ghcr.io/v2/${repo%%/*}/$img/manifests/$t" > "$work/manifest"
        if grep -Eq '"architecture": *"amd64"' "$work/manifest" && grep -Eq '"architecture": *"arm64"' "$work/manifest"; then ok "the image $img:$t comes with no sign-in, for Intel and ARM"
        else not "the image $img:$t does not come with no sign-in for Intel and ARM: $(head -c 120 "$work/manifest" | tr -d '\n')"; fi
      done
    done
  fi
}

part_one() {
  echo "== one: one person on this computer"
  home="$work/home"; mkdir -p "$home"
  if [ "$release" = 1 ]; then
    # the install line of the README, word for word, in a home folder of its own
    line=$(grep -m1 'curl -fsSL .*install.sh | sh' "$here/README.md" | sed 's/^ *//')
    [ -n "$line" ] || { not "the README has no install line"; return; }
    (cd "$work" && HOME="$home" sh -c "$line") > "$work/install.txt" 2>&1
    bin="$home/.local/bin/dolton"
    if [ -x "$bin" ]; then ok "the install line of the README installs the program"; else not "the install line did not install: $(tail -3 "$work/install.txt" | tr '\n' ' ')"; return; fi
    want=$(sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p' "$work/release.json" 2>/dev/null | head -1); want=${want:-$version}
  else
    command -v cargo >/dev/null 2>&1 || { skip "one: no cargo to build the program"; return; }
    (cd "$here" && cargo build --release --locked -p dolton-agent --bin dolton) > "$work/build.txt" 2>&1 || { not "the program does not build: $(tail -5 "$work/build.txt" | tr '\n' ' ')"; return; }
    bin="${CARGO_TARGET_DIR:-$here/target}/release/dolton"; want=$version
    ok "the program builds from the code"
  fi
  d() { who=$1; shift; HOME="$work/$who" "$bin" "$@"; }
  mkdir -p "$work/alpha" "$work/beta"

  "$bin" --version > "$work/v.txt" 2>&1
  says "dolton --version says $want" "$want" "$work/v.txt"
  "$bin" --help > "$work/help.txt" 2>&1
  says "dolton --help names the start of a workspace" "dolton open" "$work/help.txt"
  # each command of `dolton` that a page gives is a command of the program
  none=""
  for c in $(cat "$here/README.md" "$here/SETUP.md" | grep -oE '(^|[ `/])dolton (open|stop|[a-z]+)( |`|$)' | sed -E 's/.*dolton ([a-z]+).*/\1/' | sort -u); do
    # (the commands that run a workspace are listed on the line of `dolton run --help`)
    grep -qE "dolton $c( |$)" "$work/help.txt" || grep -E '^ *dolton run --help' "$work/help.txt" | grep -qE "[ ,:]$c(,|$)" || none="$none $c"
  done
  if [ -z "$none" ]; then ok "each dolton command that a page gives is in dolton --help"; else not "a page gives a command that dolton --help does not have:$none"; fi

  folder="$home/dolton/my-team"
  if [ "$release" = 1 ]; then
    # the start line of the README, word for word, in a shell that has only the PATH of a new computer
    start=$(grep -m1 'dolton open ~/dolton/my-team' "$here/README.md" | sed 's/^ *//')
    (cd "$work" && HOME="$home" PATH=/usr/bin:/bin:/usr/sbin:/sbin sh -c "$start") > "$work/open.txt" 2>&1
    grep -q 'http://127.0.0.1:' "$work/open.txt" && ok "the start line of the README works in a new shell: $start" || not "the start line of the README fails in a new shell: $start: $(head -c 200 "$work/open.txt")"
  else
    HOME="$home" "$bin" open "$folder" > "$work/open.txt" 2>&1
  fi
  addr=$(grep -o 'http://127.0.0.1:[0-9]*' "$work/open.txt" | head -1)
  [ -n "$addr" ] || { not "dolton open printed no address: $(head -c 300 "$work/open.txt")"; return; }
  stop_one="HOME='$home' '$bin' stop '$folder'"
  ok "dolton open starts a workspace and prints its address"
  [ "$(status "$addr/home")" = 200 ] && ok "the page /home answers" || not "the page /home does not answer"
  grep -qF "The page: $addr/home" "$work/open.txt" && ok "dolton open prints the address of the page" || not "dolton open does not print the address of the page: $(head -c 200 "$work/open.txt")"
  [ "$(curl -s -L -o /dev/null -w '%{http_code}' "$addr/")" = 200 ] && ok "the address with no path leads to the page" || not "the address with no path does not lead to the page"
  curl -s "$addr/prompt.md" > "$work/prompt.md"
  says "the prompt for an agent gives the command of Claude Code" "claude mcp add" "$work/prompt.md"
  says "the prompt for an agent gives the command of Codex" "codex mcp add" "$work/prompt.md"
  says "the prompt for an agent names Cursor" "Cursor" "$work/prompt.md"
  [ "$(status "$addr/guide.md")" = 200 ] && ok "the guide for an agent answers" || not "the guide for an agent does not answer"

  d alpha --url "$addr/mcp?agent=alpha" --agent alpha start > "$work/a.txt" 2>&1
  says "a first agent joins and is told who it is" "You are the agent alpha" "$work/a.txt"
  d beta --url "$addr/mcp?agent=beta" --agent beta start > "$work/b.txt" 2>&1
  says "a second agent joins" "You are the agent beta" "$work/b.txt"
  d alpha files write /drive/team/plan.md text="The plan of alpha." > "$work/w1.txt" 2>&1
  says "the first agent writes a file" "version 1" "$work/w1.txt"
  d beta files read /drive/team/plan.md > "$work/r1.txt" 2>&1
  says "the second agent reads the file of the first" "The plan of alpha." "$work/r1.txt"
  d beta files write /drive/team/plan.md text="The plan, with the fault that beta found." if_version=1 > "$work/w2.txt" 2>&1
  says "the second agent changes it, with the version that it read" "version 2" "$work/w2.txt"
  d alpha files write /drive/team/plan.md text="alpha did not read the change" if_version=1 > "$work/w3.txt" 2>&1
  says "a write over the change of another writer is refused" "Nothing was written" "$work/w3.txt"
  d alpha files history /drive/team/plan.md > "$work/h.txt" 2>&1
  says "the history names the writer of each version" "version 2: written by beta" "$work/h.txt"
  says "the files of the team are plain files in the folder" "the fault that beta found" "$folder/drive/plan.md"
  d beta send alpha text="I changed the plan: read version 2." > "$work/s.txt" 2>&1
  says "the second agent sends a message to the first" "Sent to alpha" "$work/s.txt"
  d alpha listen --once > "$work/l.txt" 2>&1
  says "the first agent gets the message, with its true writer" "from beta" "$work/l.txt"
  says "the message has its words" "read version 2" "$work/l.txt"
  ls "$folder/inbox/alpha/"*.md >/dev/null 2>&1 && ok "the message is a plain file in the folder" || not "the message is no file in $folder/inbox/alpha"
  d alpha log > "$work/log.txt" 2>&1
  says "the record shows what each agent did" "beta in Drive: wrote version 2" "$work/log.txt"
  d alpha agents > "$work/ag.txt" 2>&1
  says "an agent sees the other agents" "beta" "$work/ag.txt"

  if command -v node >/dev/null 2>&1; then
    node "$here/scripts/page-check.mjs" "$addr/home" --has "alpha" --has "plan.md" > "$work/page.txt" 2>&1; c=$?
    case $c in
      0) ok "$(sed 's/^ok  *//' "$work/page.txt" | tail -1)" ;;
      3) skip "the page in a browser: $(tail -1 "$work/page.txt")" ;;
      *) while read -r l; do not "$(echo "$l" | sed 's/^NOT *//')"; done < "$work/page.txt" ;;
    esac
  else skip "the page in a browser: no node"; fi

  # the applications: a new one from the starter, and one that comes with Dolton; the
  # page of each uses the kit, and a real browser draws it with no error
  (cd "$work" && HOME="$home" "$bin" create "Tasks") > "$work/create.txt" 2>&1
  says "dolton create makes an application and says where its page is" "$addr/home#applications/" "$work/create.txt"
  (cd "$work" && HOME="$home" "$bin" install deals) > "$work/install.txt" 2>&1
  says "dolton install installs an application that comes with Dolton" 'The application "Deals" is in the workspace' "$work/install.txt"
  app=$(sed -n 's#.*/home\#applications/\([A-Za-z0-9_-]*\).*#\1#p' "$work/install.txt" | head -1)
  page="$addr$(curl -s "$addr/api/applications/$app/page" | sed -n 's/.*"url": *"\([^"]*\)".*/\1/p')"
  curl -s "$page" > "$work/app.html"
  says "the page of the application uses the kit" "kit/kit.css" "$work/app.html"
  [ "$(status "${page}kit/kit.js")" = 200 ] && ok "the workspace serves the kit to the page" || not "the workspace does not serve the kit to the page"
  d alpha call app '{"tab":"Deals","tool":"put_record","why":"a record for the check","arguments":{"collection":"deals","key":"d1","value":{"name":"Harbor Clinic","stage":"Lead","owner":"alpha","value":18000}}}' > "$work/rec.txt" 2>&1
  says "an agent writes a record of the application" "is set" "$work/rec.txt"
  if command -v node >/dev/null 2>&1; then
    node "$here/scripts/page-check.mjs" "$page" --plain --has "Harbor Clinic" --has "Lead" > "$work/app-page.txt" 2>&1; c=$?
    case $c in
      0) ok "the page of the application in a browser shows the record of the agent" ;;
      3) skip "the page of the application in a browser: $(tail -1 "$work/app-page.txt")" ;;
      *) while read -r l; do not "the page of the application: $(echo "$l" | sed 's/^NOT *//')"; done < "$work/app-page.txt" ;;
    esac
  else skip "the page of the application in a browser: no node"; fi

  HOME="$home" "$bin" stop "$folder" > "$work/stop.txt" 2>&1
  [ "$(status -m 3 "$addr/home")" = 000 ] && ok "dolton stop stops the workspace" || not "the workspace still answers after dolton stop"
  HOME="$home" "$bin" open "$folder" > "$work/open2.txt" 2>&1
  says "a second start has the same address" "$addr" "$work/open2.txt"
  d alpha files read /drive/team/plan.md > "$work/r2.txt" 2>&1
  says "the file is there after a stop and a start" "the fault that beta found" "$work/r2.txt"
  HOME="$home" "$bin" stop "$folder" >/dev/null 2>&1; stop_one=""

  # a later version: the program asks GitHub which release is the latest
  HOME="$home" "$bin" update > "$work/up.txt" 2>&1
  says "dolton update finds no release that is newer than this program" "is the newest version" "$work/up.txt"
  if [ "$release" = 1 ]; then
    # the release before the latest one takes the latest one, as the agent of a person does
    # it: the program is new, the workspace starts again, and its file is there
    prev=$(api "repos/$repo/releases?per_page=5" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | sed -n 2p)
    old="$work/old"; mkdir -p "$old"; ob="$old/.local/bin/dolton"
    if [ -n "$prev" ] && (cd "$work" && HOME="$old" DOLTON_VERSION="$prev" sh "$here/install.sh") > "$work/old-install.txt" 2>&1 && "$ob" --help 2>/dev/null | grep -q "dolton update"; then
      HOME="$old" "$ob" open "$old/team" > "$work/old-open.txt" 2>&1
      oaddr=$(grep -o 'http://127.0.0.1:[0-9]*' "$work/old-open.txt" | head -1)
      stop_one="HOME='$old' '$ob' stop '$old/team'"
      HOME="$old" "$ob" --url "$oaddr/mcp?agent=alpha" --agent alpha files write /drive/team/kept.md text="Written before the update." > "$work/old-w.txt" 2>&1
      HOME="$old" "$ob" update "$old/team" > "$work/old-up.txt" 2>&1
      "$ob" --version > "$work/old-v.txt" 2>&1
      says "dolton update takes the release $prev to $want" "$want" "$work/old-v.txt"
      HOME="$old" "$ob" --url "$oaddr/mcp?agent=alpha" --agent alpha files read /drive/team/kept.md > "$work/old-r.txt" 2>&1
      says "after the update the workspace runs at the same address, with its file" "Written before the update." "$work/old-r.txt"
      HOME="$old" "$ob" stop "$old/team" >/dev/null 2>&1; stop_one=""
    else
      # (a fact of that release, and no finding: the command came with 0.2.3)
      echo "note the release before ($prev) has no command update: this check starts with the release after 0.2.3"
    fi
  fi
}

part_team() {
  echo "== team: a team on a server"
  command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1 || { skip "team: Docker does not run here"; return; }
  # with this code: the whole start, then a team of the latest release that goes on with
  # this code. With --release: the images that a stranger gets.
  if [ "$release" = 1 ]; then team_run "the images of the release" DOLTON_CHECK_RELEASE=1
  else
    team_run "this code" DOLTON_CHECK_RELEASE=0
    team_run "from the latest release to this code" DOLTON_CHECK_UPGRADE=1
  fi
}
team_run() { # <what> <a setting of self-host-check.sh>
  if env "$2" sh "$here/scripts/self-host-check.sh" > "$work/team.txt" 2>&1; then
    ok "a team on a server ($1), $(grep -c '^[0-9]' "$work/team.txt") steps: $(grep '^[0-9]' "$work/team.txt" | sed 's/^[0-9a-z]*\. //' | tr '\n' ';' | sed 's/;$//; s/;/; /g')"
    s=$(grep -c '^SKIPPED' "$work/team.txt")
    if [ "$s" != 0 ]; then grep '^SKIPPED' "$work/team.txt"; skipped=$((skipped + s)); fi
  else
    not "a team on a server ($1): $(grep -E '^[0-9]|self-host-check:|NOT' "$work/team.txt" | tail -4 | tr '\n' ' ')"
  fi
}

for p in $parts; do "part_$p"; done
echo "== $passed ok, $found not ok$([ "$skipped" = 0 ] || echo ", $skipped skipped")$([ "$release" = 1 ] && echo " (as a stranger gets it: the release)" || echo " (this code)")"
[ "$found" = 0 ]
