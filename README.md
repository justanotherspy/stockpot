# stockpot

Your tools, your machine, your repositories and your Claude Code setup on one
screen, from one Rust binary. garlic, garnish, shuck, restock and dead-drop live
in it, with a few new ones.

**Everything shows its plan first.** A command that would change something prints
what it would do and changes nothing. Add `--apply` to do it. In the screen, a yes
to a question that lists the steps does the same.

```
stockpot                 # the screen: nine tabs, all of it
stockpot status          # everything at a glance: time, CI, pins, toolchain, mail, drops
stockpot setup           # what Claude Code still needs, and the plan for it
stockpot shuck logs      # the failing step's log for this branch's pull request
stockpot skim            # your repositories: CI, updates, pull requests, security
stockpot pantry          # what Claude Code is set up with, scope by scope
stockpot sous            # your companion, one of a kind on each machine
stockpot garlic status   # today in Claude Code
stockpot garnish setup   # the status line's own screen
stockpot restock         # what a toolchain update would do (Pop!_OS, Ubuntu, macOS)
stockpot restock --install # which tools are missing, and how each would be installed
stockpot restock --clean # what takes up space and could go
stockpot freeze          # the plan for an encrypted, checked backup
stockpot thaw            # the plan for restoring it, all or a part
stockpot stove           # which firmware updates are waiting
stockpot serve           # dead-drop's ingest and garlic's shared state, one server
stockpot drop "hello"    # send a dead drop
```

The first word picks the tool, and each tool keeps its own `--help`. Run through
a link named `garlic`, `garnish`, `shuck` or `restock`, the binary is that tool, so
the plugins and scripts that already call them keep working.

`restock` updates the toolchain of a Pop!_OS or Ubuntu machine, in WSL too, or of a
Mac, and refuses to run anywhere else. A plain run only updates what is there, and it
leaves a tool alone that apt, snap, mise or your home directory provides in place of
the copy it would update. Installed with `cargo install --git`, stockpot
is one of the things it updates. It used to be called devup, and still answers
to that name.

**To install what is missing**, `stockpot restock --install` lists the tools that are
not here, how each would be installed, and which ones ask for your password. Then
name the ones you want:

```sh
stockpot restock --install --apply go bun
```

In the screen that is the Install page of the Software tab. Nothing is chosen for you.
On a Mac the tools come from Homebrew where it has them. On Linux they come from apt,
from a release checked against its maker's checksum or signature, or from the maker's
own installer. The list says which, and says so when an installer is not checked first.

## macOS

stockpot needs [Homebrew](https://brew.sh) and Rust to build:

```sh
brew install rustup git
rustup default stable    # brew says what to add to PATH, if anything
cargo install --git https://github.com/justanotherspy/stockpot stockpot --locked
stockpot doctor
```

- **`restock`** starts with Homebrew: it installs what your Brewfile lists and is not
  there yet, then upgrades every formula and app Homebrew installed. Tools that come
  from somewhere else, such as rustup or Claude Code, have their own modules after it.
- The Brewfile is `~/.Brewfile`, or where Homebrew's own variables say. It is a plain
  list, and `brew bundle dump --global` writes one from what you have now:

  ```ruby
  brew "gh"
  brew "ripgrep"
  cask "ghostty"
  ```

- **`stove`** has nothing to do, because macOS updates the firmware.
- **`freeze`** and **`thaw`** work as on Linux.

## Ubuntu in WSL

stockpot runs on Ubuntu 26.04 in WSL 2. To build it there:

```sh
sudo apt update && sudo apt install build-essential pkg-config curl git jq unzip
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # then open a new terminal
git clone https://github.com/justanotherspy/stockpot ~/stockpot
cd ~/stockpot
cargo install --path crates/stockpot --locked
stockpot doctor          # what is there and what is missing
stockpot setup           # the plan for Claude Code, then again with --apply
```

Keep the checkout in the Linux home directory, not under `/mnt/c`, where building is
much slower. A few things are different there:

- **`restock`** updates the tools of Linux only. WSL puts Windows' programs on the
  `PATH` as well, and stockpot passes by an `npm` or a `claude` it finds there.
- Fonts that `restock` updates are for programs of Linux. A terminal of Windows
  uses the fonts installed in Windows.
- **`restock --clean`** frees space inside Linux. The file on the Windows drive that
  holds it stays as big as it was, and Windows has to shrink that.
- **`stove`** has nothing to do, because Windows updates the firmware.
- **`freeze`** can write to a Windows drive, such as `/mnt/d/backup`. One on `C:`
  counts as being on this machine's own disk, so copy it somewhere else too. WSL
  does not mount a drive you plug in while it runs. For `D:`, that is
  `sudo mkdir -p /mnt/d` and then `sudo mount -t drvfs D: /mnt/d`.
- Links open in the browser of Windows.

## The screen

`stockpot` in a terminal opens one screen with nine tabs. A number opens a tab,
`←` and `→` go through its sections, `:` finds any command, `?` lists the keys.

- **Home** lists what needs you, most pressing first. Enter goes there.
- **Software** plans updates and frees disk space.
- **Hardware** has the firmware updates and the facts of the machine.
- **Backups** says where you stand, makes the next backup and restores one.
- **Station** checks the whole machine and links the short names.
- **Claude** manages plugins, skills, hooks, MCP servers and the status line, for
  you, a project or every repository under a folder.
- **Repos** shows the health of your repositories, merges the updates that are
  ready, reviews pull requests and checks security settings.
- **Time** is garlic: today, the past weeks, the settings.
- **Drops** is the queue of dead drops, and sends one.

The last section of a tab lists its commands, with their options to fill in and the
command line they make. Commands run in a terminal inside the screen. What cannot
be undone asks for a typed word.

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
- **`plugins/stockpot`** is the Claude Code plugin: a panel, status views, the sous
  beside the prompt, the CI monitor, the MCP server and a skill. The marketplace in
  `justanotherspy/claude-plugins` points at it.

## Claude Code

```sh
stockpot setup           # a checklist, and the plan for what is missing
stockpot setup --apply   # do it
```

The plugin is the first choice, and classic hooks in `settings.json` (`--hooks`) are
the fallback. It is never both, because both would count every minute twice. Restart
Claude Code afterwards. `stockpot setup --remove` plans the way back.

If Claude Code's own buddy covers the end of the status line, run
`stockpot garnish reserve buddy`. With the plugin, garnish is told how wide
the footer really is and fits itself.

**The sous** is a small companion. Its kind and its character come from this machine
and stay the same. Its name, hat and manner are yours to choose (`stockpot sous wear`).
Nothing about it leaves the machine.

## Repositories

`stockpot skim` reads. `skim updates --merge-ready` plans to merge every Renovate
update that is ready, and leaves major ones out unless you say `--include-major`.
`skim pr N --diff` reads a pull request in the terminal, and `--approve`, `--merge` and
`--comment TEXT` plan what to do with it. `skim secure` checks up to 25 settings, and
`--fix` plans the ones a single request can put right. A plan ends with the exact
command that runs it, with a digest, so that what runs is what was shown. What could
not be read is said, and is never counted as fine.

## Backup and firmware

```sh
stockpot freeze          # what would go in, with sizes (changes nothing)
stockpot freeze --apply  # encrypt it, then read it back and check it
stockpot thaw --apply    # restore into a new folder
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
  group covers. `freeze` alone shows all that and changes nothing.
- File names and contents are encrypted before anything reaches the folder.
  Afterwards the whole folder is read back and checked. A second run adds only what
  changed. Old backups in the folder are never removed.
- **The passphrase is the only way in. Lose it and the backup is lost.** stockpot
  does not store it unless you ask: `--keep-passphrase` puts it in the system keyring,
  and a backup is then one step. Keep it somewhere other than the laptop too.
- The backup is a local folder. Copy the whole folder off the laptop, for example to
  a private Google Drive folder, and again after each run: stockpot uploads nothing.

Without questions, for a script:

```sh
my-password-manager get backup | stockpot freeze --apply --passphrase-stdin \
    --groups documents,keys,repos --to ~/backup
```

**`thaw`** takes groups or paths (`stockpot thaw keys .config/nvim --to ~/restored`),
or restores everything. `--list` shows what there is. Files that are already there
are kept unless you add `--overwrite`, and the plan lists which it would replace.

**A fresh machine without stockpot** needs the folder, the passphrase and restic 0.17
or newer. `HOW-TO-RESTORE.txt` in the folder says the same:

```sh
restic -r BACKUP_FOLDER/repo restore latest --target restored
```

**`stove`** asks fwupd what is waiting and shows versions, urgency, and what needs a
restart or the charger. `--apply` stops when the battery is low or a needed charger is
out, looks for a checked backup from the last week and offers to make one, warns about
the disk's passphrase when the disk is encrypted, and then asks for the word `flash`. fwupd does the
installing, and you do the restart.

**With `restock`**: a plan or a run of everything ends with how many firmware updates
are waiting and how old the last backup is. It never installs firmware or starts a
backup itself. `stockpot status`, `board` and `doctor` show the same.

## Install

```sh
cargo install --locked --git https://github.com/justanotherspy/stockpot stockpot
```

That builds it from source, and stable Rust is enough. There is no release
yet. The first one brings a prebuilt binary for Linux on Intel and Arm, as
`brew install --cask justanotherspy/tap/stockpot`. Then:

```sh
stockpot link --apply    # garlic, garnish, shuck, restock and devup become links to it
stockpot setup --apply   # connect Claude Code (without --apply, both only show the plan)
stockpot doctor          # what is wired, what is missing, what to do about it
```

`link` never overwrites an installed original: it says what is in the way, and
`--force` moves it to `NAME.bak`. `link --remove` puts it back. `setup` keeps the
settings file from before as `settings.json.bak-<seconds>`, leaves a status line
that is not one of these tools alone, and adds no hook that an enabled garlic or
shuck plugin already brings.

If garlic, garnish or shuck came from the same tap, uninstall those casks before
`stockpot link` (without `--zap`, which deletes their state). Homebrew would
otherwise trip over the replaced links at their next upgrade.

Once it comes from Homebrew, `brew upgrade --cask stockpot` upgrades every tool
at once, and the links and settings follow. Before `brew uninstall`, run `stockpot setup --remove --apply` and
`stockpot link --remove --apply`.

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
| `crates/pantry` | new | what Claude Code is set up with: plugins, skills, hooks, MCP servers, by scope |
| `crates/skim` | new | repository health, Renovate updates, pull request review, security settings |
| `crates/sous` | new | the companion |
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
- **garlic's and shuck's own plugins** stay in their repositories and keep working
  through the links. Switch them off when the stockpot plugin is on.
- `shuck upgrade` and `shuck setup`: `stockpot restock` does the first for a stockpot
  installed with `cargo install --git`, as Homebrew will once it comes from there, and
  `stockpot setup` does the second.
- `devup --doctor` checks the one laptop devup was written for, so it stays with
  the original.
- The templates, the tap, the renovate preset and the site are not tools.

## Development

`just setup` installs what the work needs on Linux or a Mac: the Rust toolchain
through rustup, which is a rolling nightly, and `just`, cargo-nextest and shellcheck,
each of those three pinned and checked against its checksum. `just doctor` says what
is there and what is missing, and changes nothing.

There is no CI. `just check`, run locally before every push, is the gate: a check
that no tracked file holds anything of a real person or machine
(`scripts/nothing-personal.sh`), format, clippy (panic paths denied in every crate
but garlic, which keeps its own lints), tests, doctests, the docs built with
warnings as errors, and shellcheck over `scripts/`, the hooks, restock's modules and
the plugin's scripts. `just hooks` runs the first two before each commit too. The backup tests run a real restic, which `just tools`
puts in `target/tools`.

`just ci` is `just check` plus a build on stable Rust and `just audit`: cargo-deny
against [deny.toml](deny.toml) (advisories, licences, sources), cargo-shear for
dependencies nothing uses, and actionlint and zizmor over the release workflows.
`just setup --all` installs those tools. Run `just ci` before a release, and before a
push that touches `Cargo.toml`, `Cargo.lock`, `deny.toml` or `.github/`.

`just plugin-check` checks the plugin and needs Claude Code, shellcheck and jq.
`cargo build --release` makes the one binary.

[CONTRIBUTING.md](CONTRIBUTING.md) has the rules for a change,
[SECURITY.md](SECURITY.md) how to report a vulnerability, and
[docs/releasing.md](docs/releasing.md) the release, which is a signed tag.
