---
paths:
  - "scripts/**"
  - ".githooks/**"
  - ".claude/hooks/**"
  - "justfile"
  - "crates/devup/modules/**"
  - "crates/devup/modules.json"
  - "plugins/stockpot/scripts/**"
  - "plugins/stockpot/tests/*.sh"
---

# Scripts, hooks, the justfile, restock's modules and the plugin's scripts

They run on Linux (Pop!_OS, Ubuntu, WSL), on macOS and in Claude Code
cloud sessions, and nowhere else.

| files | shell | starts with |
|---|---|---|
| `scripts/*.sh`, `.githooks/*` | bash | `set -euo pipefail` and a `cd` to the repository's root (`commit-msg` is one `exec`) |
| `.claude/hooks/session-start.sh` | bash | `set -u` alone, because it must never fail |
| `crates/devup/modules/*.sh` | bash | `set -u`, and sources `lib.sh` when it uses a helper (`lib.sh` itself is only ever sourced) |
| `plugins/stockpot/scripts/*.sh`, `plugins/stockpot/tests/*.sh` | POSIX `sh`: no arrays, `[[ ]]` or `local` | nothing, or `set -u` in the tests |

## Portable shell

- A Mac has bash 3.2 and BSD tools, so what may run there keeps to them: no
  associative arrays or `mapfile`, an empty array counts as unset under
  `set -u` (`crates/devup/modules/cargobins.sh` shows the way round), no
  GNU-only flag of `sed`, `awk`, `grep`, `find`, `date` or `stat`, and
  `sha256sum` only with `shasum -a 256` behind it. A module that
  `modules.json` keeps to Linux (`"on": "linux"`) may use GNU tools.
- **`just lint-shell`, part of `just check`, must stay clean**: shellcheck
  over `scripts/*.sh`, `.githooks/*`, `.claude/hooks/*.sh`,
  `crates/devup/modules/*.sh`, `plugins/stockpot/scripts/*.sh` and
  `plugins/stockpot/tests/*.sh`. A script anywhere else goes onto that
  list. A `# shellcheck disable=` sits on the one command that needs it.

## Downloads

- **A prebuilt tool that a script fetches for work on stockpot is pinned
  and sha256-checked before it is used** (`download_verified` in
  `scripts/setup.sh`, the same check in `scripts/test-restic.sh`). Raise a
  version and all of its hashes together, by hand. `setup.sh --all` builds
  its cargo tools from source at a pinned version (`--binstall` is the
  opt-in way round).
- **Never pipe a download into a shell.** Fetch the whole file, check it,
  then run it. `curl` gets `--proto '=https'` (`lib.sh` wraps it so for the
  modules). `scripts/render-cask.sh` may read `file://`, so it has none.
- What `restock` fetches for a person is the newest release, so nothing
  pins it. A file it downloads is checked against a checksum or a
  signature its maker publishes: `github_fetch` (the sha256 GitHub
  publishes, and no digest means no install), `verify_sha256`,
  `verify_signed`, or the maker's own checksum file. A maker's own
  installer goes through `run_installer` or `run_bash_installer`, which
  download it whole first, and its `how` in `modules.json` says what will
  run, because the plan prints it.

## restock's modules (`crates/devup/modules/`)

- **A script installs a tool for the first time only when it was asked
  to.** `installing` (`lib.sh`) is true only under `DEVUP_INSTALL=1`, which
  `restock --install --apply` sets. A plain run updates what is there and
  leaves with 90 when the tool is missing, which restock reads as a skip.
- The plan reads two lines of a script as text
  (`crates/devup/src/plan.rs`), so keep their shape:
  `command -v <tool> >/dev/null || installing || return 90`
  (no `|| installing` where the module can only update), and
  `ours <tool> <path>... || return 90`, which keeps a module off a copy
  that something else updates. A test fails when a script that installs
  into a system directory has no `ours` line.
- Every file here is built into the binary: a new one goes into `SCRIPTS`
  in `crates/devup/src/manifest.rs`, a new module into `modules.json` too,
  and a test names what is missing. One that only knows the x86-64 build
  asks `intel_only` before its first download. The tests run the scripts
  against stub tools on a private `PATH` (`crates/devup/tests/modules.rs`),
  never a real tool.

## The justfile

- One shell, bash, with `-euo pipefail`. Every recipe but `default` has a
  one-line comment above it, which is what `just` lists.
- `check` is the gate, with no CI behind it. What needs the network on
  every run, or a tool only `just setup --all` installs, belongs to `ci`.
  A new recipe's tool goes into `scripts/setup.sh`: pinned, and in `--doctor`.
- Arguments reach a command as given: `[positional-arguments]` with
  `"$@"`, or `{{ quote(name) }}` for a named one. A recipe in which cargo
  builds or tests passes `--locked` (`run` alone does not).
- A recipe gets an allow rule in `.claude/settings.json` only when it
  writes nothing outside the tree but cargo's and rustup's own directories
  (`CLAUDE.md` § Claude Code setup).

## Hooks

- **A hook never costs a session anything.** `session-start.sh` ends with
  0 on every path, acts only when `CLAUDE_CODE_REMOTE=true`, and prints
  one line for each thing it did, because that goes into the session's
  context. Under `plugins/stockpot/`, `scripts/hook.sh` ends with 0
  whatever the binary does and prints nothing of its own (`tests/wiring.sh`
  holds it to that), and `scripts/monitor.sh` waits in silence instead of
  ending.
- `.githooks/` (`just hooks`) runs `scripts/nothing-personal.sh` over what
  is about to be committed and over the message, and `cargo fmt --check`.
  Keep it fast: the rest of `just check` is run by hand. Never `--no-verify`.
