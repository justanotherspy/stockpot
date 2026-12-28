#!/usr/bin/env bash
# devup module: node — nvm, Node LTS and the ~/.local/bin links.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_node() {
    # Install the latest LTS via nvm, make it the default, and refresh the
    # ~/.local/bin symlinks that expose node to GUI-launched apps (same links
    # the relink-node helper in .bashrc manages).
    local nvm_dir="${NVM_DIR:-$HOME/.nvm}"
    if [ ! -s "$nvm_dir/nvm.sh" ]; then
        installing || return 90
        # The newest release is checked out below. git refuses a folder with
        # something else in it.
        git clone --quiet https://github.com/nvm-sh/nvm.git "$nvm_dir" || return 1
        echo "to use nvm itself, add this to your shell's startup file: . $nvm_dir/nvm.sh"
    fi
    # Update nvm itself first — it is a git clone that otherwise stays at
    # its install-time version forever. Same method as nvm's documented
    # manual upgrade: fetch tags, check out the newest release tag. Offline
    # is a warning, not a failure.
    if [ -d "$nvm_dir/.git" ]; then
        if git -C "$nvm_dir" fetch --quiet --tags origin; then
            local nvm_tag nvm_before
            nvm_before="$(git -C "$nvm_dir" describe --tags 2>/dev/null)"
            nvm_tag="$(git -C "$nvm_dir" describe --abbrev=0 --tags --match 'v[0-9]*' \
                "$(git -C "$nvm_dir" rev-list --tags --max-count=1)")" || return 1
            git -C "$nvm_dir" checkout --quiet "$nvm_tag" || return 1
            [ "$nvm_tag" = "$nvm_before" ] || echo "nvm updated: ${nvm_before:-?} -> $nvm_tag"
        else
            echo "nvm self-update skipped (fetch failed — offline?)" >&2
        fi
    fi
    # shellcheck disable=SC1091
    \. "$nvm_dir/nvm.sh" || return 1
    # nvm narrates every step on stdout; a real download still shows its
    # progress bar on stderr. The one-line summary at the end covers the rest.
    nvm install --lts >/dev/null || return 1
    nvm alias default 'lts/*' >/dev/null || return 1
    local ver bin t
    ver="$(nvm version default)"
    bin="$nvm_dir/versions/node/$ver/bin"
    [ -d "$bin" ] || { echo "no node bin dir for $ver" >&2; return 1; }
    # corepack provides the pnpm/yarn shims inside each node version's bin;
    # without this a fresh LTS has neither, and the symlink refresh below
    # would leave ~/.local/bin/pnpm and yarn pointing at the old version.
    # Node stopped bundling corepack in 25, so there it comes from npm.
    # PATH, because npm's own shebang has to find this node.
    if [ "$(cut -d. -f1 <<<"${ver#v}")" -ge 25 ]; then
        PATH="$bin:$PATH" npm install --global --silent corepack@latest ||
            { echo "could not install corepack for $ver" >&2; return 1; }
    fi
    PATH="$bin:$PATH" corepack enable --install-directory "$bin" ||
        { echo "corepack enable failed (pnpm/yarn shims not refreshed)" >&2; return 1; }
    mkdir -p "$HOME/.local/bin"
    for t in node npm npx corepack pnpm yarn; do
        [ -e "$bin/$t" ] && ln -sf "$bin/$t" "$HOME/.local/bin/$t"
    done
    echo "node default: $ver (symlinks in ~/.local/bin refreshed)"
}

section_node
