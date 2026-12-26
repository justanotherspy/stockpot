#!/usr/bin/env bash
# devup module: flatpak — update the apps, then offer to drop what they no
# longer use.
set -u

section_flatpak() {
    command -v flatpak >/dev/null || return 90
    printf '+ flatpak update\n'
    flatpak update || return 1
    # Old runtimes stay behind when apps move on, gigabytes of them. flatpak
    # lists them and asks, so only where someone can answer. "No" is an answer,
    # not a failure.
    [ -t 0 ] || return 0
    printf '+ flatpak uninstall --unused\n'
    flatpak uninstall --unused || echo "unused runtimes left in place"
}

section_flatpak
