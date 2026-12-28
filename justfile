# Developer tasks: `just` lists them.

set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# Nothing personal, fmt --check, clippy, tests and doctests: run before every commit.
check: nothing-personal fmt-check clippy test doctest

# The repository is public: nothing of a real person or machine in a tracked file.
nothing-personal:
    scripts/nothing-personal.sh --self-test
    scripts/nothing-personal.sh

# Opt in to .githooks/: the same check before each commit and over its message.
hooks:
    git config core.hooksPath .githooks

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

# Is X.Y.Z ready to release? Checks the versions, the changelog and main.
release-check version:
    scripts/release-check.sh {{ quote(version) }}

# A signed tag vX.Y.Z on this commit, with the changelog section as message.
[confirm("Create a signed release tag on this commit?")]
tag version: (release-check version)
    scripts/changelog-section.sh {{ quote(version) }} | git tag -s {{ quote("v" + trim_start_match(version, "v")) }} --cleanup=verbatim -F -
    @echo "Tagged. This releases it: git push origin v{{ trim_start_match(version, "v") }}"

# Lint the scripts and workflows (needs shellcheck, actionlint and zizmor).
lint-release:
    shellcheck scripts/*.sh .githooks/*
    # actionlint 1.7.12 does not know GitHub's cache-mode key yet.
    actionlint -ignore 'unexpected key "cache-mode"'
    zizmor --offline .github/workflows

# The Claude Code plugin: validate, its tests, shellcheck and the wiring. Needs Claude Code 2.1.347 or later, shellcheck and jq, and says which is missing. Not part of `check`.
plugin-check:
    plugins/stockpot/tests/check.sh
