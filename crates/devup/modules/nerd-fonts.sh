#!/usr/bin/env bash
# devup module: nerd-fonts — JetBrainsMono Nerd Font in ~/.local/share/fonts.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_nerd_fonts() {
    local dir="${XDG_DATA_HOME:-$HOME/.local/share}/fonts" probe current latest tmp f n=0 rc=0
    probe="$dir/JetBrainsMonoNerdFont-Regular.ttf"
    [ -f "$probe" ] || installing || return 90
    # The patcher writes "Nerd Fonts X.Y.Z" into the font's version string.
    current="$(grep -aoE 'Nerd Fonts [0-9]+(\.[0-9]+)+' "$probe" 2>/dev/null | head -1 | awk '{print $3}')"
    latest="$(github_latest_tag ryanoasis/nerd-fonts)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "JetBrainsMono Nerd Font already up to date ($current)"
        return 0
    fi
    echo "updating JetBrainsMono Nerd Font: ${current:-not installed} -> $latest"
    tmp="$(mktemp -d)" || return 1
    if github_fetch ryanoasis/nerd-fonts "$latest" JetBrainsMono.tar.xz "$tmp/font.tar.xz" &&
        mkdir "$tmp/font" && tar -C "$tmp/font" -xJf "$tmp/font.tar.xz"; then
        mkdir -p "$dir"
        # Only the styles already installed: the archive has many more. The
        # first time, the plain family: not its Mono, Propo and NL variants.
        for f in "$tmp"/font/*.ttf; do
            case "${f##*/}" in
                JetBrainsMonoNerdFont-*) [ -f "$dir/${f##*/}" ] || [ -z "$current" ] || continue ;;
                *) [ -f "$dir/${f##*/}" ] || continue ;;
            esac
            install -m 0644 "$f" "$dir/${f##*/}" || { rc=1; break; }
            n=$((n + 1))
        done
        [ "$rc" -ne 0 ] || { fc-cache "$dir" && echo "$n font files put in place"; } || rc=1
    else
        rc=1
    fi
    rm -rf "$tmp"
    return "$rc"
}

section_nerd_fonts
