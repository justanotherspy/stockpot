# CLAUDE.md: working rules for stockpot

stockpot is Dan's command line tools as one Rust binary with one screen.
This file is how to work on the code. `README.md` is what a user needs,
`docs/ui.md` is how the screen is built and what a page must keep to,
`docs/releasing.md` is the release runbook, and `CHANGELOG.md` is what
changed for a user. Read `docs/ui.md` before touching anything under
`crates/stockpot/src/ui/`. `CONTRIBUTING.md` is the short version of this
file for a person, `SECURITY.md` is how a vulnerability is reported, and
`docs/security.md` says what each control defends against. Rules for one
kind of file live in `.claude/rules/` and load when Claude works on it,
and `crates/garnish/CLAUDE.md` holds that crate's own.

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

## Working here

1. Work on a branch from the latest `main` and open a pull request:
   nothing goes to `main` directly. Merge only when Dan asks.
2. Small commits. `just check` before every commit, and never leave the
   tree red. When a tool is missing, `just setup` (safe to run again),
   then `just doctor`.
3. Every commit is signed. When signing fails, stop and say so: never
   `--no-gpg-sign`, and never `--no-verify` to get past a hook.
4. What a user would notice gets a line under `## Unreleased` in
   `CHANGELOG.md`, and `README.md` changes when a user needs to know.
5. Stop and ask when the decision is Dan's: a new crate (the
   `add-dependency` skill), a behaviour nothing specifies, a change of
   scope, a workflow, or loosening a lint, a rule in `deny.toml`, a
   ruleset or `.claude/settings.json` to make something pass.
6. A tag is Dan's to make and to push. Never create or push a `v*` tag,
   and never run `scripts/release-settings.sh` unasked. While a release
   tag is made and not yet pushed, push a branch with `git push
   --no-follow-tags`.
7. Hand a diff that touches `.github/`, `scripts/`, the justfile,
   `crates/devup/modules/`, `plugins/stockpot/`, `.claude/`, `deny.toml`
   or the dependencies to the `security-reviewer` agent before it is
   pushed. Its description says which code goes to it too.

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
just setup [--all]  # the toolchain (a rolling nightly, through rustup) and the tools; what the script fetches itself is pinned and checksummed (--all: the tools of `just ci` too)
just doctor         # which tools are here and which are missing; changes nothing
just check          # nothing-personal, fmt --check, clippy -D warnings, nextest, doctests, rustdoc -D warnings, shellcheck: before every commit
just ci             # check, a build on stable Rust and audit: before a release, and before a push that touches the dependencies or .github/
just audit          # cargo-deny, cargo-shear, actionlint, zizmor: after a change to Cargo.toml, Cargo.lock, deny.toml or .github/
just nothing-personal   # the repository is public: no real address, home folder, link or unseen picture in a tracked file
just hooks          # opt in to .githooks/: that check and fmt --check before each commit, and the check over its message
just fmt | clippy | test [filter] | doctest | docs | stable | build | install | run [args]
just deny | shear | actionlint | zizmor | lint-shell | lint-release   # the parts of check and audit, one at a time
just tools          # the pinned restic the backup tests run, into target/tools
just bench [args]   # garnish's tick benchmark
just garnish-docs | garnish-golden   # write garnish's generated docs | its golden files again, when they are meant to change
just plugin-check   # the plugin: claude plugin validate and test, shellcheck (needs claude, shellcheck and jq)
cargo run -- ui --offline   # the screen, without the network
```

**There is no CI**, by Dan's decision (2026-12-26): `just check`, run
locally before every push, is the gate. Do not add a workflow that runs
on pushes or pull requests. The two workflows under `.github/` are the
release, and a release is on hold until Dan brings it up.

Rolling nightly (`rust-toolchain.toml`), edition 2024. A session's nightly
can be days old: when a lint differs from another machine's, `rustup
update nightly` first. Nightly is for the tools, not the code: no
`#![feature]`, because `cargo install --git` builds with whatever a user
has. `just stable` checks that.

`deny.toml` is the dependency policy `just deny` holds: RustSec
advisories, an allow list of licences, crates.io as the only source. A
new licence goes on the list on purpose, and an advisory is ignored only
with its id and a reason.

## Style

- The workspace lints are the Rust template's strict set (`Cargo.toml`,
  `clippy.toml`): `clippy::pedantic` and `clippy::nursery`, and outside
  tests every panic path (`unwrap`, `expect`, indexing, string slicing,
  `panic!`, `unreachable!`, `todo!`), unchecked arithmetic, `as`, `dbg!`,
  printing past the writer a command was handed, and
  `std::process::exit`. `unsafe` is forbidden. Use `?`, `.get(i)`,
  `let ... else`, iterators, `try_from` and `saturating_*` or `checked_*`:
  `.claude/rules/rust.md` says how for each. garlic and garnish keep
  their own lints.
- Every module has a `//!` line saying what it owns and every `pub` item a
  `///` doc. Comments say what and why, briefly, and never narrate a change.
- Small modules that own one thing. Logic in pure functions that take
  their inputs (paths, clocks, runners) as parameters, I/O at the edge.
- A file is rewritten through a temporary file in the same directory and a
  rename, keeps its mode, and is refused when it does not parse.
- Never run a program found by a relative path or named by a config value,
  unless that is the feature and the plan says so.
- No new external crate without asking Dan. `.claude/rules/rust.md` has
  the crate chosen for each job: use it, and add no second one.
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
- A test that shares a cache directory or a private `PATH` with others is
  named `cache_*`, `spawn_*`, `worker_*` or `gc_*`: `.config/nextest.toml`
  runs those one at a time.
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

## Rules by area

- `.claude/rules/rust.md` (`crates/`, `Cargo.toml`, `clippy.toml`,
  `deny.toml`): the lints and how to satisfy them, and the crate table.
- `.claude/rules/github-workflows.md` (`.github/`): pinning, token
  permissions, injection, and that no workflow runs on pushes or pull
  requests.
- `.claude/rules/scripts.md` (`scripts/`, `.githooks/`, `.claude/hooks/`,
  the justfile, devup's modules, the plugin's scripts): portable bash,
  pinned downloads, recipes and hooks.
- `.claude/rules/release.md` (`CHANGELOG.md`, the release workflows and
  scripts, the cask template): the changelog heading, the workflow's
  contract, the cask.
- `crates/garnish/CLAUDE.md`: garnish's conventions and invariants. Its
  comments that cite "CLAUDE.md" mean that file.

## Claude Code setup

`.claude/settings.json` denies reading secrets, `cargo publish` and its
siblings, and force pushes; asks before a tag, a tag push, a release and
`scripts/release-settings.sh`; and allows by exact name the `just`
recipes that only check or build. `just run`, `just setup`, `just
install` and plain `cargo` are left out on purpose: `cargo run -- ...
--apply` would change the machine. A new recipe gets an allow rule only
when it writes nothing outside the tree but cargo's and rustup's own
directories. Do not weaken these rules or work around them.

`.claude/hooks/session-start.sh` does something only in Claude Code on
the web: it runs `scripts/setup.sh` and turns the git hooks on, and it
never fails the session. A cloud session that starts with this
repository alone has no allow rules, so the deny and ask rules and the
hook are what applies there. A session with several repositories, and a
cloud thread in a Claude project, read none of the rules in
`.claude/settings.json` and run no hook: there, run `bash
scripts/setup.sh` and `git config core.hooksPath .githooks` by hand
before the first commit, and keep to the deny and ask rules yourself.
