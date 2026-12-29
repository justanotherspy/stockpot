# Garlic 🧄 — the AI Vampire 🧛 Warding Tool

[![CI](https://github.com/justanotherspy/garlic/workflows/CI/badge.svg)](https://github.com/justanotherspy/garlic/actions/workflows/ci.yml)
[![Crates.io version](https://img.shields.io/crates/v/garlic-ward.svg)](https://crates.io/crates/garlic-ward)
[![MSRV](https://img.shields.io/badge/MSRV-1.89-blue.svg)](https://blog.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Crates.io downloads](https://img.shields.io/crates/d/garlic-ward.svg)](https://crates.io/crates/garlic-ward)

Garlic is used to ward off vampires. According to Steve Yegge, AI tools have a vampiric effect on us, draining us of energy and making us tired and exhausted. Not because they are not good at coding, or do not make us much more productive, but simply because we get dopamine for getting stuff done quicker, leading us to work longer and think harder. In short, we need to touch grass. Instead of going hard for 12 hours straight with our coding agent of choice and burning ourselves out to only create value for our employer, we should be mindful of the $/hr formula and consider a new balance. He estimates there are no more than 3-4 hours of good work that we can do in a day with all this uplift without burning our own candles a little too brightly. As someone quite sensitive to the effects of extended dopamine release on the mind and body, I tend to agree with him. So I created `garlic`, a CLI tool that helps you keep the draining to a minimum and maintain your own energy levels so we can continue to be healthy little worker bees for years to come.

The idea came from [this article by Steve Yegge](https://steve-yegge.medium.com/the-ai-vampire-eda6e4f07163).

## How does it work?

`garlic` listens to Claude Code, through its plugin (a Claude Code mod) or through plain [hooks](https://docs.anthropic.com/en/docs/claude-code/hooks). It tracks three events:

- **Session start** — when you open a new Claude Code session
- **Prompt submit** — when you send a message to Claude
- **Stop** — when Claude finishes responding (the plugin also sees a turn you interrupt, which the plain Stop hook does not)

From these events, garlic estimates how much time you have spent actively coding each day. It works across multiple concurrent Claude Code sessions by sharing a single state file with file locking.

The time model counts your full engagement cycle: the time Claude spends generating a response (up to a configurable cap — 2 hours by default — to guard against hung processes or forgotten sessions inflating your daily total), plus the time you spend reading it and thinking before your next prompt. If your thinking time exceeds 40 minutes (configurable), garlic assumes you stepped away and counts nothing for that gap. Gaps within the limit are counted in full. The limit is intentionally generous: it covers the time you spend reading docs, answering a Slack message, checking email, or getting back into context — adjacent work that's still part of your coding session.

Internally each cycle is tracked as **intervals** tagged by session: a UserPrompt→Stop span is **agent time** (the agent generating) and a Stop→UserPrompt span is **user time** (you reading, thinking, or typing). `garlic status` shows the split so you can see how an hour divides between agent work and your own planning/review. Your daily total is the **union** of these intervals across all sessions — so running two agents in parallel for an hour counts as one hour of engagement, not two. When sessions do overlap, garlic reports the concurrent time as a neutral fact (e.g. `12m with 2+ sessions running at once`); it is *never* weighted as "more productive," because babysitting multiple agents at once is more draining, not less — exactly the kind of overwork garlic is here to ward off.

As you approach configurable thresholds (every 30 minutes up to 4 hours by default), garlic gently nudges you to consider taking a break. You choose how it nudges — `gentle`, `firm`, or `spicy`. Each threshold only fires once, so you won't be nagged on every prompt. The final threshold delivers a more definitive "session over" message.

With the plugin, nudges are shown to you directly above the prompt. With plain hooks, nudges are delivered to Claude wrapped in a fixed relay instruction: the message is purely informational, addressed to *you* about taking a break, and Claude is told to pass it along at its next natural opportunity without changing or stopping the task it's working on. So even a `spicy` or final "session over" nudge won't derail your work — Claude just relays what garlic said and carries on.

### What the numbers mean

The goal is one honest figure for how long you spent clauding, shown against how long your agents ran:

- **Total** is wall-clock time during which at least one session was active, counted once however many sessions overlap.
- **You** is time you were reading, thinking or typing in some session; **agents** is time some agent was generating. Each is a union across sessions, so two agents running side by side for an hour are one agent hour.
- The total splits three ways with nothing counted twice: **only you**, **you and agents at once** (you worked in one session while an agent ran in another), and **only agents**. `garlic status --json` prints these as `user_only_minutes`, `both_minutes` and `agent_only_minutes`, plus `agents_running`.
- Figures are **live**: a turn that is still running counts up to now rather than appearing when it ends. With the plugin, a break threshold crossed in the middle of a long turn nudges you then, not at your next prompt.

Known limits: time an agent spends waiting on a permission prompt counts as agent time, background agents that keep running after the main turn ends are not counted, and garlic cannot tell watching an agent work from being away while it works (which is why agent-only time is shown separately rather than called yours).

If you're still coding in the hour before the daily reset (1 AM by default, when `reset_hour` is 2), garlic sends a bedtime nudge — a distinct "wrap up and get some sleep" message that fires once per night.

## Compatibility

- macOS, Linux, and WSL
- Native Windows is not officially tested

`garlic` is a single self-contained binary — no runtime (Python, Node, etc.) is required to run it.

## Setup

Install garlic from [crates.io](https://crates.io/crates/garlic-ward) with [cargo](https://doc.rust-lang.org/cargo/):

```bash
cargo install garlic-ward
```

Or, without a Rust toolchain, grab a prebuilt binary with [cargo-binstall](https://github.com/cargo-bins/cargo-binstall):

```bash
cargo binstall garlic-ward
```

On macOS you can install the prebuilt binary with [Homebrew](https://brew.sh):

```bash
brew install --cask justanotherspy/tap/garlic
```

Or tap once, then install by short name:

```bash
brew tap justanotherspy/tap
brew install --cask garlic
```

Upgrade later with `brew upgrade --cask garlic`. The cask is republished to
[`justanotherspy/homebrew-tap`](https://github.com/justanotherspy/homebrew-tap)
automatically on every release. (The cask is macOS-only; on Linux/WSL use
`cargo install garlic-ward`, `cargo binstall garlic-ward`, or a prebuilt binary.)

The prebuilt binaries aren't Apple-notarized, so macOS Gatekeeper would
normally block them as "from an unidentified developer." The cask strips the
`com.apple.quarantine` flag on install, so `garlic` just runs. If you installed
a binary manually (not via the cask) and macOS blocks it, clear the flag
yourself:

```bash
xattr -dr com.apple.quarantine "$(command -v garlic)"
```

You can also download a prebuilt binary for your platform from the [latest release](https://github.com/justanotherspy/garlic/releases) and put `garlic` on your `PATH`.

Then add the garlic plugin from within Claude Code:

```
/plugin marketplace add justanotherspy/claude-plugins
/plugin install garlic@justanotherspy
```

That is the whole setup: `brew install`, then `/plugin install`. The plugin is a
Claude Code mod. It calls the `garlic` binary on your `PATH` to do the tracking,
and it draws garlic inside Claude Code:

- **Status line**: `🧛 2h 15m / 4h · you 1h 00m · agents 1h 30m`, kept current
  while a turn runs.
- **Break nudges**: shown to you above the prompt, with buttons to pause nudges
  for the day, open the panel, or dismiss. Nothing is added to your prompt and
  the model is not asked to relay anything.
- **`/garlic`**: a small panel with today's time against your daily target, a
  bar splitting it into only you, you and agents at once, and only agents, and
  buttons to pause or resume nudges, reset the day (it asks first), and show the
  week or month.

The status line entry and the nudge band are drawn in the terminal and in the
desktop app; the panel opens on every surface. Turn the status line entry off
in the plugin's options (`status_line`) if you already show `garlic statusline`.

The plugin needs a Claude Code that supports mods (function hooks in plugins),
which is an early-access API. On an older Claude Code the plugin does nothing,
so use `garlic setup --hooks` there. The plugin's source lives in this
repository under [`plugins/garlic`](plugins/garlic); the marketplace only points
at it.

To set your preferences (nudge interval, max prompt gap, reset hour, nudge
style), run:

```bash
garlic setup
```

Setup asks whether you use the plugin (the default) and then prompts for each
preference; press Enter to accept the defaults. With the plugin it writes
`~/.garlic/config.toml`, removes any garlic hooks an earlier setup left in
`~/.claude/settings.json`, and prints the two install commands above.

### Without the plugin: settings hooks

As a fallback, garlic can install plain hooks into `~/.claude/settings.json`,
which work on any Claude Code:

```bash
garlic setup --hooks     # config + hooks + the /garlic command file
garlic setup -y          # the same with every default, no prompts
```

`garlic setup -y` leaves the hooks out when the plugin is already enabled.
Setup is idempotent, so it is safe to run again to repair or update hooks. To
reset your config to the latest built-in defaults (useful after upgrading), run
`garlic setup --defaults`.

With hooks, a nudge reaches you through Claude: it is wrapped in a fixed relay
instruction and Claude passes it along. The status line is wired by hand (see
[Status line](#status-line)), and `/garlic` runs `garlic status` rather than
opening a panel.

To move from hooks to the plugin, install the plugin and run:

```bash
garlic setup --remove-hooks
```

It removes only garlic's own entries and leaves the rest of your settings
alone. A `settings.json` that is not valid JSON is not touched: garlic says
what is wrong with it and exits 1, and so does a plain `garlic setup` that
takes the plugin, since the hooks may still be in there. Fix the file and run
it again. The plugin also notices leftover hooks and offers to remove them. Having
both does not double your time (the day's total is a union of intervals, and a
repeated event adds nothing), but you would get each nudge twice.

## Migrating from the Python version

Earlier releases of garlic shipped as a Python package (`garlic-cli`) installed with [uv](https://github.com/astral-sh/uv). The current release is a self-contained Rust binary (`garlic-ward`) with no Python runtime required. To migrate, first uninstall the old Python tool, then install the Rust version and re-run setup:

```bash
uv tool uninstall garlic-cli
cargo install garlic-ward   # or: cargo binstall garlic-ward
garlic setup
```

Your existing `~/.garlic/` config and tracking state are preserved, so you keep your settings and daily totals across the switch. Re-running `garlic setup` points you at the plugin, or with `--hooks` refreshes the hooks in `~/.claude/settings.json` to point at the new binary.

## Upgrading

```bash
cargo install garlic-ward --force   # or: cargo binstall garlic-ward
```

`garlic version` checks crates.io once a day and tells you when a newer release is available. If garlic was installed via the Homebrew cask, it detects that and offers to run `brew upgrade --cask garlic` for you (it asks first — answer `y` to upgrade in place, or anything else to get the command to run yourself). Otherwise it prints the `cargo install` command above.

The plugin updates through Claude Code (`/plugin update garlic@justanotherspy`). If you use settings hooks instead, re-run `garlic setup --hooks` when the release notes mention hook changes.

## Usage

```bash
# Check your installed version
garlic version

# See how long you have been Clauding today (with the agent/user split)
garlic status

# Output status as JSON (for scripting and statusline integrations)
garlic status --json

# Output a compact single-line string for the Claude Code status bar
garlic statusline

# See your rolling 7-day usage summary
garlic status --week

# See monthly totals, streaks, and averages
garlic status --month

# Disable nudging for the rest of the day (tracking continues)
garlic ignore

# Update a config value without editing the file
garlic set nudge_style=spicy
garlic set max_prompt_gap_minutes=60

# Reset the daily timer to zero
garlic reset

# Push locally-tracked time to the shared backend (for cron/manual sync)
garlic sync
```

### Slash command

`/garlic` works inside Claude Code without leaving the conversation.

With the plugin:

- `/garlic` opens the panel
- `/garlic pause` (or `resume`) pauses or resumes nudges for the day
- `/garlic reset` opens the panel on the reset confirmation
- `/garlic week` and `/garlic month` show the 7-day and monthly summaries

With settings hooks, `/garlic` passes its arguments to the CLI: `/garlic status`,
`/garlic status --week`, `/garlic status --month`, `/garlic ignore`.

### Status line

The plugin adds its own status line entry. Without the plugin, wire garlic into
Claude Code's built-in status bar by running this in Claude Code:

```
/statusline add the output of the `garlic statusline` command to our status line
```

This shows a single-line readout like `🧛 2h 15m / 4h · agent 1h 30m · user 45m` —
your accumulated time and daily target, broken down into agent generation time
and your own reading/thinking time — refreshed on each Claude Code event. The
icon is normally the vampire 🧛 (you're working, being drained); it flashes to
garlic 🧄 for one refresh whenever a fresh break nudge has just fired, so the
ward briefly shows when garlic speaks up.

## Configuration

Edit `~/.garlic/config.toml` to customize:

```toml
# Max thinking time (minutes) between Claude stopping and your next
# prompt that still counts as active coding. If you take longer than
# this, garlic assumes you stepped away and counts nothing for that gap.
max_prompt_gap_minutes = 40

# Max generation time (minutes) to count per response. If Claude runs
# longer than this (hung process, forgotten session), the time is
# clamped to this cap instead of inflating the daily total.
max_generation_minutes = 120

# Hour of day (0-23) when the daily timer resets.
reset_hour = 2

# Accumulated minutes at which garlic will nudge you.
# Each threshold fires only once per day. The final threshold uses
# a more definitive "session over" message.
nudge_thresholds_minutes = [30, 60, 90, 120, 150, 180, 210, 240]

# Nudge personality: "gentle", "firm", or "spicy".
nudge_style = "gentle"
```

## Shared state backend (self-hosted)

By default garlic tracks time in a local `~/.garlic/state.toml` and never talks
to the network. If you run Claude Code across several machines or ephemeral
cloud environments and want **one shared daily total**, run `stockpot serve` on
a machine of your own and point every client at it. It is one process that
keeps the state in files: there is no database to run beside it.

On the server:

```bash
export GARLIC_AUTH_TOKENS="<a long random token>"
stockpot serve --data-dir /var/lib/stockpot
```

- `GARLIC_AUTH_TOKENS` lists the tokens the server accepts, comma separated.
  Each token is a shared day of its own. With none set, every request is
  answered 401. A token is a secret, and the server takes it from its
  environment only: keep it in a file your service manager reads, not in a
  script others can read.
- `--data-dir` is where the state is kept, one file for each token. Without it
  that is `stockpot/serve` in your user data directory.
- The server speaks plain HTTP, on `127.0.0.1:8787` unless `--listen` says
  otherwise. Put a proxy that ends TLS in front of it (Caddy, nginx, a tunnel).
- `--no-drop` leaves out the dead-drop half of the server, if garlic's state is
  all you want from it.
- `GARLIC_TZ`, such as `Europe/London`, holds every machine's day to one time
  zone. Without it the day follows the clock of the machine that sends the time,
  and machines in different zones (a laptop, cloud sessions on UTC) end one
  another's day early. `TZ`, the server's own zone, decides the day only for a
  garlic too old to say what its clock reads.

On every client:

```bash
export GARLIC_URL="https://garlic.example.com"
export GARLIC_TOKEN="<one of the server's tokens>"
```

The URL has to be `https://`: over plain `http://` anyone on the way could read
the token, so garlic refuses it, keeps tracking locally, and `garlic sync` says
why. `http://localhost` (or `127.0.0.1`, `[::1]`) is allowed, for a backend on the
same machine or at the end of an SSH tunnel. Redirects are not followed.

Every client using the same `GARLIC_TOKEN` shares one set of totals. See
[`../serve/README.md`](../serve/README.md) for running the server, the rule
for whose day it is, and the complete REST API.

### Local-first, sync later

garlic is **local-first**, even with a backend configured: hooks always account
time into `~/.garlic/state.toml` and **never block on the network**. Tracking
keeps working when the host is offline or the backend is unreachable — nothing
is lost, it's just synced later. The day's closed intervals (absolute time
spans) are the unit of sync, and the backend **merges** each client's intervals
by union — so two machines are just more sessions to union into one total, never
double-counted.

Who pushes that local outbox to the backend is decoupled from the hooks:

- **`garlic status`** flushes on the way through, then shows the merged
  (cross-machine) total. If the backend is unreachable it falls back to your
  local total and notes it — it never errors out.
- **`garlic sync`** is an explicit drain. On a laptop, schedule it with cron (or
  launchd) so a **separate process — outside any network-restricted agent
  sandbox — periodically reconciles totals** without ever slowing a hook:

  ```bash
  # crontab -e — sync every 5 minutes
  */5 * * * * GARLIC_URL=https://garlic.example.com GARLIC_TOKEN=… garlic sync
  ```

- **`GARLIC_SYNC=blocking`** makes the hooks themselves flush synchronously. Use
  it on ephemeral/managed hosts (CI, cloud agents) where the container may be
  reclaimed before any `status` or cron runs, so there's no "later" left to sync
  in. In this mode the prompt hook also nudges from the merged total, so a break
  threshold fires once across machines.

`garlic statusline` always reads local state so the status bar stays instant;
run `garlic status` for the shared cross-machine total. `ignore` and `reset`
apply locally and, when a backend is configured, mirror to it too.

The backend owns *state*; your local `~/.garlic/config.toml` still drives time
accounting and the nudge wording, and is sent with each request.

> **Nudges:** in the default (non-blocking) mode, break nudges are evaluated
> against *this machine's* local total, so hooks stay instant and
> offline-tolerant; the shared total is what `garlic status` and the backend
> reconcile. On a single machine the two are identical — only set
> `GARLIC_SYNC=blocking` if you want nudge thresholds shared across machines in
> real time.

## Project layout

`garlic` is a Rust crate (`garlic-ward`) that builds a single binary named `garlic`. Source modules in `src/`:

- `cli.rs` — CLI parsing (clap) and subcommand dispatch
- `commands.rs` — implementations of `status` (with `--week`/`--month` summaries), `statusline`, `set`, `reset`, `ignore`, `sync`, `setup`, `version`
- `intervals.rs` — interval types (agent/user spans tagged by session) and the sweep-line that derives daily totals, the agent/user split, and concurrency
- `day.rs`: the rules of a tracking day as plain functions, which the shared-state server calls too (when a stored day still stands, how one is closed into the history, which thresholds a total crosses, which hour is bedtime)
- `config.rs` — loads/creates `~/.garlic/config.toml` with defaults
- `state.rs` — reads and changes `~/.garlic/state.toml` under an advisory file lock, handles daily reset
- `files.rs` — replaces a file in one step, so a crash never leaves half of one
- `engine.rs` — gap calculation, accumulation, threshold checking, and the live view that projects in-flight intervals up to now
- `nudges.rs` — hardcoded gentle/firm/spicy message pools
- `hooks.rs` — handlers for the `session-start`, `prompt`, `stop`, `session-end`, and `tick` hook subcommands, and the `--json` reply the plugin reads
- `setup.rs` — installs, updates and removes hooks in `~/.claude/settings.json`, and detects the plugin
- `version.rs` — daily crates.io update check
- `remote.rs` — client for the optional shared-state backend (`$GARLIC_URL`/`$GARLIC_TOKEN`)
- `sync.rs` — local-first sync policy: pushes the day's intervals to the backend (`garlic sync`, or inline when `GARLIC_SYNC=blocking`)
- `paths.rs` — resolves `~/.garlic` (overridable via `$GARLIC_DIR`) and `~/.claude`

Runtime state lives in `~/.garlic/`: `config.toml` (settings), `state.toml` (daily tracking) and `state.lock` (held while it is changed, for concurrent sessions). A settings or state file that cannot be parsed is moved to `<name>.damaged-<n>` and garlic starts over with a new one. Set `$GARLIC_DIR` to an absolute path to relocate the folder.

The Claude Code plugin lives in [`plugins/garlic/`](plugins/garlic) and is published through [`justanotherspy/claude-plugins`](https://github.com/justanotherspy/claude-plugins), which references this repository as its source:

- `hooks/register.tsx` — the mod: hands session and turn events to `garlic hook <event> --json`, and draws the status line entry, the nudge band and the `/garlic` panel
- `hooks/garlic.ts` — pure helpers that read and format what the CLI prints
- `types/index.d.ts` — the plugin's state contract
- `tests/garlic.test.tsx` — run with `claude plugin test plugins/garlic`; check the plugin with `claude plugin validate plugins/garlic`
- `skills/garlic-time/` — a read-only skill so Claude can answer questions about your tracked time

`garlic hook <event> --json` prints one line, `{event, version, nudge, status}`, and is the contract between the plugin and the CLI. The plugin falls back to the plain hook commands with a garlic older than 0.4.0.

Claude Code hooks written to `~/.claude/settings.json` by `garlic setup --hooks`:

- **SessionStart** (matcher `"startup"`) → `garlic hook session-start`
- **UserPromptSubmit** → `garlic hook prompt`
- **Stop** → `garlic hook stop`
- **SessionEnd** → `garlic hook session-end` — finalizes in-flight generation time and clears `last_event_time` so a crashed or killed session can't leak time into the next one

Each hook reads JSON from stdin and either writes a nudge to stdout or exits silently.

The optional self-hosted state backend is `stockpot serve`, which lives in
[`../serve`](../serve): a Rust (axum) HTTP service that keeps one file of state
for each token and merges the intervals every machine sends, so totals can be
shared across environments. For the rules both sides keep (when a stored day
still stands, how a day is closed, which thresholds a total crosses, which hour
is bedtime, the union of intervals) it calls this crate's `day.rs` and
`intervals.rs`. It is documented in [`../serve/README.md`](../serve/README.md).

## Things I should know?

**No prompt injection risk.** The nudge messages output by garlic's hooks are hardcoded in the project. There is no mechanism for external input to influence what gets sent to your agent. You can audit every possible message in [`src/nudges.rs`](src/nudges.rs).

**Minimal, audited dependencies.** Rust's standard library has no TOML parser, argument parser, or HTTP client, so garlic relies on a small set of widely-used crates (clap, serde, toml, chrono, rand, ureq, tempfile, dirs). They are pinned via the committed `Cargo.lock`, and `just deny` at the top of this repository checks them against the RustSec advisory database ([`deny.toml`](../../deny.toml)). garlic runs on every prompt you send, so the supply chain is kept small and auditable on purpose.

**No data leaves your machine by default.** All state lives in `~/.garlic/` and is never transmitted anywhere. There are two opt-in exceptions: the daily update check, which fetches the latest version number from crates.io when you run `garlic version`; and the shared-state backend, which (only when you set `$GARLIC_URL`/`$GARLIC_TOKEN`) sends the day's intervals (when each session was active, and whether it was you or the agent), four of your settings and how far your clock is from UTC to the server you choose to self-host.

**Built with Claude.** This project was built with Claude Code, which is fitting given what it does.

## Release process

Inside stockpot, garlic is released with the one binary: see [`docs/releasing.md`](../../docs/releasing.md). What follows is how the standalone `garlic-ward` crate is released from [its own repository](https://github.com/justanotherspy/garlic).

- Run `make release BUMP=patch|minor|major` (bumps `Cargo.toml`, opens a PR; needs `cargo install cargo-edit`)
- Merge the release PR
- Release drafter updates the draft GitHub release
- Publish the draft release **as a pre-release**
- The release workflow then:
  - publishes `garlic-ward` to crates.io (via Trusted Publishing / OIDC) and uploads prebuilt binaries for Linux and macOS to the release;
  - regenerates the Homebrew cask from the macOS binaries and pushes it to [`justanotherspy/homebrew-tap`](https://github.com/justanotherspy/homebrew-tap) (`Casks/garlic.rb`); and
  - promotes the release to **Latest** (clears the pre-release flag) once the binaries and cask are in place, so the "Latest" badge and the tap never point at a half-published release.

The cask push requires a `HOMEBREW_TAP_GITHUB_TOKEN` repository secret — a token
with `contents:write` on `justanotherspy/homebrew-tap`. The cask template lives
at [`.github/homebrew/garlic-cask.rb.tmpl`](.github/homebrew/garlic-cask.rb.tmpl).
