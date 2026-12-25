#!/usr/bin/env bash
# devup module: hadolint — release binary from GitHub.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_hadolint() {
    command -v hadolint >/dev/null || return 90
    local current tag tmp rc=0
    current="$(hadolint --version 2>/dev/null | awk '{print $NF}')"
    tag="$(github_latest_tag hadolint/hadolint)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$tag")" ]; then
        echo "hadolint already up to date ($current)"
        return 0
    fi
    echo "updating hadolint: $current -> $tag"
    tmp="$(mktemp -d)" || return 1
    curl -fsSL "https://github.com/hadolint/hadolint/releases/download/${tag}/hadolint-Linux-x86_64" -o "$tmp/hadolint" &&
        sudo install -m 0755 "$tmp/hadolint" /usr/local/bin/hadolint &&
        hadolint --version || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_hadolint
