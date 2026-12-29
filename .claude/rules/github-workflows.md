---
paths:
  - ".github/**"
  - "scripts/release-settings.sh"
---

# GitHub workflows and repository settings

## No workflow runs on pushes or pull requests

There is no CI, by the maintainer's decision (`CLAUDE.md` § Commands):
`just check`, run locally before every push, is the gate. Never add a
workflow, a job or a trigger that runs on a push to a branch or on a pull
request, and never propose one. Any other new workflow is the maintainer's
decision too: stop and ask. The only workflows are the release:

| file | starts on | does |
|---|---|---|
| `release.yml` | the push of a `vX.Y.Z` tag | checks the tag, calls the build, drafts and publishes the release, pushes the cask after approval |
| `release-build.yml` | a call from `release.yml`, or `workflow_dispatch` by hand | builds the two archives and the SBOM; by hand it also tries the cask, and it publishes nothing |

Their contract, the changelog and the cask template are in
`.claude/rules/release.md`.

## What both workflows keep

- **Every action is pinned to a full commit SHA** with a `# vX.Y.Z` comment
  (`uses: owner/action@<40 hex> # v1.2.3`), never a tag or a branch. No bot
  raises a pin here: move the SHA and the comment together, by hand, to a
  release you have checked.
- The two build tools come from the install action in `release-build.yml`,
  each with its version (`cargo-auditable@0.7.8`, `cargo-cyclonedx@0.5.10`)
  and `fallback: none`: a tool the action has no checksum for is an error,
  not a build from somewhere else. A new download in a workflow is pinned
  and sha256-checked, and never piped into a shell.
- `permissions: {}` at the top. Each job grants only what it uses, with a
  comment per permission that says why. `contents: write`, `id-token:
  write` and `attestations: write` are only in the jobs that use them.
- **The jobs that compile hold `contents: read` and nothing else**: they
  run every dependency's build script. The jobs with a write token compile
  nothing.
- `cache-mode: none` in both, so no job restores or saves a cache: a binary
  that ships is built from its commit alone, with `--locked`.
  `.github/actionlint.yaml` ignores the one message actionlint 1.7.12 has
  for that key. Drop the ignore once actionlint knows the key.
- `persist-credentials: false` on every checkout but the tap's in `publish
  cask (approval)`, whose push uses the token. Its comment says so.
- No `${{ }}` inside `run:`. A value reaches a script through `env:` and is
  quoted there. A tag name or any other text from outside reaches a shell
  no other way.
- `timeout-minutes` on every job that runs steps (the job that calls
  `release-build.yml` cannot carry one, and the jobs it calls do).
- `release.yml` runs one at a time, and a run in progress is never
  cancelled. `release-build.yml` has a group of its own for each run.
- No `pull_request`, `pull_request_target` or `workflow_run` trigger, and
  no `push` trigger but the release tag's.
- No stored secret. The jobs use `github.token`, and the tap's token comes
  from octo-sts for the one job that pushes there.

## Before a change is pushed

`just actionlint` (it also runs shellcheck over the `run:` blocks) and
`just zizmor` (`zizmor --offline .github/workflows`) report nothing. Both
are part of `just audit`, so of `just ci`, and of `just lint-release`. A
finding that is meant gets an inline `# zizmor: ignore[<audit>]`, as the
call of `release-build.yml` has. Nothing runs these for you, so run them,
and hand the diff to the `security-reviewer` agent.

## Settings as files

`scripts/release-settings.sh` applies what a workflow file cannot carry
(`--dry-run` prints what it would change). It finds a ruleset by its
`name`, and a second run changes nothing that is right already. It changes
GitHub settings as an admin: a Claude Code session never runs it unasked
(`.claude/settings.json` asks first).

| file in `.github/rulesets/` | name | holds | who may bypass |
|---|---|---|---|
| `main.json` | `main` | the default branch: no deletion, no force push, signed commits, changes through a pull request (no approval asked, merge or squash) | the admin role, in a pull request only |
| `tags.json` | `release tags` | nobody creates a `v*` tag | the admin role |
| `tags-locked.json` | `release tags locked` | a `v*` tag is never updated or deleted, and its commits are signed | nobody |

- No ruleset names a required status check: there is no CI to report one.
- A bypass covers every rule of its ruleset. So what nobody may skip sits
  in `tags-locked.json`: never move a rule into a ruleset that has a
  bypass, and never add a bypass actor or drop a rule without asking.
- A ruleset's signature rule looks at commits, never at the tag itself.
  The tag's own signature is checked by `release.yml`'s `verify tag` job.
- The script also sets the `release` environment (whoever runs it as
  required reviewer, no admin bypass, deployments from `v*` tags alone) and
  turns immutable releases on. `verify tag` reads the environment back on
  every run and stops without it.
- A file says what a setting should be, not what it is today. Never write
  that a GitHub setting is on (secret scanning, push protection, private
  vulnerability reporting) on the strength of a file.
