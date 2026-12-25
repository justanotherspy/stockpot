#!/usr/bin/env bash
# devup module: nvim — release tarball swapped into /opt/nvim.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_nvim() {
    # Same layout as the original install: the release tree lives at
    # /opt/nvim with /usr/local/bin/nvim symlinked to /opt/nvim/bin/nvim.
    # Download and verify the tarball first, replace the tree second.
    command -v nvim >/dev/null || return 90
    local current latest tmp rc=0
    current="$(nvim --version 2>/dev/null | head -1 | awk '{print $2}')"   # v0.12.4
    latest="$(github_latest_tag neovim/neovim)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "nvim already up to date ($current)"
        return 0
    fi
    echo "updating nvim: $current -> $latest"
    tmp="$(mktemp -d)" || return 1
    curl -fsSL "https://github.com/neovim/neovim/releases/download/${latest}/nvim-linux-x86_64.tar.gz" -o "$tmp/nvim.tar.gz" &&
        tar -tzf "$tmp/nvim.tar.gz" >/dev/null &&
        sudo rm -rf /opt/nvim &&
        sudo tar -C /opt -xzf "$tmp/nvim.tar.gz" &&
        sudo mv /opt/nvim-linux-x86_64 /opt/nvim &&
        nvim --version | head -1 || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_nvim
