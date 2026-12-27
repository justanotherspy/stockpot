#!/bin/sh
# Holds the plugin's files to one another, where its own tests cannot reach.
#
# A test of a hooks module may import code and nothing else, so it can read
# neither `.mcp.json`, a script, the manifest nor the skill. This does:
# `just plugin-check` runs it after `claude plugin test`.
#
# It needs `jq`. It runs the hook script against a pretend `stockpot` in a
# temporary directory, reads the plugin's files, and changes nothing.
set -u

here=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd) || exit 1
cd "$here" || exit 1

if ! command -v jq >/dev/null 2>&1; then
  echo "wiring.sh needs jq, and jq is not installed." >&2
  exit 1
fi

failed=0
# check <what is promised> <command ...>: the command says whether it holds.
check() {
  what=$1
  shift
  if "$@" >/dev/null 2>&1; then
    printf 'ok    %s\n' "$what"
  else
    printf 'FAIL  %s\n' "$what"
    failed=$((failed + 1))
  fi
}
has() { grep -qF -- "$2" "$1"; }
lacks() { ! grep -qF -- "$2" "$1"; }
is() { test "$1" = "$2"; }

# The four commands the plugin relies on are named in lib/binary.ts. The files
# that cannot import it say the same words, and the mod runs the binary in one
# place, with arguments that come from there.
check 'lib/binary.ts names the binary' has lib/binary.ts "export const BINARY = 'stockpot'"
check 'lib/binary.ts names status --json' has lib/binary.ts "status: ['status', '--json']"
check 'lib/binary.ts names garlic hook <event> --json' has lib/binary.ts "['garlic', 'hook', event, '--json']"
check 'lib/binary.ts names shuck monitor stream' has lib/binary.ts "monitor: ['shuck', 'monitor', 'stream']"
check 'lib/binary.ts names mcp' has lib/binary.ts "mcp: ['mcp']"
check '.mcp.json runs stockpot mcp' jq -e '.mcpServers.stockpot.command == "stockpot" and .mcpServers.stockpot.args == ["mcp"]' .mcp.json
check 'scripts/monitor.sh runs stockpot shuck monitor stream' has scripts/monitor.sh 'stockpot shuck monitor stream'
# shellcheck disable=SC2016 # The variable is Claude Code's to fill in, not this shell's.
check 'monitors/monitors.json is a bare array of the one monitor, on the script' \
  jq -e 'type == "array" and length == 1 and .[0].command == "sh \"${CLAUDE_PLUGIN_ROOT}/scripts/monitor.sh\""' monitors/monitors.json
check 'the mod runs the binary in one place' is "$(cat hooks/*.ts hooks/*.tsx | grep -cF 'process.run(')" 1
check 'and that place puts the name from lib/binary.ts in front' has hooks/stove.ts '$.process.run([BINARY, ...argv]'
check 'no caller spells its arguments by hand' is "$(cat hooks/*.ts hooks/*.tsx | grep -cE "run\(\\\$, \[?['\"]")" 0

# The manifest, by the marketplace's rules.
manifest=.claude-plugin/plugin.json
check 'the manifest has a version' jq -e '.version | test("^[0-9]+\\.[0-9]+\\.[0-9]+$")' "$manifest"
check 'the manifest points at the stockpot repository' \
  jq -e '(.homepage | startswith("https://github.com/justanotherspy/stockpot")) and .repository == "https://github.com/justanotherspy/stockpot"' "$manifest"
# shellcheck disable=SC2016 # A key of the manifest, not a variable.
check 'the manifest has no $schema, and declares neither the monitor nor the hooks' \
  jq -e '(has("$schema") or has("monitors") or has("hooks")) | not' "$manifest"
check 'the manifest says which Claude Code it needs, and where its types are' \
  jq -e '(.engines["claude-code"] | startswith(">=")) and .types == "./types/index.d.ts"' "$manifest"
check 'the corner option leads with the sous' \
  jq -e '.userConfig.corner.default == "sous" and .userConfig.corner.options == ["sous", "pot", "meter", "off"]' "$manifest"
check 'there is no bin/ at the plugin root' test ! -e bin
check 'there is one skill' is "$(find skills -name SKILL.md | wc -l | tr -d ' ')" 1

# Time is counted once: the module sits above every hook command, and every
# hook command is the one script that steps aside for it.
hooks=hooks/hooks.json
check 'hooks.json loads the module' jq -e '.modules == ["./register.tsx"]' "$hooks"
check 'hooks.json has the five events' \
  jq -e '(.hooks | keys) == ["PostToolUse", "SessionEnd", "SessionStart", "Stop", "UserPromptSubmit"]' "$hooks"
# shellcheck disable=SC2016
check 'every hook command is scripts/hook.sh with its event' \
  jq -e '{"SessionStart": "session-start", "UserPromptSubmit": "prompt", "Stop": "stop", "SessionEnd": "session-end", "PostToolUse": "post-tool-use"} as $word
    | [.hooks | to_entries[] | .key as $event | .value[].hooks[] | .type == "command" and .command == "sh \"${CLAUDE_PLUGIN_ROOT}/scripts/hook.sh\" " + $word[$event]]
    | length == 5 and all' "$hooks"
for event in $(jq -r '.hooks | keys[]' "$hooks"); do
  check "the module hears classic.$event above the command" has hooks/register.tsx "on('classic.$event'"
done
check 'the module sets the marker, spelled out' has hooks/register.tsx "\$.env.set('STOCKPOT_MOD', '1')"
check 'the hook script reads the same marker' has scripts/hook.sh 'STOCKPOT_MOD'
check 'lib/binary.ts names the same marker' has lib/binary.ts "MOD_COUNTS = 'STOCKPOT_MOD'"
check 'the module sets the footer variable, spelled out' has hooks/register.tsx "\$.env.set('GARNISH_FOOTER_COLUMNS',"
check 'lib/binary.ts names the same footer variable' has lib/binary.ts "FOOTER_COLUMNS = 'GARNISH_FOOTER_COLUMNS'"

# The hook script, against a pretend binary that writes down what it was given.
work=$(mktemp -d) || exit 1
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM
mkdir "$work/bin" "$work/empty"
cat >"$work/bin/stockpot" <<'EOF'
#!/bin/sh
printf '%s|' "$*" >>"$STOCKPOT_TEST_LOG"
cat >>"$STOCKPOT_TEST_LOG"
echo 'a nudge from the binary'
exit "${STOCKPOT_TEST_EXIT:-0}"
EOF
chmod +x "$work/bin/stockpot"
log=$work/log
with_binary="$work/bin:$PATH"

: >"$log"
out=$(printf '{"session_id":"s1"}' | env STOCKPOT_MOD=1 STOCKPOT_TEST_LOG="$log" PATH="$with_binary" sh scripts/hook.sh prompt)
check 'with the module counting, the hook command ends with 0' is "$?" 0
check 'with the module counting, it hands the binary nothing and prints nothing' is "$out$(cat "$log")" ''

: >"$log"
out=$(printf '{"session_id":"s1"}' | env -u STOCKPOT_MOD STOCKPOT_TEST_LOG="$log" PATH="$with_binary" sh scripts/hook.sh prompt)
check 'without the module, it ends with 0' is "$?" 0
check 'without the module, it hands over the one event, with what came on stdin' is "$(cat "$log")" 'hook prompt|{"session_id":"s1"}'
check 'without the module, what the binary prints is passed on' is "$out" 'a nudge from the binary'

: >"$log"
printf '{}' | env -u STOCKPOT_MOD STOCKPOT_TEST_LOG="$log" STOCKPOT_TEST_EXIT=2 PATH="$with_binary" sh scripts/hook.sh stop >/dev/null
check 'a binary that fails still costs the session nothing' is "$?" 0
check 'and it was asked' is "$(cat "$log")" 'hook stop|{}'

: >"$log"
env -u STOCKPOT_MOD STOCKPOT_TEST_LOG="$log" PATH="$with_binary" sh scripts/hook.sh </dev/null
check 'with no event named, it ends with 0' is "$?" 0
check 'with no event named, it runs nothing' test ! -s "$log"

env -u STOCKPOT_MOD PATH="$work/empty" "$(command -v sh)" scripts/hook.sh prompt </dev/null
check 'with no binary, it ends with 0' is "$?" 0

# The skill teaches the plan first, with the commands lib/binary.ts names.
skill=skills/kitchen/SKILL.md
for plan in 'stockpot restock --plan' 'stockpot restock --clean --plan' 'stockpot freeze --plan' 'stockpot thaw --plan' 'stockpot stove --plan' 'stockpot pantry' 'stockpot skim' 'stockpot sous'; do
  check "lib/binary.ts names: $plan" has lib/binary.ts "'$plan'"
  check "the skill names: $plan" has "$skill" "$plan"
done
# shellcheck disable=SC2016 # Backticks in the skill's own words.
check 'the skill says never to run --apply unasked' has "$skill" 'Never run `--apply` unasked'
check 'no plan the panel copies carries --apply' is "$(sed -n '/^export const PLANS/,/^}/p' lib/binary.ts | grep -cF -- '--apply')" 0

# The README says how to check the plugin and how to move over from the old one.
check 'the README names just plugin-check' has README.md 'just plugin-check'
check 'the README has the first migration command' has README.md 'claude plugin marketplace update justanotherspy'
check 'the README has the second migration command' has README.md 'claude plugin update stockpot@justanotherspy'
check 'the README does not send anyone to the old home' lacks README.md 'claude-plugins/tree/main/plugins/stockpot'

# No em dash and no en dash, in anything the plugin ships. The types Claude
# Code writes beside the manifest are its own and are not shipped.
en=$(printf '\342\200\223')
em=$(printf '\342\200\224')
dashed=$(find . \( -path ./.claude-plugin/types -o -name node_modules \) -prune -o -type f ! -name icon.png -exec grep -l -e "$en" -e "$em" {} +)
check "no em or en dash in the plugin's files${dashed:+ (found in: $(echo "$dashed" | tr '\n' ' '))}" is "$dashed" ''

if [ "$failed" -gt 0 ]; then
  printf '\n%s of the wiring checks failed.\n' "$failed"
  exit 1
fi
printf '\nThe wiring holds.\n'
