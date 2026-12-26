#!/usr/bin/env bash
# Pack one target's release binary the way a release ships it:
# stockpot-<target>.tar.gz with the binary, LICENSE and README.md, and beside
# it stockpot-<target>.sha256 in sha256sum's format.
#
#   scripts/package-release.sh x86_64-unknown-linux-musl dist
#
# The binary must already be at target/<target>/release/stockpot.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$#" -ne 2 ]; then
  echo "usage: scripts/package-release.sh <target> <out-dir>" >&2
  exit 2
fi
target="$1"
built="target/$target/release/stockpot"
archive="stockpot-$target.tar.gz"
if [ ! -f "$built" ]; then
  echo "package-release: $built is missing" >&2
  exit 1
fi

mkdir -p "$2"
out="$(cd "$2" && pwd)"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cp "$built" LICENSE README.md "$stage/"
# COPYFILE_DISABLE keeps macOS tar from adding ._* files.
COPYFILE_DISABLE=1 tar -czf "$out/$archive" -C "$stage" stockpot LICENSE README.md

cd "$out"
if command -v sha256sum >/dev/null; then
  sha256sum "$archive" > "stockpot-$target.sha256"
else
  shasum -a 256 "$archive" > "stockpot-$target.sha256"
fi
cat "stockpot-$target.sha256"
