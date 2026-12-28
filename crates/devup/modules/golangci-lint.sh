#!/usr/bin/env bash
# devup module: golangci-lint — official install script, pinned to latest tag.
set -u
# shellcheck disable=SC1091
. "$(dirname "$(readlink -f "$0")")/lib.sh"

golangci_version() { golangci-lint version 2>/dev/null | sed -n 's/.*version \([0-9][^ ]*\) .*/\1/p'; }

section_golangci_lint() {
    # Excluded from the gobin module on purpose: upstream advises against
    # `go install` for golangci-lint (unpinned, unreproducible builds) and
    # documents this install script instead. Installs over the existing
    # binary, wherever it currently lives.
    command -v golangci-lint >/dev/null || installing || return 90
    local current latest bindir
    current="$(golangci_version)"
    latest="$(github_latest_tag golangci/golangci-lint)" || return 1
    if [ "$(ver_norm "$current")" = "$(ver_norm "$latest")" ]; then
        echo "golangci-lint already up to date ($current)"
        return 0
    fi
    echo "updating golangci-lint: ${current:-not installed} -> $latest"
    bindir="$HOME/.local/bin"
    ! command -v golangci-lint >/dev/null || bindir="$(dirname "$(command -v golangci-lint)")"
    run_installer "https://raw.githubusercontent.com/golangci/golangci-lint/${latest}/install.sh" \
        -b "$bindir" "$latest" &&
        expect_version golangci-lint "$(golangci_version)" "$latest"
}

section_golangci_lint
