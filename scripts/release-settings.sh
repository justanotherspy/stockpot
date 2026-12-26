#!/usr/bin/env bash
# The GitHub settings a release relies on and files cannot carry. Run it once
# before the first tag, signed in to gh as an admin. Running it again changes
# nothing that is right already.
#
#   scripts/release-settings.sh --dry-run    say what it would change
#   scripts/release-settings.sh
#
#   release environment  you approve, admins included, and only v* tags deploy
#   rulesets             .github/rulesets: main takes pull requests with signed
#                        commits, only admins make v* tags, and those never move
#   immutable releases   a published release's files and tag are frozen
set -euo pipefail
cd "$(dirname "$0")/.."

repo=repos/justanotherspy/stockpot
dry_run=0
case "$*" in
  "") ;;
  --dry-run) dry_run=1 ;;
  *) echo "usage: scripts/release-settings.sh [--dry-run]" >&2; exit 2 ;;
esac

# change METHOD PATH: one request, with its body on stdin.
change() {
  if [ "$dry_run" = 1 ]; then
    echo "  would $1 $2"
    jq . | sed 's/^/    /'
  else
    echo "  $1 $2"
    gh api --method "$1" "$2" --input - >/dev/null
  fi
}

echo "release environment"
me="$(gh api user --jq .id)"
jq -n --argjson me "$me" '{
  wait_timer: 0,
  prevent_self_review: false,
  reviewers: [{type: "User", id: $me}],
  can_admins_bypass: false,
  deployment_branch_policy: {protected_branches: false, custom_branch_policies: true}
}' | change PUT "$repo/environments/release"
rules="$(gh api "$repo/environments/release/deployment-branch-policies" \
  --jq '[.branch_policies[] | "\(.type) \(.name)"] | join(", ")' 2>/dev/null || true)"
case "$rules" in
  "tag v*") echo "  deploys from v* tags already" ;;
  "" | *"{"*) jq -n '{name: "v*", type: "tag"}' |
    change POST "$repo/environments/release/deployment-branch-policies" ;;
  *)
    echo "it deploys from: $rules. Remove what is not 'tag v*' at" >&2
    echo "https://github.com/justanotherspy/stockpot/settings/environments and run this again" >&2
    exit 1
    ;;
esac

echo "rulesets"
existing="$(gh api "$repo/rulesets?per_page=100" --jq '.[] | "\(.id) \(.name)"')"
for file in .github/rulesets/*.json; do
  name="$(jq -r .name "$file")"
  id="$(awk -v name="$name" '{ id = $1; sub(/^[0-9]+ /, "") } $0 == name { print id }' <<< "$existing")"
  if [ -n "$id" ]; then
    change PUT "$repo/rulesets/$id" < "$file"
  else
    change POST "$repo/rulesets" < "$file"
  fi
done

echo "immutable releases"
echo '{}' | change PUT "$repo/immutable-releases"
