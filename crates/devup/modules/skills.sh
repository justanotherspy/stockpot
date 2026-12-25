#!/usr/bin/env bash
# devup module: skills — body extracted verbatim from the original section_skills.
set -u

section_skills() {
    # Claude skills that live in a git checkout instead of being copied into
    # ~/.claude/skills: fast-forward the repo to its default remote branch, then
    # refresh the symlinks pointing at it. Skill dirs added upstream get linked,
    # and links whose upstream dir went away get pruned. A real directory in the
    # destination is left alone — that's a hand-made skill, not ours to delete.
    local repo="$HOME/repos/sprites-agent-plugin"
    local dest="$HOME/.claude/skills"
    [ -d "$repo/.git" ] || return 90
    local branch
    git -C "$repo" remote set-head origin --auto >/dev/null 2>&1
    branch="$(git -C "$repo" symbolic-ref --short refs/remotes/origin/HEAD 2>/dev/null)"
    branch="${branch#origin/}"
    [ -n "$branch" ] || branch="$(git -C "$repo" rev-parse --abbrev-ref HEAD)"
    git -C "$repo" fetch --quiet --prune origin || return 1
    git -C "$repo" checkout --quiet "$branch" || return 1
    git -C "$repo" merge --ff-only "origin/$branch" || return 1
    echo "sprites-agent-plugin: $branch @ $(git -C "$repo" rev-parse --short HEAD)"

    mkdir -p "$dest"
    local src name d linked=0 skipped=0 pruned=0
    for src in "$repo"/skills/*/; do
        [ -d "$src" ] || continue
        name="$(basename "$src")"
        d="$dest/$name"
        if [ -e "$d" ] && [ ! -L "$d" ]; then
            echo "  skip $name (real file/dir in place, not a link)" >&2
            skipped=$((skipped + 1))
            continue
        fi
        ln -sfn "$repo/skills/$name" "$d" && linked=$((linked + 1))
    done
    for d in "$dest"/*; do
        [ -L "$d" ] || continue
        case "$(readlink "$d")" in
            "$repo"/skills/*) [ -e "$d" ] || { rm -f "$d"; pruned=$((pruned + 1)); } ;;
        esac
    done
    echo "  skills linked: $linked  skipped: $skipped  pruned: $pruned"
}

section_skills
