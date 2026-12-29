//! What skim knows about a repository, as plain values that serialise to
//! JSON. Nothing here reads anything: `load` fills these in, the pure
//! modules (`ready`, `renovate`, `posture`) decide, `show` prints.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use shuck_core::model::SecuritySource;
use shuck_gh::write::Request;

/// Something skim asked GitHub for and did not get. It is shown, never
/// swallowed: a source that could not be read is not a clean one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unread {
    /// What was asked for, in a few words.
    pub what: String,
    /// The HTTP status, or 0 when there was no answer at all.
    pub status: u16,
    /// What GitHub said, or what went wrong.
    pub why: String,
}

impl Unread {
    /// "could not read the branch rules (403: Upgrade to GitHub Pro)".
    #[must_use]
    pub fn line(&self) -> String {
        format!("could not read {} ({})", self.what, self.reason())
    }

    /// "403: Upgrade to GitHub Pro", or the reason alone without a status.
    #[must_use]
    pub fn reason(&self) -> String {
        if self.status == 0 { self.why.clone() } else { format!("{}: {}", self.status, self.why) }
    }
}

/// Where the checks of a commit stand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiState {
    /// Every check finished and none failed.
    Passing,
    /// At least one check failed.
    Failing,
    /// Nothing failed, something still runs.
    Pending,
    /// The commit has no checks.
    None,
    /// The checks could not be read.
    #[default]
    Unknown,
}

impl CiState {
    /// The word for it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Passing => "passing",
            Self::Failing => "failing",
            Self::Pending => "pending",
            Self::None => "none",
            Self::Unknown => "unknown",
        }
    }
}

/// The checks of one commit, counted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ci {
    /// The commit.
    pub sha: String,
    /// Where it stands.
    pub state: CiState,
    /// Checks that passed (skipped and neutral ones count as passed).
    pub passed: usize,
    /// Checks that failed.
    pub failed: usize,
    /// Checks still running or waiting.
    pub pending: usize,
    /// The names of the failed ones.
    pub failing: Vec<String>,
}

/// What kind of update a Renovate pull request is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A fix for a known vulnerability.
    Security,
    /// A new major version.
    Major,
    /// A new minor version.
    Minor,
    /// A new patch version.
    Patch,
    /// A new digest of the same version (an action's commit, an image).
    Digest,
    /// A version range turned into an exact pin.
    Pin,
    /// The lock file regenerated.
    Lockfile,
    /// Anything else Renovate opens: its onboarding, a replacement, a
    /// change skim could not size.
    #[default]
    Other,
}

impl Kind {
    /// Every kind, in the order they are listed.
    pub const ALL: [Self; 8] = [
        Self::Security,
        Self::Major,
        Self::Minor,
        Self::Patch,
        Self::Digest,
        Self::Pin,
        Self::Lockfile,
        Self::Other,
    ];

    /// The word for it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Security => "security",
            Self::Major => "major",
            Self::Minor => "minor",
            Self::Patch => "patch",
            Self::Digest => "digest",
            Self::Pin => "pin",
            Self::Lockfile => "lockfile",
            Self::Other => "other",
        }
    }
}

/// What makes a pull request one of Renovate's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    /// The kind of update.
    pub kind: Kind,
    /// Whether a version in it crosses a major, whatever the kind says. A
    /// security fix can be a major update too.
    pub major: bool,
    /// The change in a few words: "1.26.0 to 1.30.0", "3 packages".
    pub change: String,
}

/// Whether a pull request can be merged now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Readiness {
    /// GitHub says it can merge and every check passed.
    Ready,
    /// A check has not finished.
    ChecksPending,
    /// A check failed.
    ChecksFailed,
    /// The branch must be brought up to date with its base first.
    Behind,
    /// It conflicts with its base.
    Conflict,
    /// A branch rule stands in the way (a review, a signature).
    Blocked,
    /// It is a draft.
    Draft,
    /// A hold rule of skim's, or Renovate itself, holds it back.
    Held,
    /// It could not be worked out.
    #[default]
    Unknown,
}

impl Readiness {
    /// The word for it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::ChecksPending => "checks_pending",
            Self::ChecksFailed => "checks_failed",
            Self::Behind => "behind",
            Self::Conflict => "conflict",
            Self::Blocked => "blocked",
            Self::Draft => "draft",
            Self::Held => "held",
            Self::Unknown => "unknown",
        }
    }
}

/// A pull request's readiness, with the reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    /// The verdict.
    pub state: Readiness,
    /// Why, in one sentence.
    pub why: String,
    /// Checks that failed; a required one ends in " (required)".
    pub failing: Vec<String>,
    /// Checks not finished, and required ones that never started.
    pub pending: Vec<String>,
}

impl Ready {
    /// Whether it can be merged now.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.state == Readiness::Ready
    }
}

/// One open pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullSummary {
    /// Its number.
    pub number: u64,
    /// Its title, as GitHub has it (not yet made safe to print).
    pub title: String,
    /// Who opened it.
    pub author: String,
    /// Its labels.
    pub labels: Vec<String>,
    /// Whether it is a draft.
    pub draft: bool,
    /// The branch it comes from.
    pub head_ref: String,
    /// The commit at the tip of that branch.
    pub head_sha: String,
    /// The branch it goes into.
    pub base_ref: String,
    /// The method auto-merge is armed with, or empty.
    pub auto_merge: String,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
    /// Its page.
    pub url: String,
    /// Lines added.
    pub additions: u64,
    /// Lines removed.
    pub deletions: u64,
    /// Files changed.
    pub changed_files: u64,
    /// Checks on the head that passed.
    pub checks_passed: usize,
    /// Whether it can be merged now.
    pub readiness: Ready,
    /// Set when it is one of Renovate's.
    pub update: Option<Update>,
}

/// Whether Renovate looks after a repository, and how.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Renovate {
    /// The config file found, or empty.
    pub config: String,
    /// The presets it extends.
    pub extends: Vec<String>,
    /// The open pull request that would set Renovate up, or 0.
    pub onboarding: u64,
    /// The open dependency dashboard issue, or 0.
    pub dashboard: u64,
    /// Whether the search for the dashboard and onboarding could be made.
    pub issues_read: bool,
    /// What looks off, one sentence each.
    pub findings: Vec<String>,
}

impl Renovate {
    /// Whether a config file was found.
    #[must_use]
    pub const fn configured(&self) -> bool {
        !self.config.is_empty()
    }
}

/// Open security alerts, counted, and how each source answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alerts {
    /// Critical ones.
    pub critical: usize,
    /// High ones.
    pub high: usize,
    /// Medium ones.
    pub medium: usize,
    /// Low ones, and code scanning's warnings and notes.
    pub low: usize,
    /// Leaked secrets. They have no severity and count as urgent.
    pub secrets: usize,
    /// Dependabot alerts.
    pub dependabot: usize,
    /// Code scanning alerts.
    pub code_scanning: usize,
    /// How the Dependabot source answered.
    pub dependabot_source: SecuritySource,
    /// How the code scanning source answered.
    pub code_scanning_source: SecuritySource,
    /// How the secret scanning source answered.
    pub secret_scanning_source: SecuritySource,
    /// Whether the alerts were asked for at all.
    pub asked: bool,
}

impl Alerts {
    /// All open alerts.
    #[must_use]
    pub const fn total(&self) -> usize {
        self.dependabot.saturating_add(self.code_scanning).saturating_add(self.secrets)
    }

    /// The ones that should not wait: critical, high and leaked secrets.
    #[must_use]
    pub const fn urgent(&self) -> usize {
        self.critical.saturating_add(self.high).saturating_add(self.secrets)
    }
}

/// How a posture check came out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// As it should be.
    Pass,
    /// Worth a look.
    Warn,
    /// Not as it should be.
    Fail,
    /// It could not be read; the check says why.
    #[default]
    Unknown,
    /// It does not apply to this repository (its plan, its visibility).
    NotApplicable,
}

impl Verdict {
    /// The word for it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
            Self::Unknown => "unknown",
            Self::NotApplicable => "n/a",
        }
    }
}

/// The change that would make a posture check pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fix {
    /// What it does: "turn on secret scanning".
    pub title: String,
    /// The one request it sends.
    pub request: Request,
    /// What could go wrong, in one sentence.
    pub risk: String,
    /// Whether it can be undone.
    pub reversible: bool,
    /// How to undo it, or why it cannot be.
    pub undo: String,
}

/// One posture check of a repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// A stable name: `secret-scanning`.
    pub id: String,
    /// What it checks.
    pub title: String,
    /// How it came out.
    pub verdict: Verdict,
    /// What was read: the value found, or why it could not be read.
    pub read: String,
    /// Why it matters, in one sentence.
    pub why: String,
    /// The change that would make it pass, when skim can send one.
    pub fix: Option<Fix>,
}

/// One repository, as far as it was asked about.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    /// Its owner.
    pub owner: String,
    /// Its name.
    pub name: String,
    /// Whether it is private.
    pub private: bool,
    /// Whether it is a fork.
    pub fork: bool,
    /// Whether the token may administer it. Most settings need that.
    pub admin: bool,
    /// The default branch.
    pub default_branch: String,
    /// When it was last pushed to.
    pub pushed_at: Option<Timestamp>,
    /// The merge methods the repository and its branch rules both allow, in
    /// the order skim prefers them. Empty when unknown.
    pub merge_methods: Vec<String>,
    /// The checks of the default branch's tip.
    pub ci: Ci,
    /// Whether Renovate looks after it.
    pub renovate: Renovate,
    /// Renovate's open pull requests.
    pub updates: Vec<PullSummary>,
    /// The other open pull requests.
    pub pulls: Vec<PullSummary>,
    /// Open security alerts.
    pub alerts: Alerts,
    /// The posture checks; empty when not asked for.
    pub posture: Vec<Check>,
    /// What could not be read.
    pub unread: Vec<Unread>,
}

impl Repo {
    /// `owner/name`.
    #[must_use]
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// How many posture checks came out as `verdict`.
    #[must_use]
    pub fn count(&self, verdict: Verdict) -> usize {
        self.posture.iter().filter(|c| c.verdict == verdict).count()
    }

    /// The updates that can be merged now.
    #[must_use]
    pub fn ready_updates(&self) -> usize {
        self.updates.iter().filter(|u| u.readiness.is_ready()).count()
    }

    /// How much the repository needs its owner, higher first: failing
    /// checks on the default branch, then urgent alerts, then updates
    /// ready to merge, then failed posture checks.
    #[must_use]
    pub fn need(&self) -> (bool, usize, usize, usize) {
        (
            self.ci.state == CiState::Failing,
            self.alerts.urgent(),
            self.ready_updates(),
            self.count(Verdict::Fail),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_in_json_are_the_words_on_screen() {
        for kind in Kind::ALL {
            assert_eq!(serde_json::to_value(kind).unwrap(), kind.as_str());
        }
        assert_eq!(serde_json::to_value(Readiness::ChecksFailed).unwrap(), "checks_failed");
        assert_eq!(Readiness::ChecksFailed.as_str(), "checks_failed");
        assert_eq!(serde_json::to_value(CiState::Passing).unwrap(), CiState::Passing.as_str());
    }

    #[test]
    fn a_failing_default_branch_comes_before_everything() {
        let red = Repo { ci: Ci { state: CiState::Failing, ..Ci::default() }, ..Repo::default() };
        let alerts = Repo { alerts: Alerts { high: 3, ..Alerts::default() }, ..Repo::default() };
        assert!(red.need() > alerts.need());
        assert!(alerts.need() > Repo::default().need());
    }

    #[test]
    fn what_was_not_read_says_so_with_its_status() {
        let u = Unread { what: "the branch rules".into(), status: 403, why: "Upgrade".into() };
        assert_eq!(u.line(), "could not read the branch rules (403: Upgrade)");
        let u = Unread { what: "the checks".into(), status: 0, why: "timed out".into() };
        assert_eq!(u.line(), "could not read the checks (timed out)");
    }
}
