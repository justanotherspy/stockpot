---
paths:
  - "CHANGELOG.md"
  - ".github/workflows/release*.yml"
  - ".github/homebrew/**"
  - "scripts/release-*.sh"
  - "scripts/package-release.sh"
  - "scripts/render-cask.sh"
  - "scripts/try-cask.sh"
  - "scripts/changelog-section.sh"
  - "docs/releasing.md"
---

# Releases, the changelog and the Homebrew cask

A release is a signed, annotated `vX.Y.Z` tag on `main`.
`.github/workflows/release.yml` does the rest and stops once, before the
Homebrew cask is pushed, for the maintainer's approval. `docs/releasing.md`
is the runbook. **No release has been made, and the first is on hold until
the maintainer brings it up**: never write that a release, a download or a
cask in the tap exists today, and prepare none unasked.

## What a Claude Code session never does

- It never creates or pushes a `v*` tag, and never runs
  `scripts/release-settings.sh` unasked. `.claude/settings.json` asks before
  a tag, a tag push, `gh release` and that script. The tag is the
  maintainer's to make (`just tag X.Y.Z` checks, signs and does not push)
  and to push.
- A tag is never moved or deleted, and the tag of a deleted release cannot
  be used again. What needs a change to the code is the next version.
- While a release tag is made and not yet pushed, a session pushes
  branches with `git push --no-follow-tags`. With `push.followTags=true` in
  a git config, a plain `git push` sends the tag too, and the ask rules read
  only the command line.

## The changelog

- What a user would notice gets a line under `## Unreleased`, at the top of
  `CHANGELOG.md`, in the same pull request.
- A release's heading is `## X.Y.Z (YYYY-MM-DD)`, the date in round
  brackets. `scripts/changelog-section.sh` finds the section by the
  version after `## `. `scripts/release-check.sh`, which the `verify tag`
  job runs too, takes exactly that shape and refuses a file that still has
  `## Unreleased` or a section with nothing in it.
- The section is the tag's message, and its body is the release's notes.
  `just tag` passes `--cleanup=verbatim`, so the message is the section as
  written (git's default drops a line that starts with `#`).
- The `0.1.0` heading has a date from before any tag. It gets the day it is
  tagged, in that release's pull request.

## The workflow's contract

| job | token | does |
|---|---|---|
| `verify tag` | `contents: read`, `actions: read` | `release-check.sh --files` (the tag, `Cargo.toml`, `Cargo.lock` and the changelog agree), the tag's commit is on `main`, the `release` environment has a required reviewer, no admin bypass and deploys from `v*` tags alone, the tag is annotated and GitHub verified its signature |
| `build` | `contents: read` | calls `release-build.yml`: `cargo auditable build --release --locked` for the two targets, each binary tried, and the SBOM |
| `draft release` | `contents: write`, `id-token: write`, `attestations: write` | exactly the expected files, each matching its checksum, then the provenance and SBOM attestations, then all of it onto a draft pre-release |
| `publish pre-release` | `contents: write` | publishes the draft only when it holds byte for byte what this run built, then stops unless GitHub says the release is immutable |
| `render and fetch cask` | `contents: read` | `scripts/render-cask.sh`, printed, then `brew trust --cask` for the one cask and `brew fetch`, then kept as the `cask` artifact |
| `publish cask (approval)` | `id-token: write` | **waits for the `release` environment's reviewer**, then pushes that artifact, as it was shown, to `justanotherspy/homebrew-tap` as `Casks/stockpot.rb` with an octo-sts token, unless the tap has a newer version |
| `mark latest` | `contents: write` | makes it a full release, and Latest only when it is the highest |

- **Asset names are a contract** between the matrix in `release-build.yml`,
  the `want` list in `draft release`, `scripts/package-release.sh`,
  `scripts/render-cask.sh`, the cask template, `docs/releasing.md` and
  `SECURITY.md` § Verifying a download: change them together. The targets
  are `x86_64-unknown-linux-musl` and
  `aarch64-unknown-linux-musl`, and no other. Each has
  `stockpot-<target>.tar.gz` and `stockpot-<target>.sha256` (one
  `<hex>  <archive>` line). With `stockpot-X.Y.Z.cdx.json` and
  `stockpot-X.Y.Z.provenance.sigstore.json` that is six files.
- The SBOM is `cargo cyclonedx --format json --spec-version 1.6`, and its
  step unsets `SOURCE_DATE_EPOCH`: with it set the document has no serial
  number and the attestation refuses it.
- `release-build.yml` started by hand builds the same files and runs
  `scripts/try-cask.sh` on them. It publishes nothing and needs no tag.
- A failed setting or octo-sts is fixed and the failed jobs re-run. Never
  re-run all jobs once `publish pre-release` has passed: it is frozen.
- What it needs outside the files is in `docs/releasing.md` § Before the
  first release: `scripts/release-settings.sh`, and the tap's
  `.github/chainguard/stockpot.sts.yaml`, by which only the approved job
  pushes there.

## The cask template (`.github/homebrew/stockpot.rb.tmpl`)

- `scripts/render-cask.sh` fills `@@VERSION@@`, `@@SHA_LINUX_ARM@@` and
  `@@SHA_LINUX_INTEL@@`, and fails on a placeholder it does not fill: a new
  one goes into both files.
- Linux only: a `sha256` and a bare `url` in each of `on_arm` and
  `on_intel`, inside `on_linux`. Keep each `url` built from `v#{version}`
  under the release's download address: the script swaps exactly that
  prefix when it is handed another base.
- It installs `binary "stockpot"` and runs nothing. Linking the other names
  and wiring Claude Code stay with `stockpot link --apply` and
  `stockpot setup --apply`, which the caveats name: a plan first, here too.
- Its first two lines say the workflow wrote the file. A copy in the tap
  is never edited by hand.
- `scripts/try-cask.sh` installs, upgrades and removes the cask from a
  throwaway tap made as a plain directory (`brew tap-new` would turn on
  Homebrew's developer mode), with a home of its own, and refuses to start
  where stockpot is already in Homebrew's bin.
