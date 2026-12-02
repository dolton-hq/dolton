#!/bin/sh
# SurrealDB for the gateway's tests and the walks: the release that the gateway is built
# against, into a folder. It prints the path of the program (the SURREAL_BIN of the tests).
#
#   sh scripts/surreal-install.sh <folder>
#
# SURREAL_TGZ=<file>: take this archive of the release and download nothing.
set -eu
version=v3.3.5
to=${1:?usage: surreal-install.sh <folder>}
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) build=linux-amd64 ;;
  Linux-aarch64) build=linux-arm64 ;;
  Darwin-arm64) build=darwin-arm64 ;;
  Darwin-x86_64) build=darwin-amd64 ;;
  *) echo "surreal-install: no release for $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac
mkdir -p "$to"
tgz=${SURREAL_TGZ:-}
if [ -z "$tgz" ]; then
  tgz="$to/surreal-$version.$build.tgz"
  curl -fsSL --retry 3 -o "$tgz" "https://download.surrealdb.com/$version/surreal-$version.$build.tgz"
fi
tar xzf "$tgz" -C "$to" surreal
"$to/surreal" version >&2
echo "$to/surreal"
