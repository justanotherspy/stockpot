# Releasing

A signed, annotated `vX.Y.Z` tag on `main` starts
[`release.yml`](../.github/workflows/release.yml). It builds the binaries,
publishes a GitHub release, and stops once, before the Homebrew cask is pushed,
for your approval.

## Before the first release

1. **Settings.** `scripts/release-settings.sh --dry-run` prints what it would
   change, and without the flag it changes it. It needs `gh` signed in as an
   admin.

   - The `release` environment: you as required reviewer, admins cannot bypass
     it, only `v*` tags deploy. The workflow refuses to start without it.
   - A ruleset for `main`: changes come through a pull request with green CI,
     because a release builds whatever is on `main` and runs no tests of its own.
     An admin can still merge a red one, but not push past it.
   - Two tag rulesets: only admins create `v*` tags, and those never move. The
     signature is checked by the workflow, which refuses a tag GitHub cannot
     verify.
   - Immutable releases: a published release's files are frozen.

   By hand it is
   [Environments](https://github.com/justanotherspy/stockpot/settings/environments),
   [Rules](https://github.com/justanotherspy/stockpot/settings/rules) and the
   Releases part of [General](https://github.com/justanotherspy/stockpot/settings).

2. **The tap's trust.** `.github/chainguard/stockpot.sts.yaml` in
   [homebrew-tap](https://github.com/justanotherspy/homebrew-tap) lets the
   approved job, and nothing else, push there. No token is stored anywhere.

## Each release

1. In a pull request: bump `version` in `Cargo.toml`, run
   `cargo update --workspace` to bring `Cargo.lock` along, and give the changelog
   section its heading, `## X.Y.Z (YYYY-MM-DD)`. Collect changes under
   `## Unreleased` until then.
2. After the merge:

   ```sh
   git switch main && git pull
   just tag X.Y.Z               # checks everything, signs, does not push
   git push origin vX.Y.Z
   ```

3. When `publish cask (approval)` waits, read the cask in the log of `render and
   fetch cask`: the version, four links to this release, and `brew fetch` passed.
   Then approve it. The release becomes Latest after the tap has it.

## What a release holds

`stockpot-<target>.tar.gz` and `.sha256` for `x86_64` and `aarch64`, on
`unknown-linux-musl` and `apple-darwin`; one SBOM
(`stockpot-X.Y.Z.cdx.json`); and the build provenance. To check a download:

```sh
gh attestation verify stockpot-aarch64-apple-darwin.tar.gz --repo justanotherspy/stockpot
```

## Trying it without releasing

A pull request that touches the pipeline or `Cargo.lock` runs
[`release-build.yml`](../.github/workflows/release-build.yml): the same builds,
then `scripts/try-cask.sh`, which installs the cask from those files on macOS and
Linux, links the tools, upgrades to a made-up next version and takes it all out
again.

## When a job fails

- A Mac job that was cancelled without a single step: GitHub found no machine for
  it within 15 minutes. Re-run the failed jobs.
- A setting or octo-sts: fix it and re-run the failed jobs. Never
  re-run all jobs once `publish pre-release` has passed, because that release is
  frozen. octo-sts keeps a trust policy for a few minutes after it changes.
- The code: fix it on `main` and release the next version. A tag is never moved,
  and the tag of a deleted release cannot be used again. Delete a draft that was
  left over.
- The next release does not start: one runs at a time, and one that waits for
  your approval counts. Approve or reject it first. A third tag cancels the
  second while that one waits, so re-run the second's workflow.
