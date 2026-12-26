#!/usr/bin/env bash
# Puts a pinned, checked restic in target/tools for the backup tests, unless
# it is there already. What people get is newer: crates/devup/modules/restic.sh.
set -euo pipefail
cd "$(dirname "$0")/.."

version=0.20.0
case "$(uname -m)" in
    x86_64) arch=amd64 sum=0ccd9fa7885074a24603b051e01bf9bd8b5e45d6a1791e9d9887e9e9372107f7 ;;
    aarch64) arch=arm64 sum=1188daded239bccb5952a01d2ad33e77a0d3dc34f9d9fc1e7fdda618d44938ef ;;
    *) echo "no restic release for $(uname -m)" >&2; exit 1 ;;
esac

dest=target/tools/restic
if [ -x "$dest" ] && [ "$("$dest" version | awk '{print $2}')" = "$version" ]; then
    exit 0
fi
mkdir -p "${dest%/*}"
tmp="$(mktemp -d "${dest%/*}/.restic.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
name="restic_${version}_linux_${arch}"
curl -fsSL "https://github.com/restic/restic/releases/download/v$version/$name.bz2" -o "$tmp/$name.bz2"
sha256sum --check --status <<<"$sum  $tmp/$name.bz2" || { echo "restic: wrong checksum" >&2; exit 1; }
bunzip2 "$tmp/$name.bz2"
chmod 0755 "$tmp/$name"
mv -f "$tmp/$name" "$dest"
