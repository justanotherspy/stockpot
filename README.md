# stockpot

garlic, garnish, shuck, restock and dead-drop as one Rust binary.

```
stockpot                # every tool on one screen, a tab for each
stockpot status         # everything at a glance: time, CI, pins, toolchain, mail, drops
stockpot shuck logs     # the failing step's log for this branch's pull request
stockpot garlic status  # today in Claude Code
stockpot garnish setup  # the status line's own screen
stockpot restock --plan # what a toolchain update would do (Pop!_OS only)
stockpot restock --clean # see what takes up space, choose what to remove
stockpot freeze         # an encrypted, checked backup of what you choose
stockpot thaw           # restore it, all or a part
stockpot stove          # firmware updates, with a backup check before any goes in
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

## The screen

`stockpot` in a terminal opens a screen with a tab for each tool. The first visit
starts with a short welcome that says what each one is for; `w` shows it again.

- **Home** lists what needs you, most pressing first. Enter does it.
- **Laptop, GitHub, Time, Status line and Drops** each say what the tool does,
  where to start, and how things stand. Beside that are all its commands, with
  their options to fill in and the command line they make.
- **Setup** shows what is connected to Claude Code and your shell, and does what
  is missing.

Every command is one `/` away. A command that needs a password or draws a screen
of its own gets the whole terminal and brings you back after. Anything that
changes or removes something asks first.

`t` goes through eight themes and `a` turns the animations off; both are
remembered. It draws up to sixty frames a second, fewer when you have not
touched it for a while, and stands still when another window has the keyboard.
`stockpot ui github` opens at a tab, and `?` lists the keys.

In a pipe or a script, `stockpot` alone is `stockpot status`.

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

## Backup and firmware

```sh
stockpot freeze          # choose what goes in, with sizes, then encrypt and check it
stockpot thaw            # restore into a new folder
stockpot stove           # which firmware updates are waiting (changes nothing)
stockpot stove --apply   # install them, after the checks and your yes
```

**`freeze`** drives [restic](https://restic.net), which does all the encrypting. If
restic is not there, stockpot offers to fetch the official release, checks it
against the sha256 GitHub publishes, and `restock` keeps it current.

- You choose between groups: documents, keys, config, repos, browsers, packages,
  media, downloads and apps. The choice and the folder are remembered. `--include
  PATH` adds anything else in the home directory.
- Repos go in whole, with uncommitted and unpushed work. Build output, caches and
  downloaded toolchains stay out, and it lists what it skipped and which folders no
  group covers. `freeze --plan` shows all that and changes nothing.
- File names and contents are encrypted before anything reaches the folder.
  Afterwards the whole folder is read back and checked. A second run adds only what
  changed. Old backups in the folder are never removed.
- **The passphrase is the only way in. Lose it and the backup is lost.** stockpot
  does not store it. Keep it somewhere other than the laptop.
- The backup is a local folder. Copy the whole folder off the laptop, for example to
  a private Google Drive folder, and again after each run: stockpot uploads nothing.

Without questions, for a script:

```sh
my-password-manager get backup | stockpot freeze --yes --passphrase-stdin \
    --groups documents,keys,repos --to ~/backup
```

**`thaw`** takes groups or paths (`stockpot thaw keys .config/nvim --to ~/restored`),
or restores everything. `--list` shows what there is. Files that are already there
are kept unless you say otherwise.

**A fresh machine without stockpot** needs the folder, the passphrase and restic 0.17
or newer. `HOW-TO-RESTORE.txt` in the folder says the same:

```sh
restic -r BACKUP_FOLDER/repo restore latest --target restored
```

**`stove`** asks fwupd what is waiting and shows versions, urgency, and what needs a
restart or the charger. `--apply` stops when the battery is low or a needed charger is
out, looks for a checked backup from the last week and offers to make one, warns about
the disk's passphrase when the disk is encrypted, and then asks. fwupd does the
installing, and you do the restart.

**With `restock`**: a full run, or `restock --plan`, ends with how many firmware updates
are waiting and how old the last backup is. It never installs firmware or starts a
backup itself. `stockpot status`, `board` and `doctor` show the same.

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
| `crates/freezer` | new | `freeze`, `thaw` and `stove`, on top of restic and fwupd |
| `crates/stockpot` | new | the binary: dispatch, the screen, status, board, line, hook, mcp, link, setup, doctor |

What the ports do differently, on purpose:

- **CI verdicts.** The monitor no longer says "all checks passed" when an outside
  check (Vercel, Codecov) goes red after the last job, when those checks could not
  be read, or when a run has no job to show for it. It notices a new pull request
  on a branch name that was used before, and a re-run that turned green between
  two looks. A pull request that was green before anyone watched shows as passing.
  A commit passes only when a check did, and none was cancelled, waits for an
  approval or is still going. A run that a newer one replaced does not count.
- **Comments from others.** Anyone can comment on a public pull request, so only a
  review from somebody who may push asks Claude for anything. What the monitor
  quotes cannot end the block it is in, and nothing from GitHub steers the terminal.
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
garlic, which keeps its own lints), tests, doctests. The backup tests run a real
restic, which `just tools` puts in `target/tools`. `cargo build --release` makes the one binary.

A release is a signed tag: [docs/releasing.md](docs/releasing.md).
