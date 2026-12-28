#!/usr/bin/env bash
# devup module: starship — release binary from GitHub, checksum-verified.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

starship_version() { starship --version 2>/dev/null | awk 'NR==1 {print $2}'; }

section_starship() {
    # The same file that starship's installer fetches, put where it puts it.
    command -v starship >/dev/null || installing || return 90
    ours starship /usr/local/bin/starship || return 90
    intel_only starship || return 1
    local current latest tmp rc=0
    current="$(starship_version)"
    latest="$(github_latest_tag starship/starship)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "starship already up to date ($current)"
        return 0
    fi
    echo "updating starship: ${current:-not installed} -> $latest"
    tmp="$(mktemp -d)" || return 1
    github_fetch starship/starship "$latest" starship-x86_64-unknown-linux-gnu.tar.gz "$tmp/starship.tar.gz" &&
        tar -C "$tmp" -xzf "$tmp/starship.tar.gz" starship &&
        sudo install -m 0755 "$tmp/starship" /usr/local/bin/starship &&
        expect_version starship "$(starship_version)" "$latest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_starship
