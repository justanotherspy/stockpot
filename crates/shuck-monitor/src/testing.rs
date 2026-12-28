//! Fixtures shared by this crate's unit tests: checkouts on disk, a fake GitHub.

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

use color_eyre::{Result, eyre::eyre};
use jiff::Timestamp;
use shuck_core::model::{JobResult, OtherCheck, Pr, RunningJob};

use crate::github::{GitHub, Jobs, Others, Review, ReviewComment};

/// Writes a file, creating its directories.
pub(crate) fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Lays out a minimal checkout of `owner/repo` on `branch`.
pub(crate) fn checkout(dir: &Path, owner: &str, repo: &str, branch: &str) {
    write(&dir.join(".git/HEAD"), &format!("ref: refs/heads/{branch}\n"));
    write(
        &dir.join(".git/config"),
        &format!("[remote \"origin\"]\n\turl = https://github.com/{owner}/{repo}.git\n"),
    );
}

/// The canned answers a [`Fake`] gives. A `None` error field means success.
#[derive(Default, Clone)]
pub(crate) struct Canned {
    pub pr: Pr,
    pub pr_err: Option<String>,
    pub open_pr: Option<u64>,
    pub open_pr_err: Option<String>,
    pub failed: Vec<JobResult>,
    pub cancelled: Vec<JobResult>,
    pub running: Vec<RunningJob>,
    pub passed: usize,
    pub broken: Vec<OtherCheck>,
    pub jobs_err: Option<String>,
    pub other: Vec<OtherCheck>,
    pub pending: Vec<String>,
    pub unverified: Vec<String>,
    pub other_err: Option<String>,
    pub job_log: String,
    pub job_log_err: Option<String>,
    pub fingerprint: String,
    pub fingerprint_err: Option<String>,
    pub reviews: Vec<Review>,
    pub reviews_err: Option<String>,
    pub comments: Vec<ReviewComment>,
    pub comments_err: Option<String>,
    pub thread: Vec<ReviewComment>,
    pub file: Option<String>,
    pub rate_remaining: u64,
    pub counts: BTreeMap<&'static str, usize>,
}

/// Stands in for GitHub so a whole round runs without a network, and counts the
/// calls so the tests can hold the poller to its cost discipline.
#[derive(Clone)]
pub(crate) struct Fake(pub Arc<Mutex<Canned>>);

impl Fake {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(Canned { rate_remaining: 4000, ..Canned::default() })))
    }

    /// Changes the canned answers.
    pub(crate) fn set(&self, change: impl FnOnce(&mut Canned)) {
        change(&mut self.0.lock().unwrap());
    }

    pub(crate) fn calls(&self, name: &str) -> usize {
        self.0.lock().unwrap().counts.get(name).copied().unwrap_or(0)
    }

    fn ask<T>(
        &self,
        name: &'static str,
        answer: impl FnOnce(&Canned) -> (T, Option<String>),
    ) -> Result<T> {
        let mut c = self.0.lock().unwrap();
        let count = c.counts.entry(name).or_default();
        *count = count.saturating_add(1);
        let answered = answer(&c);
        drop(c);
        match answered {
            (_, Some(err)) => Err(eyre!(err)),
            (value, None) => Ok(value),
        }
    }
}

impl GitHub for Fake {
    fn get_pr(&self, _: &str, _: &str, _: u64) -> Result<Pr> {
        self.ask("get_pr", |c| (c.pr.clone(), c.pr_err.clone()))
    }
    fn find_open_pr(&self, _: &str, _: &str, _: &str, _: &str) -> Result<Option<u64>> {
        self.ask("find_open_pr", |c| (c.open_pr, c.open_pr_err.clone()))
    }
    fn list_jobs(&self, _: &str, _: &str, _: &str) -> Result<Jobs> {
        self.ask("list_jobs", |c| {
            let jobs = Jobs {
                failed: c.failed.clone(),
                cancelled: c.cancelled.clone(),
                running: c.running.clone(),
                passed: c.passed,
                broken: c.broken.clone(),
                unverified: c.unverified.clone(),
            };
            (jobs, c.jobs_err.clone())
        })
    }
    fn other_checks(&self, _: &str, _: &str, _: &str) -> Result<Others> {
        self.ask("other_checks", |c| {
            let others = Others { failed: c.other.clone(), pending: c.pending.clone(), passed: 0 };
            (others, c.other_err.clone())
        })
    }
    fn job_log(&self, _: &str, _: &str, _: u64) -> Result<String> {
        self.ask("job_log", |c| (c.job_log.clone(), c.job_log_err.clone()))
    }
    fn reviews_fingerprint(&self, _: &str, _: &str, _: u64) -> Result<String> {
        self.ask("reviews_fingerprint", |c| (c.fingerprint.clone(), c.fingerprint_err.clone()))
    }
    fn pr_reviews_since(
        &self,
        _: &str,
        _: &str,
        _: u64,
        since: Option<Timestamp>,
    ) -> Result<Vec<Review>> {
        self.ask("pr_reviews_since", |c| {
            let new = c.reviews.iter().filter(|r| r.submitted_at > since).cloned().collect();
            (new, c.reviews_err.clone())
        })
    }
    // GitHub's `since` is strictly after here too; a kinder fake would hide the
    // watermark's same-second gap from every test.
    fn pr_review_comments_since(
        &self,
        _: &str,
        _: &str,
        _: u64,
        since: Option<Timestamp>,
    ) -> Result<Vec<ReviewComment>> {
        self.ask("pr_review_comments_since", |c| {
            let new = c.comments.iter().filter(|r| r.created_at > since).cloned().collect();
            (new, c.comments_err.clone())
        })
    }
    fn pr_comment_thread(&self, _: &str, _: &str, _: u64, _: u64) -> Result<Vec<ReviewComment>> {
        self.ask("pr_comment_thread", |c| (c.thread.clone(), None))
    }
    fn file_content(&self, _: &str, _: &str, _: &str, _: &str) -> Result<Option<Vec<u8>>> {
        self.ask("file_content", |c| (c.file.clone().map(String::into_bytes), None))
    }
    fn rate_remaining(&self) -> Result<(u64, u64)> {
        self.ask("rate_remaining", |c| ((c.rate_remaining, 5000), None))
    }
}
