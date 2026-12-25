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
    pub completed_at: Option<Timestamp>,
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
    pub reviews: Vec<Review>,
    pub reviews_fingerprint: String,
    #[serde(skip)]
    pub reviews_only: bool,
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
        self.running_jobs.is_empty()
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
