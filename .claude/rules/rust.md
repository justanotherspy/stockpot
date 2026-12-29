---
paths:
  - "crates/**"
  - "Cargo.toml"
  - "Cargo.lock"
  - "clippy.toml"
  - "rustfmt.toml"
  - "deny.toml"
---

# Rust code: strict lints, never panic

The root `Cargo.toml` denies `clippy::pedantic`, `clippy::nursery` and every
panic path (`unwrap_used`, `expect_used`, `indexing_slicing`,
`arithmetic_side_effects`, `unreachable`, `unimplemented`,
`unchecked_time_subtraction`, `todo`, `string_slice`, `panic_in_result_fn`,
`panic`, `exit`, `as_conversions`), plus `dbg_macro`, `print_stdout` and
`print_stderr`, and warns on `unreachable_pub`. `unsafe_code` is forbidden.
`clippy.toml` allows unwrap, expect, panic and indexing in unit tests only.
`just clippy` runs the whole set over every target with warnings as errors.

Eleven crates inherit that table (`[lints] workspace = true`). Two do not:
`garnish` has its own table in its own `Cargo.toml` (pedantic, nursery and
the panic paths, without `unreachable_pub`, `dbg_macro`, `print_stdout`
and `print_stderr`), and `garlic` keeps the lints it came with, which are
none. Leave both as they are.

- Never `unwrap()` or `expect()` outside `#[cfg(test)]`: use `?`,
  `unwrap_or`, `map_or`, `ok_or_else`, `let ... else`.
- Never index: `v[i]` becomes `v.get(i)`. Never slice a string by byte
  range.
- Never `as`: `u32::from(x)`, `usize::try_from(x)`, `f64::from(x)`. A float
  becomes an integer, and the other way round, through the crate's one
  small helper for it, which holds the only allow.
- Arithmetic on non-constant operands is `checked_*`, `saturating_*` or
  `wrapping_*`: saturating for counts, sizes and screen coordinates,
  checked where a wrong number is worse than none, wrapping only where
  wrapping is the meaning.
- Output goes through a writer handed down from the command, never
  `println!` or `eprintln!`, so a command can be run inside a test.
- A command returns its exit code. In the binary, `std::process::exit` is
  called only by the two guards that must leave with 0 from inside a panic
  (`line.rs`, `hook.rs`) and by the thread that ends the screen when its
  terminal is gone and the loop cannot return (`see_out` in `ui/mod.rs`).
  garnish's own panic guard calls it too (`render_panics_as_a_row`).
  Beyond those, a `main` that only hands its command's code to the process
  may call it (the small binaries of devup and garlic, the monitor's
  example: clippy's `exit` lint does not look inside `main`), and so may a
  test that plays a child process, with an allow
  (`crates/serve/tests/server.rs`).
- What a crate keeps to itself is `pub(crate)`, not `pub`.
  `clippy::redundant_pub_crate` asks for the opposite and is the one lint
  the table allows.
- `#[allow(clippy::...)]` only on the item that needs it, with a one-line
  reason above it, never crate-wide in `src/`. An integration test under
  `tests/` is not `#[cfg(test)]`, so it may start with one `#![allow(...)]`
  and that comment.
- A shape lint (`too_many_lines`, `cognitive_complexity`,
  `too_many_arguments`) is a reason to look, not to cut a function in two:
  when the shape is right, allow it there and say why.
- An item another crate of the workspace calls keeps its signature. When a
  lint asks to change it, change the callers in the same commit, or allow
  it there with the reason.
- Logic in pure functions that take their inputs (paths, clocks, runners)
  as parameters, I/O at the edge. Iterator pipelines over index loops:
  they satisfy `indexing_slicing` by construction.
- No `#![feature(...)]`: nightly is for rustfmt and clippy, not for the
  code. `just stable` checks that it builds on stable.
- Do not loosen `[workspace.lints]`, `clippy.toml`, `deny.toml` or the
  release profile (`panic = "abort"`, `overflow-checks = true`) to make
  code pass. Fix the code, or ask Dan.

## Comments and documentation

- Every file has a `//!` line saying what it owns, and every `pub` item a
  `///` doc (`missing_docs`). Docs say what and why, in rustdoc form: a
  short first sentence, `# Errors` where a function can fail, links that
  resolve. `just docs` builds them with warnings as errors.
- A `//` comment is for what the code cannot say: an invariant, a quirk,
  an ordering. No narration, no "changed X", no commented-out code.

## Crates

The crate chosen for each job. Do not add a second one for the same job,
and ask Dan before any new dependency (the `add-dependency` skill has the
checks). Versions and features live in `[workspace.dependencies]` in the
root `Cargo.toml`, and a crate takes one with `workspace = true`. A crate
only one member uses may stay in that member (`rpassword`, `tower`), and
`garlic` and `garnish` declare their own, as they came.

| crate | job | used by |
|---|---|---|
| clap (derive, env) | argument parsing | `stockpot`, `freezer`, `pantry`, `serve`, `skim`, `sous`, `garnish`, `garlic`. `shuck` and `devup` read their own arguments: leave them so |
| color-eyre | errors with context, and the report in `main` | all but `shuck-core` and `garlic` |
| serde + serde_json (`preserve_order`) | JSON read and written, key order kept | nearly all |
| jiff | dates and times (not chrono) | nearly all |
| ureq (`json`, `platform-verifier`) | HTTP client, blocking | `shuck-gh`, `serve`, `garlic` |
| axum + tokio | the HTTP server and its runtime, nowhere else | `serve` |
| ratatui (crossterm) | the screen | `stockpot`, `garnish` |
| pty-process, vt100 | the terminal inside the screen: a pty and its emulation | `stockpot` |
| signal-hook | signals | `stockpot`, `devup` |
| regex | patterns over logs and text | `shuck-core`, `shuck`, `skim`, `pantry` |
| saphyr-parser | YAML events with positions, for workflow files | `shuck-core` |
| sha2 | SHA-256 | `pantry`, `serve`, `shuck-monitor`, `skim`, `sous` |
| unicode-width | how many cells a string takes | `stockpot`, `garnish`, `sous` |
| unicode-normalization | NFC for text that comes in | `serve` |
| uuid (v4) | ids | `serve` |
| rpassword | a passphrase typed without echo | `freezer` |
| tempfile | temporary files and directories | tests, and writes that go through a rename |
| toml, rayon, criterion | the config file, parallel tests, the bench | `garnish` |
| tower (dev) | one request through the router, in tests | `serve` |
| toml, chrono, rand, dirs, and in tests assert_cmd, predicates, httpmock | as it came | `garlic` only |

`just shear` (cargo-shear) fails on a declared dependency no code uses.
`just deny` (cargo-deny, `deny.toml`) holds RustSec advisories anywhere in
the graph, an allow list of licences, no wildcard versions, and crates.io
as the only source. A new licence goes on the list on purpose, with Dan's
agreement, and an advisory is ignored only with its id and a reason.
`Cargo.lock` is committed, and every recipe in which cargo compiles or
tests passes `--locked`. `just run` does not.

No crate has a `rust-version`: the toolchain is a rolling nightly, and
`just stable` is what shows the code still builds on stable.
