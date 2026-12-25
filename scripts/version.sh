#!/usr/bin/env bash
# Print stockpot's version: the `version` of [workspace.package] in Cargo.toml.
set -euo pipefail
cd "$(dirname "$0")/.."
version="$(awk '
  /^\[/ { inside = ($0 == "[workspace.package]") }
  inside && /^version = "/ { gsub(/^version = "|"$/, ""); print; exit }
' Cargo.toml)"
if [ -z "$version" ]; then
  echo "version: no version in Cargo.toml's [workspace.package]" >&2
  exit 1
fi
printf '%s\n' "$version"
