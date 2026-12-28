# Contributing

Thanks for helping in the kitchen. This page takes a change from a fresh
clone to `main`. The working rules in full are in [CLAUDE.md](CLAUDE.md).

## Setting up

On Linux (Pop!_OS, Ubuntu, WSL) or macOS:

```sh
scripts/setup.sh   # the nightly toolchain, just, cargo-nextest and shellcheck; later, just setup
just doctor        # says what is installed and what is missing, and changes nothing
just hooks         # once in every new clone, before the first commit
```

`scripts/setup.sh` can be run again. What it fetches itself (rustup's
installer, just, cargo-nextest and shellcheck) is pinned to a version and
checked against a sha256 before it is used. The toolchain comes through
rustup and is a rolling nightly. `just setup --all` adds the tools of
`just ci`.

Do not skip `just hooks`. The repository is public, and what has been pushed
is hard to take back. The hooks run `scripts/nothing-personal.sh` over what
is about to be committed and over the commit's message, which no other check
reads, and `cargo fmt --check`. A word no shape gives away, such as a host
name, goes on a line of its own in `.git/info/personal-words`, which git
never tracks.

## The gate

There is no CI: no workflow runs when a branch is pushed or a pull request is
opened, so the checks a change gets are the ones run on your own machine.

| recipe | when | what it runs |
| --- | --- | --- |
| `just check` | before every push, and better before every commit | the nothing-personal check, `cargo fmt --check`, clippy with warnings as errors, the tests and doctests, rustdoc with warnings as errors, and shellcheck over `scripts/`, the hooks, restock's modules and the plugin's scripts |
| `just ci` | before a release, and before a push that touches dependencies (`Cargo.toml`, `Cargo.lock`, `deny.toml`), `scripts/` or `.github/` | `just check`, `cargo check` on stable Rust, and the audits: cargo-deny against `deny.toml` (it needs the network), cargo-shear, actionlint and zizmor |

## The rules a change keeps

| rule | what it asks |
| --- | --- |
| A plan first | A command you add that would change anything prints what it would do and changes nothing unless `--apply` is given. A page in the screen asks, then runs that same command. |
| Outside text is data | Text from a command, a file or GitHub goes through `plain` before it reaches a terminal, so it cannot carry escape codes. A token or a passphrase is never printed, logged or put on a command line. |
| Nothing personal | Nothing of a real person or a real machine: no full name, email or network address, host name or path under a real home, and no output pasted from a real run. That holds for files, commit messages and a pull request's text. Samples are made up, such as `cook@example.com` and `/home/cook`. |
| Tests | Every behaviour has a test, and a bug fix has one that fails without it. No test touches the real home directory, the real `~/.claude`, the network or a package manager: temporary directories and stub programs stand in. |
| Dependencies | No new crate without asking the maintainer first, in an issue. `.claude/skills/add-dependency/SKILL.md` is the checklist for one that is agreed. |
| Commits | Conventional commits (`feat(ui): ...`, `fix(shuck): ...`), each one [signed](https://docs.github.com/en/authentication/managing-commit-signature-verification). |
| Changelog | A line under `## Unreleased` in `CHANGELOG.md` for anything a user would notice. |
| The plugin | A merge to `main` reaches the users of `plugins/stockpot` without waiting for a release, so the four commands it stands on keep their output ([CLAUDE.md](CLAUDE.md) § Layout). `just plugin-check` tests the plugin, and needs Claude Code, shellcheck and jq. |
| Words | Plain, short, full sentences in the screen, the help and the docs. No em dashes and no en dashes. |

## Where things are

| file | covers |
| --- | --- |
| [CLAUDE.md](CLAUDE.md) | the working rules: the three rules everything follows from, the layout, style, tests, and how to add a command or a page |
| [docs/ui.md](docs/ui.md) | the screen, and what a page must keep to. Read it before touching `crates/stockpot/src/ui/` |
| `.claude/rules/` | rules for one kind of file: `rust.md` (the lints and the chosen crates), `github-workflows.md`, `scripts.md` and `release.md` |
| [SECURITY.md](SECURITY.md), [docs/security.md](docs/security.md) | how to report a vulnerability, and the threat model: what each control defends against and what is not defended |
| [docs/releasing.md](docs/releasing.md) | the release runbook |

## Pull requests

Branch off an up-to-date `main` and open a pull request against it. Give it
a title in the conventional-commit form too: when a pull request is squash
merged, it lands on `main` as one commit, and the title is what that commit
should say. Fill in the template, and let
`scripts/nothing-personal.sh --message <file>` read the text before you post
it. Run `just check` on the last commit, because no workflow tests `main`
after a merge.

## Reporting a vulnerability

Follow [SECURITY.md](SECURITY.md). Never put the details of one in a public
issue or a pull request.
