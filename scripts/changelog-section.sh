#!/usr/bin/env bash
# Print one release's section of CHANGELOG.md. `just tag` makes it the tag
# message, and the release workflow makes its body the release notes.
#
#   scripts/changelog-section.sh 0.2.0            "0.2.0 (date)", then the body
#   scripts/changelog-section.sh --body 0.2.0     the body only
#
# Exits 1 when there is no such section.
set -euo pipefail
cd "$(dirname "$0")/.."

body_only=0
if [ "${1:-}" = --body ]; then
  body_only=1
  shift
fi
if [ "$#" -ne 1 ]; then
  echo "usage: scripts/changelog-section.sh [--body] <X.Y.Z>" >&2
  exit 2
fi
version="${1#v}"

# A heading is `## X.Y.Z (YYYY-MM-DD)`; the section runs to the next one.
section="$(awk -v want="$version" '
  /^## / {
    if (found) exit
    found = ($2 == want)
    if (found) { sub(/^## /, ""); print }
    next
  }
  found { print }
' CHANGELOG.md)"
if [ -z "$section" ]; then
  echo "changelog-section: CHANGELOG.md has no \"## $version\" section" >&2
  exit 1
fi

if [ "$body_only" = 1 ]; then
  # Without the heading and the blank lines after it.
  printf '%s\n' "$section" | sed '1d' | sed '/./,$!d'
else
  printf '%s\n' "$section"
fi
