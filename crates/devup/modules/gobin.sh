#!/usr/bin/env bash
# devup module: gobin — refresh every `go install`ed binary in GOPATH/bin.
set -u

section_gobin() {
    # rustup-style ecosystem coverage for Go: every `go install`ed binary
    # records its package path (readable via `go version -m`), so no
    # hardcoded tool list is needed — anything newly installed is covered
    # automatically. Must run after the go module so binaries build with
    # the fresh toolchain.
    command -v go >/dev/null || return 90
    local bindir bin name path failed=0
    bindir="$(go env GOPATH)/bin"
    [ -d "$bindir" ] || return 90
    for bin in "$bindir"/*; do
        [ -f "$bin" ] || continue
        [ -x "$bin" ] || continue
        name="${bin##*/}"
        # golangci-lint has its own module: upstream advises against go install
        [ "$name" = "golangci-lint" ] && continue
        path="$(go version -m "$bin" 2>/dev/null | awk '$1=="path"{print $2; exit}')"
        if [ -z "$path" ] || [ "$path" = "command-line-arguments" ]; then
            echo "skipping $name (no module path — ad-hoc or non-Go binary)"
            continue
        fi
        printf '+ go install %s@latest\n' "$path"
        go install "$path@latest" || { echo "FAILED: $name" >&2; failed=1; }
    done
    return "$failed"
}

section_gobin
