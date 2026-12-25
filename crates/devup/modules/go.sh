#!/usr/bin/env bash
# devup module: go — body extracted verbatim from the original section_go.
set -u

section_go() {
    # Go lives in /usr/local/go (manual install, not apt-managed), so update it
    # the officially documented way: fetch the latest version string, and if it
    # differs, replace /usr/local/go with the new tarball's tree.
    command -v go >/dev/null || return 90
    local current latest tarball tmp rc
    current="$(go version | awk '{print $3}')"
    latest="$(curl -fsSL 'https://go.dev/VERSION?m=text' | head -1)"
    if [ -z "$latest" ]; then
        echo "could not fetch latest Go version" >&2
        return 1
    fi
    if [ "$current" = "$latest" ]; then
        echo "Go already up to date ($current)"
        return 0
    fi
    echo "updating Go: $current -> $latest"
    tarball="${latest}.linux-amd64.tar.gz"
    tmp="$(mktemp -d)" || return 1
    # No RETURN trap here: bash traps are global, so one set inside this
    # function stays armed and fires again when the *caller* returns, where
    # $tmp no longer exists — fatal under set -u. Clean up explicitly instead.
    rc=0
    curl -fsSL "https://go.dev/dl/${tarball}" -o "$tmp/$tarball" &&
        sudo rm -rf /usr/local/go &&
        sudo tar -C /usr/local -xzf "$tmp/$tarball" &&
        go version || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_go
