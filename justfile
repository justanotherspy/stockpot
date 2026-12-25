# Developer tasks: `just` lists them.

set shell := ["bash", "-euo", "pipefail", "-c"]

default:
    @just --list

# fmt --check, clippy, tests and doctests: run before every commit.
check: fmt-check clippy test doctest

# Format the code.
fmt:
    cargo fmt --all

# Fail if any file is not formatted.
fmt-check:
    cargo fmt --all --check

# Clippy over every target, warnings as errors.
clippy:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# Tests through nextest; extra arguments go to nextest: `just test board`.
[positional-arguments]
test *args:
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
