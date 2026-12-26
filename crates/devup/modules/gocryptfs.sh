#!/usr/bin/env bash
# devup module: gocryptfs — built from source, installed to /usr/local/bin.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

gocryptfs_version() { gocryptfs --version 2>/dev/null | awk 'NR==1 {print $2}' | tr -d ';'; }

section_gocryptfs() {
    # A static build without OpenSSL. It is not in GOPATH/bin, so the gobin
    # module never sees it (and would drop the build tag). Must run after
    # the go module.
    command -v gocryptfs >/dev/null || return 90
    [ "$(command -v gocryptfs)" = /usr/local/bin/gocryptfs ] || return 90   # apt's copy
    command -v go >/dev/null || { echo "go is required to build gocryptfs" >&2; return 1; }
    local current latest tmp rc=0
    current="$(gocryptfs_version)"
    latest="$(github_latest_tag rfjakob/gocryptfs)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "gocryptfs already up to date ($current)"
        return 0
    fi
    echo "updating gocryptfs: $current -> $latest"
    tmp="$(mktemp -d)" || return 1
    CGO_ENABLED=0 GOBIN="$tmp" go install -tags without_openssl \
        "github.com/rfjakob/gocryptfs/v2@$latest" &&
        sudo install -m 0755 "$tmp/gocryptfs" /usr/local/bin/gocryptfs &&
        expect_version gocryptfs "$(gocryptfs_version)" "$latest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_gocryptfs
