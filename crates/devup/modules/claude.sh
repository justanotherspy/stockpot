#!/usr/bin/env bash
# devup module: claude — body extracted verbatim from the original section_claude.
set -u

section_claude() {
    local claude="$HOME/.claude/local/claude"
    [ -x "$claude" ] || claude="$(command -v claude 2>/dev/null)" || return 90
    [ -n "$claude" ] || return 90
    "$claude" update
}

section_claude
