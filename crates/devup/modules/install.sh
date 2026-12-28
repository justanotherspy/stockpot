#!/usr/bin/env bash
# restock --install: the tools that a maker's own installer puts in place. The
# module of the same name keeps each one up to date from then on.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

# The release from GitHub, as its installer would fetch it, but checked. It
# goes where `bun upgrade` and `bun add --global` expect it.
install_bun() {
    local tag os arch name tmp rc=0 bin="$HOME/.bun/bin"
    case "$(uname -m)" in
        x86_64 | amd64) arch=x64 ;;
        aarch64 | arm64) arch=aarch64 ;;
        *) echo "no bun release for $(uname -m)" >&2; return 1 ;;
    esac
    case "$(uname -s)" in
        Darwin) os=darwin ;;
        *) os=linux ;;
    esac
    name="bun-$os-$arch"
    # The usual build needs a processor with AVX2.
    if [ "$arch" = x64 ] && ! grep -qw avx2 /proc/cpuinfo 2>/dev/null; then
        name="$name-baseline"
    fi
    tag="$(github_latest_tag oven-sh/bun)" || return 1
    echo "installing bun: ${tag#bun-}"
    tmp="$(mktemp -d)" || return 1
    github_fetch oven-sh/bun "$tag" "$name.zip" "$tmp/bun.zip" &&
        unzip -q "$tmp/bun.zip" -d "$tmp" &&
        mkdir -p "$bin" &&
        install -m 0755 "$tmp/$name/bun" "$bin/bun" &&
        ln -sf bun "$bin/bunx" &&
        "$bin/bun" --version || rc=$?
    rm -rf "$tmp"
    return "$rc"
}

section_install() { # section_install <tool>
    case "$1" in
        brew) run_bash_installer https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh ;;
        rust) run_installer https://sh.rustup.rs -y ;;
        uv) run_installer https://astral.sh/uv/install.sh ;;
        bun) install_bun ;;
        sprite) run_installer https://sprites.dev/install.sh ;;
        # Signing in and the rest of its setup are for later: hey setup.
        hey) HEY_SKIP_SETUP=1 HEY_NONINTERACTIVE=1 run_bash_installer https://hey.com/install-cli ;;
        claude) run_bash_installer https://claude.ai/install.sh ;;
        grok) run_bash_installer https://x.ai/cli/install.sh ;;
        *) echo "no installer for ${1:-nothing}" >&2; return 1 ;;
    esac
}

section_install "${1:-}"
