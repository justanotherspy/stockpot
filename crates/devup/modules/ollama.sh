#!/usr/bin/env bash
# devup module: ollama — official installer, run only when a release is out.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

ollama_version() { ollama --version 2>/dev/null | sed -n 's/.*version is //p' | tail -1; }

section_ollama() {
    # ollama's documented update method is re-running its installer, which
    # also restarts the systemd service. The download is large (>1GB), so
    # probe the latest release first and skip when current. The installer
    # uses sudo itself.
    command -v ollama >/dev/null || installing || return 90
    ours ollama /usr/local/bin/ollama /usr/bin/ollama || return 90
    local current latest
    current="$(ollama_version)"
    latest="$(github_latest_tag ollama/ollama)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "ollama already up to date ($current)"
        return 0
    fi
    echo "updating ollama: ${current:-not installed} -> $latest"
    # The server is still restarting here, so only the installer's own exit
    # status is checked: --version asks the server, not the binary.
    run_installer https://ollama.com/install.sh
}

section_ollama
