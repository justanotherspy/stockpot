#!/usr/bin/env bash
# devup module: lazygit — release tarball from GitHub, checksum-verified.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

# --version prints comma-separated fields; "git version=..." is also in
# there, so split on commas and take the field that starts with version=.
lazygit_version() { lazygit --version 2>/dev/null | tr ',' '\n' | sed -n 's/^ *version=//p'; }

section_lazygit() {
    command -v lazygit >/dev/null || installing || return 90
    ours lazygit /usr/local/bin/lazygit || return 90
    intel_only lazygit || return 1
    local current tag version tmp rc=0
    current="$(lazygit_version)"
    tag="$(github_latest_tag jesseduffield/lazygit)" || return 1
    version="${tag#v}"
    if [ "$(ver_norm "$current")" = "$(ver_norm "$version")" ]; then
        echo "lazygit already up to date ($current)"
        return 0
    fi
    echo "updating lazygit: ${current:-not installed} -> $version"
    tmp="$(mktemp -d)" || return 1
    github_fetch jesseduffield/lazygit "$tag" "lazygit_${version}_linux_x86_64.tar.gz" "$tmp/lazygit.tar.gz" &&
        tar -C "$tmp" -xzf "$tmp/lazygit.tar.gz" lazygit &&
        sudo install -m 0755 "$tmp/lazygit" /usr/local/bin/lazygit &&
        expect_version lazygit "$(lazygit_version)" "$version" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_lazygit
