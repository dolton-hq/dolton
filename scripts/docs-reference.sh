#!/bin/sh
# Writes the reference pages of the docs (usedolton.com/docs) from the program itself, so
# they never say what the program does not do: cli.md (dolton --help), mcp-tools.md (each
# tool of a workspace, with its inputs), and changes.md and security.md (copies of
# CHANGELOG.md and SECURITY.md).
#
#   sh scripts/docs-reference.sh <folder> [<the program dolton>]   # default: build it from this code
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
[ $# -ge 1 ] || { echo "usage: docs-reference.sh <folder for the pages> [<program>]" >&2; exit 2; }
dest=$1
bin=${2:-}
if [ -z "$bin" ]; then
  (cd "$here" && cargo build --release --locked -q -p dolton-agent --bin dolton)
  bin="${CARGO_TARGET_DIR:-$here/target}/release/dolton"
fi
work=$(mktemp -d)
folder="$work/home/ws"
end() { HOME="$work/home" "$bin" stop "$folder" >/dev/null 2>&1 || true; rm -rf "$work"; }
trap end EXIT
out="$work/out"; mkdir -p "$out" "$work/home" "$work/agent"

{
  echo '---'
  echo 'title: dolton CLI'
  echo 'description: Each command of the program dolton. Made from dolton --help by scripts/docs-reference.sh.'
  echo '---'
  echo
  echo 'This page is made from the program itself (`scripts/docs-reference.sh`).'
  echo
  echo '## dolton'
  echo
  echo '```text'
  "$bin" --help
  echo '```'
  for c in open stop run team check; do
    if HOME="$work/home" "$bin" "$c" --help > "$work/h.txt" 2>&1 && grep -q '^Usage' "$work/h.txt"; then
      echo; echo "## dolton $c"; echo; echo '```text'; cat "$work/h.txt"; echo '```'
    fi
  done
} > "$out/cli.md"

HOME="$work/home" "$bin" open "$folder" > "$work/open.txt" 2>&1
addr=$(grep -o 'http://127.0.0.1:[0-9]*' "$work/open.txt" | head -1)
[ -n "$addr" ] || { cat "$work/open.txt" >&2; echo "docs-reference: no workspace started" >&2; exit 1; }
d() { HOME="$work/agent" "$bin" "$@"; }
d --url "$addr/mcp?agent=reference" --agent reference start >/dev/null
{
  echo '---'
  echo 'title: MCP tools'
  echo 'description: Each tool that a workspace gives an agent, with its inputs. Made from the program by scripts/docs-reference.sh.'
  echo '---'
  echo
  echo 'An agent sees these tools when it connects to `<address>/mcp`. The same call on the'
  echo 'command line: `dolton <tool> [command] name=value …`. This page is made from the'
  echo 'program itself (`scripts/docs-reference.sh`).'
  for t in $(d tools | awk '{print $1}' | sort); do
    d help "$t" > "$work/t.txt"
    echo
    echo "## $t"
    echo
    # the description, then the inputs as a table
    awk 'NR>2 && /^Inputs:/{exit} NR>2 && NF{print}' "$work/t.txt"
    echo
    echo '| Input | Type | What it is |'
    echo '| --- | --- | --- |'
    awk '/^Inputs:/{on=1;next} /^A call:/{on=0} on && /^  [a-z_]+/{
      line=$0; sub(/^  /,"",line)
      name=line; sub(/[ :].*/,"",name)
      need=(line ~ /^[a-z_]+ \(needed\)/) ? " (needed)" : ""
      rest=line; sub(/^[a-z_]+( \(needed\))?: /,"",rest)
      type=rest; sub(/ .*/,"",type)
      desc=rest; sub(/^[a-z]+ ?/,"",desc)
      gsub(/\|/,"\\|",desc)
      printf "| `%s`%s | %s | %s |\n", name, need, type, desc }' "$work/t.txt"
  done
} > "$out/mcp-tools.md"

{
  echo '---'
  echo 'title: Changes'
  echo 'description: What changed in each version of Dolton. A copy of CHANGELOG.md.'
  echo '---'
  echo
  sed '1{/^# /d;}' "$here/CHANGELOG.md" | sed '1{/^$/d;}'
} > "$out/changes.md"

{
  echo '---'
  echo 'title: Security'
  echo 'description: What Dolton trusts, the reviews, the known limits, and how to report a problem. A copy of SECURITY.md.'
  echo '---'
  echo
  sed '1{/^# /d;}' "$here/SECURITY.md" | sed '1{/^$/d;}'
} > "$out/security.md"

mkdir -p "$dest"
for f in cli.md mcp-tools.md changes.md security.md; do cp "$out/$f" "$dest/$f"; done
echo "docs-reference: wrote cli.md, mcp-tools.md, changes.md, security.md in $dest"
