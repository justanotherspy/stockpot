# Changelog

What changed for someone who uses stockpot. A version's section is its tag
message and its release notes ([docs/releasing.md](docs/releasing.md)).

## Unreleased

- **Everything that changes something shows its plan first and needs `--apply`**:
  `restock`, `restock --clean`, `freeze`, `thaw`, `setup` and `link`, as `stove` did
  already. **Add `--apply` where a script or a cron line calls one of them.**
  `--plan` names the default. `freeze` and `thaw` no longer take `--yes`.
- `stockpot` in a terminal opens one screen with nine tabs: Home, Software,
  Hardware, Backups, Station, Claude, Repos, Time and Drops. Each shows its plan,
  asks, and runs the command in a terminal inside the screen. In a pipe it still
  prints `stockpot status`.
- Closing the terminal ends the screen. It used to keep running and keep a
  processor busy.
- `stockpot skim` shows your repositories: CI, Renovate updates and which can merge,
  pull requests, security alerts and settings. It plans merges, reviews and fixes.
- `stockpot pantry` shows and changes what Claude Code is set up with: plugins,
  skills, hooks and MCP servers, by scope.
- `stockpot sous` is a companion, one of a kind on each machine, that you can dress.
- `stockpot setup` is a checklist with a plan, and prefers the plugin over hooks.
- The Claude Code plugin lives in this repository now.
- `garnish` can leave room at the end of its rows (`reserve_right`), so Claude Code's
  buddy no longer covers them, and fits the real footer when the plugin is on.
- `garnish` refuses to fetch on its timer when a repository's own git settings could
  make the fetch run a program or change where it goes.
- `freeze` and `thaw` can keep the passphrase in the system keyring
  (`--keep-passphrase`) and print their plan as JSON.
- stockpot runs on macOS. `restock` there starts with Homebrew: what your Brewfile
  lists, then an upgrade of everything Homebrew installed.
- `restock --install` lists the tools that are missing and installs the ones you name.
  The Software tab has an Install page for it.
- After a run, `restock` no longer counts tools that were already up to date as waiting.
  What is due is called "to check", because only a run finds out if there is an update.
- `restock` no longer has a `shuck` module: shuck is part of stockpot.
- `stockpot freeze` backs up what you choose into an encrypted folder and checks it,
  and `stockpot thaw` restores all or part of it. restic does the work. stockpot
  fetches it, and `restock` keeps it current.
- `stockpot stove` shows waiting firmware updates. `stove --apply` installs them
  after checking power, disk encryption and the last backup, and asking.
- A full `restock`, `stockpot status` and `stockpot board` mention waiting firmware
  and the last backup. `restock` never installs firmware.
- `devup` is now `restock`. The old name still works, as `stockpot devup` and as
  a link. Run `stockpot link` again to get the new one.
- Prebuilt binaries and the Homebrew cask are for Linux only.
- `restock` also updates crates installed from git or from a local checkout,
  stockpot itself among them. A checkout has to be clean and on its default
  branch.
- `restock` offers to remove unused Flatpak runtimes.
- `restock --clean` shows what apt, npm, uv, Go, old Node versions, stale Rust
  builds, logs and thumbnails take up, and asks about each before it removes
  anything. `restock --clean --plan` only shows it. When uv's cache is in use, it
  names the apps to quit, and tries again or skips it.
- `restock` runs on Pop!_OS and Ubuntu, the systems its modules are written for.
- stockpot runs on Ubuntu 26.04 in WSL. `restock` leaves the programs of Windows
  alone, `stove` says that Windows updates the firmware, the Hardware tab shows the
  Windows drives, a backup on `C:` counts as being on the machine's own disk, and
  links open in the browser of Windows.
- `restock` updates a tool only where it keeps one itself. A Go from mise or apt,
  or an AWS CLI in the home directory, is left alone, and the plan says so.
- The plan of `restock` no longer counts tools there is nothing to update for,
  and the summary after a run gives the same reasons for what it skipped.
- `freeze` shows no free space for a drive that is not there, and in WSL names the
  Windows drives that are.
- `restock` prints no colours into a file or a pipe, or with `NO_COLOR` set.
- `freeze` leaves out the tools that mise, Claude Code and Grok download again.
- `restock` no longer counts a failed installer download as a success, verifies
  release downloads against a published sha256, and checks that most updates
  took.
- `restock` keeps pnpm and yarn on the current Node LTS, which no longer bundles
  corepack.
- `restock` also updates gocryptfs, the JetBrainsMono Nerd Font, gh extensions and
  the Grok CLI.
- `restock` refuses to run twice at once, refreshes completions after an upgrade,
  and is not fooled by a last run dated in the future.
- `garlic` no longer loses time when sessions write at the same moment, or when a
  crash or a full disk interrupts a write. A state or settings file it cannot
  parse is kept as `<name>.damaged-<n>`, and one wrong value in `config.toml` no
  longer resets the others.
- `garlic` counts a turn that runs across `reset_hour` in both days, each its part,
  and keeps the day when the clock or `reset_hour` moves it back by one.
  `garlic reset` during a turn counts the rest of that turn.
- `garlic setup --hooks` refuses a `settings.json` it cannot parse, where it replaced
  the file before. It follows a link, keeps the old file as
  `settings.json.garlic.bak`, and only removes its own block from `CLAUDE.md`.
- `garlic` sends its token over `https://` only, and to localhost. **A `GARLIC_URL`
  with plain `http://` to another machine stops syncing**, and `garlic sync` says
  so. It follows no redirects.
- `garlic status` with a shared backend counts the turns running on this machine.
  `garlic ignore` and `garlic reset` fail when they could not be saved.
- `GARLIC_DIR` and `CLAUDE_HOME` have to be absolute paths, or they are ignored. A
  new `~/.garlic` is private to you.
- `stockpot serve` takes 5 drops an hour from one address, 20 before, and only
  accepted drops use up the hourly limit for everybody. It has at most 512
  connections open, and answers 400 to a broken body and 408 to a slow one.
- `stockpot serve` keeps time from before its day began out of garlic's shared total.
- `stockpot status` and `shuck` say that CI passes only when a check passed and none
  was cancelled, waits for an approval or is still going. A failure that a newer
  run replaced no longer counts. `shuck reviews` fails when the reviews cannot be
  read, and `--offline` no longer mixes one commit's checks with another's.
- The shuck monitor asks Claude to act only on reviews by people who may push to the
  repository. It notices checks that finish between two looks, says when it could
  not read them, and names each outside check that fails once.
- Text from GitHub and from programs `stockpot` runs can no longer move the cursor or
  change the terminal.
- `restock` checks the AWS CLI and restic against their makers' signing keys.
- `stockpot stove` says what the last backup leaves out before it installs firmware.
- The screen ends what it started when it is closed, says why it has nothing to show,
  and starts each form empty.
- `stockpot setup` leaves your own part of a hook that also runs garlic or shuck.
- `stockpot garnish install` keeps a `stockpot line` status line. garnish's optional
  fetch runs no program that the repository's own settings name, and gets five
  minutes for a slow link. Half an emoji no longer blanks the status line.
- `stockpot drop` only says "dropped" when the server took the message.
  `drop queue` and `drop retry` fail for a `--data-dir` that is not there.
- The Homebrew cask's note after an install gives `stockpot link --apply` and
  `stockpot setup --apply`. Without `--apply` each only printed its plan.
- A released build stops with an error when a number overflows, where it used to
  go on with a wrong one. `stockpot line` and `stockpot hook` still never fail a
  Claude Code session.
- When a line cannot be written (a closed pipe, a full disk), `shuck` says so and
  ends and `restock` goes on. Both used to stop with a panic. A `shuck --watch`
  ends too, once nobody can read its progress.
- `stockpot garnish install` and `garnish doctor` no longer point at `make install`
  when garnish is not on PATH.

## 0.1.0 (2026-12-25)

First release: garlic, garnish, shuck, devup and dead-drop as one binary.

- `brew install --cask justanotherspy/tap/stockpot`, for Linux on Intel
  and Arm. The Linux builds are static and run on any distribution.
- `stockpot` shows time, CI, action pins, toolchain, mail and drops at once.
  `stockpot board` keeps that on screen, and `stockpot status --json` hands it
  to a script.
- `stockpot line`, `stockpot hook` and `stockpot mcp` put all of it into Claude
  Code. `stockpot setup` wires the first two.
- `stockpot link` makes the binary answer to `garlic`, `garnish`, `shuck` and
  `devup`.
- `stockpot serve` is dead-drop's ingest and garlic's shared state in one
  server.
