#!/bin/sh
# Everything that checks the plugin, in one go: `just plugin-check` runs this.
#
#   1. claude plugin validate --strict: the manifest, the hooks, the monitor, the skill
#   2. claude plugin test: the mod's own tests (tests/stockpot.test.tsx)
#   3. the shell linter over the plugin's scripts, and over these two
#   4. tests/wiring.sh: the files a test cannot read, held to one another
#
# It needs Claude Code 2.1.347 or later, shellcheck and jq, and says which of
# them is missing before it runs anything. `claude` gets a temporary config
# directory, so nobody's own settings are read or written.
set -u

least=2.1.347
plugin=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1

missing=0
need() {
  command -v "$1" >/dev/null 2>&1 && return
  echo "plugin-check needs $1, and it is not installed. $2" >&2
  missing=1
}
need claude "That is Claude Code, $least or later: npm install -g @anthropic-ai/claude-code"
need shellcheck "It lints the plugin's scripts."
need jq "tests/wiring.sh reads the manifests with it."
command -v bun >/dev/null 2>&1 ||
  echo "note: bun is not installed. Nothing in this check needs it: claude runs the plugin's tests itself." >&2
[ "$missing" -eq 0 ] || exit 1

config=$(mktemp -d) || exit 1
trap 'rm -rf "$config"' EXIT
trap 'exit 1' HUP INT TERM
export CLAUDE_CONFIG_DIR="$config"

version=$(claude --version 2>/dev/null | awk '{ print $1; exit }')
if [ "$(printf '%s\n' "$least" "$version" | sort -V | head -n 1)" != "$least" ]; then
  echo "plugin-check needs Claude Code $least or later, and this one is ${version:-older than it can say}." >&2
  exit 1
fi

failed=''
step() {
  printf '\n== %s\n' "$1"
  shift
  "$@" || failed="$failed $1"
}
step 'claude plugin validate --strict' claude plugin validate --strict "$plugin"
step 'claude plugin test' claude plugin test "$plugin"
step 'shellcheck' shellcheck "$plugin"/scripts/*.sh "$plugin"/tests/*.sh
step 'the wiring' sh "$plugin/tests/wiring.sh"

if [ -n "$failed" ]; then
  printf '\nplugin-check failed.\n' >&2
  exit 1
fi
printf '\nplugin-check passed, with Claude Code %s.\n' "$version"
