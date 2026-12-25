#!/usr/bin/env bash
# devup module: ollama — official installer, run only when a release is out.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

section_ollama() {
    # ollama's documented update method is re-running its installer, which
    # also restarts the systemd service. The download is large (>1GB), so
    # probe the latest release first and skip when current. The installer
    # uses sudo itself.
    command -v ollama >/dev/null || return 90
    local current latest
    current="$(ollama --version 2>/dev/null | sed -n 's/.*version is //p')"
    latest="$(github_latest_tag ollama/ollama)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "ollama already up to date ($current)"
        return 0
    fi
    echo "updating ollama: $current -> $latest"
    curl -fsSL https://ollama.com/install.sh | sh &&
        ollama --version
}

section_ollama
