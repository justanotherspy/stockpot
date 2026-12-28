#!/usr/bin/env bash
# devup module: shellcheck — upstream release binary in /usr/local/bin.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

shellcheck_version() { "$1" --version 2>/dev/null | sed -n 's/^version: //p'; }

section_shellcheck() {
    # apt ships an old shellcheck (0.9.0 on noble) and pins it there, so
    # track the upstream release binary instead. It installs to
    # /usr/local/bin, which shadows the apt copy in /usr/bin.
    command -v shellcheck >/dev/null || installing || return 90
    ours shellcheck /usr/local/bin/shellcheck /usr/bin/shellcheck || return 90
    intel_only shellcheck || return 1
    local current latest tmp rc=0
    current="$(shellcheck_version shellcheck)"
    latest="$(github_latest_tag koalaman/shellcheck)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "shellcheck already up to date ($current)"
        return 0
    fi
    echo "updating shellcheck: ${current:-not installed} -> $latest"
    tmp="$(mktemp -d)" || return 1
    github_fetch koalaman/shellcheck "$latest" "shellcheck-${latest}.linux.x86_64.tar.xz" "$tmp/shellcheck.tar.xz" &&
        tar -C "$tmp" -xJf "$tmp/shellcheck.tar.xz" "shellcheck-${latest}/shellcheck" &&
        sudo install -m 0755 "$tmp/shellcheck-${latest}/shellcheck" /usr/local/bin/shellcheck &&
        expect_version shellcheck "$(shellcheck_version /usr/local/bin/shellcheck)" "$latest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_shellcheck
