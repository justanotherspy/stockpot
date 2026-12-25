#!/usr/bin/env bash
# devup module: hey — HEY email CLI. `hey upgrade`, then re-run its setup
# after a real upgrade so the agent skill, completions and coding-agent
# integrations match the new binary.
set -u

# Print the summary of a hey JSON envelope, or the raw output when it isn't
# one (a crash, a stray non-JSON line).
hey_summary() { # hey_summary <json>
    jq -r '.summary // .error.message // .' <<<"$1" 2>/dev/null || printf '%s\n' "$1"
}

section_hey() {
    command -v hey >/dev/null || return 90
    local out status
    # `hey upgrade` never prompts: it is a no-op at the latest release and
    # otherwise swaps the verified binary in place. --json gives a
    # parseable envelope (status: up_to_date | upgraded).
    out="$(hey upgrade --json)" || { hey_summary "$out"; return 1; }
    status="$(jq -r '.data.status // empty' <<<"$out" 2>/dev/null)"
    case "$status" in
        up_to_date)
            echo "hey already up to date ($(jq -r '.data.version' <<<"$out"))"
            return 0 ;;
        upgraded)
            echo "updated hey: $(jq -r '"\(.data.from) -> \(.data.to)"' <<<"$out")" ;;
        *)  hey_summary "$out"; return 1 ;;
    esac
    # `hey setup` is a wizard with a TUI: HEY_NONINTERACTIVE=1 disables every
    # prompt (no OAuth browser hand-off, no questions). A missing login then
    # shows up as an issue hint below rather than a prompt — logging in is
    # Daniel's to do by hand (`hey auth login`). Omarchy is another desktop.
    # HEY_SETUP_AGENT is deliberately left to the environment so the
    # coding-agent selection matches whatever Daniel's own setup run chose.
    out="$(HEY_NONINTERACTIVE=1 hey setup --skip-omarchy --json)" ||
        { hey_summary "$out"; return 1; }
    hey_summary "$out"
    jq -r '.data.issues[]? | "  \(.check) — \(.hint)"' <<<"$out" 2>/dev/null
    return 0
}

section_hey
