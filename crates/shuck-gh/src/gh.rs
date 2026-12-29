//! The GitHub REST client: the narrow set of calls shuck needs.
//!
//! Every call blocks. `SHUCK_API_URL` replaces `https://api.github.com`, which
//! the tests use to point the client at a local server.

use std::{
    fmt::{self, Write as _},
    time::Duration,
};

use color_eyre::eyre::{Report as EyreReport, Result, WrapErr as _, bail, eyre};
use jiff::Timestamp;
use serde_json::Value;
use shuck_core::model::{
    ActionTag, Annotation, Artifact, JobResult, OtherCheck, Pr, RunInfo, RunningJob, StepOverview,
    is_cancelled_conclusion, is_failure_conclusion,
};
use ureq::{
    Agent, Body,
    config::RedirectAuthHeaders,
    http::Response,
    tls::{RootCerts, TlsConfig},
};

use crate::target;

mod guard;
mod paging;

const API: &str = "https://api.github.com";
/// The most of one response body that is read: whole job logs can be large.
const MAX_BODY: u64 = 512 * 1024 * 1024;

/// A response GitHub answered with a status other than success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    /// HTTP method.
    pub method: &'static str,
    /// Request URL, without credentials.
    pub url: String,
    /// HTTP status.
    pub status: u16,
    /// GitHub's message.
    pub message: String,
    /// GitHub's `errors` array, rendered.
    pub errors: String,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { method, url, status, message, errors } = self;
        write!(f, "{method} {url}: {status} {message} [{errors}]")
    }
}

impl std::error::Error for ApiError {}

/// A branch has no open pull request: the normal state of a new branch, and
/// not a failed lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoOpenPr {
    /// The branch looked for.
    pub branch: String,
    /// `owner/repo`.
    pub slug: String,
}

impl fmt::Display for NoOpenPr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "no open pull request for this branch: {:?} in {}", self.branch, self.slug)
    }
}

impl std::error::Error for NoOpenPr {}

/// The HTTP status GitHub refused a call with, when it was GitHub that did.
#[must_use]
pub fn api_status(err: &EyreReport) -> Option<u16> {
    err.chain().find_map(|e| e.downcast_ref::<ApiError>()).map(|e| e.status)
}

/// GitHub's own words for a refusal, when it was GitHub that refused.
///
/// The same status means different things on different paths, and only the
/// message tells them apart ("Branch not protected" is not "no access").
#[must_use]
pub fn api_message(err: &EyreReport) -> Option<&str> {
    err.chain().find_map(|e| e.downcast_ref::<ApiError>()).map(|e| e.message.as_str())
}

/// What GitHub answered to one request, whatever the status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answer {
    /// HTTP status.
    pub status: u16,
    /// The body as JSON; null when there was none or it was not JSON.
    pub body: Value,
}

impl Answer {
    /// Whether the status is a 2xx.
    #[must_use]
    pub const fn ok(&self) -> bool {
        self.status >= 200 && self.status < 300
    }

    /// GitHub's `message`, empty when the answer has none.
    #[must_use]
    pub fn message(&self) -> String {
        text(&self.body, "/message")
    }
}

/// Whether `err` is a GitHub 404.
#[must_use]
pub fn is_not_found(err: &EyreReport) -> bool {
    api_status(err) == Some(404)
}

/// Whether `err` is a GitHub 403.
#[must_use]
pub fn is_forbidden(err: &EyreReport) -> bool {
    api_status(err) == Some(403)
}

/// Whether a content fetch failed because the file is not there. A typed
/// response is judged by its status alone; only an untyped error falls back to
/// looking for "404" in the text.
#[must_use]
pub fn file_not_found(err: &EyreReport) -> bool {
    api_status(err).map_or_else(|| format!("{err:#}").contains("404"), |s| s == 404)
}

/// Whether [`Client::find_open_pr`] failed because there is no such pull
/// request, rather than because the lookup did.
#[must_use]
pub fn is_no_open_pr(err: &EyreReport) -> bool {
    err.chain().any(|e| e.downcast_ref::<NoOpenPr>().is_some())
}

/// One pull request review comment, from the REST feed the monitor polls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrReviewComment {
    /// Comment id.
    pub id: u64,
    /// The review it belongs to, or 0.
    pub review_id: u64,
    /// The thread's first comment, or 0 when this is it.
    pub in_reply_to: u64,
    /// File path.
    pub path: String,
    /// Last line; 0 for a file-level comment.
    pub line: u64,
    /// First line of a multi-line comment, or 0.
    pub start_line: u64,
    /// `LEFT` or `RIGHT`.
    pub side: String,
    /// The text.
    pub body: String,
    /// The diff around it.
    pub diff_hunk: String,
    /// The head commit it was anchored to.
    pub commit_id: String,
    /// Who wrote it.
    pub user_login: String,
    /// When it was written.
    pub created_at: Option<Timestamp>,
    /// When it was last edited.
    pub updated_at: Option<Timestamp>,
    /// What the author is to the repository, as in [`PrReview`].
    pub association: String,
}

/// One pull request review's verdict.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrReview {
    /// Review id.
    pub id: u64,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED` or `DISMISSED`.
    pub state: String,
    /// The review's own text.
    pub body: String,
    /// Who wrote it.
    pub user_login: String,
    /// When it was submitted.
    pub submitted_at: Option<Timestamp>,
    /// What the author is to the repository: `OWNER`, `MEMBER`,
    /// `COLLABORATOR`, `CONTRIBUTOR`, `NONE` and others.
    pub association: String,
}

/// The jobs of one commit or run, sorted into what shuck reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Jobs {
    /// Failed jobs, steps listed, logs not yet read.
    pub failed: Vec<JobResult>,
    /// Cancelled jobs, likewise.
    pub cancelled: Vec<JobResult>,
    /// Jobs still queued or running.
    pub running: Vec<RunningJob>,
    /// Runs that ended badly without a job to show for it: a workflow file
    /// that does not parse, most often. They have no log.
    pub broken: Vec<OtherCheck>,
    /// Runs that ended without running a job, and why: `CI (cancelled)`.
    pub unverified: Vec<String>,
    /// How many jobs succeeded. Without one, "nothing failed" is not "passed".
    pub passed: usize,
}

/// The checks of a commit that are not Actions jobs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Others {
    /// The ones that failed.
    pub failed: Vec<OtherCheck>,
    /// The ones that have not finished, by name.
    pub pending: Vec<String>,
    /// How many succeeded.
    pub passed: usize,
}

/// Talks to the GitHub REST and GraphQL APIs.
#[derive(Clone)]
pub struct Client {
    agent: Agent,
    base: String,
    token: String,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client").field("base", &self.base).finish_non_exhaustive()
    }
}

// The nil-safe getters of go-github, over raw JSON: a missing field is empty.

pub(crate) fn text(v: &Value, path: &str) -> String {
    v.pointer(path).and_then(Value::as_str).unwrap_or_default().to_owned()
}

pub(crate) fn num(v: &Value, path: &str) -> u64 {
    v.pointer(path).and_then(Value::as_u64).unwrap_or_default()
}

pub(crate) fn flag(v: &Value, path: &str) -> bool {
    v.pointer(path).and_then(Value::as_bool).unwrap_or_default()
}

pub(crate) fn time(v: &Value, path: &str) -> Option<Timestamp> {
    v.pointer(path).and_then(Value::as_str).and_then(|s| s.parse().ok())
}

pub(crate) fn items<'a>(v: &'a Value, path: &str) -> &'a [Value] {
    v.pointer(path).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// Percent-encodes a query value, or a path when `keep_slash`.
pub(crate) fn enc(s: &str, keep_slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) || (keep_slash && b == b'/') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The `rel="next"` target of a `Link` header.
fn next_link(resp: &Response<Body>) -> Option<String> {
    let link = resp.headers().get("link")?.to_str().ok()?;
    link.split(',').find_map(|part| {
        let (url, rel) = part.split_once(';')?;
        rel.contains("rel=\"next\"")
            .then(|| url.trim().trim_start_matches('<').trim_end_matches('>').to_owned())
    })
}

fn body(resp: &mut Response<Body>) -> Result<Vec<u8>> {
    Ok(resp.body_mut().with_config().limit(MAX_BODY).read_to_vec()?)
}

/// A log answer as text, broken UTF-8 replaced.
fn log_text(resp: &mut Response<Body>, job_id: u64) -> Result<String> {
    let raw = body(resp).wrap_err_with(|| format!("read log for job {job_id}"))?;
    Ok(String::from_utf8(raw)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

fn status_line(resp: &Response<Body>) -> String {
    let s = resp.status();
    format!("{} {}", s.as_u16(), s.canonical_reason().unwrap_or_default()).trim().to_owned()
}

fn api_error(method: &'static str, url: &str, resp: &mut Response<Body>) -> ApiError {
    let status = resp.status().as_u16();
    let v: Value =
        body(resp).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let errors = items(&v, "/errors")
        .iter()
        .map(|e| {
            let (resource, field, code) =
                (text(e, "/resource"), text(e, "/field"), text(e, "/code"));
            let message = e.as_str().map_or_else(|| text(e, "/message"), str::to_owned);
            format!("{{Resource:{resource} Field:{field} Code:{code} Message:{message}}}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    ApiError { method, url: url.to_owned(), status, message: text(&v, "/message"), errors }
}

/// The trailing id of a job's check-run URL; 0 when there is none.
fn check_run_id(url: &str) -> u64 {
    url.rsplit_once('/').and_then(|(_, id)| id.parse().ok()).unwrap_or_default()
}

fn job_result(run: &Value, job: &Value) -> JobResult {
    JobResult {
        id: num(job, "/id"),
        run_id: num(run, "/id"),
        name: text(job, "/name"),
        status: text(job, "/status"),
        conclusion: text(job, "/conclusion"),
        run_attempt: num(job, "/run_attempt"),
        workflow_name: text(job, "/workflow_name"),
        workflow_path: text(run, "/path"),
        check_run_id: check_run_id(&text(job, "/check_run_url")),
        completed_at: time(job, "/completed_at"),
        run_started_at: time(run, "/run_started_at"),
        steps: items(job, "/steps")
            .iter()
            .map(|s| StepOverview {
                number: num(s, "/number"),
                name: text(s, "/name"),
                status: text(s, "/status"),
                conclusion: text(s, "/conclusion"),
            })
            .collect(),
        ..JobResult::default()
    }
}

/// Sorts a run's jobs into failed, cancelled and still running.
fn classify_jobs(run: &Value, jobs: &[Value], out: &mut Jobs) {
    for job in jobs {
        let conclusion = text(job, "/conclusion");
        if text(job, "/status") != "completed" {
            out.running.push(RunningJob {
                name: text(job, "/name"),
                status: text(job, "/status"),
                workflow_name: text(job, "/workflow_name"),
                run_id: num(run, "/id"),
                run_attempt: num(job, "/run_attempt"),
                run_started_at: time(run, "/run_started_at"),
            });
        } else if is_failure_conclusion(&conclusion) {
            out.failed.push(job_result(run, job));
        } else if is_cancelled_conclusion(&conclusion) {
            out.cancelled.push(job_result(run, job));
        } else if conclusion == "success" {
            out.passed = out.passed.saturating_add(1);
        }
    }
}

/// Sorts a run by its jobs, and by its own state where those do not tell.
fn classify_run(run: &Value, jobs: &[Value], out: &mut Jobs) {
    let running = out.running.len();
    classify_jobs(run, jobs, out);
    let name = text(run, "/name");
    let (status, conclusion) = (text(run, "/status"), text(run, "/conclusion"));
    if !matches!(status.as_str(), "" | "completed") {
        if out.running.len() == running {
            // GitHub lists a job that `needs` another only once that one is
            // done, so for a moment a run in flight has none in flight.
            out.running.push(RunningJob {
                name: name.clone(),
                status,
                workflow_name: name,
                run_id: num(run, "/id"),
                run_attempt: num(run, "/run_attempt"),
                run_started_at: time(run, "/run_started_at"),
            });
        }
    } else if jobs.is_empty() {
        match conclusion.as_str() {
            "failure" | "startup_failure" | "timed_out" => {
                out.broken.push(OtherCheck { name, conclusion, url: text(run, "/html_url") });
            }
            "" | "success" | "neutral" | "skipped" => {}
            "action_required" => out.unverified.push(format!("{name} (waits for approval)")),
            other => out.unverified.push(format!("{name} ({other})")),
        }
    }
}

/// The newest run of each workflow and event: what a rerun or a newer run
/// replaced no longer counts. A run that skipped everything replaces nothing.
fn newest_runs(runs: &[Value]) -> Vec<&Value> {
    let key = |r: &Value| (num(r, "/workflow_id"), text(r, "/event"));
    let age = |r: &Value| (num(r, "/run_number"), num(r, "/run_attempt"));
    let counts = |r: &Value| text(r, "/conclusion") != "skipped";
    runs.iter()
        .filter(|run| {
            num(run, "/workflow_id") == 0
                || !runs.iter().any(|o| key(o) == key(run) && counts(o) && age(o) > age(run))
        })
        .collect()
}

fn review_comment(rc: &Value) -> PrReviewComment {
    PrReviewComment {
        id: num(rc, "/id"),
        review_id: num(rc, "/pull_request_review_id"),
        in_reply_to: num(rc, "/in_reply_to_id"),
        path: text(rc, "/path"),
        line: num(rc, "/line"),
        start_line: num(rc, "/start_line"),
        side: text(rc, "/side"),
        body: text(rc, "/body"),
        diff_hunk: text(rc, "/diff_hunk"),
        commit_id: text(rc, "/commit_id"),
        user_login: text(rc, "/user/login"),
        created_at: time(rc, "/created_at"),
        updated_at: time(rc, "/updated_at"),
        association: text(rc, "/author_association"),
    }
}

impl Client {
    /// Builds a client. An empty token gives an anonymous one, which can read
    /// public repositories at a lower rate limit.
    #[must_use]
    pub fn new(token: &str) -> Self {
        let base = std::env::var("SHUCK_API_URL").ok().filter(|u| !u.is_empty());
        Self::with_base(token, base.as_deref().unwrap_or(API))
    }

    /// Builds a client for an API at `base` instead of github.com's.
    #[must_use]
    pub fn with_base(token: &str, base: &str) -> Self {
        let agent = Agent::config_builder()
            .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
            .http_status_as_error(false)
            .redirect_auth_headers(RedirectAuthHeaders::SameHost)
            .timeout_global(Some(Duration::from_secs(60)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .user_agent("stockpot-shuck")
            .build()
            .new_agent();
        Self { agent, base: base.trim_end_matches('/').to_owned(), token: token.to_owned() }
    }

    fn get(&self, url: &str) -> Result<Response<Body>> {
        self.checked(url)?;
        let mut req = self
            .agent
            .get(url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if !self.token.is_empty() {
            req = req.header("Authorization", format!("Bearer {}", self.token));
        }
        let mut resp = req.call().wrap_err_with(|| format!("GET {url}"))?;
        if !resp.status().is_success() {
            return Err(api_error("GET", url, &mut resp).into());
        }
        Ok(resp)
    }

    /// Whether a link is on the API's own host, the only one that gets the
    /// token.
    fn is_ours(&self, link: &str) -> bool {
        link.strip_prefix(&self.base).is_some_and(|path| path.starts_with('/'))
    }

    /// GETs `path` (from the leading slash) as JSON.
    pub(crate) fn json(&self, path: &str) -> Result<Value> {
        let mut resp = self.get(&format!("{}{path}", self.base))?;
        Ok(serde_json::from_slice(&body(&mut resp)?)?)
    }

    /// Sends one request to `path` (from the leading slash) and answers with
    /// whatever came back, at any status. It is sent once: a redirect is not
    /// followed and nothing is tried again, so a write cannot happen twice.
    pub(crate) fn once(
        &self,
        method: &'static str,
        path: &str,
        send: Option<&Value>,
    ) -> Result<Answer> {
        let url = format!("{}{path}", self.base);
        self.checked(&url)?;
        let mut req = ureq::http::Request::builder()
            .method(method)
            .uri(&url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if !self.token.is_empty() {
            req = req.header("Authorization", format!("Bearer {}", self.token));
        }
        let bytes = match send {
            Some(v) => {
                req = req.header("Content-Type", "application/json");
                serde_json::to_vec(v)?
            }
            None => Vec::new(),
        };
        let req = req.body(bytes).wrap_err_with(|| format!("{method} {url}"))?;
        let req = self
            .agent
            .configure_request(req)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build();
        let mut resp = self.agent.run(req).wrap_err_with(|| format!("{method} {url}"))?;
        let status = resp.status().as_u16();
        let body =
            body(&mut resp).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(Answer { status, body })
    }

    /// The typed error for an answer of [`Client::once`] that was not what the
    /// call hoped for, with GitHub's status and words.
    pub(crate) fn refusal(&self, method: &'static str, path: &str, answer: &Answer) -> ApiError {
        let errors = items(&answer.body, "/errors")
            .iter()
            .map(|e| e.as_str().map_or_else(|| text(e, "/message"), str::to_owned))
            .filter(|m| !m.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        ApiError {
            method,
            url: format!("{}{path}", self.base),
            status: answer.status,
            message: answer.message(),
            errors,
        }
    }

    /// GETs every page of a listing, joining the arrays found at `list`. A
    /// listing with more pages than the budget in `paging` is an error.
    pub(crate) fn pages(&self, path: &str, list: &str) -> Result<Vec<Value>> {
        self.every_page(path, list)
    }

    /// POSTs a GraphQL query and answers its `data`.
    pub(crate) fn graphql(&self, query: &str, vars: &Value) -> Result<Value> {
        let url = format!("{}/graphql", self.base);
        let mut resp = self
            .agent
            .post(&url)
            .header("Authorization", format!("bearer {}", self.token))
            .header("Content-Type", "application/json")
            .send(serde_json::to_vec(&serde_json::json!({"query": query, "variables": vars}))?)
            .wrap_err("graphql request")?;
        if resp.status().as_u16() != 200 {
            let status = status_line(&resp);
            let err = api_error("POST", &url, &mut resp);
            return Err(EyreReport::from(err).wrap_err(format!("graphql request: status {status}")));
        }
        let mut v: Value = serde_json::from_slice(&body(&mut resp)?).wrap_err("graphql decode")?;
        if let Some(first) = items(&v, "/errors").first() {
            bail!("graphql: {}", text(first, "/message"));
        }
        Ok(v.pointer_mut("/data").map_or_default(Value::take))
    }

    /// The core REST quota as (remaining, limit). Asking is free.
    ///
    /// # Errors
    /// When the call fails.
    pub fn rate_remaining(&self) -> Result<(u64, u64)> {
        let v = self.json("/rate_limit").wrap_err("get rate limit")?;
        if v.pointer("/resources/core").is_none() {
            bail!("rate limit response has no core rate");
        }
        Ok((num(&v, "/resources/core/remaining"), num(&v, "/resources/core/limit")))
    }

    /// A pull request's head, title and state.
    ///
    /// # Errors
    /// When the call fails.
    pub fn get_pr(&self, owner: &str, repo: &str, number: u64) -> Result<Pr> {
        let v = self
            .json(&format!("/repos/{owner}/{repo}/pulls/{number}"))
            .wrap_err_with(|| format!("get PR {owner}/{repo}#{number}"))?;
        Ok(Pr {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            number,
            title: text(&v, "/title"),
            head_sha: text(&v, "/head/sha"),
            head_branch: text(&v, "/head/ref"),
            updated_at: time(&v, "/updated_at"),
            state: text(&v, "/state"),
            draft: flag(&v, "/draft"),
            merged: flag(&v, "/merged"),
        })
    }

    /// The commit at the default branch's head, in one call.
    ///
    /// # Errors
    /// When the call fails.
    pub fn default_branch_sha(&self, owner: &str, repo: &str) -> Result<String> {
        let v = self
            .json(&format!("/repos/{owner}/{repo}/commits/HEAD"))
            .wrap_err_with(|| format!("get default branch SHA {owner}/{repo}"))?;
        Ok(text(&v, "/sha"))
    }

    /// The number of the open pull request whose head is `head_owner:branch`.
    ///
    /// # Errors
    /// [`NoOpenPr`] (see [`is_no_open_pr`]) when there is none; otherwise when
    /// the call fails.
    pub fn find_open_pr(
        &self,
        owner: &str,
        repo: &str,
        head_owner: &str,
        branch: &str,
    ) -> Result<u64> {
        let head = enc(&format!("{head_owner}:{branch}"), false);
        let v = self
            .json(&format!("/repos/{owner}/{repo}/pulls?head={head}&per_page=10&state=open"))
            .wrap_err_with(|| format!("list PRs for {owner}/{repo} head {head_owner}:{branch}"))?;
        items(&v, "").first().map(|p| num(p, "/number")).ok_or_else(|| {
            NoOpenPr { branch: branch.to_owned(), slug: format!("{owner}/{repo}") }.into()
        })
    }

    /// The failed, cancelled and still running Actions jobs of a commit.
    ///
    /// # Errors
    /// When a call fails.
    pub fn list_jobs(&self, owner: &str, repo: &str, head_sha: &str) -> Result<Jobs> {
        let runs = self
            .pages(
                &format!(
                    "/repos/{owner}/{repo}/actions/runs?head_sha={}&per_page=100",
                    enc(head_sha, false)
                ),
                "/workflow_runs",
            )
            .wrap_err_with(|| format!("list workflow runs for {head_sha}"))?;
        let mut out = Jobs::default();
        for run in newest_runs(&runs) {
            let jobs = self.run_jobs(owner, repo, num(run, "/id"), 0)?;
            classify_run(run, &jobs, &mut out);
        }
        Ok(out)
    }

    /// One workflow run: its header and its jobs, or just `job_id` when that is
    /// not 0. `attempt` 0 is the latest attempt.
    ///
    /// # Errors
    /// When a call fails.
    pub fn run_report(
        &self,
        owner: &str,
        repo: &str,
        run_id: u64,
        job_id: u64,
        attempt: u64,
    ) -> Result<(RunInfo, Jobs)> {
        let mut path = format!("/repos/{owner}/{repo}/actions/runs/{run_id}");
        if attempt != 0 {
            let _ = write!(path, "/attempts/{attempt}");
        }
        let run =
            self.json(&path).wrap_err_with(|| format!("get run {run_id} for {owner}/{repo}"))?;
        let info = RunInfo {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            run_id,
            job_id,
            attempt,
            title: text(&run, "/display_title"),
            head_sha: text(&run, "/head_sha"),
            head_branch: text(&run, "/head_branch"),
            workflow_name: text(&run, "/name"),
        };
        let mut out = Jobs::default();
        if job_id == 0 {
            classify_run(&run, &self.run_jobs(owner, repo, run_id, attempt)?, &mut out);
        } else {
            let job = self
                .json(&format!("/repos/{owner}/{repo}/actions/jobs/{job_id}"))
                .wrap_err_with(|| format!("get job {job_id} for {owner}/{repo}"))?;
            classify_jobs(&run, &[job], &mut out);
        }
        Ok((info, out))
    }

    /// The Actions run and job behind a check run, or `None` when it is not an
    /// Actions check.
    ///
    /// # Errors
    /// When the call fails.
    pub fn check_run_target(
        &self,
        owner: &str,
        repo: &str,
        check_run_id: u64,
    ) -> Result<Option<(u64, u64)>> {
        let v = self
            .json(&format!("/repos/{owner}/{repo}/check-runs/{check_run_id}"))
            .wrap_err_with(|| format!("get check run {check_run_id} for {owner}/{repo}"))?;
        Ok(target::parse_actions_url(&text(&v, "/details_url")).map(|r| (r.run_id, r.job_id)))
    }

    fn run_jobs(&self, owner: &str, repo: &str, run_id: u64, attempt: u64) -> Result<Vec<Value>> {
        let run = format!("/repos/{owner}/{repo}/actions/runs/{run_id}");
        let path = if attempt == 0 {
            format!("{run}/jobs?filter=latest&per_page=100")
        } else {
            format!("{run}/attempts/{attempt}/jobs?per_page=100")
        };
        self.pages(&path, "/jobs").wrap_err_with(|| format!("list jobs for run {run_id}"))
    }

    /// A job's whole plain-text log. GitHub answers with a short-lived link to
    /// another host, which is fetched without the token.
    ///
    /// # Errors
    /// When the log has expired, or a call fails.
    pub fn job_log(&self, owner: &str, repo: &str, job_id: u64) -> Result<String> {
        let mut url = format!("{}/repos/{owner}/{repo}/actions/jobs/{job_id}/logs", self.base);
        let what = || format!("get log URL for job {job_id}");
        let mut found = None;
        // A renamed repository answers 301 on the API host first.
        for _ in 0..5 {
            self.checked(&url)?;
            let mut req = self
                .agent
                .get(&url)
                .config()
                .max_redirects(0)
                .max_redirects_will_error(false)
                .build()
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28");
            if !self.token.is_empty() {
                req = req.header("Authorization", format!("Bearer {}", self.token));
            }
            let mut resp = req.call().wrap_err_with(what)?;
            let to =
                resp.headers().get("location").and_then(|l| l.to_str().ok()).map(str::to_owned);
            match (resp.status().as_u16(), to) {
                (302, Some(to)) => {
                    found = Some(to);
                    break;
                }
                (301 | 307 | 308, Some(to)) if self.is_ours(&to) => url = to,
                // A proxy in between followed the link itself: this is the log.
                (200, _) => return log_text(&mut resp, job_id),
                _ => {
                    let status = status_line(&resp);
                    return Err(eyre!("unexpected status code: {status}")).wrap_err_with(what);
                }
            }
        }
        let link = found.ok_or_else(|| eyre!("too many redirects")).wrap_err_with(what)?;
        let mut resp = self
            .agent
            .get(&link)
            .call()
            .wrap_err_with(|| format!("download log for job {job_id}"))?;
        if resp.status().as_u16() != 200 {
            bail!("download log for job {job_id}: status {}", status_line(&resp));
        }
        log_text(&mut resp, job_id)
    }

    /// The artifacts a run uploaded, expired ones included.
    ///
    /// # Errors
    /// When a call fails.
    pub fn run_artifacts(&self, owner: &str, repo: &str, run_id: u64) -> Result<Vec<Artifact>> {
        let all = self
            .pages(
                &format!("/repos/{owner}/{repo}/actions/runs/{run_id}/artifacts?per_page=100"),
                "/artifacts",
            )
            .wrap_err_with(|| format!("list artifacts for run {run_id}"))?;
        Ok(all
            .iter()
            .map(|a| Artifact {
                id: num(a, "/id"),
                run_id,
                name: text(a, "/name"),
                size_bytes: num(a, "/size_in_bytes"),
                expired: flag(a, "/expired"),
                created_at: time(a, "/created_at"),
                expires_at: time(a, "/expires_at"),
                ..Artifact::default()
            })
            .collect())
    }

    /// A job's annotations (file and line messages). An id of 0 has none.
    ///
    /// # Errors
    /// When a call fails.
    pub fn job_annotations(
        &self,
        owner: &str,
        repo: &str,
        check_run_id: u64,
    ) -> Result<Vec<Annotation>> {
        if check_run_id == 0 {
            return Ok(Vec::new());
        }
        let all = self
            .pages(
                &format!(
                    "/repos/{owner}/{repo}/check-runs/{check_run_id}/annotations?per_page=100"
                ),
                "",
            )
            .wrap_err_with(|| format!("list annotations for check run {check_run_id}"))?;
        Ok(all
            .iter()
            .map(|a| Annotation {
                path: text(a, "/path"),
                start_line: num(a, "/start_line"),
                end_line: num(a, "/end_line"),
                start_column: num(a, "/start_column"),
                end_column: num(a, "/end_column"),
                level: text(a, "/annotation_level"),
                title: text(a, "/title"),
                message: text(a, "/message"),
            })
            .collect())
    }

    /// The checks that are not Actions jobs: other apps' check runs, the check
    /// runs a workflow posts by itself, and old-style commit statuses. They
    /// have no logs.
    ///
    /// # Errors
    /// When a call fails.
    pub fn other_checks(&self, owner: &str, repo: &str, sha: &str) -> Result<Others> {
        let commit = format!("/repos/{owner}/{repo}/commits/{}", enc(sha, true));
        let runs = self
            .pages(&format!("{commit}/check-runs?per_page=100"), "/check_runs")
            .wrap_err_with(|| format!("list check runs for {sha}"))?;
        let statuses = self
            .pages(&format!("{commit}/status?per_page=100"), "/statuses")
            .wrap_err_with(|| format!("get combined status for {sha}"))?;
        let mut out = Others::default();
        let job = |r: &&Value| {
            target::is_actions_job(&text(r, "/app/slug"), &text(r, "/details_url"), num(r, "/id"))
        };
        for r in runs.iter().filter(|r| !job(r)) {
            let (name, conclusion) = (text(r, "/name"), text(r, "/conclusion"));
            if text(r, "/status") != "completed" {
                out.pending.push(name);
            } else if is_failure_conclusion(&conclusion) {
                out.failed.push(OtherCheck { name, conclusion, url: text(r, "/details_url") });
            } else if conclusion == "success" {
                out.passed = out.passed.saturating_add(1);
            }
        }
        for s in &statuses {
            let (name, state) = (text(s, "/context"), text(s, "/state"));
            match state.as_str() {
                "failure" | "error" => {
                    let url = text(s, "/target_url");
                    out.failed.push(OtherCheck { name, conclusion: state, url });
                }
                "pending" => out.pending.push(name),
                "success" => out.passed = out.passed.saturating_add(1),
                _ => {}
            }
        }
        Ok(out)
    }

    /// The reviews submitted strictly after `since` (`None` keeps them all).
    /// The caller's own unsubmitted draft is not one.
    ///
    /// # Errors
    /// When a call fails.
    pub fn pr_reviews_since(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        since: Option<Timestamp>,
    ) -> Result<Vec<PrReview>> {
        let all = self
            .pages(&format!("/repos/{owner}/{repo}/pulls/{number}/reviews?per_page=100"), "")
            .wrap_err_with(|| format!("list reviews on {owner}/{repo}#{number}"))?;
        Ok(all
            .iter()
            .map(|r| PrReview {
                id: num(r, "/id"),
                state: text(r, "/state"),
                body: text(r, "/body"),
                user_login: text(r, "/user/login"),
                submitted_at: time(r, "/submitted_at"),
                association: text(r, "/author_association"),
            })
            .filter(|r| r.submitted_at.is_some_and(|at| since.is_none_or(|s| at > s)))
            .collect())
    }

    fn review_comments(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        query: &str,
    ) -> Result<Vec<PrReviewComment>> {
        let all = self
            .pages(
                &format!("/repos/{owner}/{repo}/pulls/{number}/comments?{query}per_page=100"),
                "",
            )
            .wrap_err_with(|| format!("list review comments on {owner}/{repo}#{number}"))?;
        Ok(all.iter().map(review_comment).collect())
    }

    /// The review comments created or updated after `since`, newest last.
    ///
    /// # Errors
    /// When a call fails.
    pub fn pr_review_comments_since(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        since: Option<Timestamp>,
    ) -> Result<Vec<PrReviewComment>> {
        let mut query = "sort=created&direction=asc&".to_owned();
        if let Some(at) = since {
            let _ = write!(query, "since={}&", enc(&at.to_string(), false));
        }
        self.review_comments(owner, repo, number, &query)
    }

    /// The thread whose first comment is `root_id`: it and every reply, oldest
    /// first.
    ///
    /// # Errors
    /// When a call fails.
    pub fn pr_comment_thread(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        root_id: u64,
    ) -> Result<Vec<PrReviewComment>> {
        let mut all = self.review_comments(owner, repo, number, "")?;
        all.retain(|c| c.id == root_id || c.in_reply_to == root_id);
        Ok(all)
    }

    /// The tags of a repository with the commit each resolves to: the first
    /// 2,000 GitHub lists, which is every tag of all but a few repositories.
    ///
    /// # Errors
    /// When a call fails.
    pub fn list_action_tags(&self, owner: &str, repo: &str) -> Result<Vec<ActionTag>> {
        let (all, _) = self
            .pages_within(
                &format!("/repos/{owner}/{repo}/tags?per_page=100"),
                "",
                paging::TAG_PAGES,
            )
            .wrap_err_with(|| format!("list tags for {owner}/{repo}"))?;
        Ok(all
            .iter()
            .map(|t| ActionTag { name: text(t, "/name"), sha: text(t, "/commit/sha") })
            .filter(|t| !t.name.is_empty() && !t.sha.is_empty())
            .collect())
    }

    /// One file's bytes at `git_ref` (empty = the default branch).
    ///
    /// # Errors
    /// When the path is not a file (see [`file_not_found`]) or the call fails.
    pub fn file_content(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
        git_ref: &str,
    ) -> Result<Vec<u8>> {
        let mut url = format!("{}/repos/{owner}/{repo}/contents/{}", self.base, enc(path, true));
        if !git_ref.is_empty() {
            let _ = write!(url, "?ref={}", enc(git_ref, false));
        }
        let what = || format!("get {path} from {owner}/{repo}");
        self.checked(&url)?;
        // The raw media type spares a base64 decoder and has no 1 MB limit; a
        // directory still answers as a JSON array.
        let mut req = self.agent.get(&url).header("Accept", "application/vnd.github.raw+json");
        if !self.token.is_empty() {
            req = req.header("Authorization", format!("Bearer {}", self.token));
        }
        let mut resp = req.call().wrap_err_with(what)?;
        if !resp.status().is_success() {
            return Err(EyreReport::from(api_error("GET", &url, &mut resp))).wrap_err_with(what);
        }
        let kind =
            resp.headers().get("content-type").and_then(|c| c.to_str().ok()).unwrap_or_default();
        if kind.starts_with("application/json") {
            bail!("{path} in {owner}/{repo} is not a file");
        }
        body(&mut resp).wrap_err_with(what)
    }
}
