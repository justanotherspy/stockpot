#!/usr/bin/env bash
# devup module: blesh — body extracted verbatim from the original section_blesh.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_blesh() {
    # Same method as the original install and the update-blesh helper in
    # .bashrc: pull the clone, reinstall, clear the freshness-check cache.
    if [ ! -d "$HOME/.local/src/blesh" ]; then
        installing || return 90
        mkdir -p "$HOME/.local/src" &&
            git clone --quiet --recursive --depth 1 --shallow-submodules \
                https://github.com/akinomyoga/ble.sh.git "$HOME/.local/src/blesh" || return 1
        echo "to use it, add this to the end of ~/.bashrc: source -- ~/.local/share/blesh/ble.sh"
    fi
    git -C "$HOME/.local/src/blesh" pull --quiet --recurse-submodules &&
        make -C "$HOME/.local/src/blesh" install PREFIX="$HOME/.local" >/dev/null &&
        rm -f "$HOME/.cache/blesh-update-note" "$HOME/.cache/blesh-update-stamp" &&
        bash "$HOME/.local/share/blesh/ble.sh" --version
}

section_blesh
