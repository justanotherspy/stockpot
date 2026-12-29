//! Builds the report of a pull request or a single run: fetch the cheap
//! metadata, read logs only for new failed or cancelled jobs, distil, cache.

use std::{cell::RefCell, time::Duration};

use color_eyre::eyre::{Result, WrapErr as _, bail, eyre};
use jiff::Timestamp;
use regex::Regex;
use shuck_core::{
    distil, golang, logs,
    model::{FailedStep, JobResult, Report, Review, is_cancelled_conclusion},
};
use shuck_gh::{cache, gh::Client, target::Target, token};

/// How long an untouched pull request entry stays in the cache.
const PR_TTL: Duration = Duration::from_secs(3600);

/// The flags of a report command.
#[derive(Debug, Clone)]
// One per command line switch.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Options {
    /// Lines of context around each error match.
    pub context: i64,
    /// Logs of at most this many lines are shown whole.
    pub short_threshold: i64,
    /// Lines tailed when a long log has no error match.
    pub tail: i64,
    /// Replaces the error pattern.
    pub pattern: String,
    /// Show logs untrimmed.
    pub full: bool,
    /// Lines of a failed step's command to show; 0 is no limit.
    pub max_command_lines: i64,
    /// Comments shown per open review thread.
    pub review_comment_limit: i64,
    /// Leave the reviews out.
    pub ci_only: bool,
    /// Leave the checks out.
    pub reviews_only: bool,
    /// The token flag.
    pub token: String,
    /// Ignore and rebuild the cache.
    pub refresh: bool,
    /// Neither read nor write the cache.
    pub no_cache: bool,
    /// Render only from the cache.
    pub offline: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            context: 10,
            short_threshold: 100,
            tail: 100,
            pattern: String::new(),
            full: false,
            max_command_lines: i64::try_from(logs::DEFAULT_MAX_COMMAND_LINES).unwrap_or(30),
            review_comment_limit: 5,
            ci_only: false,
            reviews_only: false,
            token: String::new(),
            refresh: false,
            no_cache: false,
            offline: false,
        }
    }
}

fn extract_options(o: &Options) -> Result<logs::Options> {
    let size = |name: &str, n: i64| {
        usize::try_from(n).map_err(|_| eyre!("{name} must be non-negative, got {n}"))
    };
    let mut opts = logs::Options {
        context: size("--context", o.context)?,
        short_threshold: size("--short-threshold", o.short_threshold)?,
        tail: size("--tail", o.tail)?,
        pattern: Some(logs::default_pattern()),
        noise: Some(logs::default_noise_pattern()),
    };
    if !o.pattern.is_empty() {
        let re: Regex = golang::regex(&o.pattern).wrap_err("invalid --pattern")?;
        opts.pattern = Some(re);
    }
    if o.full {
        opts.short_threshold = usize::MAX;
        opts.noise = None;
    }
    Ok(opts)
}

/// Builds the report for a resolved target.
///
/// # Errors
/// When a flag's value makes no sense, there is no token, or GitHub cannot be
/// read. Reviews, annotations and logs degrade instead: what went wrong is in
/// the report's `warnings`, and nothing here writes to the terminal, because a
/// dashboard may own it.
pub(crate) fn inspect(tgt: &Target, o: &Options) -> Result<Report> {
    let extract = extract_options(o)?;
    let max_command_lines = usize::try_from(o.max_command_lines).map_err(|_| {
        eyre!("--max-command-lines must be non-negative, got {}", o.max_command_lines)
    })?;
    let comment_limit =
        usize::try_from(o.review_comment_limit).ok().filter(|n| *n > 0).ok_or_else(|| {
            eyre!("--review-comment-limit must be at least 1, got {}", o.review_comment_limit)
        })?;

    if o.offline {
        if tgt.run_id != 0 {
            bail!(
                "offline is not supported for run/job URLs; it works only with PR targets, which are cached"
            );
        }
        let mut report = load_offline(tgt)?;
        let what = format!("{}/{}#{}", tgt.owner, tgt.repo, tgt.number);
        // Each half of the entry is written by a command of its own.
        if !o.reviews_only && report.checks_sha != report.pr.head_sha {
            bail!("the checks of {what} at its last known commit are not cached; run online first");
        }
        if o.reviews_only && !report.reviews_read {
            bail!("the reviews of {what} are not cached; run online first");
        }
        if o.ci_only {
            report.reviews.clear();
            report.reviews_fingerprint.clear();
        } else if !report.reviews_read {
            "not cached; run online first".clone_into(&mut report.reviews_error);
        }
        if o.reviews_only {
            report.reviews_only = true;
            report.failed_jobs.clear();
            report.cancelled_jobs.clear();
            report.running_jobs.clear();
            report.other_checks.clear();
        }
        return Ok(report);
    }

    let app = App {
        client: Client::new(&token::resolve(&o.token)?),
        opts: distil::Options { extract, max_command_lines },
        comment_limit,
        o,
        warnings: RefCell::default(),
    };
    let mut tgt = tgt.clone();
    if tgt.check_run_id != 0
        && !o.reviews_only
        && let Some((run, job)) =
            app.client.check_run_target(&tgt.owner, &tgt.repo, tgt.check_run_id)?
    {
        tgt.run_id = run;
        tgt.job_id = job;
    }
    let mut report = if tgt.run_id != 0 { app.run_report(&tgt) } else { app.pr_report(&tgt) }?;
    report.warnings = app.warnings.take();
    Ok(report)
}

fn load_offline(tgt: &Target) -> Result<Report> {
    if tgt.number == 0 {
        bail!("offline requires an explicit PR number");
    }
    let Target { owner, repo, number, .. } = tgt;
    cache::load(owner, repo, *number)?
        .ok_or_else(|| eyre!("no cache for {owner}/{repo}#{number}; run online first"))
}

struct App<'a> {
    client: Client,
    opts: distil::Options,
    comment_limit: usize,
    o: &'a Options,
    /// What went wrong without costing the report, for whoever shows it.
    warnings: RefCell<Vec<String>>,
}

impl App<'_> {
    fn warn(&self, what: &str, e: &color_eyre::Report) {
        self.warnings.borrow_mut().push(format!("could not {what}: {e:#}"));
    }

    fn pr_report(&self, tgt: &Target) -> Result<Report> {
        let Target { owner, repo, .. } = tgt;
        let number = match tgt.number {
            0 => self.client.find_open_pr(owner, repo, owner, &tgt.branch)?,
            n => n,
        };
        if let Ok(dir) = cache::dir(owner, repo, number) {
            let _ = cache::purge(PR_TTL, dir);
        }
        let pr = self.client.get_pr(owner, repo, number)?;
        let reuse = !self.o.refresh && !self.o.no_cache;
        let cached = if reuse { cache::load(owner, repo, number)? } else { None };
        let mut report = Report {
            reviews_only: self.o.reviews_only,
            checked_at: Some(Timestamp::now()),
            ..Report::default()
        };
        if !self.o.reviews_only {
            let mut jobs = self.client.list_jobs(owner, repo, &pr.head_sha)?;
            let mut other = self.client.other_checks(owner, repo, &pr.head_sha)?;
            other.failed.append(&mut jobs.broken);
            // A finished job's log never changes: on the same commit the cached
            // one is parsed again under the current flags.
            let same = cached.as_ref().is_some_and(|c| c.pr.head_sha == pr.head_sha);
            for job in jobs.failed.iter_mut().chain(&mut jobs.cancelled) {
                self.drill_cached(owner, repo, number, job, same);
            }
            report.failed_jobs = jobs.failed;
            report.cancelled_jobs = jobs.cancelled;
            report.running_jobs = jobs.running;
            report.other_checks = other.failed;
            report.pending = other.pending;
            report.unverified = jobs.unverified;
            report.passed = jobs.passed.saturating_add(other.passed);
            report.checks_sha.clone_from(&pr.head_sha);
        }
        report.pr = pr;
        if !self.o.ci_only {
            match self.reviews(owner, repo, number, cached.as_ref()) {
                Ok((fingerprint, reviews)) => {
                    report.reviews = reviews;
                    report.reviews_fingerprint = fingerprint;
                    report.reviews_read = true;
                }
                // They are all that was asked for.
                Err(e) if self.o.reviews_only => return Err(e.wrap_err("read the reviews")),
                Err(e) => {
                    self.warn("read the reviews", &e);
                    report.reviews_error = format!("{e:#}");
                }
            }
        }
        if !self.o.no_cache {
            // `logs` and `reviews` each keep the other's half of the entry.
            let mut keep = Report { reviews_error: String::new(), ..report.clone() };
            if let Some(c) = cached {
                if self.o.reviews_only {
                    keep.failed_jobs = c.failed_jobs;
                    keep.cancelled_jobs = c.cancelled_jobs;
                    keep.running_jobs = c.running_jobs;
                    keep.other_checks = c.other_checks;
                    keep.pending = c.pending;
                    keep.unverified = c.unverified;
                    keep.passed = c.passed;
                    keep.checks_sha = c.checks_sha;
                    keep.run = c.run;
                }
                if !report.reviews_read {
                    keep.reviews = c.reviews;
                    keep.reviews_fingerprint = c.reviews_fingerprint;
                    keep.reviews_read = c.reviews_read;
                }
            }
            if let Err(e) = cache::save(&keep) {
                self.warn("write cache", &e);
            }
        }
        Ok(report)
    }

    /// Fetches the reviews, or reuses the cached ones while the cheap
    /// fingerprint says nothing changed.
    fn reviews(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        cached: Option<&Report>,
    ) -> Result<(String, Vec<Review>)> {
        let fingerprint = self.client.reviews_fingerprint(owner, repo, number)?;
        let kept: Option<&Vec<Review>> = cached
            .filter(|c| c.reviews_fingerprint == fingerprint && !c.reviews.is_empty())
            .map(|c| &c.reviews);
        let reviews = match kept {
            Some(reviews) => reviews.clone(),
            None => self.client.pr_reviews(owner, repo, number, self.comment_limit)?,
        };
        Ok((fingerprint, reviews))
    }

    fn run_report(&self, tgt: &Target) -> Result<Report> {
        let Target { owner, repo, .. } = tgt;
        let (info, mut jobs) =
            self.client.run_report(owner, repo, tgt.run_id, tgt.job_id, tgt.attempt)?;
        for job in jobs.failed.iter_mut().chain(&mut jobs.cancelled) {
            self.attach_annotations(owner, repo, job);
            self.drill(owner, repo, job);
        }
        let artifacts = self.client.run_artifacts(owner, repo, tgt.run_id).unwrap_or_else(|e| {
            self.warn("list artifacts", &e);
            Vec::new()
        });
        Ok(Report {
            artifacts,
            run: Some(info),
            failed_jobs: jobs.failed,
            cancelled_jobs: jobs.cancelled,
            running_jobs: jobs.running,
            other_checks: jobs.broken,
            unverified: jobs.unverified,
            passed: jobs.passed,
            checked_at: Some(Timestamp::now()),
            ..Report::default()
        })
    }

    fn drill_cached(&self, owner: &str, repo: &str, number: u64, job: &mut JobResult, same: bool) {
        self.attach_annotations(owner, repo, job);
        if same
            && let Ok(Some(raw)) = cache::load_job_log(owner, repo, number, job.id, job.run_attempt)
        {
            job.failed_steps = self.failed_steps(job, raw);
            job.inspected = true;
            return;
        }
        if let Some(raw) = self.drill(owner, repo, job)
            && !self.o.no_cache
            && let Err(e) = cache::save_job_log(owner, repo, number, job.id, job.run_attempt, &raw)
        {
            self.warn("cache job log", &e);
        }
    }

    fn attach_annotations(&self, owner: &str, repo: &str, job: &mut JobResult) {
        match self.client.job_annotations(owner, repo, job.check_run_id) {
            Ok(found) => job.annotations = found,
            Err(e) => self.warn("fetch annotations", &e),
        }
    }

    /// Downloads a job's log and distils it; answers the raw log to cache.
    fn drill(&self, owner: &str, repo: &str, job: &mut JobResult) -> Option<String> {
        job.inspected = true;
        match self.client.job_log(owner, repo, job.id) {
            Ok(raw) => {
                job.failed_steps = self.failed_steps(job, raw.clone());
                Some(raw).filter(|r| !r.is_empty())
            }
            // A job cancelled before its runner started has no log.
            Err(_) if is_cancelled_conclusion(&job.conclusion) => {
                job.inspected = false;
                None
            }
            Err(e) => {
                job.failed_steps = vec![FailedStep {
                    name: "(logs unavailable)".to_owned(),
                    excerpt: format!("could not download logs: {e:#}"),
                    ..FailedStep::default()
                }];
                None
            }
        }
    }

    fn failed_steps(&self, job: &JobResult, raw_log: String) -> Vec<FailedStep> {
        distil::ci_failure(&distil::Input {
            job_name: job.name.clone(),
            job_conclusion: job.conclusion.clone(),
            steps: job.steps.clone(),
            raw_log,
            options: self.opts.clone(),
        })
        .failed_steps
    }
}
