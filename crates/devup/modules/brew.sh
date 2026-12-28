#!/usr/bin/env bash
# devup module: brew — Homebrew on a Mac: what the Brewfile lists, then every
# formula and app Homebrew installed.
set -u

# The Brewfile of this user, looked for where `brew bundle --global` looks.
brewfile() {
    local config="${XDG_CONFIG_HOME:-}" file
    for file in "${HOMEBREW_BUNDLE_FILE_GLOBAL:-}" "${config:+$config/homebrew/Brewfile}" \
        "$HOME/.homebrew/Brewfile" "$HOME/.Brewfile"; do
        [ -n "$file" ] && [ -f "$file" ] || continue
        printf '%s\n' "$file"
        return
    done
}

section_brew() {
    command -v brew >/dev/null || return 90
    local list failed=0
    export HOMEBREW_NO_ENV_HINTS=1
    echo "+ brew update"
    brew update || return 1
    # Once is enough for this run.
    export HOMEBREW_NO_AUTO_UPDATE=1
    list="$(brewfile)"
    if [ -n "$list" ]; then
        # Only what is missing: the upgrade below is for the rest, and at a
        # terminal it asks first.
        echo "+ brew bundle install --no-upgrade --file=$list"
        brew bundle install --no-upgrade --file="$list" || failed=1
    fi
    echo "+ brew upgrade"
    brew upgrade || failed=1
    return "$failed"
}

section_brew
