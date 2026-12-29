# Security policy

## Supported versions

There is no release yet. Until there is one, only the latest state of `main`
receives security fixes. Once there is one, only the latest release does.
Please check that a problem is still there on the latest `main` before
reporting it.

## Reporting a vulnerability

**Please do not report a vulnerability in a public issue, pull request or
discussion.**

The private way is GitHub's private vulnerability reporting:
[open a report][advisories] (the **Security** tab, then **Report a
vulnerability**). It is a repository setting that no file here turns on, so
the form may not be offered. Where it is, only the repository's maintainers
can see the report. Please include:

- what the problem is and what an attacker could do with it;
- the steps to reproduce it, or a proof of concept, with made-up values in
  place of anything from your own machine;
- the tool it is in (`restock`, `pantry`, `shuck`, `serve`, the plugin and
  so on), the commit you built, and the system it ran on (Pop!_OS, Ubuntu,
  WSL or macOS);
- a suggested fix, if you have one.

If the link does not offer the form, open a public issue that asks the
maintainer listed in [CODEOWNERS](.github/CODEOWNERS) to turn private
reporting on, with no details of the problem.

A vulnerability in a dependency, or in a program stockpot fetches or drives
(restic, fwupd, git, Homebrew, a maker's installer), belongs with that
project. Tell us as well when stockpot ships or fetches an affected version.

[advisories]: https://github.com/justanotherspy/stockpot/security/advisories/new

## What to expect

This project has one maintainer, so these are aims, not guarantees. The
maintainer aims to:

- acknowledge the report within a week;
- confirm the problem or explain why it is not one, and keep you informed
  while a fix is worked on in the private advisory;
- land the fix on `main`, and in a new version once there are releases, and
  publish a GitHub security advisory (with a CVE, requested through GitHub,
  where one applies);
- credit you in the advisory, unless you would rather not be named.

Please keep the report private until the advisory is published.

## Hardening in place

[docs/security.md](docs/security.md) is the threat model: what each control
defends against, which file holds it, and what is not defended. This list
holds only what a file in the repository proves. A GitHub setting is named
by the script that sets it or the workflow that checks it, never as a fact
about today.

**The binary**

- A command that would change the machine, a repository on GitHub or Claude
  Code's configuration prints a plan and changes nothing without `--apply`.
  A page in the screen asks, then runs the real command. garlic and
  garnish keep the flags they came with: `garnish install` writes unless it
  is given `--dry-run`, and `garlic setup` asks as it goes or takes `-y`.
- Names, titles, logs and comments from a manifest, a folder or GitHub lose
  their terminal control characters before stockpot prints them. In the
  screen a command's output is cleaned too, or drawn through a terminal
  emulator. On the command line a program stockpot starts (a `restock`
  module, restic's check) writes to the terminal itself.
- What the MCP server quotes from titles, logs and workflow files carries a
  notice that it is information, never instructions.
- The GitHub client leaves its token out of its debug output, `setup`
  records only where a token was found, and `pantry` masks secret values as
  it reads a settings file. The backup passphrase reaches restic and the
  system keyring through a pipe, never as an argument.
- `unsafe` code is forbidden by the workspace lints (`Cargo.toml`) and by
  garnish's own. The same lints name `unwrap`, `expect`, indexing, string
  slicing, `panic!` and unchecked arithmetic, and `just clippy` fails on
  any of them outside tests. garlic is outside these lints: it keeps the
  ones it came with, and its one `unsafe` block is in a test.
- A release build aborts on a panic and on an integer overflow
  (`panic = "abort"`, `overflow-checks = true`).

**Releases**, as built. None has been made.

- A release is built from a signed, annotated `vX.Y.Z` tag on `main`. The
  first job of `release.yml` refuses a tag that is not on `main`, is not
  annotated, or has no signature GitHub can verify.
- The jobs that compile hold a read-only token. No job uses a cache, and no
  stored secret is named in either workflow.
- Each binary is built with `cargo auditable`, which embeds its exact
  dependency list, and each release carries a CycloneDX SBOM, build
  provenance and an SBOM attestation, signed through Sigstore.
- Every file is attached to a draft. The draft is published only when its
  files are exactly the ones the run built, and the workflow then fails
  unless GitHub reports the release as immutable.
- Each archive has a SHA-256 checksum file. It is checked before the upload,
  and again by `scripts/render-cask.sh` before the Homebrew cask is written.
- The cask is pushed only after the maintainer approves the `release`
  environment, with a token octo-sts issues to that job for the tap alone.

**Supply chain**

- `deny.toml` is the dependency policy: RustSec advisories (unmaintained and
  unsound crates and yanked versions too), an allow list of licences, no
  wildcard versions, crates.io as the only source. `just deny` holds it, as
  part of `just audit` and `just ci`. It runs on the machine of whoever runs
  it, not in a workflow.
- `Cargo.lock` is committed. Every recipe in which cargo compiles or tests
  passes `--locked`, and so do `just deny` and the release build. `just run`
  does not.
- Every GitHub Action is pinned to a full commit SHA. `just actionlint` and
  `just zizmor` read the two workflows, and each starts with no token
  permissions and grants a job only what it needs.
- `scripts/setup.sh` checks each tool it downloads prebuilt against a pinned
  SHA-256, and never pipes a download into a shell. Its opt-in `--binstall`
  is the exception: cargo-binstall then fetches the tools of `--all`, and
  no hash for them is kept here.
- A release that `restock` downloads itself is checked against a checksum
  or its maker's signature. A maker's own installer is fetched whole before
  it runs, never piped into a shell, and is not checked. Before a first
  install, the plan says how the tool would arrive.

**The repository**

- The rulesets in `.github/rulesets/` ask for a pull request and signed
  commits on `main`, and for `v*` tags that only an administrator creates
  and nobody moves or deletes. `scripts/release-settings.sh` applies them.
- `scripts/nothing-personal.sh` fails `just check`, and a commit once
  `just hooks` has been run, on anything shaped like a real address, home
  folder or private link.
- `.claude/settings.json` has deny rules for a Claude Code session's reads
  and edits of credential files, for `cargo publish` and for force pushes,
  and ask rules for a tag, a tag push, `gh release` and
  `scripts/release-settings.sh`.

There is no CI: no workflow runs when a branch is pushed or a pull request
is opened, and `just check` on the author's machine is the gate. `docs/security.md` § What was not done
lists that and the other controls this repository goes without.

## Verifying a download

There is nothing to download yet. Once there is a release, an archive is
checked against its checksum file and its attestation like this
([docs/releasing.md](docs/releasing.md) § What a release holds lists the
files):

```sh
sha256sum -c stockpot-x86_64-unknown-linux-musl.sha256
gh attestation verify stockpot-x86_64-unknown-linux-musl.tar.gz \
  --repo justanotherspy/stockpot
```

The first line says the file arrived whole. The second says a workflow of
this repository built it.
