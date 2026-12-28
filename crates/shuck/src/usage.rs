//! The help texts, as the Go tool prints them, less what stockpot does not carry.

/// Help for bare `shuck` and `shuck all`.
pub(crate) const USAGE: &str = r#"shuck — be told what is wrong with the branch you are on, and show it.

"shuck monitor" follows this working tree in the background and hands over CI
failures, review comments, and stale action pins as they happen. The report
commands answer the same question on demand: by default (and via "shuck all")
shuck reports a PR's failing CI, its reviews, and the repo's security alerts
together. Use a subcommand to focus on one.

Usage:
  shuck monitor               follow this working tree in the background and stream what changes
  shuck [target]              CI + reviews + security for a PR (same as "shuck all")
  shuck <owner>/<repo> <pr>   an explicit PR ("shuck <pr-url>", "shuck <pr>", or "shuck" for the current branch)
  shuck <run-url> | <job-url> a single GitHub Actions run / job (CI only; a run URL may name an /attempts/<n>)
  shuck <pr-checks-url>       a PR "Checks" tab link (.../checks?check_run_id=…) → just that check's job
  shuck --watch [target]      poll until every check finishes, then print the report

Subcommands (single-letter shorthands in parentheses):
  shuck monitor (m) [watch|events|status|…]  the background monitor: CI, reviews, and pin drift as they happen
  shuck logs (l) [target] [--run <id|url>]   failing CI step logs for a PR or a single run
  shuck reviews (r) [target]                 a PR's reviews and review-comment threads
  shuck all [target]                         CI + reviews + security (the default)
  shuck security (s) [owner/repo | url]      a repo's security alerts (code scanning, secrets, Dependabot)
  shuck pins (p) [dir]                       find workflow actions that are unpinned or whose SHA pin is stale
  shuck action (a) <owner>/<action>[@<version>]  resolve one Action to its latest tag + SHA for pinning
  shuck version               print the installed version

Auth:
  Set GITHUB_TOKEN (or GH_TOKEN), or pass --token. Failing both, shuck asks the
  gh CLI for the token it is logged in with.

Exit codes:
  0 a report was produced (even one showing failures); 2 an operational error.
  --exit-code gates on the CI verdict alone: a repo's security alerts are
  reported but never flip the exit code (use "shuck security --exit-code").

Flags:
"#;

/// Help for `shuck logs`.
pub(crate) const LOGS: &str = r"shuck logs (alias: l) — show the exact failing CI step logs for a PR or a single run.

Usage:
  shuck logs [target]         inspect a PR's failing CI (target forms below)
  shuck logs --run <id|url>   inspect a single GitHub Actions run

Target forms (when --run is not given):
  shuck logs <owner>/<repo> <pr>
  shuck logs <pr-url> | <run-url> | <job-url>
  shuck logs <pr>             owner/repo from the local repo
  shuck logs                  the open PR for the current branch

--run accepts a run ID (repo inferred from the local repo, or pass owner/repo)
or a github.com/.../actions/runs/<id> URL.

Flags:
";

/// Help for `shuck reviews`.
pub(crate) const REVIEWS: &str = r#"shuck reviews (alias: r) — summarize a PR's reviews and review-comment threads.

Usage:
  shuck reviews <owner>/<repo> <pr>
  shuck reviews <pr-url>
  shuck reviews <pr>          owner/repo from the local repo
  shuck reviews               the open PR for the current branch

Exit codes:
  0 a report was produced; 2 an operational error. --exit-code is accepted here
  (it is one of the shared report flags) but has nothing to gate on: reviews
  carry no pass/fail verdict, and this command fetches only the review half, so
  it never reaches 1. To gate on a verdict use "shuck logs --exit-code" or
  "shuck --exit-code" (failing CI checks), "shuck security --exit-code" (open
  alerts), or "shuck pins --exit-code" (unpinned or stale actions).

Flags:
"#;

/// Help for `shuck pins`.
pub(crate) const PINS: &str = r##"shuck pins — find the GitHub Actions in your workflows that are not SHA-pinned, or whose pin has gone stale.

A workflow that says "uses: actions/checkout@v4" runs whatever commit that tag
points at today. Pinning to a SHA fixes that, but a pin left alone drifts
behind the releases it was taken from — so both halves matter, and shuck
reports both: references that are still on a mutable tag, and pins whose
"# v4.2.2" comment names a release that has since been superseded.

Every finding comes with the line to paste.

Usage:
  shuck pins [dir]      audit a checkout's .github/workflows (default: the current directory)

Auth is optional for public actions: set GITHUB_TOKEN/GH_TOKEN or pass --token
to lift the unauthenticated rate limit. Tag lists are cached under ~/.cache/stockpot/shuck
for an hour.

Flags:
"##;

/// Help for `shuck action`.
pub(crate) const ACTION: &str = r#"shuck action — resolve a GitHub Action to its latest tag and commit SHA, for SHA-pinning.

Usage:
  shuck action <owner>/<action>            latest stable release
  shuck action <owner>/<action>@<version>  latest release matching a version (e.g. @v3 or @3.1)
  shuck action <owner>/<action> <version>  same, with the version as a separate argument

It prints the resolved tag, the commit SHA, and a pin line ready to drop after
"uses:":
  owner/action@<sha> # <tag>

Auth is optional for public repos: set GITHUB_TOKEN/GH_TOKEN or pass --token to
lift the unauthenticated rate limit. Tags are cached under ~/.cache/stockpot/shuck for an hour,
re-validated against the repo's default-branch commit.

Flags:
"#;

/// Help for `shuck security`.
pub(crate) const SECURITY: &str = r"shuck security — summarize a repository's GitHub security alerts.

Usage:
  shuck security                 the repo of the local working directory
  shuck security <owner>/<repo>  an explicit repository
  shuck security <url>           a github.com/<owner>/<repo>[/...] URL

It lists code scanning, secret scanning, and Dependabot alerts (npm malware
advisories surface as Dependabot alerts) with severity, file:line, the vulnerable
package -> fix version, and CVE/GHSA IDs. Raw secret values are never shown.

A source that is not enabled, or not visible to the token, is reported and
skipped rather than failing the command. Results are cached under ~/.cache/stockpot/shuck for
an hour; --refresh re-fetches.

Auth: set GITHUB_TOKEN (or GH_TOKEN), or pass --token. Security data on private
repos needs a token with the security_events (or repo) scope.

Flags:
";
