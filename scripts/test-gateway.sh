#!/bin/sh
# The gateway's tests, with their database. Without SurrealDB each test that needs it
# prints SKIPPED and still says ok: such a run proved nothing, so it fails here.
#
#   SURREAL_BIN=<path to surreal> sh scripts/test-gateway.sh
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
log=$(mktemp)
trap 'rm -f "$log"' EXIT
cd "$here"
# the words of a skipped test show only when the output of the tests is not kept back
if ! cargo test --locked -p dolton-gateway -- --nocapture >"$log" 2>&1; then
  cat "$log"
  exit 1
fi
grep -E '^(running|test result)' "$log"
skipped=$(grep -c SKIPPED "$log" || true)
if [ "$skipped" -gt 0 ]; then
  echo "test-gateway: $skipped tests were SKIPPED (no SurrealDB: set SURREAL_BIN). The run proved nothing." >&2
  exit 1
fi
echo "test-gateway: no test was skipped"
