# stockpot

garlic, garnish, shuck, restock and dead-drop as one Rust binary.

```
stockpot                # everything at a glance: time, CI, pins, toolchain, mail, drops
stockpot board          # the same, live in the terminal
stockpot shuck logs     # the failing step's log for this branch's pull request
stockpot garlic status  # today in Claude Code
stockpot garnish setup  # the status line's own screen
stockpot restock --plan # what a toolchain update would do (Pop!_OS only)
stockpot restock --clean # see what takes up space, choose what to remove
stockpot serve          # dead-drop's ingest and garlic's shared state, one server
stockpot drop "hello"   # send a dead drop
```

The first word picks the tool, and each tool keeps its own `--help`. Run through
a link named `garlic`, `garnish`, `shuck` or `restock`, the binary is that tool, so
the plugins and scripts that already call them keep working.

`restock` is a personal tool: it updates the toolchain of one Pop!_OS laptop,
and refuses to run anywhere else. Installed with `cargo install --git`, stockpot
is one of the things it updates. It used to be called devup, and still answers
to that name.

## What is shared

The point of one binary is what the tools can do together:

- **`stockpot line`** is the Claude Code status line: garnish's rows, then a row
  with garlic's time and shuck's verdict on this branch. It reads files only, no
  network.
- **`stockpot hook <event>`** is one hook for every tool. garlic counts the turn,
  shuck follows the session into worktrees and re-checks CI after a push.
- **`stockpot mcp`** gives Claude read-only tools over all of it: status, today's
  time, failing CI logs, action pins, one action's pin, the toolchain plan.
- **`stockpot status --json`** is the same snapshot the board draws, for scripts.
- **`plugins/stockpot`** is the Claude Code plugin: hooks, the CI monitor, the MCP
  server and a skill.

## Install

```sh
brew install --cask justanotherspy/tap/stockpot
```

That is a prebuilt binary, for Linux on Intel and Arm. With a Rust
nightly, `cargo install --locked --git https://github.com/justanotherspy/stockpot stockpot`
builds the same thing. Then:

```sh
stockpot link      # garlic, garnish, shuck, restock and devup become links to it
stockpot setup     # wire the status line and hooks into Claude Code (--dry-run to look first)
stockpot doctor    # what is wired, what is missing, what to do about it
```

`link` never overwrites an installed original: it says what is in the way, and
`--force` moves it to `NAME.bak`. `link --remove` puts it back. `setup` keeps the
settings file from before as `settings.json.stockpot.bak`, leaves a status line
that is not one of these tools alone, and adds no hook that an enabled garlic or
shuck plugin already brings.

If garlic, garnish or shuck came from the same tap, uninstall those casks before
`stockpot link` (without `--zap`, which deletes their state). Homebrew would
otherwise trip over the replaced links at their next upgrade.

`brew upgrade --cask stockpot` upgrades every tool at once, and the links and
settings follow. Before `brew uninstall`, run `stockpot setup --remove` and
`stockpot link --remove`.

garlic, garnish and restock keep their state where they keep it today, so nothing
has to be migrated and going back is a matter of removing the links. The shuck
half has a cache of its own (`~/.cache/stockpot/shuck`), so the Go version can
run beside it.

## Where the parts came from

| Crate | From | How |
| --- | --- | --- |
| `crates/garlic` | [garlic](https://github.com/justanotherspy/garlic) `8c7a1ee318b4` | already Rust: moved whole with its tests, plus an entry point that takes arguments |
| `crates/garnish` | [garnish](https://github.com/justanotherspy/garnish) `458b0a187a47` | already Rust: moved whole with its tests, plus the same |
| `crates/shuck-core` | [shuck](https://github.com/justanotherspy/shuck) `beaa673ec51d` (Go) | log parsing, distillation, rendering, pins, semver, ported against the Go golden files |
| `crates/shuck-gh`, `crates/shuck` | the same | GitHub client, cache, and the `logs`, `reviews`, `all`, `pins`, `action`, `security` commands |
| `crates/shuck-monitor` | the same | the background monitor: daemon, journal, stream, hook |
| `crates/devup` | [devup](https://github.com/justanotherspy/devup) `4c710f7ac18b` (bash) | the engine, plus a plan; the module manifest and scripts began as the originals and are kept here now, built in |
| `crates/serve` | [dead-drop](https://github.com/justanotherspy/dead-drop) `ccd2f012f602` (TypeScript, Cloudflare Workers) and garlic's `backend/` (axum and Redis) | one server, with a queue and state on disk in place of Cloudflare Queues, KV and Redis |
| `crates/stockpot` | new | the binary: dispatch, status, board, line, hook, mcp, link, setup, doctor |

What the ports do differently, on purpose:

- **CI verdicts.** The monitor no longer says "all checks passed" when an outside
  check (Vercel, Codecov) goes red after the last job, when those checks could not
  be read, or when a run has no job to show for it. It notices a new pull request
  on a branch name that was used before, and a re-run that turned green between
  two looks. A pull request that was green before anyone watched shows as passing.
- **Reviews** fall back to REST when GraphQL is refused, and say so. **`shuck pins`**
  takes flags after the directory. Dependabot alerts follow every page.
  `--download-artifacts` is gone.
- **`serve`** counts an IPv6 client by its /64, so one network is one client, and
  closes a connection 60 s after its last answer. A drop that grows past Slack's
  block limit is split. It has no limit on connections per address: keep it behind
  a proxy.
- **restock** (devup) refuses a manifest with an entry that is not an object, where the bash
  one skipped it, and a module that exits 130 stops the run.

Left out on purpose:

- **hey-cli** is Basecamp's program, not one of these. `stockpot status` calls the
  installed `hey` for one number, the unseen count.
- **The mods in claude-plugins** (garlic's panel among them) have to be TypeScript,
  because Claude Code loads them. They keep working through the links.
- `shuck upgrade` and `shuck setup`: Homebrew does the first and `stockpot setup`
  the second.
- `devup --doctor` checks the one laptop devup was written for, so it stays with
  the original.
- The templates, the tap, the renovate preset and the site are not tools.

## Development

There is no CI. `just check`, run locally before every push, is the gate: format, clippy (panic paths denied in every crate but
garlic, which keeps its own lints), tests, doctests. `cargo build --release` makes the one binary.

A release is a signed tag: [docs/releasing.md](docs/releasing.md).
