//! Renders a [`model::Report`] as JSON with a stable, versioned schema. The
//! view types are separate from [`model`] on purpose, so a refactor or a
//! cache-only field cannot change what programs depend on.

use std::io;

use serde::Serialize;

use crate::{
    golang::{encode_json, rfc3339},
    model::{self, is_zero},
};

/// Bumped only on a breaking change; new fields keep it.
pub const SCHEMA_VERSION: u32 = 1;

/// The top-level value `--json` prints. `run` is present, and `pr` left at
/// zero values, for run and job URLs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Document {
    pub schema_version: u32,
    pub pr: Pr,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    pub summary: Summary,
    pub failed_jobs: Vec<Job>,
    /// The same shape: `failed_steps` holds the interrupted step.
    pub cancelled_jobs: Vec<Job>,
    pub other_checks: Vec<OtherCheck>,
    pub running_jobs: Vec<RunningJob>,
    /// Only for run and job targets.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<Artifact>,
    pub reviews: Vec<Review>,
    /// Checks of other apps that have not finished.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending_checks: Vec<String>,
    /// Runs that ended without running a job.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unverified: Vec<String>,
    /// Why `reviews` is empty when they could not be read.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reviews_error: String,
}

/// A workflow run or single job target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Run {
    pub owner: String,
    pub repo: String,
    pub run_id: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub job_id: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub attempt: u64,
    pub title: String,
    pub head_sha: String,
    pub head_branch: String,
    pub workflow_name: String,
}

/// The inspected pull request and its head commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Pr {
    pub owner: String,
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub head_sha: String,
    pub head_branch: String,
}

/// Counts, so a consumer can branch without walking every list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Summary {
    pub failed: usize,
    pub cancelled: usize,
    pub running: usize,
    pub other_failed: usize,
    pub reviews: usize,
    /// How many checks succeeded.
    pub passed: usize,
    /// `failing`, `running`, `passing` or `unknown`; left out when only the
    /// reviews were asked for.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub verdict: &'static str,
}

/// A failed or cancelled job and its failing or interrupted steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Job {
    pub id: u64,
    pub run_id: u64,
    pub name: String,
    pub conclusion: String,
    pub workflow_name: String,
    pub workflow_path: String,
    pub failed_steps: Vec<FailedStep>,
    pub annotations: Vec<Annotation>,
}

/// One failing step. `class` is left out when it could not be classified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct FailedStep {
    pub number: u64,
    pub name: String,
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub class: String,
    pub command: String,
    pub excerpt: String,
}

/// A file and line message from a problem matcher.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Annotation {
    pub path: String,
    pub start_line: u64,
    pub end_line: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub start_column: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub end_column: u64,
    pub level: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub message: String,
}

/// A file bundle the run uploaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Artifact {
    pub id: u64,
    pub run_id: u64,
    pub name: String,
    pub size_bytes: u64,
    pub expired: bool,
    pub created_at: String,
    pub expires_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
}

/// A failing check that is not an Actions job, so it has no logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct OtherCheck {
    pub name: String,
    pub conclusion: String,
    pub url: String,
}

/// A job that has not finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct RunningJob {
    pub name: String,
    pub status: String,
    pub workflow_name: String,
}

/// A submitted review with its inline threads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Review {
    pub author: String,
    pub author_type: String,
    pub state: String,
    pub body: String,
    pub submitted_at: String,
    pub threads: Vec<ReviewThread>,
}

/// A conversation on a line of code; collapsed when resolved or outdated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct ReviewThread {
    pub path: String,
    pub line: u64,
    pub resolved: bool,
    pub outdated: bool,
    pub collapsed: bool,
    pub collapse_reason: String,
    pub total_comments: usize,
    pub hidden_comments: usize,
    pub comments: Vec<ReviewComment>,
}

/// One comment within a thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct ReviewComment {
    pub author: String,
    pub author_type: String,
    pub body: String,
}

/// Writes `r` as an indented JSON document with a trailing newline.
///
/// # Errors
/// When the writer fails.
pub fn encode(w: &mut dyn io::Write, r: &model::Report) -> io::Result<()> {
    encode_json(w, &new_document(r))
}

/// Projects a report onto the stable JSON view.
#[must_use]
pub fn new_document(r: &model::Report) -> Document {
    Document {
        schema_version: SCHEMA_VERSION,
        pr: Pr {
            owner: r.pr.owner.clone(),
            repo: r.pr.repo.clone(),
            number: r.pr.number,
            title: r.pr.title.clone(),
            head_sha: r.pr.head_sha.clone(),
            head_branch: r.pr.head_branch.clone(),
        },
        run: r.run.as_ref().map(|run| Run {
            owner: run.owner.clone(),
            repo: run.repo.clone(),
            run_id: run.run_id,
            job_id: run.job_id,
            attempt: run.attempt,
            title: run.title.clone(),
            head_sha: run.head_sha.clone(),
            head_branch: run.head_branch.clone(),
            workflow_name: run.workflow_name.clone(),
        }),
        summary: Summary {
            failed: r.failed_jobs.len(),
            cancelled: r.cancelled_jobs.len(),
            running: r.running_jobs.len(),
            other_failed: r.other_checks.len(),
            reviews: r.reviews.len(),
            passed: r.passed,
            verdict: if r.reviews_only { "" } else { r.verdict() },
        },
        pending_checks: r.pending.clone(),
        unverified: r.unverified.clone(),
        reviews_error: r.reviews_error.clone(),
        failed_jobs: r.failed_jobs.iter().map(new_job).collect(),
        cancelled_jobs: r.cancelled_jobs.iter().map(new_job).collect(),
        other_checks: r
            .other_checks
            .iter()
            .map(|c| OtherCheck {
                name: c.name.clone(),
                conclusion: c.conclusion.clone(),
                url: c.url.clone(),
            })
            .collect(),
        running_jobs: r
            .running_jobs
            .iter()
            .map(|j| RunningJob {
                name: j.name.clone(),
                status: j.status.clone(),
                workflow_name: j.workflow_name.clone(),
            })
            .collect(),
        artifacts: r
            .artifacts
            .iter()
            .map(|a| Artifact {
                id: a.id,
                run_id: a.run_id,
                name: a.name.clone(),
                size_bytes: a.size_bytes,
                expired: a.expired,
                created_at: rfc3339(a.created_at),
                expires_at: rfc3339(a.expires_at),
                path: a.path.clone(),
            })
            .collect(),
        reviews: r.reviews.iter().map(new_review).collect(),
    }
}

fn new_review(r: &model::Review) -> Review {
    Review {
        author: r.author.clone(),
        author_type: r.author_type.as_str().to_owned(),
        state: r.state.clone(),
        body: r.body.clone(),
        submitted_at: rfc3339(r.submitted_at),
        threads: r
            .threads
            .iter()
            .map(|t| ReviewThread {
                path: t.path.clone(),
                line: t.line,
                resolved: t.resolved,
                outdated: t.outdated,
                collapsed: t.collapsed,
                collapse_reason: t.collapse_reason.clone(),
                total_comments: t.total_comments,
                hidden_comments: t.hidden_comments,
                comments: t
                    .comments
                    .iter()
                    .map(|c| ReviewComment {
                        author: c.author.clone(),
                        author_type: c.author_type.as_str().to_owned(),
                        body: c.body.clone(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn new_job(j: &model::JobResult) -> Job {
    Job {
        id: j.id,
        run_id: j.run_id,
        name: j.name.clone(),
        conclusion: j.conclusion.clone(),
        workflow_name: j.workflow_name.clone(),
        workflow_path: j.workflow_path.clone(),
        failed_steps: j
            .failed_steps
            .iter()
            .map(|s| FailedStep {
                number: s.number,
                name: s.name.clone(),
                kind: s.kind.as_str().to_owned(),
                class: s.class.as_str().to_owned(),
                command: s.command.clone(),
                excerpt: s.excerpt.clone(),
            })
            .collect(),
        annotations: j
            .annotations
            .iter()
            .map(|a| Annotation {
                path: a.path.clone(),
                start_line: a.start_line,
                end_line: a.end_line,
                start_column: a.start_column,
                end_column: a.end_column,
                level: a.level.clone(),
                title: a.title.clone(),
                message: a.message.clone(),
            })
            .collect(),
    }
}
