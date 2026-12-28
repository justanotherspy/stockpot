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
   - A ruleset for `main`: changes come through a pull request with signed
     commits. There is no CI, and a release builds whatever is on `main` without
     testing it, so run `just check` before you merge.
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

1. Run `just ci`: the gate, a build on stable Rust and the audits (`just setup
   --all` installs their tools). In a pull request: bump `version` in `Cargo.toml`, run
   `cargo update --workspace` to bring `Cargo.lock` along, and give the changelog
   section its heading, `## X.Y.Z (YYYY-MM-DD)`. Collect changes under
   `## Unreleased` until then.
2. After the merge:

   ```sh
   git switch main && git pull
   just tag X.Y.Z               # checks everything, signs, does not push
   git verify-tag vX.Y.Z        # the signature is yours
   git cat-file -p vX.Y.Z       # the commit and the message that were signed
   git push origin vX.Y.Z
   ```

   The tag is yours to make and to push. A Claude Code session asks before
   either (`.claude/settings.json`) and does neither by itself.

3. When `publish cask (approval)` waits, read the cask in the log of `render and
   fetch cask`: the version, two links to this release, and `brew fetch` passed.
   Then approve it. The release becomes Latest after the tap has it.

## Around the first release

These say today that there is no release yet:

- `CHANGELOG.md` has a `0.1.0` heading with a date from before any tag. In the
  release pull request, give the first release's heading the day it is tagged.
- `README.md` § Install and `plugins/stockpot/README.md` lead with the build from
  source. Once the cask is in the tap, put the `brew install --cask` line first.
- `INSTALL` in `plugins/stockpot/hooks/stove.ts` is what the plugin tells a user
  whose machine has no binary. Then it can name the `brew` line too.

## What a release holds

`stockpot-<target>.tar.gz` and `.sha256` for `x86_64` and `aarch64`, on
`unknown-linux-musl`; one SBOM
(`stockpot-X.Y.Z.cdx.json`); and the build provenance. To check a download:

```sh
gh attestation verify stockpot-x86_64-unknown-linux-musl.tar.gz --repo justanotherspy/stockpot
```

## Trying it without releasing

`gh workflow run release-build.yml` (or `--ref <branch>`) runs
[`release-build.yml`](../.github/workflows/release-build.yml): the same builds,
then `scripts/try-cask.sh`, which installs the cask from those files on
Linux, links the tools, upgrades to a made-up next version and takes it all out
again.

## When a job fails

- A setting or octo-sts: fix it and re-run the failed jobs. Never
  re-run all jobs once `publish pre-release` has passed, because that release is
  frozen. octo-sts keeps a trust policy for a few minutes after it changes.
- The code: fix it on `main` and release the next version. A tag is never moved,
  and the tag of a deleted release cannot be used again. Delete a draft that was
  left over.
- The next release does not start: one runs at a time, and one that waits for
  your approval counts. Approve or reject it first. A third tag cancels the
  second while that one waits, so re-run the second's workflow.
