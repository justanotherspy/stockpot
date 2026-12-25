//! The slice of GitHub the monitor needs, behind a trait so a whole polling
//! round is testable with a fake and no network.

use color_eyre::Result;
use jiff::Timestamp;
use shuck_core::model::{OtherCheck, Pr};
use shuck_gh::gh::{Client, file_not_found, is_no_open_pr};
pub use shuck_gh::gh::{Jobs, PrReview as Review, PrReviewComment as ReviewComment};

/// What a poll round asks of GitHub.
pub trait GitHub: Send + Sync {
    /// The pull request's head and lifecycle.
    fn get_pr(&self, owner: &str, repo: &str, number: u64) -> Result<Pr>;
    /// The open pull request for a branch, or `None` when it has none.
    fn find_open_pr(
        &self,
        owner: &str,
        repo: &str,
        head_owner: &str,
        branch: &str,
    ) -> Result<Option<u64>>;
    /// The failed, cancelled and running Actions jobs on a commit.
    fn list_jobs(&self, owner: &str, repo: &str, sha: &str) -> Result<Jobs>;
    /// The non-Actions checks that completed red.
    fn other_checks(&self, owner: &str, repo: &str, sha: &str) -> Result<Vec<OtherCheck>>;
    /// One job's raw log.
    fn job_log(&self, owner: &str, repo: &str, job_id: u64) -> Result<String>;
    /// A cheap value that changes when anything about the reviews does.
    fn reviews_fingerprint(&self, owner: &str, repo: &str, number: u64) -> Result<String>;
    /// Reviews submitted strictly after `since`.
    fn pr_reviews_since(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        since: Option<Timestamp>,
    ) -> Result<Vec<Review>>;
    /// Inline comments left strictly after `since`.
    fn pr_review_comments_since(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        since: Option<Timestamp>,
    ) -> Result<Vec<ReviewComment>>;
    /// A comment thread, by its root comment.
    fn pr_comment_thread(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        root: u64,
    ) -> Result<Vec<ReviewComment>>;
    /// A file at a commit, or `None` when it is not there.
    fn file_content(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
        at: &str,
    ) -> Result<Option<Vec<u8>>>;
    /// The token's remaining REST quota and its limit.
    fn rate_remaining(&self) -> Result<(u64, u64)>;
}

impl GitHub for Client {
    fn get_pr(&self, owner: &str, repo: &str, number: u64) -> Result<Pr> {
        Self::get_pr(self, owner, repo, number)
    }
    fn find_open_pr(
        &self,
        owner: &str,
        repo: &str,
        head_owner: &str,
        branch: &str,
    ) -> Result<Option<u64>> {
        match Self::find_open_pr(self, owner, repo, head_owner, branch) {
            Ok(number) => Ok(Some(number)),
            Err(err) if is_no_open_pr(&err) => Ok(None),
            Err(err) => Err(err),
        }
    }
    fn list_jobs(&self, owner: &str, repo: &str, sha: &str) -> Result<Jobs> {
        Self::list_jobs(self, owner, repo, sha)
    }
    fn other_checks(&self, owner: &str, repo: &str, sha: &str) -> Result<Vec<OtherCheck>> {
        Self::other_checks(self, owner, repo, sha)
    }
    fn job_log(&self, owner: &str, repo: &str, job_id: u64) -> Result<String> {
        Self::job_log(self, owner, repo, job_id)
    }
    fn reviews_fingerprint(&self, owner: &str, repo: &str, number: u64) -> Result<String> {
        Self::reviews_fingerprint(self, owner, repo, number)
    }
    fn pr_reviews_since(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        since: Option<Timestamp>,
    ) -> Result<Vec<Review>> {
        Self::pr_reviews_since(self, owner, repo, number, since)
    }
    fn pr_review_comments_since(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        since: Option<Timestamp>,
    ) -> Result<Vec<ReviewComment>> {
        Self::pr_review_comments_since(self, owner, repo, number, since)
    }
    fn pr_comment_thread(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        root: u64,
    ) -> Result<Vec<ReviewComment>> {
        Self::pr_comment_thread(self, owner, repo, number, root)
    }
    fn file_content(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
        at: &str,
    ) -> Result<Option<Vec<u8>>> {
        match Self::file_content(self, owner, repo, path, at) {
            Ok(content) => Ok(Some(content)),
            Err(err) if file_not_found(&err) => Ok(None),
            Err(err) => Err(err),
        }
    }
    fn rate_remaining(&self) -> Result<(u64, u64)> {
        Self::rate_remaining(self)
    }
}
