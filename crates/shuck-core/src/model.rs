//! Shared domain types: the vocabulary every shuck crate speaks. A port of
//! the Go `internal/model` package; field names in JSON are the Go tags.
#![allow(missing_docs)]

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// A pull request's head and lifecycle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pr {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub head_sha: String,
    pub head_branch: String,
    #[serde(deserialize_with = "go_time")]
    pub updated_at: Option<Timestamp>,
    /// `open` or `closed`.
    pub state: String,
    pub draft: bool,
    pub merged: bool,
}

impl Pr {
    /// `merged`, `closed`, `draft`, `open`, or empty when unknown.
    #[must_use]
    pub fn lifecycle(&self) -> &'static str {
        match (self.merged, self.state.as_str(), self.draft) {
            (true, _, _) => "merged",
            (_, "closed", _) => "closed",
            (_, _, true) => "draft",
            (_, "open", _) => "open",
            _ => "",
        }
    }
}

/// Who wrote a review.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthorType {
    #[default]
    Human,
    Bot,
    Ai,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Review {
    pub author: String,
    pub author_type: AuthorType,
    /// `approved`, `changes_requested`, `commented` or `dismissed`.
    pub state: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(deserialize_with = "go_time")]
    pub submitted_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<ReviewThread>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewThread {
    pub path: String,
    pub line: u64,
    pub resolved: bool,
    pub outdated: bool,
    /// Resolved or outdated: shown as one line.
    pub collapsed: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub collapse_reason: String,
    pub total_comments: usize,
    pub hidden_comments: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewComment {
    pub author: String,
    pub author_type: AuthorType,
    pub body: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepOverview {
    pub number: u64,
    pub name: String,
    pub status: String,
    pub conclusion: String,
}

/// What a step ran.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StepKind {
    #[serde(rename = "action")]
    Action,
    #[serde(rename = "bash")]
    Bash,
    #[default]
    #[serde(rename = "")]
    Unknown,
}

/// A coarse class for a failure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailureClass {
    #[default]
    #[serde(rename = "")]
    Unknown,
    #[serde(rename = "lint")]
    Lint,
    #[serde(rename = "test")]
    Test,
    #[serde(rename = "build")]
    Build,
    #[serde(rename = "timeout")]
    Timeout,
    #[serde(rename = "oom")]
    Oom,
    #[serde(rename = "infra")]
    Infra,
}

impl AuthorType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Bot => "bot",
            Self::Ai => "ai",
        }
    }
}

impl StepKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Action => "action",
            Self::Bash => "bash",
            Self::Unknown => "",
        }
    }
}

impl FailureClass {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Lint => "lint",
            Self::Test => "test",
            Self::Build => "build",
            Self::Timeout => "timeout",
            Self::Oom => "oom",
            Self::Infra => "infra",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FailedStep {
    pub number: u64,
    pub name: String,
    pub command: String,
    pub kind: StepKind,
    pub class: FailureClass,
    pub excerpt: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Annotation {
    pub path: String,
    pub start_line: u64,
    pub end_line: u64,
    pub start_column: u64,
    pub end_column: u64,
    /// `notice`, `warning` or `failure`.
    pub level: String,
    pub title: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JobResult {
    pub id: u64,
    pub run_id: u64,
    pub name: String,
    pub status: String,
    pub conclusion: String,
    pub run_attempt: u64,
    pub workflow_name: String,
    pub workflow_path: String,
    pub steps: Vec<StepOverview>,
    pub failed_steps: Vec<FailedStep>,
    pub check_run_id: u64,
    pub annotations: Vec<Annotation>,
    /// Logs were drilled for this (id, attempt).
    pub inspected: bool,
    #[serde(deserialize_with = "go_time")]
    pub completed_at: Option<Timestamp>,
    #[serde(deserialize_with = "go_time")]
    pub run_started_at: Option<Timestamp>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActionTag {
    pub name: String,
    pub sha: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OtherCheck {
    pub name: String,
    pub conclusion: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunningJob {
    pub name: String,
    pub status: String,
    pub workflow_name: String,
    pub run_id: u64,
    pub run_attempt: u64,
    #[serde(deserialize_with = "go_time")]
    pub run_started_at: Option<Timestamp>,
}

/// A single Actions run or job, targeted by URL.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunInfo {
    pub owner: String,
    pub repo: String,
    pub run_id: u64,
    /// 0 when the whole run was targeted.
    pub job_id: u64,
    /// 0 when the latest attempt was used.
    pub attempt: u64,
    pub title: String,
    pub head_sha: String,
    pub head_branch: String,
    pub workflow_name: String,
}

/// A file bundle a workflow run uploaded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Artifact {
    pub id: u64,
    pub run_id: u64,
    pub name: String,
    pub size_bytes: u64,
    pub expired: bool,
    #[serde(deserialize_with = "go_time")]
    pub created_at: Option<Timestamp>,
    #[serde(deserialize_with = "go_time")]
    pub expires_at: Option<Timestamp>,
    /// Where it was extracted, only when a download was asked for.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
}

/// Everything one report command knows about a pull request or run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub pr: Pr,
    pub run: Option<RunInfo>,
    pub failed_jobs: Vec<JobResult>,
    pub cancelled_jobs: Vec<JobResult>,
    pub running_jobs: Vec<RunningJob>,
    pub other_checks: Vec<OtherCheck>,
    /// Listed only for run and job targets.
    pub artifacts: Vec<Artifact>,
    pub reviews: Vec<Review>,
    pub reviews_fingerprint: String,
    #[serde(skip)]
    pub reviews_only: bool,
    /// How many checks succeeded.
    pub passed: usize,
    /// Checks of other apps that have not finished, by name.
    pub pending: Vec<String>,
    /// Runs that ended without running a job, and why: `CI (cancelled)`.
    pub unverified: Vec<String>,
    /// The commit whose checks these are; empty when they were not read.
    pub checks_sha: String,
    /// The reviews were read, so an empty list means there are none.
    pub reviews_read: bool,
    /// Why the reviews are missing.
    pub reviews_error: String,
    /// What could not be done on the way and did not cost the report, in the
    /// order it happened: `could not fetch annotations: ...`. Words from
    /// GitHub may be in them. Never stored: whoever owns the screen shows
    /// them, and nothing below the command line prints them.
    #[serde(skip)]
    pub warnings: Vec<String>,
    #[serde(deserialize_with = "go_time")]
    pub checked_at: Option<Timestamp>,
}

impl Report {
    #[must_use]
    pub const fn has_failures(&self) -> bool {
        !self.failed_jobs.is_empty() || !self.other_checks.is_empty()
    }

    /// Nothing is still running.
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        self.running_jobs.is_empty() && self.pending.is_empty()
    }

    /// Not one check was found, which right after a push only means that they
    /// have not started.
    #[must_use]
    pub const fn has_no_checks(&self) -> bool {
        self.is_terminal()
            && !self.has_failures()
            && self.passed == 0
            && self.cancelled_jobs.is_empty()
            && self.unverified.is_empty()
    }

    /// `failing`, `running`, `passing` or `unknown`. It passes only when
    /// something did and nothing was cancelled or never ran.
    #[must_use]
    pub const fn verdict(&self) -> &'static str {
        if self.has_failures() {
            "failing"
        } else if !self.is_terminal() {
            "running"
        } else if self.passed > 0 && self.cancelled_jobs.is_empty() && self.unverified.is_empty() {
            "passing"
        } else {
            "unknown"
        }
    }
}

#[must_use]
pub fn is_failure_conclusion(conclusion: &str) -> bool {
    matches!(conclusion, "failure" | "timed_out" | "startup_failure" | "action_required")
}

#[must_use]
pub fn is_cancelled_conclusion(conclusion: &str) -> bool {
    conclusion == "cancelled"
}

#[must_use]
pub fn is_drillable_conclusion(conclusion: &str) -> bool {
    is_failure_conclusion(conclusion) || is_cancelled_conclusion(conclusion)
}

/// The normalized severity every security source is mapped onto, most severe
/// first.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum SecuritySeverity {
    Critical,
    High,
    Medium,
    Low,
    Warning,
    Note,
    #[default]
    #[serde(other)]
    Unknown,
}

impl SecuritySeverity {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Warning => "warning",
            Self::Note => "note",
            Self::Unknown => "unknown",
        }
    }
}

/// Orders severities for sorting: higher is more severe, unknown is last.
#[must_use]
pub const fn severity_rank(severity: SecuritySeverity) -> u8 {
    match severity {
        SecuritySeverity::Critical => 6,
        SecuritySeverity::High => 5,
        SecuritySeverity::Medium => 4,
        SecuritySeverity::Low => 3,
        SecuritySeverity::Warning => 2,
        SecuritySeverity::Note => 1,
        SecuritySeverity::Unknown => 0,
    }
}

/// How one security source answered: enabled and clean is not the same as not
/// enabled or not allowed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceStatus {
    Ok,
    Disabled,
    Forbidden,
    #[default]
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySource {
    pub status: SourceStatus,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CodeScanningAlert {
    pub number: u64,
    pub state: String,
    pub severity: SecuritySeverity,
    pub rule_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tool: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub start_line: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub end_line: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub html_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecretLocation {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub start_line: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub end_line: u64,
}

/// Deliberately has no field for the raw secret, so it cannot leak.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecretScanningAlert {
    pub number: u64,
    pub state: String,
    pub secret_type: String,
    #[serde(rename = "secret_type_display_name", skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resolution: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<SecretLocation>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub html_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DependabotAlert {
    pub number: u64,
    pub state: String,
    pub severity: SecuritySeverity,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ecosystem: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub package: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub manifest_path: String,
    #[serde(rename = "vulnerable_version_range", skip_serializing_if = "String::is_empty")]
    pub vulnerable_versions: String,
    #[serde(rename = "first_patched_version", skip_serializing_if = "String::is_empty")]
    pub fixed_version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ghsa_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cve_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub html_url: String,
}

/// One repository's alerts and how each source answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecurityReport {
    pub owner: String,
    pub repo: String,
    /// The state filter asked for (`open`, `all`, ...).
    pub state: String,
    pub code_scanning: SecuritySource,
    pub secret_scanning: SecuritySource,
    pub dependabot: SecuritySource,
    pub code_scanning_alerts: Vec<CodeScanningAlert>,
    pub secret_scanning_alerts: Vec<SecretScanningAlert>,
    pub dependabot_alerts: Vec<DependabotAlert>,
    #[serde(deserialize_with = "go_time")]
    pub checked_at: Option<Timestamp>,
}

impl SecurityReport {
    #[must_use]
    pub const fn total_alerts(&self) -> usize {
        self.code_scanning_alerts
            .len()
            .saturating_add(self.secret_scanning_alerts.len())
            .saturating_add(self.dependabot_alerts.len())
    }
}

/// Reads a time, taking Go's zero time (what the Go shuck wrote to its cache for
/// "unset") as none.
fn go_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Timestamp>, D::Error> {
    let at = Option::<Timestamp>::deserialize(d)?;
    Ok(at.filter(|t| t.as_second() != -62_135_596_800))
}

/// `omitempty` for a number.
// serde's `skip_serializing_if` hands the field over by reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
pub(crate) const fn is_zero(n: &u64) -> bool {
    *n == 0
}
