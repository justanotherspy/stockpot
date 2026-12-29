---
name: add-dependency
description: Checklist for adding a crate to a Cargo.toml of the workspace (dependency, dev-dependency or build-dependency) - ask the maintainer first, look in .claude/rules/rust.md for the crate already chosen, check maintenance, licence and features, add it to [workspace.dependencies] and to the crate with workspace = true, then run just deny and just shear and say why in the commit. Use before any Cargo.toml edit or cargo add that brings in a new crate.
---

# Adding a dependency

Every dependency costs compile time, binary size and supply-chain surface,
and stockpot is one binary that changes a person's machine and holds their
tokens. So a new crate is the maintainer's decision, and it goes into the
pot only after these checks.

## 1. Ask first

No new external crate without asking (`CLAUDE.md` § Style), and a dev- or
build-dependency is a crate too. Tell the maintainer, briefly:

- the crate and version, the job it does, and which crate of the
  workspace needs it;
- why the standard library or a crate already in the workspace will not do;
- what the checks in step 3 found (licence, maintenance, footprint);
- the alternatives you looked at.

Then wait for a yes. A dependency that only makes a test or a refactor
slightly shorter is usually a no.

## 2. Use the crate already chosen

`.claude/rules/rust.md` has the table of the crate chosen for each job and
of the crates that use it. When the job is in it, use that crate and never
a second one for the same job. A crate that is in the root `Cargo.toml`
already, and only new to the member that wants it, needs the member's line
alone (step 4), unless the table keeps it to the crates that have it. What
the table gives to `garlic` or `garnish` alone came with them: it is not a
choice for the other crates.

## 3. Check the crate

- **What it is**: `cargo info <crate>` shows the licence, `rust-version`,
  repository, and every feature with its defaults.
- **Licence**: it, and everything it pulls in, must be on `deny.toml`'s
  allow list (Apache-2.0, Apache-2.0 WITH LLVM-exception, BSD-2-Clause,
  BSD-3-Clause, ISC, MIT, Unicode-3.0, Zlib). Never add a licence or an
  exception yourself: one that is missing goes back to the maintainer.
- **Maintenance**: a release within roughly the last year, more than one
  maintainer or an organisation behind it, a repository that answers
  issues, no RustSec advisory (`just deny` fails on an unmaintained,
  unsound or yanked crate anywhere in the graph). Treat a recently
  transferred crate, or a name one typo away from a popular one, as
  suspect.
- **Footprint**: how many crates it brings (the "Dependencies" tab on
  crates.io, or `git diff Cargo.lock` after adding), and whether any are C
  libraries (`-sys` crates, `cc` in a build script). The release builds
  are static musl for two processors, and a C library has to build for
  both. Pure Rust keeps them simple.
- **Build-time code**: a `build.rs` or a proc macro runs on every machine
  that builds stockpot. For a small or unfamiliar crate, read them.
- **Stable Rust**: it must build on stable and need no `#![feature]`,
  because `cargo install --git` builds with whatever toolchain a person
  has. `just stable` checks that after adding.

## 4. Add it with the fewest features

Two lines, written by hand:

```toml
# Cargo.toml at the root, under [workspace.dependencies], in alphabetical order
<crate> = "1.4"
# or, with the fewest features:
<crate> = { version = "1.4", default-features = false, features = ["a"] }

# crates/<member>/Cargo.toml, under [dependencies] or [dev-dependencies]
<crate>.workspace = true
```

- `garlic` and `garnish` take nothing from `[workspace.dependencies]`: a
  crate for one of them is one line, with its version, in its own
  `Cargo.toml`.
- Turn default features off when they bring in more than the code uses,
  and list only the features it needs. A member may add a feature on top
  (`{ workspace = true, features = ["a"] }`).
- A plain version requirement (`"1.4"`). Never `*` (`deny.toml` denies
  wildcards). An exact `=x.y.z` pin only for a reason, written in a
  comment above the line.
- crates.io only: no `git =` dependency and no other registry (`deny.toml`
  refuses both), and `path =` only for the workspace's own crates.
- `cargo update --workspace` brings `Cargo.lock` along and leaves the
  crates already in it where they are. The recipes of `just check` that
  build pass `--locked` and fail until the lock agrees. Commit the lock
  with the change.
- Use it in the code in the same change: `just shear` fails on a declared
  dependency nothing uses.

## 5. Check the result

```sh
just deny     # advisories, licences, bans, sources (deny.toml); needs the network
just shear    # nothing declared but unused
just stable   # the workspace still builds on stable Rust
just check    # the gate
```

`just ci` runs all four, and `just setup --all` installs cargo-deny and
cargo-shear when they are missing. Then read `git diff Cargo.lock`: every
new crate in it came with this one. `just deny` warns when one of them is
a second version of a crate already there.

## 6. Record it

- If the crate is now the crate for a job, add its row to the table in
  `.claude/rules/rust.md`.
- Hand the diff to the `security-reviewer` agent before it is pushed.
- Commit the dependency on its own (a conventional commit, for example
  `chore(deps): add <crate> for <job>`), and say in the body why it was
  needed, why not std or a crate already here, its licence, the features
  turned on, how many crates `Cargo.lock` gained, and that the maintainer
  agreed.
- No bot raises versions here. `just outdated` shows what `cargo update`
  would change.

Removing one is the reverse: delete the uses and both lines, run
`cargo update --workspace`, then `just shear` and `just deny`.
