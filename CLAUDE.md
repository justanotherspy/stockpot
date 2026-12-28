# CLAUDE.md: working rules for stockpot

stockpot is Dan's command line tools as one Rust binary with one screen.
This file is how to work on the code. `README.md` is what a user needs,
`docs/ui.md` is how the screen is built and what a page must keep to,
`docs/releasing.md` is the release runbook, and `CHANGELOG.md` is what
changed for a user. Read `docs/ui.md` before touching anything under
`crates/stockpot/src/ui/`.

## Three rules everything else follows from

1. **A plan first.** A command or a page that would change the machine, a
   repository on GitHub or Claude Code's configuration shows what it would
   do and changes nothing. Making the plan only reads. On the command line
   the change needs `--apply`, and `--plan` is accepted everywhere as the
   name of the default. In the screen it needs a yes to a question that
   lists the steps again, and what cannot be undone asks for a typed word.
2. **The screen and the command line are one thing.** A page never changes
   anything itself: it asks, and on a yes it runs the real command
   (`stockpot <tool> ... --apply`) in the terminal inside the screen. So
   whatever the screen can do, a person can type, and the same code does it.
3. **Text from outside is data, and secrets are never shown.** Command
   output, file names, anything from GitHub or from a config file may carry
   terminal escape codes: it goes through `kit::text::plain` (or the
   crate's own, `shuck_core::plain`, `devup::plain`) before it reaches a
   terminal, and through the notice in `mcp.rs` before it reaches a model.
   Tokens, passphrases and the values of `env` blocks are masked, never
   printed, logged or put on a command line.

## Nothing personal

The repository is public, and one person's machines are behind it. Nothing
of a real person or a real machine goes into a file, a commit message or a
pull request's text:

- No full name outside `LICENSE`, no email address, no login or host name,
  no employer or work account, no path under a real home, no network
  address, serial number or account id, no link to a session or a private
  project, and no name of a repository that is not public.
- The lines Claude Code adds by itself stay: a commit's session trailer,
  and the "Requested by" line and the session link in a pull request's
  text. Their ids open nothing without the owner's sign-in.
- Samples are made up, the machine in them too: `cook@example.com`,
  `/home/cook`, `192.0.2.1`, `acme/bakery`, a laptop called `Acme
  Stockbook`. Output from a real run (a plan, a log, a listing, an error)
  is never pasted: say what it showed with made-up values, in the pull
  request's text too.
- A picture is taken with a home of its own, so that it shows sample data,
  and is looked at before it is added.

`just nothing-personal`, part of `just check`, holds what a shape gives
away: addresses, home and media folders, prompts, links to private places,
and pictures nobody has recorded as looked at
(`scripts/nothing-personal.sh --seen <file>`). `just hooks` runs it before
each commit and over each commit message, so turn the hooks on in every
new clone before the first commit (without `just`: `git config
core.hooksPath .githooks`). `scripts/nothing-personal.sh --message <file>`
reads any other text, such as a pull request's before it is posted. It
cannot read meaning, and a real folder name in a sample passes it: the
rule is yours to keep. Words no shape gives away (a host name, a private
project's name) go one a line in `.git/info/personal-words`, which git
never tracks; the licence is not read for them.

## Layout

One workspace, one binary. The first word picks the tool, and a link named
`garlic`, `garnish`, `shuck` or `devup` acts as that tool (`stockpot link`).

| crate | owns |
|---|---|
| `stockpot` | the binary: argument parsing, the screen (`src/ui/`), `status`, `line`, `hook`, `mcp`, `setup`, `doctor` |
| `garlic` | time spent in Claude Code. Keeps its own lints, as it came |
| `garnish` | Claude Code's status line. `SPEC.md` there is its contract |
| `shuck`, `shuck-core`, `shuck-gh`, `shuck-monitor` | CI logs, reviews, action pins, the GitHub client, the monitor daemon |
| `skim` | repository health: Renovate, security posture, pull request review and merging. Built on `shuck-gh` |
| `devup` | `restock`: the toolchain of a Pop!_OS or Ubuntu machine or a Mac, from `modules.json` and `modules/*.sh`. `system.rs` says what is different in WSL and on macOS, `install.rs` how a missing tool is installed. A script that would install a tool for the first time does so only when `installing` (`lib.sh`) says it was asked to |
| `freezer` | `freeze`, `thaw` (restic backups) and `stove` (firmware through fwupd) |
| `pantry` | what Claude Code is set up with: plugins, skills, hooks, MCP servers, by scope |
| `sous` | the companion: one per machine, drawn beside the prompt and in the screen |
| `serve` | `serve` and `drop`: dead-drop messages and garlic's shared state |

`plugins/stockpot/` is the Claude Code plugin (a mod). The marketplace in
`justanotherspy/claude-plugins` points at it and pins no ref, so **a merge
to main reaches plugin users before the next release of the binary**: the
mod must keep working with the released `stockpot`.

These four commands are what the plugin stands on. Keep their output
stable, and change the plugin in the same pull request when one must move:
`stockpot status --json`, `stockpot garlic hook <event> --json`,
`stockpot shuck monitor stream`, `stockpot mcp`.

## Commands

```
just check          # nothing-personal, fmt --check, clippy -D warnings, nextest, doctests: before every commit
just nothing-personal   # the repository is public: no real address, home folder, link or unseen picture in a tracked file
just hooks          # opt in to .githooks/: that check before each commit and over its message
just fmt | clippy | test [filter] | doctest | build | install | run [args]
just tools          # the pinned restic the backup tests run, into target/tools
just plugin-check   # the plugin: claude plugin validate and test, shellcheck (needs claude and bun)
cargo run -- ui --offline   # the screen, without the network
```

**There is no CI**, by Dan's decision (2026-12-26): `just check`, run
locally before every push, is the gate. Do not add a workflow that runs
on pushes or pull requests. The two workflows under `.github/` are the
release, and a release is on hold until Dan brings it up.

Rolling nightly (`rust-toolchain.toml`), edition 2024. A session's nightly
can be days old: when a lint differs from another machine's, `rustup
update nightly` first.

## Style

- Outside tests, `unwrap`, `expect`, indexing, string slicing, `panic!`,
  `unreachable!`, `todo!` and `dbg!` are denied and `unsafe` is forbidden
  (`Cargo.toml`, `clippy.toml`). Use `?`, `.get(i)`, `let ... else`,
  iterators.
- Every module has a `//!` line saying what it owns and every `pub` item a
  `///` doc. Comments say what and why, briefly, and never narrate a change.
- Small modules that own one thing. Logic in pure functions that take
  their inputs (paths, clocks, runners) as parameters, I/O at the edge.
- A file is rewritten through a temporary file in the same directory and a
  rename, keeps its mode, and is refused when it does not parse.
- Never run a program found by a relative path or named by a config value,
  unless that is the feature and the plan says so.
- No new external crate without asking Dan.
- Words in the screen, the help and the docs: plain, short, full
  sentences. A little kitchen humour where it costs no clarity. No em
  dashes and no en dashes.
- Conventional commits (`feat(ui): ...`, `fix(shuck): ...`), signed.

## Tests

- Every behaviour has a test, and a bug gets a test that fails without the
  fix.
- Tests never touch the real home directory, the real `~/.claude`, the
  network, a package manager, firmware tools or the clipboard: temporary
  directories, the environment overrides each crate has (`GARLIC_DIR`,
  `CLAUDE_CONFIG_DIR`, `GARNISH_CACHE_DIR`, ...), stub programs on a
  private `PATH`, injected clocks.
- Pages are tested by drawing into ratatui's `TestBackend` and reading the
  cells back, and by sending keys and looking at the `Act` that returns.
  The tests in `ui/tabs/mod.rs` draw every tab's first page at five sizes.
- `crates/stockpot/tests/ui.rs` holds `ui/catalog.rs` against every
  command's real `--help`, both ways: a renamed flag or a forgotten
  command fails there.
- Try an `--apply` only with a home of its own (`HOME`, `CLAUDE_CONFIG_DIR`,
  `GARLIC_DIR` and `XDG_CONFIG_HOME` pointing into a temporary directory).
- One test fails in a cloud session and is not yours: garnish
  `git::tests::the_dirty_check_never_runs_a_filter_driver` (it needs a git
  that runs filter programs).

## Adding things

- **A command**: the tool's crate parses and runs it, `crates/stockpot/src/main.rs`
  names it, `ui/catalog.rs` lists it with its flags (the test will say
  what is missing), and it prints a plan unless `--apply` is given when it
  changes anything.
- **A page**: `docs/ui.md` § Writing a page. It never blocks, never
  changes anything, draws at any size and takes its colours from the theme.
- **A tool for Claude** (`mcp.rs`): read-only, listed with its schema
  (calls are checked against it), and prefixed with the notice when it
  quotes anything a stranger could have written.
- **A check for the plugin's contract**: when one of the four commands
  above gains a field, the plugin's types and tests gain it too.
