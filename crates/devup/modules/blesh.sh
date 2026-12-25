#!/usr/bin/env bash
# devup module: blesh — body extracted verbatim from the original section_blesh.
set -u

section_blesh() {
    # Same method as the original install and the update-blesh helper in
    # .bashrc: pull the clone, reinstall, clear the freshness-check cache.
    [ -d "$HOME/.local/src/blesh" ] || return 90
    git -C "$HOME/.local/src/blesh" pull --quiet --recurse-submodules &&
        make -C "$HOME/.local/src/blesh" install PREFIX="$HOME/.local" >/dev/null &&
        rm -f "$HOME/.cache/blesh-update-note" "$HOME/.cache/blesh-update-stamp" &&
        bash "$HOME/.local/share/blesh/ble.sh" --version
}

section_blesh
