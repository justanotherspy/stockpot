#!/usr/bin/env bash
# devup module: nvim — release tarball swapped into /opt/nvim.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

nvim_version() { nvim --version 2>/dev/null | awk 'NR==1 {print $2}'; }

section_nvim() {
    # Same layout as the original install: the release tree lives at
    # /opt/nvim with /usr/local/bin/nvim symlinked to /opt/nvim/bin/nvim.
    # Download and verify the tarball first, replace the tree second.
    restore_tree /opt/nvim || return 1
    command -v nvim >/dev/null || return 90
    ! from_packages nvim || return 90   # apt's or snap's copy
    intel_only nvim || return 1
    local current latest tmp rc=0
    current="$(nvim_version)"   # v0.12.4
    latest="$(github_latest_tag neovim/neovim)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "nvim already up to date ($current)"
        return 0
    fi
    echo "updating nvim: $current -> $latest"
    tmp="$(mktemp -d)" || return 1
    github_fetch neovim/neovim "$latest" nvim-linux-x86_64.tar.gz "$tmp/nvim.tar.gz" &&
        swap_tree "$tmp/nvim.tar.gz" nvim-linux-x86_64 /opt/nvim &&
        expect_version nvim "$(nvim_version)" "$latest" || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_nvim
