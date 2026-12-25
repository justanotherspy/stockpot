#!/usr/bin/env bash
# devup module: cargobins — refresh every `cargo install`ed crate.
set -u

section_cargobins() {
    # rustup only updates toolchains; crates installed with `cargo install`
    # never move on their own. `cargo install <crate>` is idempotent: it
    # rebuilds when a newer version exists and no-ops with "Ignored package
    # ... already installed" when current. Registry crates only — for a
    # git/path install (a "(...)" in the listing line) a plain reinstall
    # would silently switch it to the crates.io version, so warn instead.
    command -v cargo >/dev/null || return 90
    local line crate ver failed=0 found=0
    while IFS= read -r line; do
        case "$line" in
            " "*) continue ;;    # indented lines list the crate's binaries
            *"("*")":) echo "skipping ${line%% *} (git/path install — update manually)" ;;
            *" v"*:)
                found=1
                crate="${line%% *}"
                printf '+ cargo install --locked %s\n' "$crate"
                # --quiet drops the per-crate compile spam; print the crate's
                # resulting version ourselves so the run still shows where
                # each one landed.
                if cargo install --locked --quiet "$crate"; then
                    ver="$(cargo install --list | awk -v c="$crate" '$1==c {print $2; exit}')"
                    echo "  $crate ${ver%:}"
                else
                    echo "FAILED: $crate" >&2; failed=1
                fi
                ;;
        esac
    done < <(cargo install --list)
    [ "$found" = 1 ] || return 90
    return "$failed"
}

section_cargobins
