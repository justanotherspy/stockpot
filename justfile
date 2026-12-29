# Developer tasks: `just` lists them. `just check` is the gate before every
# commit, and there is no CI behind it. `just ci` adds what needs the network
# or more tools. `just setup` installs the tools, `just doctor` says which
# are missing.

set shell := ["bash", "-euo", "pipefail", "-c"]

# `just setup` installs 1.59.0, and nothing older than this was tried. A just
# from 1.55 on says here which version it needs. An older one stops at this
# line too, because it does not know the setting: run scripts/setup.sh then.
set minimum-version := "1.56.0"

default:
    @just --list --unsorted

# --- gates ------------------------------------------------------------------

# Nothing personal, fmt --check, clippy, tests, doctests, rustdoc and shellcheck: run before every commit.
check: nothing-personal fmt-check clippy test doctest docs lint-shell

# check, the build on stable Rust and the audits: before a release, and before a push that touches dependencies or workflows.
ci: check stable audit

# fmt --check and clippy.
lint: fmt-check clippy

# Dependencies and workflows: cargo-deny, cargo-shear, actionlint, zizmor. cargo-deny needs the network.
audit: deny shear actionlint zizmor

# The repository is public: nothing of a real person or machine in a tracked file.
nothing-personal:
    scripts/nothing-personal.sh --self-test
    scripts/nothing-personal.sh

# --- code -------------------------------------------------------------------

# Format the code.
fmt:
    cargo fmt --all

# Fail if any file is not formatted.
fmt-check:
    cargo fmt --all --check

# Clippy over every target, warnings as errors.
clippy:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# The restic the backup tests run, pinned, in target/tools.
tools:
    scripts/test-restic.sh

# Tests through nextest; extra arguments go to nextest: `just test board`.
[positional-arguments]
test *args: tools
    cargo nextest run --workspace --locked "$@"

# Doctests (nextest does not run them).
doctest:
    cargo test --doc --workspace --locked

# The API docs, with every rustdoc warning an error (a link to nothing, a private item named from a public one).
docs:
    RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --workspace --locked

# The workspace on stable Rust: `cargo install --git` builds with whatever toolchain the person has.
stable:
    cargo +stable check --workspace --locked

# garnish's criterion benchmarks: `just bench --save-baseline main`.
[positional-arguments]
bench *args:
    cargo bench --package garnish --bench tick --locked -- "$@"

# --- generated files --------------------------------------------------------

# Write garnish's docs/ and examples/ again from its module schemas.
garnish-docs:
    UPDATE_DOCS=1 cargo nextest run --package garnish --locked --test docs_sync

# Write garnish's golden renders again: only when a render is meant to change.
garnish-golden:
    UPDATE_GOLDEN=1 cargo nextest run --package garnish --locked

# --- dependencies, scripts and workflows -------------------------------------

# cargo-deny: advisories, licences, bans and sources (deny.toml).
deny:
    cargo deny --all-features --locked check

# Dependencies a Cargo.toml declares and no code uses.
shear:
    cargo shear

# Dependencies with newer versions (what `cargo update` would change).
outdated:
    cargo update --dry-run --verbose

# Lint the GitHub Actions workflows (and shellcheck their run: blocks).
actionlint:
    actionlint

# Audit the GitHub Actions workflows for security problems, offline.
zizmor:
    zizmor --offline .github/workflows

# shellcheck every shell script: scripts/, the git and session hooks, restock's modules, the plugin's.
lint-shell:
    #!/usr/bin/env bash
    set -euo pipefail
    shopt -s nullglob
    files=(scripts/*.sh .githooks/* .claude/hooks/*.sh crates/devup/modules/*.sh plugins/stockpot/scripts/*.sh plugins/stockpot/tests/*.sh)
    shellcheck "${files[@]}"

# The scripts and workflows, as the release runbook asks before a tag.
lint-release: lint-shell actionlint zizmor

# --- build and run ----------------------------------------------------------

# The release binary.
build:
    cargo build --release --locked

# Install to ~/.cargo/bin.
install:
    cargo install --path crates/stockpot --locked

# Run the debug binary.
[positional-arguments]
run *args:
    cargo run --quiet -- "$@"

# Remove target/.
clean:
    cargo clean

# --- release (docs/releasing.md) --------------------------------------------

# Is X.Y.Z ready to release? Checks the versions, the changelog and main.
release-check version:
    scripts/release-check.sh {{ quote(version) }}

# A signed tag vX.Y.Z on this commit, with the changelog section as message.
[confirm("Create a signed release tag on this commit?")]
tag version: (release-check version)
    scripts/changelog-section.sh {{ quote(version) }} | git tag -s {{ quote("v" + trim_start_match(version, "v")) }} --cleanup=verbatim -F -
    @echo "Tagged. This releases it: git push origin v{{ trim_start_match(version, "v") }}"

# The Claude Code plugin: validate, its tests, shellcheck and the wiring. Needs Claude Code 2.1.347 or later, shellcheck and jq, and says which is missing. Not part of `check`.
plugin-check:
    plugins/stockpot/tests/check.sh

# --- machine ----------------------------------------------------------------

# Install or update what `just check` needs; `just setup --all` adds the tools of `just ci`.
[positional-arguments]
setup *args:
    scripts/setup.sh "$@"

# Say which tools are here and which are missing; exits 1 when `just check` cannot run.
doctor:
    scripts/setup.sh --doctor

# Opt in to .githooks/: nothing personal and fmt --check before each commit, and the first over its message.
hooks:
    git config core.hooksPath .githooks
