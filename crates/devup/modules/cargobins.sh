#!/usr/bin/env bash
# devup module: cargobins — refresh every `cargo install`ed crate.
set -u
command -v cargo >/dev/null || exit 90

# What `cargo install --list` says about a crate: "v1.2.3" or "v1.2.3 (source)".
cargobin_version() { # cargobin_version <crate>
    cargo install --list | awk -v c="$1" '$1==c {sub(/^[^ ]+ /, ""); sub(/:$/, ""); print; exit}'
}

# The programs a crate installed: their names need not be the crate's.
cargobin_programs() { # cargobin_programs <crate>
    cargo install --list | awk -v c="$1" '/^[^ ]/ {on = ($1==c); next} on {print $1}'
}

# The feature flags a crate was installed with, one a line. Without them cargo
# builds it again, and without those features.
cargobin_features() { # cargobin_features <crate>
    local record="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/.crates2.json"
    [ -f "$record" ] || return 0
    command -v jq >/dev/null || { echo "jq is required to keep the features of $1" >&2; return 1; }
    jq -r --arg c "$1 " '.installs | to_entries[] | select(.key | startswith($c)) | .value
        | (if .all_features then "--all-features" else empty end),
          (if .no_default_features then "--no-default-features" else empty end),
          (if (.features // []) != [] then "--features=" + (.features | join(",")) else empty end)' "$record"
}

# macOS has no timeout of its own; there git gives up by itself, later.
within() { # within <seconds> <command...>
    if command -v timeout >/dev/null; then timeout "$@"; else shift; "$@"; fi
}

# Installed with --git: cargo rebuilds when the branch has moved and no-ops
# when it has not. One pinned to a tag or a commit stays where it was put.
cargobin_git() { # cargobin_git <crate> <source>
    local crate="$1" url="${2%%#*}" args
    case "$url" in
        *\?tag=* | *\?rev=*) echo "skipping $crate (pinned: ${url#*\?})"; return 0 ;;
        *\?branch=*) args=(--git "${url%%\?*}" --branch "${url#*\?branch=}") ;;
        *) args=(--git "$url") ;;
    esac
    args+=(${features[@]+"${features[@]}"})
    printf '+ cargo install --locked %s %s\n' "${args[*]}" "$crate"
    cargo install --locked --quiet "${args[@]}" "$crate" </dev/null || return 1
    echo "  $crate $(cargobin_version "$crate")"
}

# Installed with --path: pull that checkout, then rebuild if it has moved since
# the binary was built (cargo itself would rebuild every time). Only a clean
# default branch: work in progress is not something to install unasked.
cargobin_path() { # cargobin_path <crate> <dir>
    local crate="$1" dir="$2" branch main log bin program
    if ! branch="$(git -C "$dir" symbolic-ref --short HEAD 2>/dev/null)"; then
        echo "skipping $crate ($dir is not a git checkout on a branch)"
        return 0
    fi
    main="$(git -C "$dir" symbolic-ref --short refs/remotes/origin/HEAD 2>/dev/null)"
    main="${main#origin/}"
    if [ "$branch" != "${main:-main}" ]; then
        echo "skipping $crate ($dir is on $branch)"
        return 0
    fi
    if [ -n "$(git -C "$dir" status --porcelain)" ]; then
        echo "skipping $crate ($dir has uncommitted changes)"
        return 0
    fi
    printf '+ git -C %s pull --ff-only\n' "$dir"
    # No prompts: a locked SSH agent should fail here, not hang the run.
    GIT_TERMINAL_PROMPT=0 GIT_SSH_COMMAND="${GIT_SSH_COMMAND:-ssh -o BatchMode=yes}" \
        within 60 git -C "$dir" pull --quiet --ff-only </dev/null || return 1
    log="$(git -C "$dir" rev-parse --path-format=absolute --git-path logs/HEAD)"
    program="$(cargobin_programs "$crate" | head -1)"
    bin="${CARGO_INSTALL_ROOT:-${CARGO_HOME:-$HOME/.cargo}}/bin/${program:-$crate}"
    if [ -e "$bin" ] && [ ! "$log" -nt "$bin" ]; then
        echo "  $crate already up to date ($(cargobin_version "$crate"))"
        return 0
    fi
    printf '+ cargo install --locked --path %s\n' "$dir${features[*]:+ ${features[*]}}"
    # From inside, so that its rust-toolchain.toml counts.
    (cd "$dir" && cargo install --locked --quiet --path . ${features[@]+"${features[@]}"}) </dev/null || return 1
    echo "  $crate $(cargobin_version "$crate")"
}

section_cargobins() {
    # rustup only updates toolchains; crates installed with `cargo install`
    # never move on their own. `cargo install <crate>` is idempotent: it
    # rebuilds when a newer version exists and no-ops with "Ignored package
    # ... already installed" when current. A git or path install (a "(...)" in
    # the listing line) is refreshed from where it came from: a plain
    # reinstall would silently switch it to the crates.io version.
    local line crate source flags flag features failed=0 found=0
    while IFS= read -r line; do
        case "$line" in
            " "*) continue ;;    # indented lines list the crate's binaries
            *" v"*:) ;;
            *) continue ;;
        esac
        found=1
        crate="${line%% *}"
        flags="$(cargobin_features "$crate")" || { echo "FAILED: $crate" >&2; failed=1; continue; }
        features=()
        # macOS has bash 3.2: no mapfile, and an empty array counts as unset.
        while IFS= read -r flag; do
            [ -z "$flag" ] || features+=("$flag")
        done <<<"$flags"
        case "$line" in
            *" ("*"):")
                source="${line#* (}"
                source="${source%"):"}"
                case "$source" in
                    /*) cargobin_path "$crate" "$source" ;;
                    *) cargobin_git "$crate" "$source" ;;
                esac
                ;;
            *)
                printf '+ cargo install --locked %s\n' "$crate${features[*]:+ ${features[*]}}"
                # --quiet drops the per-crate compile spam; print the crate's
                # resulting version ourselves so the run still shows where
                # each one landed.
                cargo install --locked --quiet "$crate" ${features[@]+"${features[@]}"} </dev/null &&
                    echo "  $crate $(cargobin_version "$crate")"
                ;;
        esac || { echo "FAILED: $crate" >&2; failed=1; }
    done < <(cargo install --list)
    [ "$found" = 1 ] || return 90
    return "$failed"
}

section_cargobins
