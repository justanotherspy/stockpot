#!/usr/bin/env bash
# Is version X.Y.Z ready to tag? Read-only, apart from a `git fetch`. The
# release workflow checks the same things after the push, when a mistake
# costs a version number.
#
#   scripts/release-check.sh 0.2.0            everything, before `just tag`
#   scripts/release-check.sh --files 0.2.0    the files only (the workflow)
#
# Stops at the first problem with exit 1. Runs on macOS's bash 3.2 too.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() {
  echo "release-check: $*" >&2
  exit 1
}

files_only=0
if [ "${1:-}" = --files ]; then
  files_only=1
  shift
fi
if [ "$#" -ne 1 ]; then
  echo "usage: scripts/release-check.sh [--files] <X.Y.Z>" >&2
  exit 2
fi
version="${1#v}"
tag="v$version"

semver='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
[[ "$version" =~ $semver ]] || fail "'$version' is not a version of the form X.Y.Z"

crate="$(scripts/version.sh)"
[ "$crate" = "$version" ] || fail "Cargo.toml says $crate, not $version"

# The release builds with --locked, so a lock left behind fails every build.
lock="$(awk '
  $0 == "name = \"stockpot\"" { getline; gsub(/^version = "|"$/, ""); print; exit }
' Cargo.lock)"
[ "$lock" = "$version" ] || fail "Cargo.lock says ${lock:-nothing}, not $version; commit the lock cargo rewrote"

if grep -q '^## Unreleased' CHANGELOG.md; then
  fail "CHANGELOG.md still has an Unreleased section; name it \"## $version (YYYY-MM-DD)\""
fi
# Not through `head`, which can stop reading first and fail the pipe.
section="$(scripts/changelog-section.sh "$version")"
heading="${section%%$'\n'*}"
[[ "$heading" =~ ^[0-9.]+\ \([0-9]{4}-[0-9]{2}-[0-9]{2}\)$ ]] ||
  fail "CHANGELOG.md: \"## $heading\" is not \"## $version (YYYY-MM-DD)\""
[ -n "$(scripts/changelog-section.sh --body "$version")" ] ||
  fail "the CHANGELOG.md section for $version is empty; it becomes the release notes"

if [ "$files_only" = 1 ]; then
  echo "release-check: the files are ready for $version"
  exit 0
fi

branch="$(git symbolic-ref --quiet --short HEAD || true)"
[ "$branch" = main ] || fail "on ${branch:-a detached HEAD}, not main (git switch main && git pull)"
[ -z "$(git status --porcelain)" ] || fail "the working tree has changes (git status)"
git fetch --quiet origin main || fail "git fetch origin main failed"
[ "$(git rev-parse HEAD)" = "$(git rev-parse refs/remotes/origin/main)" ] ||
  fail "HEAD is not origin/main (git pull)"

if git rev-parse --quiet --verify "refs/tags/$tag" >/dev/null; then
  fail "tag $tag exists here already; a release tag is never moved, so release the next version"
fi
remote_tag=0
git ls-remote --exit-code --tags origin "refs/tags/$tag" >/dev/null || remote_tag=$?
case "$remote_tag" in
  0) fail "tag $tag is on GitHub already; release the next version" ;;
  2) ;;
  *) fail "git ls-remote origin failed (exit $remote_tag)" ;;
esac

echo "release-check: $version is ready to tag"
