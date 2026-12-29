# CLAUDE.md: working rules for garnish

garnish draws Claude Code's status line. Here it is a library that stockpot's
binary calls (`garnish::cli::run_from` for `stockpot garnish ...` and a link
named `garnish`, `garnish::render::tick` for `stockpot line`); `src/main.rs` is
a thin wrapper that only this crate's tests run, and nothing releases it.

The crate came whole from justanotherspy/garnish; a comment in it that cites
"CLAUDE.md" means this file. The root `CLAUDE.md` and `.claude/rules/rust.md`
hold here and are not repeated. `SPEC.md` is the contract: what garnish does
changes there first, with the reason, then in the code.

- `just garnish-docs` writes `docs/` and `examples/garnish.toml` again from the
  module schemas (`tests/docs_sync.rs` fails on drift), and `just
  garnish-golden` writes `tests/golden/` again, only when a render is meant to
  change. A conflict in a generated file is resolved by generating it again.
- `just bench` runs `benches/tick.rs`. The budget is SPEC § 8 (a warm tick
  under 3 ms mean); justify anything over 0.2 ms in the commit message. Its
  hyperfine gate did not come along, so nothing checks the budget for you.

## Style: strict lints, never panic

The crate has its own `[lints]` table: `clippy::pedantic`, `clippy::nursery`
and thirteen panic-path lints (`unwrap_used` to `as_conversions`) are denied,
and `clippy.toml` relaxes four of them in unit tests only. Particular to here:

- Never slice a string: iterate chars (see `ansi::truncate`). A float becomes
  an integer through the helpers in `num.rs`. `clamp` panics on inverted
  bounds: with run-time bounds use `.max(lo).min(hi)`. Arithmetic is checked or
  saturating also in a test module's helper that is not itself a `#[test]`.
- **`render` never exits non-zero**: an error becomes a `⚠ garnish: ...` row on
  stdout and a note on stderr (SPEC § 5). `cli::Quiet` exits 1 with no report.
- `unsafe_code` is forbidden, so a unit test cannot set an environment
  variable; to keep a render from spawning, hold a live lock.

## Comments and documentation

`lib.rs` makes a module `pub` only when `main.rs`, `tests/`, `benches/` or
another crate of the workspace uses it. A public doc names a `pub(crate)` item
as a code span, not an intra-doc link.

## Crate map

The workspace's table is in `.claude/rules/rust.md`. Here: clap parses in
`cli.rs` (no subcommand is `render`); serde_json reads the payload and Claude's
settings files and toml the config, both with `preserve_order` so a file
written back keeps its order; every external command goes through
`git::run_program`, which kills it at its timeout. **rayon (`refresh --all`,
tests) and ratatui (`setup/`) are never on the tick path.** The `sous` crate
gives `modules/sous.rs` the companion and runs nothing. No network call.

## Architecture in one breath

stdin JSON, then `Payload`, then `Config` (TOML and presets), then each
`[[row]]`'s modules render `Vec<Segment>` from the payload or their cache file,
then `layout` places columns on lines in the box `Config::room` gives (SPEC
§ 2.1), then stdout. A cached module past its TTL spawns a detached `refresh`
worker and keeps the last value; only `stale_after` TTLs overdue does it dim
with `⟳`. **No child process on a warm tick.** The worker is the running
binary started again (`spawn.rs`), and that binary is stockpot's:
`crates/stockpot/src/main.rs` routes a bare `refresh` or `--config` to garnish,
so a change to `spawn::Job::args` keeps that route. `garnish setup`
(`src/setup/`) is never on the render path: it edits the config as a table,
previews through `render::render_tree_at`, installs through `install::Steps`.

## Conventions

### Schema and config

- **The module schema is the single source of truth** for every option, icon,
  colour and preset value. Adding an option: schema, render, `just
  garnish-docs`, `just garnish-golden`, and commit what they wrote with it
  (`docs/guide.md` is the one hand-written page). An option that sizes an
  allocation or a loop carries `.max(...)`. A rule beyond the kind goes on
  `OptSpec.rule` (`Rule::TimeZone`), never in the render.
- **Common options** are `COMMON_OPTS` in `config/schema.rs`; a sixth needs the
  SPEC, a field on `Overrides`, an arm in `set_common`, and a `ModuleCfg` field
  with arms in `resolve` and `common`
  (`no_schema_redeclares_a_common_key_and_every_common_key_is_stored` checks).
  **Hand-parsed** keys are `HAND_PARSED`; a fifth also needs `parse_overrides`,
  `docs::write_modules`, `module_reference` and `setup::form::module_fields`.
- **Every word list has one source**: a config enum implements `config::Vocab`
  and joins the `vocab!` list; table key lists are the `*_KEYS` arrays.
- **Tightening a rule breaks configs already written.** Check what
  `examples/garnish.toml` contains first (`separator_frames = []` is in every
  generated config, and a file on disk may carry an all-blank frame list). A
  generator changed to dodge its own new error means the rule is wrong.
- A **gallery preset** is a promise `tests/presets.rs` checks (an uncut width
  at three instants, promised motion, a ticker slide of `ticker_step`); it
  joins `FILES` in `gallery.rs`, alphabetical. Write frame glyphs as TOML
  escapes (`"\U000025D0"`) and check the bytes: the tools decode `\uXXXX`.

### One helper per rule

New code uses the existing helper: each was once written out per call site and
drifted. **Fix the shape, not the example.**

| rule | helper |
|---|---|
| the config file a writing command writes | `config::write_target` (explicit, else the `--config` the `statusLine.command` passes, else `locate`, else the default) |
| the config a looking command reads (`config check/show`, `preview`, `doctor`) | `config::read_target` (the same, no default) |
| `GARNISH_CONFIG` from a hand command | `config::hand_explicit` via `cli::explicit_or_quiet`; the managed hook: `hand_managed` |
| a config named by a checkout's own settings | `config::Checkout`: refused, never followed |
| `GARNISH_CONFIG` on the tick | `explicit`: absolute taken as is, relative ignored; a settings `env` block's value is followed by `command_target` (`env_target`) |
| reading a settings file | the tick: `claude_settings::read_file` (stops at 1 MiB); hand commands: `read_file_up_to`; the tick and workers use `locate` alone |
| the managed layer that decides a config | `chain_files` (`chain_files_rewriting` for `install`); `doctor` lists via `config::managed_layer`, loads via `config::load_exactly` |
| splitting a `statusLine.command` | `install::shell_words`, `Word::expanded` (never `Path::join`); `stockpot_at` finds where garnish's words begin in `stockpot line` and `stockpot garnish` |
| the width of a render | `Config::room` (`Room::of`): `COLUMNS`, the measured footer, `reserve_right` and `padding` meet nowhere else |
| stderr on the render path | `debug::stderr_line` (`eprintln!` only in `cli.rs` and `setup/`) |
| user settings directory; boolean env hooks; `NO_COLOR` | `claude_settings::user_dir` (`CLAUDE_CONFIG_DIR` first); `claude_settings::env_flag`; `config::no_color_env` |
| a refusal | `cli::refusal` (one stderr line, `Quiet`) |
| any file read on a timer | `claude_settings::read_regular` (regular files only, capped) |
| a module context | `render::context` |
| a path in an env variable | `config::env_path` (set but empty is unset; `GARNISH_MANAGED_SETTINGS` is the documented exception), `claude_settings::home_dir`, `xdg_path` in `config/load.rs` (must be absolute) |
| rewriting a file | `install::replace_file` (backup, temp, `rename`); refuse an unparsable file first (`install::merge`, `config::syntax_error`) |
| module glyphs and marks | `modules::lead`/`lead_only`/`badge`/`glyph_prefix`/`close_up`/`show_icon_opt`, `util::cut_name`, `util::bar_opt`, `util::added_removed`, `IconSet::ellipsis`/`stale_glyphs`/`placeholder` |
| a glyph repeated cell by cell | one cell wide: `ONE_CELL_ICONS` (`fill`, `empty`, `marker`, which may be blank), in `<key>_frames` too |
| a time read; an env hook | `time::now()`; a `*_ENV` constant that is in `doctor::TEST_HOOKS` and SPEC § 9 (`every_garnish_hook_is_reported_and_specified`) |
| text into a `Segment` | `Segment::plain`, `styled`, `with_text`, `push_str`, which strip escapes (`Segment.text` is private) |
| a cached module outside the repo group (`account`) | `Ctx::cached`, gated by `Clock.workers`; a module reading the settings chain gets its docs sample from `Clock.settings_keys` |
| a module | one of the fixed ids in SPEC § 3, or `text.<name>` (static text only); none runs anything, and a key it reads by name is one its schema declares (`KEY_CALLS` in `modules/mod.rs`) |

### Setup screen

- Generated from the same schema: every `OptSpec` kind and top-level key has a
  form row; pickers come from `modules::SCHEMAS` and `icons::suggestions` (Nerd
  glyphs as `\u{...}` escapes; no empty suggestion). Its own marks are plain
  ASCII (`*` for a set key): geometric dots draw two cells in some terminals.
- The draft is the file's `toml::Table` (`setup::Draft`), never a resolved
  `Config`: `Draft::resolved` runs the real parser and `App::try_set` refuses
  what it would report. A form lists only keys the parser takes there plus any
  the file sets, and every picker entry is a value the parser takes.
- Snapshot goldens are under `tests/golden/setup/`, listed in `tests/setup.rs`;
  `setup::for_test` pins clock and home.

### Layout

- **`frame.rs` owns the characters, `layout.rs` where they go.** One composer
  for every shape: `Layout::lines`, then `row_columns` (`frame_plan`,
  `frame_row`, `row_body`), then `wrap_frame` or `box_lines` (the only box
  drawer; `fit_title` places titles). Measure height at the laid-out width.
- A plain row is one `1fr` column, so the whole golden suite guards layout: an
  invisible change leaves every golden byte-identical, a visible one changes
  exactly the goldens of its shape.
- A layout key: `RowCfg`/`ColCfg`, `resolve_row`/`resolve_col`,
  `docs::write_rows`, `layout`, a config-golden fixture, `just garnish-docs`,
  `row_fields`/`col_fields`.
- Never drop a piece because its text is empty, and never copy the rendered
  groups (borrow them). `Line::modules()` and `Elem::Group` are the placement
  map the setup preview clicks through.

### Fixtures and tests

- Payloads are `tests/fixtures/payloads/*.json` (embedded in `fixtures.rs`),
  configs `tests/fixtures/configs/*.toml`. A payload golden varies fixture,
  preset and icon set; a config golden renders one file by its `#
  fixture/columns/now/icons/color/env` header. Both fail on a golden whose
  fixture is gone and on a row starting with whitespace.
- Pinned renders use `Clock::fixed()` (no git, settings, cache or workers), so
  `branch` and `sync` are tested in a real repository
  (`worker_repo_modules_render_in_every_preset_and_icon_set`).
- The serial names are in the root file's § Tests. To kill a process group,
  spawn with `process_group(0)` and use the `kill` binary with `LC_ALL=C`. On
  macOS canonicalise paths, and never assert the Linux-only `--lock-held`.

## Testing tricks

- A test running a logged spawn by hand passes `--lock-held` on Linux. A test
  that measures an age reads the clock *after* the event.
- A layout fuzz must include `custom` frames. "A line is exactly the box" holds
  only with `fill = true` or on a boxed line; otherwise it is at most the box.
- A PATH-shim `git` that logs `CALL $*` sees a child's arguments
  (`recorded_git_calls`); print only the variables asked about, never the
  whole environment. A test that commits points `GIT_CONFIG_GLOBAL` and
  `GIT_CONFIG_SYSTEM` at `/dev/null`: commit signing would call a pinentry.
- Logic that depends on the platform's managed settings file takes paths as
  parameters and is unit-tested pure (`demote_hooked`, `layer_of`,
  `own_settings_files_in`, `chain_target`, `managed_env` over `ChainFile`s).
  Each case must set up the input its guard exists for.
- macOS temp paths are about 60 characters (Linux about 15): run a test that
  bounds a message or names a file once with `TMPDIR` longer than 100.
- A new payload field takes `#[serde(deserialize_with = "or_none")]` (a struct:
  `object_or_none`) and goes into `FULL` in `payload.rs`, which the sweep test
  feeds every wrong JSON type.
- `benches/tick.rs` judges a seeded entry by the reader's TTL: a new cached
  module needs seeding there and a long `refresh` in `warm()`.

## Claude Code facts we depend on

SPEC § 2 is the contract and names the version each fact was read in. After an
upgrade, look in the new binary (the `@anthropic-ai/claude-code-linux-x64` npm
package, `npm pack`) for whole strings, never for minified names or code: a
recent binary holds its strings in a table, with no source text to match.

- Autocompact at `effective_window - 13_000` (SPEC § 2.3, `testPctOverride`);
  `modules.context.compact_buffer_tokens` holds the buffer.
- Every row is drawn dim, and a tall status line keeps only so many rows (SPEC
  § 2.1): `Full reset (shrink->below)`, `fullscreenUpsellSeenCount`.
- The box is `COLUMNS - 4 - 2 * statusLine.padding` wide, less what is beside
  the prompt (`HARNESS_PADDING`, `Config::room`); a wider row is cut with `…`.
- **The harness trims stdout and every row** and drops empty rows.
  `render_loaded` holds a leading blank once: `ESC[0m` in front with colour,
  `frame::BLANK_CELL` (U+2800) without. A non-zero exit or empty stdout
  *clears* the line (hence § Style).

## The repository is not the user's file

garnish runs git on a *timer* in whatever directory the payload names, which
may be an unpacked archive nobody here built. It never reads or writes a file
such a repository chooses (`config::Checkout`), and:

- **Path rule, not name rule.** A ref is read through `git::read_ref_file` (the
  resolved path stays inside the git directory; `git::joinable_ref` keeps `..`
  out). Every file under `.git`, and every settings file, goes through
  `claude_settings::read_regular` (regular, capped, opened `O_NONBLOCK`,
  re-checked after open). `.git/config` streams 64 KiB at a time and skips
  other sections unparsed. A `gitdir:` or `commondir` counts only if git would
  call it a git directory, and a symbolic ref points only under `refs/` or at
  a capitalised pseudo-ref.
- **Every git call clears what it can.** `run_git` adds `-c core.fsmonitor=`,
  runs `git` from an absolute `PATH` entry only, removes `GIT_DIR`,
  `GIT_WORK_TREE`, `GIT_INDEX_FILE` and kin, sets `GIT_NO_LAZY_FETCH=1` and
  (all but `fetch`) an empty `GIT_ALLOW_PROTOCOL`. No worker hashes worktree
  content (no `status`, porcelain `diff`, `add`): `is_dirty` is
  `diff-index --cached` and `diff-files` with `core.checkStat=default` pinned
  and `core.trustctime` left to the repository.
- **`fetch` is opt-in (`fetch_interval`)** and takes its commands from the
  user's own settings alone: `--upload-pack git-upload-pack`,
  `--no-auto-maintenance`, `--recurse-submodules=no`, the remote after `--`, a
  failing `SSH_ASKPASS`, only `FETCH_PROTOCOLS`, and a refusal when the
  repository's own settings would steer it (`steered`).
- **Cached strings from outside are bounded and plain** (`cache::bounded_text`,
  `MAX_ERROR_CHARS`), `fetch_error` included.
- **A stored stamp in the future means the clock moved** and is overdue, never
  "very recent" (`Entry::is_fresh`, `lock_is_live`, the `fetch_attempt` stamp).

## Cache and worker invariants

- A lock file always holds `pid epoch_ms`; it is created by `hard_link` from a
  pre-written temp file and re-stamped by `rename`, never truncated. One
  younger than `LOCK_GRACE_MS` is live regardless of pid. Only Linux hands the
  worker the lock (`--lock-held`, `/proc/<pid>` liveness).
- **A failed entry is fresh for its TTL.** Making failure "not fresh" spawns a
  worker every tick. `Cache::write` stores a failed entry when the value would
  not read back or is over 64 KiB, for the same reason.
- Entries carry what they were computed for (`head`, `upstream`). A validator
  for `Ctx::cached` makes another branch's overdue and accepts a failed one.
- `refresh = 0` only for payload-only modules, which take only 0.
- GC compares mtimes with the wall clock, runs when a worker writes a module's
  first entry in a scope (never on the tick) and removes only garnish-named
  files, never through a link.
- Temp files: unlink, then `create_new` (`cache::create_fresh`,
  `cache::create_private_dir`). The fallback root `garnish-<uid>` is 0700 and
  refused when it is a link, writable by others or not ours.
- Only `render::tick` and the setup preview build a clock from the environment;
  all else takes a `Clock` (docs, in-process tests: `Clock::fixed()`).
  `Ctx::settings()` reads the settings chain once a tick, and only when needed.
- **No test that runs the binary forks a worker, uses the developer's cache or
  reads the developer's settings** (SPEC § 9): a `HOME` that is not the
  developer's, its own `GARNISH_CACHE_DIR`, `GARNISH_NO_SPAWN`, an empty
  `GARNISH_MANAGED_SETTINGS`, its own directory if the command reads the
  current one's settings, and no inherited `CLAUDE_*`, `DISABLE_*` or
  `GARNISH_*` variable that matters (`tests/presets.rs` drops them all).
