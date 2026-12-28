#!/usr/bin/env bash
# devup module: go — official tarball in /usr/local/go, checksum-verified.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

# GOTOOLCHAIN=local: run from inside a Go module, plain `go version` reports
# whatever toolchain that go.mod selects, not the one installed here.
go_version() { GOTOOLCHAIN=local go version 2>/dev/null | awk '{print $3}'; }

section_go() {
    # Go lives in /usr/local/go (manual install, not apt-managed), so update it
    # the officially documented way: fetch the latest version string, and if it
    # differs, replace /usr/local/go with the new tarball's tree.
    restore_tree /usr/local/go || return 1
    command -v go >/dev/null || installing || return 90
    ours go /usr/local/go/bin/go || return 90
    intel_only go || return 1
    local current latest release sha tarball tmp rc=0
    current="$(go_version)"
    release="$(curl -fsSL 'https://go.dev/dl/?mode=json')" || return 1
    latest="$(jq -r '.[0].version // empty' <<<"$release")"
    if [ -z "$latest" ]; then
        echo "could not fetch latest Go version" >&2
        return 1
    fi
    if [ "$current" = "$latest" ]; then
        echo "Go already up to date ($current)"
        return 0
    fi
    echo "updating Go: ${current:-not installed} -> $latest"
    tarball="${latest}.linux-amd64.tar.gz"
    tmp="$(mktemp -d)" || return 1
    # No RETURN trap here: bash traps are global, so one set inside this
    # function stays armed and fires again when the *caller* returns, where
    # $tmp no longer exists — fatal under set -u. Clean up explicitly instead.
    sha="$(jq -r --arg f "$tarball" '.[0].files[] | select(.filename == $f) | .sha256' <<<"$release")"
    curl -fsSL "https://go.dev/dl/${tarball}" -o "$tmp/$tarball" &&
        verify_sha256 "$tmp/$tarball" "$sha" &&
        swap_tree "$tmp/$tarball" go /usr/local/go &&
        expect_version Go "$(go_version)" "$latest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_go
