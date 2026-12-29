#!/usr/bin/env bash
# Puts a pinned, checked restic in target/tools for the backup tests, unless
# it is there already. What people get is newer: crates/devup/modules/restic.sh.
#
# The sums are the ones restic publishes in the release's SHA256SUMS: bump
# the version and all four together.
set -euo pipefail
cd "$(dirname "$0")/.."

version=0.20.0
case "$(uname -s)" in
    Linux) os=linux ;;
    Darwin) os=darwin ;;
    *) echo "no restic for the backup tests on $(uname -s)" >&2; exit 1 ;;
esac
case "$(uname -m)" in
    x86_64 | amd64) arch=amd64 ;;
    aarch64 | arm64) arch=arm64 ;;
    *) echo "no restic release for $(uname -m)" >&2; exit 1 ;;
esac
case "$os-$arch" in
    linux-amd64) sum=0ccd9fa7885074a24603b051e01bf9bd8b5e45d6a1791e9d9887e9e9372107f7 ;;
    linux-arm64) sum=1188daded239bccb5952a01d2ad33e77a0d3dc34f9d9fc1e7fdda618d44938ef ;;
    darwin-amd64) sum=21f0070ef2bc6f3da2e33c070628e3e026e5237ba5fcddb1f9e0e8cabdd809d5 ;;
    darwin-arm64) sum=0962c515acd9fb6937a658e9d8505200f72a6a0c6a2d334c0290b8002377dfb7 ;;
esac

dest=target/tools/restic
if [ -x "$dest" ] && [ "$("$dest" version | awk '{print $2}')" = "$version" ]; then
    exit 0
fi
mkdir -p "${dest%/*}"
tmp="$(mktemp -d "${dest%/*}/.restic.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
name="restic_${version}_${os}_${arch}"
curl --proto '=https' --tlsv1.2 -fsSL --retry 3 \
    "https://github.com/restic/restic/releases/download/v$version/$name.bz2" -o "$tmp/$name.bz2"
# A Mac has shasum and no sha256sum.
if command -v sha256sum >/dev/null 2>&1; then
    got="$(sha256sum "$tmp/$name.bz2" | awk '{print $1}')"
else
    got="$(shasum -a 256 "$tmp/$name.bz2" | awk '{print $1}')"
fi
if [ "$got" != "$sum" ]; then
    echo "restic: wrong checksum" >&2
    exit 1
fi
bunzip2 "$tmp/$name.bz2"
chmod 0755 "$tmp/$name"
mv -f "$tmp/$name" "$dest"
