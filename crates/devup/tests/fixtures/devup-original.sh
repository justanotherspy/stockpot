#!/usr/bin/env bash
# devup — keep this machine's dev toolchain up to date.
#
# Usage:
#   devup                    self-update, then run every module
#   devup go node            run only the named modules
#   devup --list             show available modules
#   devup --plan [names]     show what a run would do, without running it
#   devup --doctor           read-only host check: tools devup doesn't cover,
#                            broken commands, firmware, services, disk
#   devup --no-self-update   skip the repo pull (for testing local changes)
#
# devup first fast-forwards its own repo from origin/main and re-executes
# itself if that changed anything, so a run always uses the latest module
# manifest. Modules live in modules.json next to this script: simple tools
# are declarative entries (requires/update/completions), complex ones point
# at a script in modules/. Manifest document order is the run order.
# Modules skip cleanly when their tool isn't installed (exit 90) and each
# runs in a subshell, so no failure can stop the rest; a summary prints at
# the end.

set -u

# Ctrl-C must abort the whole run, not just the module in flight: modules run
# in subshells, so without this a child that traps INT and exits non-zero
# would just be marked FAILED and the next module would start.
trap 'printf "\ndevup: interrupted\n" >&2; exit 130' INT

SCRIPT="$(readlink -f "$0")"
REPO_DIR="$(dirname "$SCRIPT")"
MANIFEST="$REPO_DIR/modules.json"

BOLD=$'\033[1m' GREEN=$'\033[32m' RED=$'\033[31m' YELLOW=$'\033[33m' DIM=$'\033[2m' RESET=$'\033[0m'

command -v jq >/dev/null || { echo "devup: jq is required (sudo apt install jq)" >&2; exit 1; }
[ -f "$MANIFEST" ] || { echo "devup: manifest not found: $MANIFEST" >&2; exit 1; }

# ---- argument scan -----------------------------------------------------------
# Flags are handled here; module names are validated only after self-update,
# so a module that exists upstream but not locally yet still resolves.

NO_SELF_UPDATE=0
PLAN=0
DOCTOR=0
WANTED=()
for arg in "$@"; do
    case "$arg" in
        --no-self-update) NO_SELF_UPDATE=1 ;;
        --list|-l) jq -r 'keys_unsorted[]' "$MANIFEST"; exit 0 ;;
        --plan) PLAN=1 ;;
        --doctor) DOCTOR=1 ;;
        --help|-h)
            awk 'NR==1{next} /^#/{sub(/^# ?/,""); print; next} {exit}' "$SCRIPT"
            exit 0 ;;
        -*) echo "devup: unknown flag '$arg' (see devup --help)" >&2; exit 2 ;;
        *) WANTED+=("$arg") ;;
    esac
done

if [ "$DOCTOR" = 1 ]; then
    [ "$PLAN" = 0 ] && [ "${#WANTED[@]}" -eq 0 ] ||
        { echo "devup: --doctor takes no modules or --plan" >&2; exit 2; }
    exec "$REPO_DIR/doctor.sh"
fi

# ---- self-update -------------------------------------------------------------
# Pull only when safe: on main with a clean tree. Anything else — a feature
# branch mid-edit, a dirty tree, no network, a diverged main — is a one-line
# warning and the local version runs. Never stash, reset, or switch branches.

self_update() {
    [ "${DEVUP_SELF_UPDATED:-0}" = "1" ] && return 0
    [ "$NO_SELF_UPDATE" = "1" ] && return 0
    local branch before after
    branch="$(git -C "$REPO_DIR" rev-parse --abbrev-ref HEAD 2>/dev/null)" ||
        { echo "devup: self-update skipped (not a git checkout)" >&2; return 0; }
    [ "$branch" = "main" ] ||
        { echo "devup: self-update skipped (on branch $branch)" >&2; return 0; }
    [ -z "$(git -C "$REPO_DIR" status --porcelain)" ] ||
        { echo "devup: self-update skipped (working tree not clean)" >&2; return 0; }
    before="$(git -C "$REPO_DIR" rev-parse --short HEAD)"
    timeout 15 git -C "$REPO_DIR" fetch --quiet origin main 2>/dev/null ||
        { echo "devup: self-update skipped (fetch failed — offline?)" >&2; return 0; }
    git -C "$REPO_DIR" merge --ff-only --quiet origin/main 2>/dev/null ||
        { echo "devup: self-update skipped (main diverged from origin)" >&2; return 0; }
    after="$(git -C "$REPO_DIR" rev-parse --short HEAD)"
    [ "$before" = "$after" ] && return 0
    if ! bash -n "$SCRIPT"; then
        echo "devup: updated script fails bash -n — aborting, fix the repo" >&2
        exit 1
    fi
    echo "devup: self-updated $before -> $after, re-executing"
    exec env DEVUP_SELF_UPDATED=1 "$SCRIPT" "$@"
}
[ "$PLAN" = 1 ] || self_update "$@"   # a plan changes nothing, the repo included

# ---- module selection --------------------------------------------------------

mapfile -t MODULES < <(jq -r 'keys_unsorted[]' "$MANIFEST")

if [ "${#WANTED[@]}" -gt 0 ]; then
    for want in "${WANTED[@]}"; do
        case " ${MODULES[*]} " in
            *" $want "*) ;;
            *) echo "devup: unknown module '$want' (see devup --list)" >&2; exit 2 ;;
        esac
    done
    selected=("${WANTED[@]}")
else
    selected=("${MODULES[@]}")
fi

# ---- engine ------------------------------------------------------------------

# Explicitly named modules always run; only bare runs honour cadence.
FORCED=0
[ "${#WANTED[@]}" -gt 0 ] && FORCED=1

STATE_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/devup"

declare -A RESULTS=() DURATIONS=() NOTES=()

header() { printf '\n%s== %s ==%s\n' "$BOLD" "$1" "$RESET"; }

cadence_seconds() { # cadence_seconds <Nh|Nd|Nw> -> seconds, or fail
    local n unit
    n="${1%[hdw]}"
    unit="${1#"$n"}"
    case "$n" in '' | *[!0-9]*) return 1 ;; esac
    case "$unit" in
        h) echo $((n * 3600)) ;;
        d) echo $((n * 86400)) ;;
        w) echo $((n * 604800)) ;;
        *) return 1 ;;
    esac
}

fmt_dur() { # fmt_dur <seconds> -> "42s" / "2m08s"
    if [ "$1" -ge 60 ]; then
        printf '%dm%02ds' $(($1 / 60)) $(($1 % 60))
    else
        printf '%ds' "$1"
    fi
}

human_age() { # human_age <seconds> -> "45s" / "12m" / "3h" / "2d"
    if [ "$1" -ge 86400 ]; then echo "$(($1 / 86400))d"
    elif [ "$1" -ge 3600 ]; then echo "$(($1 / 3600))h"
    elif [ "$1" -ge 60 ]; then echo "$(($1 / 60))m"
    else echo "${1}s"
    fi
}

manifest_get() { # manifest_get <module> <jq-expr>
    jq -r --arg m "$1" ".[\$m]$2" "$MANIFEST"
}

# Write bash completions if the module declares a generate command, and
# rewrite them when an upgrade changed them. Never fatal.
install_completions() { # install_completions <module>
    local gen dest
    gen="$(manifest_get "$1" '.completions.generate // empty')"
    [ -n "$gen" ] || return 0
    dest="${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion/completions/$1"
    mkdir -p "${dest%/*}"
    if eval "$gen" > "$dest.tmp" 2>/dev/null && [ -s "$dest.tmp" ]; then
        if cmp -s "$dest.tmp" "$dest"; then rm -f "$dest.tmp"; return 0; fi
        mv "$dest.tmp" "$dest"
        echo "bash completions installed -> $dest"
    else
        rm -f "$dest.tmp"
        echo "completions generation failed for $1 (non-fatal)" >&2
    fi
    return 0
}

# Runs only inside a module subshell, hence the exits: 90 = tool not
# installed (skip), otherwise the first failing update command's code.
declarative_module() { # declarative_module <module>
    local req cmd
    # shellcheck disable=SC2016  # $m is a jq variable, not a shell expansion
    while IFS= read -r req; do
        command -v "$req" >/dev/null || exit 90
    done < <(manifest_get "$1" '.requires // $m | if type=="array" then .[] else . end')
    # The command list is fed on fd 3, not stdin, so the eval'd commands
    # keep the terminal as stdin — apt's [Y/n] confirm must read the
    # keyboard, not the exhausted pipe (which answers "Abort" for you).
    while IFS= read -r cmd <&3; do
        printf '+ %s\n' "$cmd"
        eval "$cmd" || exit "$?"
    done 3< <(manifest_get "$1" '.update[]')
    install_completions "$1"
}

# Cadence: a module may declare e.g. "cadence": "1d"; a bare run skips it
# (silently — it surfaces in the summary as "fresh") while its last success is
# younger than that window. A stamp from the future (the clock was wrong when
# it was written) doesn't count, or the module would stay fresh until then.
is_fresh() { # is_fresh <module>; sets NOTES when it is
    local cad win stamp="$STATE_DIR/$1" age
    [ "$FORCED" = 0 ] || return 1
    cad="$(manifest_get "$1" '.cadence // empty')"
    [ -n "$cad" ] && [ -f "$stamp" ] && win="$(cadence_seconds "$cad")" || return 1
    age=$(($(date +%s) - $(stat -c %Y "$stamp")))
    [ "$age" -ge 0 ] && [ "$age" -lt "$win" ] || return 1
    NOTES[$1]="ran $(human_age "$age") ago, cadence $cad"
}

run_module() { # run_module <name>
    local script rc start
    if is_fresh "$1"; then
        RESULTS[$1]="fresh"
        return
    fi
    header "$1"
    start=$(date +%s)
    script="$(manifest_get "$1" '.script // empty')"
    # Subshell on purpose: a module that dies outright takes the subshell with
    # it and nothing else. Traps reset in a subshell, so INT still kills it.
    if [ -n "$script" ]; then
        ( "$REPO_DIR/$script" ) 9>&-; rc=$?
    else
        ( declarative_module "$1" ) 9>&-; rc=$?
    fi
    DURATIONS[$1]=$(($(date +%s) - start))
    if [ "$rc" -eq 0 ]; then
        RESULTS[$1]="ok"
        mkdir -p "$STATE_DIR" && touch "$STATE_DIR/$1"
    elif [ "$rc" -eq 90 ]; then
        RESULTS[$1]="skip"
    else
        RESULTS[$1]="fail"
    fi
}

# ---- plan --------------------------------------------------------------------

# The command a module needs: its `requires`, a script's plain
# `command -v X >/dev/null || return 90` guard, or the module's own name.
# Prints nothing when only the script itself can tell.
needed_tools() { # needed_tools <module>
    local script
    script="$(manifest_get "$1" '.script // empty')"
    if [ -n "$script" ]; then
        sed -n 's/^ *command -v \([A-Za-z0-9._+-]*\) >\/dev\/null || return 90.*/\1/p' \
            "$REPO_DIR/$script" | head -1
    else
        # shellcheck disable=SC2016  # $m is a jq variable
        manifest_get "$1" '.requires // $m | if type=="array" then .[] else . end'
    fi
}

if [ "$PLAN" = 1 ]; then
    for m in "${selected[@]}"; do
        state="would run"
        if is_fresh "$m"; then
            state="fresh (${NOTES[$m]})"
        else
            while IFS= read -r tool; do
                [ -z "$tool" ] || command -v "$tool" >/dev/null || state="not installed"
            done < <(needed_tools "$m")
        fi
        printf '%-15s %-14s %s\n' "$m" "$state" "$(manifest_get "$m" '.description // ""')"
    done
    exit 0
fi

# ---- run ---------------------------------------------------------------------

# One run at a time: two would race on the same trees in /usr/local and /opt.
# Modules get fd 9 closed, so nothing they leave running can hold the lock.
if ! { mkdir -p "$STATE_DIR" && exec 9>"$STATE_DIR/.lock"; }; then
    echo "devup: cannot write to $STATE_DIR" >&2
    exit 1
fi
flock -n 9 || { echo "devup: another devup is already running" >&2; exit 1; }

for m in "${selected[@]}"; do
    run_module "$m"
done

# ---- summary -----------------------------------------------------------------

header "summary"
width=0
for m in "${selected[@]}"; do
    [ "${#m}" -gt "$width" ] && width=${#m}
done
n_ok=0 n_fresh=0 n_skip=0 n_fail=0 total_s=0
for m in "${selected[@]}"; do
    total_s=$((total_s + ${DURATIONS[$m]-0}))
    case "${RESULTS[$m]-}" in
        ok)
            n_ok=$((n_ok + 1))
            printf '  %s✓%s %-*s %s\n' "$GREEN" "$RESET" "$width" "$m" \
                "$(fmt_dur "${DURATIONS[$m]-0}")" ;;
        fresh)
            n_fresh=$((n_fresh + 1))
            printf '  %s·%s %-*s %s%s%s\n' "$DIM" "$RESET" "$width" "$m" \
                "$DIM" "fresh (${NOTES[$m]-})" "$RESET" ;;
        skip)
            n_skip=$((n_skip + 1))
            printf '  %s-%s %-*s %s\n' "$YELLOW" "$RESET" "$width" "$m" \
                "${YELLOW}skipped (not installed)$RESET" ;;
        fail)
            n_fail=$((n_fail + 1))
            printf '  %s✗%s %-*s %s\n' "$RED" "$RESET" "$width" "$m" \
                "${RED}FAILED$RESET after $(fmt_dur "${DURATIONS[$m]-0}") — see output above" ;;
        *)
            n_fail=$((n_fail + 1))
            printf '  %s?%s %-*s %s\n' "$RED" "$RESET" "$width" "$m" \
                "${RED}no result$RESET" ;;
    esac
done
printf '\n  %d modules · %s%d ok%s' "${#selected[@]}" "$GREEN" "$n_ok" "$RESET"
[ "$n_fresh" -gt 0 ] && printf ' · %d fresh' "$n_fresh"
[ "$n_skip" -gt 0 ] && printf ' · %s%d skipped%s' "$YELLOW" "$n_skip" "$RESET"
[ "$n_fail" -gt 0 ] && printf ' · %s%d failed%s' "$RED" "$n_fail" "$RESET"
printf ' · %s\n' "$(fmt_dur "$total_s")"

[ "$n_fail" -eq 0 ] || exit 1
