#!/usr/bin/env bash
# Install, upgrade and remove the cask with Homebrew, from archives on disk:
# everything `brew install` does for a user, before anything is published.
#
#   scripts/try-cask.sh dist
#
# `dist` holds the archives and their .sha256 files. The cask goes into
# a throwaway local tap, and the script refuses to start where stockpot, or
# one of the names it links, is already in Homebrew's bin.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$#" -ne 1 ] || [ ! -d "$1" ]; then
  echo "usage: scripts/try-cask.sh <dir-with-the-archives>" >&2
  exit 2
fi
dist="$(cd "$1" && pwd)"
bin="$(brew --prefix)/bin"
for name in stockpot garlic garnish shuck restock devup; do
  if [ -e "$bin/$name" ] || [ -L "$bin/$name" ]; then
    echo "try-cask: $bin/$name exists; run this where stockpot was never installed" >&2
    exit 1
  fi
done

step() {
  printf '\n== %s\n' "$*"
}
fail() {
  echo "try-cask: $*" >&2
  exit 1
}

# A tap is a directory of this name; `brew tap-new` would turn on Homebrew's
# developer mode.
tap="$(brew --repository)/Library/Taps/stockpot/homebrew-try"
[ ! -e "$tap" ] || fail "$tap exists already"
home="$(mktemp -d)"
cleanup() {
  # `stockpot link --apply` made these, and the cask does not know them.
  for name in garlic garnish shuck restock devup; do
    [ ! -L "$bin/$name" ] || rm -f "$bin/$name"
  done
  brew uninstall --cask --force stockpot/try/stockpot >/dev/null 2>&1 || true
  brew untrust --cask stockpot/try/stockpot >/dev/null 2>&1 || true
  rm -rf "$tap" "$home"
}
trap cleanup EXIT
mkdir -p "$tap/Casks"

# Its settings land in a home of their own, whatever the calling shell points
# Claude Code, garlic or the config folder at. It runs from that home too:
# `setup` takes the repository around the working directory as its project,
# and this checkout's `.claude/` is not the trial's to rewrite.
pot() {
  (cd "$home" && env -u CLAUDE_CONFIG_DIR -u GARLIC_DIR -u XDG_CONFIG_HOME HOME="$home" "$bin/stockpot" "$@")
}

version="$(scripts/version.sh)"
step "install $version"
scripts/render-cask.sh "$version" "file://$dist" > "$tap/Casks/stockpot.rb"
brew install --cask stockpot/try/stockpot
[ "$(pot --version)" = "stockpot $version" ] || fail "--version says '$(pot --version)'"
if command -v xattr >/dev/null && xattr -p com.apple.quarantine "$bin/stockpot" 2>/dev/null; then
  fail "the quarantine flag is still on"
fi

step "link and set up"
# Both only print a plan without --apply. --hooks takes the settings file
# also where Claude Code is installed, since that file is what is read below.
pot link --apply
pot setup --hooks --apply
[ "$("$bin/garlic" --version | cut -d' ' -f1)" = garlic ] || fail "garlic is not garlic"
[ -f "$home/.claude/settings.json" ] || fail "setup wrote no settings file"
grep -q Caskroom "$home/.claude/settings.json" && fail "the settings name a versioned directory"

# The same archives as the next version: what a user's upgrade does.
next="${version%.*}.$((${version##*.} + 1))"
step "upgrade to $next"
scripts/render-cask.sh "$next" "file://$dist" > "$tap/Casks/stockpot.rb"
brew upgrade --cask stockpot/try/stockpot
[ -d "$(brew --prefix)/Caskroom/stockpot/$next" ] || fail "no Caskroom/stockpot/$next"
[ ! -e "$(brew --prefix)/Caskroom/stockpot/$version" ] || fail "$version was left behind"
# `shuck --help` exits 2, as it always has, so these ask each for something it
# answers with 0.
for ask in "garlic --version" "garnish --version" "shuck --version" "restock --help" "devup --help"; do
  # shellcheck disable=SC2086 # a name and one flag
  HOME="$home" "$bin/"$ask >/dev/null || fail "'$ask' does not run after the upgrade"
done

step "take it out"
pot setup --remove --apply
pot link --remove --apply
brew uninstall --cask stockpot/try/stockpot
for name in stockpot garlic garnish shuck restock devup; do
  [ ! -L "$bin/$name" ] || fail "$bin/$name was left behind"
done

# Advice, not a gate: findings here do not break an install.
step "brew style"
brew style "$tap/Casks/stockpot.rb" || true

printf '\ntry-cask: installed, linked, upgraded and removed\n'
