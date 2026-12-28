#!/usr/bin/env bash
# devup module: hadolint — release binary from GitHub, checksum-verified.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

hadolint_version() { hadolint --version 2>/dev/null | awk '{print $NF}'; }

section_hadolint() {
    command -v hadolint >/dev/null || installing || return 90
    ours hadolint /usr/local/bin/hadolint || return 90
    intel_only hadolint || return 1
    local current tag tmp rc=0
    current="$(hadolint_version)"
    tag="$(github_latest_tag hadolint/hadolint)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$tag")" ]; then
        echo "hadolint already up to date ($current)"
        return 0
    fi
    echo "updating hadolint: ${current:-not installed} -> $tag"
    tmp="$(mktemp -d)" || return 1
    github_fetch hadolint/hadolint "$tag" hadolint-linux-x86_64 "$tmp/hadolint" &&
        sudo install -m 0755 "$tmp/hadolint" /usr/local/bin/hadolint &&
        expect_version hadolint "$(hadolint_version)" "$tag" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_hadolint
