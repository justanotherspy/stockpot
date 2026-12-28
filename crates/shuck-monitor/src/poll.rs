//! One pull request's GitHub round: what changed, and which events that means.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::PathBuf,
};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use shuck_core::{
    distil, logs,
    model::{self, JobResult, OtherCheck, Pr, RunningJob},
    render,
};

use crate::{
    event::{Event, Kind},
    github::{GitHub, Jobs, Others, ReviewComment},
    sets::{trim_ids, trim_job_keys},
    store::{
        ACTIVE_INTERVAL, DORMANT_INTERVAL, IDLE_INTERVAL, LOW_RATE_THRESHOLD, MAX_BACKOFF, after,
        count, since,
    },
};

/// Under this a log goes into the event whole: there is nothing to gain by
/// excerpting it, and nobody has to wonder what was cut.
const WHOLE_LOG_LIMIT: usize = 8 << 10;
/// Past this even the distilled text is trimmed.
const SUMMARY_LIMIT: usize = 12 << 10;

/// How far into a run a job may go red and still be worth interrupting for. It
/// catches what is cheap to produce (compile errors, lint, formatting) and
/// nothing that had to build first.
pub const FAST_FAIL_WINDOW: SignedDuration = SignedDuration::from_secs(60);

/// The escape hatch on "wait for the run to finish": past this, a run's known
/// failures go out and the event says what is still pending.
pub const RUN_STALL_AFTER: SignedDuration = SignedDuration::from_secs(30 * 60);

/// How long after a push its checks are looked for often. The push hook asks
/// before GitHub has made the runs.
const FRESH_FOR: SignedDuration = SignedDuration::from_secs(5 * 60);

/// How long after a push finished checks are taken for all of them, when none
/// was seen running: one workflow can be done before the next is listed.
const SETTLED_AFTER: SignedDuration = SignedDuration::from_secs(60);

/// How far back a review watermark reaches as a query bound. GitHub stamps to
/// the whole second, so a second review in the same second would otherwise be
/// excluded from every later poll.
const WATERMARK_SLACK: SignedDuration = SignedDuration::from_secs(1);

/// Everything the poller remembers about one pull request between rounds.
///
/// It is persisted, or a restart would replay a PR's review history as news.
/// Keyed by target, not by watch, so two watches on one PR share one poll.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrState {
    /// `owner/repo#42`.
    pub target: String,
    /// The repository's owner.
    pub owner: String,
    /// The repository's name.
    pub repo: String,
    /// The pull request's number.
    pub number: u64,
    /// The pull request's title, for the standing file.
    pub title: String,
    /// The commit the last round saw. A change means a push.
    pub head_sha: String,
    /// This commit was seen with checks in flight, which is what makes a later
    /// silence mean "green".
    pub announced: bool,
    /// The terminal verdict already reported: "passed" when every check passed,
    /// "finished" when nothing failed but something never ran to the end,
    /// "failed", or "" while none has been said.
    pub verdict: String,
    /// `<job id>/<attempt>` keys already reported as failed.
    pub reported_jobs: Vec<String>,
    /// The checks without a job already reported as failed, by name.
    pub reported_checks: Vec<String>,
    /// When a push was first seen, while watching.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed: Option<Timestamp>,
    /// The last reported lifecycle.
    pub lifecycle: String,
    /// The cheap review probe's last value.
    pub review_fingerprint: String,
    /// The newest review seen, by GitHub's clock and never this machine's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviews_since: Option<Timestamp>,
    /// The newest comment seen, by GitHub's clock.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comments_since: Option<Timestamp>,
    /// Comment ids recently reported.
    pub reported_comments: Vec<u64>,
    /// Review ids recently reported.
    pub reported_reviews: Vec<u64>,
    /// The checks red on this commit as of the last round, by name.
    pub failing: Vec<String>,
    /// How many jobs the last round saw in flight.
    pub running: usize,
    /// How many checks of other apps it saw that had not finished.
    pub pending: usize,
    /// The last round saw at least one job succeed and nothing red, cancelled
    /// or in flight. A fact for the standing file, never an event.
    pub green: bool,
    /// Ids of review events no reader has been handed yet.
    pub unread_reviews: Vec<u64>,
    /// A client brought the deadline forward; the poll in flight must not put
    /// it back.
    pub poked: bool,
    /// When the next round is due.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_poll: Option<Timestamp>,
    /// Consecutive failed rounds, which drive the backoff.
    pub failures: u32,
    /// When the checks were last read. A round that could not read them leaves
    /// it alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<Timestamp>,
    /// When the last round ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_polled: Option<Timestamp>,
    /// The most recent poll failure.
    pub last_error: String,
    /// When the last watch stopped pointing here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unreferenced: Option<Timestamp>,
}

/// Stores a raw job log and says where, or `None` when it could not.
pub type SaveLog = fn(&PrState, &JobResult, &str) -> Option<PathBuf>;

/// Stores a raw log beside the rest of shuck's cache for this PR: the file
/// `shuck logs` reuses, so the monitor warms that cache as it reports.
#[must_use]
pub fn cache_log(st: &PrState, job: &JobResult, raw: &str) -> Option<PathBuf> {
    use shuck_gh::cache::{job_log_path, save_job_log};
    save_job_log(&st.owner, &st.repo, st.number, job.id, job.run_attempt, raw).ok()?;
    job_log_path(&st.owner, &st.repo, st.number, job.id, job.run_attempt).ok()
}

/// Turns GitHub's state into events for one target at a time.
pub struct Poller {
    /// Where the answers come from.
    pub client: Box<dyn GitHub>,
    /// Lines of the file around a review comment; 0 for the default.
    pub context_lines: usize,
    /// Where a drilled log is kept.
    pub save_log: SaveLog,
    /// Receives diagnostics.
    pub log: crate::daemon::Log,
}

impl Poller {
    /// Runs one round and returns the updated state with the events it made. It
    /// never fails: a failed round is itself reported, once.
    #[must_use]
    pub fn poll(&self, mut st: PrState, now: Timestamp) -> (PrState, Vec<Event>) {
        let pr = match self.client.get_pr(&st.owner, &st.repo, st.number) {
            Ok(pr) => pr,
            Err(err) => return fail(st, now, &format!("{err:#}")),
        };
        st.title.clone_from(&pr.title);
        let mut events = lifecycle_event(&mut st, &pr, now);
        st.last_error.clear();
        events.extend(self.ci_events(&mut st, &pr, now));
        events.extend(self.review_events(&mut st, &pr, now));
        st.failures = 0;
        st.last_polled = Some(now);
        st.next_poll = Some(after(now, self.interval(&st, &pr, now)));
        (st, events)
    }

    /// The next poll delay: close while a run is in flight, a glance for an open
    /// PR at rest, barely at all once merged. Low quota stretches everything.
    fn interval(&self, st: &PrState, pr: &Pr, now: Timestamp) -> SignedDuration {
        let d = match pr.lifecycle() {
            "merged" | "closed" => DORMANT_INTERVAL,
            _ if st.running > 0 => ACTIVE_INTERVAL,
            _ if st.verdict.is_empty()
                && st.pushed.is_some_and(|at| since(now, at) < FRESH_FOR) =>
            {
                ACTIVE_INTERVAL
            }
            _ => IDLE_INTERVAL,
        };
        let low = self.client.rate_remaining().is_ok_and(|(left, _)| left < LOW_RATE_THRESHOLD);
        if low { d.saturating_mul(2) } else { d }
    }

    /// The CI half: notice a new head, drill what newly went red, and report the
    /// verdict once per commit.
    fn ci_events(&self, st: &mut PrState, pr: &Pr, now: Timestamp) -> Vec<Event> {
        if pr.head_sha.is_empty() {
            return Vec::new();
        }
        if pr.head_sha != st.head_sha {
            // A push invalidates every CI conclusion held.
            st.pushed = (!st.head_sha.is_empty()).then_some(now);
            st.head_sha.clone_from(&pr.head_sha);
            st.announced = false;
            st.verdict.clear();
            st.running = 0;
            st.pending = 0;
            st.green = false;
            st.checked = None;
            st.failing.clear();
            st.reported_jobs.clear();
            st.reported_checks.clear();
        }
        let jobs = match self.client.list_jobs(&st.owner, &st.repo, &pr.head_sha) {
            Ok(jobs) => jobs,
            Err(err) => {
                self.log.line(&format!("list jobs for {}: {err:#}", st.target));
                // Not known to be green any more, and not checked just now.
                st.green = false;
                st.last_error = format!("could not read the checks: {err:#}");
                return Vec::new();
            }
        };
        st.running = jobs.running.len();
        if st.running > 0 {
            // In flight again after a verdict means a re-run: the commit is open
            // for judgement again. Seeing it run is also what lets a later round
            // call it green.
            st.verdict.clear();
            st.announced = true;
        }
        // Losing these costs the verdict some precision, not the round its point.
        let other = self.client.other_checks(&st.owner, &st.repo, &pr.head_sha);
        let complete = other.is_ok();
        let mut other = other.unwrap_or_else(|err| {
            self.log.line(&format!("other checks for {}: {err:#}", st.target));
            st.last_error = format!("could not read the checks of other apps: {err:#}");
            Others::default()
        });
        other.failed.extend(jobs.broken.iter().cloned());
        if complete {
            st.checked = Some(now);
            st.pending = other.pending.len();
        }
        let red = jobs.failed.iter().map(|j| &j.name).chain(other.failed.iter().map(|c| &c.name));
        let mut red: BTreeSet<String> = red.cloned().collect();
        if !complete {
            // What could not be read is as red as it last was.
            red.extend(std::mem::take(&mut st.failing));
        }
        st.failing = red.into_iter().collect();
        st.green = complete
            && jobs.passed.saturating_add(other.passed) > 0
            && st.running == 0
            && st.pending == 0
            && st.failing.is_empty()
            && jobs.cancelled.is_empty()
            && jobs.unverified.is_empty();

        // A verdict stands only while what it was based on does: an outside
        // check can go red after the last job, and a re-run can turn green
        // between two rounds.
        let gone_red =
            matches!(st.verdict.as_str(), "passed" | "finished") && !other.failed.is_empty();
        // What was only "finished" is news again once the check that never ran
        // has run and passed.
        let gone_green = match st.verdict.as_str() {
            "failed" => complete && st.running == 0 && st.failing.is_empty(),
            "finished" => st.green,
            _ => false,
        };
        if gone_red || gone_green {
            st.verdict.clear();
            st.announced = true;
        }

        let mut events = self.failure_events(st, pr, &jobs, now);
        // Without the outside checks "all passed" would be a guess, and one
        // nothing takes back. The next round asks again.
        if complete {
            events.extend(verdict_event(st, pr, &jobs, &other.failed, now));
        }
        events
    }

    /// One event per workflow run, not one per job.
    ///
    /// A run is reported when it has finished, so an agent is handed everything
    /// that went wrong in it at once. Two things override that: a job that failed
    /// inside [`FAST_FAIL_WINDOW`], and a run past [`RUN_STALL_AFTER`].
    /// Cancelled jobs never make an event of their own; they are a note on their
    /// run's. Only new failures are drilled: a log is the one expensive call.
    fn failure_events(&self, st: &mut PrState, pr: &Pr, jobs: &Jobs, now: Timestamp) -> Vec<Event> {
        let mut events = Vec::new();
        for group in group_runs(jobs) {
            let hold = !group.running.is_empty() && !group.stalled(now);
            let mut fresh = Vec::new();
            for job in &group.failed {
                let key = format!("{}/{}", job.id, job.run_attempt);
                if st.reported_jobs.contains(&key) || (hold && !early_failure(job)) {
                    continue;
                }
                st.reported_jobs.push(key);
                fresh.push(*job);
            }
            if fresh.is_empty() {
                continue;
            }
            // Never fewer than are failed now, or the oldest would be news again.
            let keep = crate::sets::MAX_REMEMBERED.max(jobs.failed.len());
            st.reported_jobs = trim_job_keys(std::mem::take(&mut st.reported_jobs), keep);
            "failed".clone_into(&mut st.verdict);
            events.push(self.run_failure_event(st, pr, &group, &fresh, now));
        }
        events
    }

    fn run_failure_event(
        &self,
        st: &PrState,
        pr: &Pr,
        group: &RunGroup<'_>,
        jobs: &[&JobResult],
        now: Timestamp,
    ) -> Event {
        let mut body = String::new();
        for (i, job) in jobs.iter().enumerate() {
            if jobs.len() > 1 {
                let gap = if i > 0 { "\n" } else { "" };
                let _ = writeln!(body, "{gap}▸ {}", job.name);
            }
            let _ = writeln!(body, "{}", self.failure_body(st, job));
        }
        if let Some(note) = group.pending_note() {
            let _ = writeln!(body, "\n{note}");
        }

        let (what, url) = match jobs {
            [job] => {
                let verb = if model::is_cancelled_conclusion(&job.conclusion) {
                    "was cancelled"
                } else {
                    "failed"
                };
                let url = format!(
                    "https://github.com/{}/{}/actions/runs/{}/job/{}",
                    st.owner, st.repo, job.run_id, job.id
                );
                (format!("{} {verb}", job.name), url)
            }
            _ if group.run_id != 0 => (
                format!("{} failed", count(jobs.len(), "job")),
                format!(
                    "https://github.com/{}/{}/actions/runs/{}",
                    st.owner, st.repo, group.run_id
                ),
            ),
            _ => (format!("{} failed", count(jobs.len(), "job")), checks_url(st)),
        };
        let prefix = if group.workflow.is_empty() {
            String::new()
        } else {
            format!("{} — ", group.workflow)
        };
        let title = format!("{prefix}{what} on {} — {}", short_sha(&pr.head_sha), pr.title);
        Event { body, url, ..Event::new(now, Kind::CiFailed, &st.target, title) }
    }

    /// The text an agent is handed for a failed job: a short log whole, a long
    /// one rendered the way `shuck logs` renders it, and either way the path of
    /// the raw log. A log that cannot be downloaded still makes an event.
    fn failure_body(&self, st: &PrState, job: &JobResult) -> String {
        let raw = match self.client.job_log(&st.owner, &st.repo, job.id) {
            Ok(raw) => raw,
            Err(err) => return format!("(logs unavailable: {err:#})"),
        };
        let path = (self.save_log)(st, job, &raw);
        let body = if raw.len() > WHOLE_LOG_LIMIT {
            distilled(job, raw)
        } else {
            logs::strip_timestamps(&raw).trim_end_matches('\n').to_owned()
        };
        let (body, _) = distil::cap_summary(&body, SUMMARY_LIMIT, "… trimmed.");
        let refetch = format!("shuck logs {}/{} {}", st.owner, st.repo, st.number);
        path.map_or_else(
            || format!("{body}\n\nFull log: {refetch}"),
            |p| {
                format!(
                    "{body}\n\nFull log on disk: {}\n(or re-fetch it with: {refetch})",
                    p.display()
                )
            },
        )
    }

    /// The review half. It leads with the cheap fingerprint: while that is
    /// unchanged a round costs one small query instead of two listings.
    fn review_events(&self, st: &mut PrState, pr: &Pr, now: Timestamp) -> Vec<Event> {
        let fingerprint = match self.client.reviews_fingerprint(&st.owner, &st.repo, st.number) {
            Ok(fp) => fp,
            Err(err) => {
                self.log.line(&format!("reviews fingerprint for {}: {err:#}", st.target));
                return Vec::new();
            }
        };
        if fingerprint == st.review_fingerprint {
            return Vec::new();
        }
        if st.review_fingerprint.is_empty() {
            // A PR's existing history is the state of the world, not news.
            self.seed_review_watermarks(st, fingerprint);
            return Vec::new();
        }
        let reviews = self.submitted_review_events(st, now);
        let comments = self.comment_events(st, pr, now);
        // The fingerprint gates the listings, so it only advances once both ran:
        // advancing after a failed fetch would close the gate on a review nobody
        // ever heard about.
        if reviews.is_some() && comments.is_some() {
            st.review_fingerprint = fingerprint;
        }
        reviews.into_iter().chain(comments).flatten().collect()
    }

    /// Records where a PR's review history already stands. Every mark is a
    /// timestamp GitHub stamped: a local clock that runs fast would swallow every
    /// review inside the skew. A listing that fails leaves the fingerprint empty,
    /// so the next poll seeds again.
    fn seed_review_watermarks(&self, st: &mut PrState, fingerprint: String) {
        let listed = self.client.pr_reviews_since(&st.owner, &st.repo, st.number, None).and_then(
            |reviews| {
                let comments =
                    self.client.pr_review_comments_since(&st.owner, &st.repo, st.number, None)?;
                Ok((reviews, comments))
            },
        );
        let (reviews, comments) = match listed {
            Ok(both) => both,
            Err(err) => {
                self.log.line(&format!("seed reviews for {}: {err:#}", st.target));
                return;
            }
        };
        let mut seen: BTreeSet<u64> = st.reported_reviews.iter().copied().collect();
        for review in reviews {
            seen.insert(review.id);
            st.reviews_since = st.reviews_since.max(review.submitted_at);
        }
        st.reported_reviews = trim_ids(seen);
        let mut seen: BTreeSet<u64> = st.reported_comments.iter().copied().collect();
        for comment in comments {
            seen.insert(comment.id);
            st.comments_since = st.comments_since.max(comment.created_at);
        }
        st.reported_comments = trim_ids(seen);
        st.review_fingerprint = fingerprint;
    }

    /// Reviews submitted since the last round, or `None` when the listing failed.
    fn submitted_review_events(&self, st: &mut PrState, now: Timestamp) -> Option<Vec<Event>> {
        let since = st.reviews_since.map(query_from);
        let reviews = match self.client.pr_reviews_since(&st.owner, &st.repo, st.number, since) {
            Ok(reviews) => reviews,
            Err(err) => {
                self.log.line(&format!("reviews for {}: {err:#}", st.target));
                return None;
            }
        };
        let mut seen: BTreeSet<u64> = st.reported_reviews.iter().copied().collect();
        let mut events = Vec::new();
        for review in reviews {
            if !seen.insert(review.id) {
                continue;
            }
            st.reviews_since = st.reviews_since.max(review.submitted_at);
            let input = distil::ReviewInput {
                reviewer: review.user_login,
                state: review.state,
                body: review.body,
                ..Default::default()
            };
            let res = distil::review(&input);
            let (body, _) = distil::cap_summary(&res.summary, SUMMARY_LIMIT, "… truncated.");
            let title =
                format!("{} {} on {}", res.reviewer, verdict_phrase(&res.verdict), st.target);
            events.push(Event {
                body,
                url: pr_url(&st.owner, &st.repo, st.number),
                association: review.association,
                ..Event::new(now, Kind::ReviewSubmitted, &st.target, title)
            });
        }
        st.reported_reviews = trim_ids(seen);
        Some(events)
    }

    /// Inline comments left since the last round, or `None` when the listing
    /// failed. Each carries its diff hunk and the lines around it at the head.
    fn comment_events(&self, st: &mut PrState, pr: &Pr, now: Timestamp) -> Option<Vec<Event>> {
        let since = st.comments_since.map(query_from);
        let listed = self.client.pr_review_comments_since(&st.owner, &st.repo, st.number, since);
        let comments = match listed {
            Ok(comments) => comments,
            Err(err) => {
                self.log.line(&format!("review comments for {}: {err:#}", st.target));
                return None;
            }
        };
        let mut seen: BTreeSet<u64> = st.reported_comments.iter().copied().collect();
        let mut events = Vec::new();
        for comment in comments {
            if !seen.insert(comment.id) {
                continue;
            }
            st.comments_since = st.comments_since.max(comment.created_at);
            events.push(self.comment_event(st, pr, comment, now));
        }
        st.reported_comments = trim_ids(seen);
        Some(events)
    }

    fn comment_event(&self, st: &PrState, pr: &Pr, rc: ReviewComment, now: Timestamp) -> Event {
        let id = rc.id;
        let association = rc.association.clone();
        let input = distil::ReviewCommentInput {
            thread: self.thread(st, &rc),
            file_content: self.file_at_head(st, pr, &rc),
            reviewer: rc.user_login,
            path: rc.path,
            line: rc.line,
            start_line: rc.start_line,
            side: rc.side,
            body: rc.body,
            diff_hunk: rc.diff_hunk,
            context_lines: self.context_lines,
        };
        let res = distil::review_comment(&input);
        let (body, _) = distil::cap_summary(&res.summary, SUMMARY_LIMIT, "… truncated.");
        let mut title = format!("{} commented on {}", res.reviewer, res.path);
        if !res.lines.is_empty() {
            let _ = write!(title, ":{}", res.lines);
        }
        Event {
            body,
            url: format!("{}#discussion_r{id}", pr_url(&st.owner, &st.repo, st.number)),
            association,
            ..Event::new(now, Kind::ReviewComment, &st.target, title)
        }
    }

    /// The earlier comments of a reply's thread: a reply read without what it
    /// replies to is close to meaningless.
    fn thread(&self, st: &PrState, rc: &ReviewComment) -> Vec<distil::ThreadComment> {
        if rc.in_reply_to == 0 {
            return Vec::new();
        }
        let listed = self.client.pr_comment_thread(&st.owner, &st.repo, st.number, rc.in_reply_to);
        listed
            .inspect_err(|err| self.log.line(&format!("thread for comment {}: {err:#}", rc.id)))
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.id != rc.id)
            .map(|c| distil::ThreadComment { author: c.user_login, body: c.body })
            .collect()
    }

    /// The commented file at the commit the comment is anchored to, or "". Only
    /// "no such file" degrades quietly; a broken fetch is logged.
    fn file_at_head(&self, st: &PrState, pr: &Pr, rc: &ReviewComment) -> String {
        if rc.path.is_empty() || rc.line == 0 || rc.side.eq_ignore_ascii_case("LEFT") {
            return String::new();
        }
        let at = if rc.commit_id.is_empty() { &pr.head_sha } else { &rc.commit_id };
        match self.client.file_content(&st.owner, &st.repo, &rc.path, at) {
            Ok(content) => String::from_utf8_lossy(&content.unwrap_or_default()).into_owned(),
            Err(err) => {
                self.log.line(&format!(
                    "file {} at {} for comment {}: {err:#}",
                    rc.path,
                    short_sha(at),
                    rc.id
                ));
                String::new()
            }
        }
    }
}

/// The failing steps of a long log, rendered as `shuck logs` renders them.
fn distilled(job: &JobResult, raw: String) -> String {
    let res = distil::ci_failure(&distil::Input {
        job_name: job.name.clone(),
        job_conclusion: job.conclusion.clone(),
        steps: job.steps.clone(),
        raw_log: raw,
        options: distil::Options::default(),
    });
    let job = JobResult { failed_steps: res.failed_steps, ..job.clone() };
    render::job_text(&job).trim().to_owned()
}

/// Records a failed round. The first failure is reported; the same one again
/// only lengthens the backoff.
fn fail(mut st: PrState, now: Timestamp, message: &str) -> (PrState, Vec<Event>) {
    st.failures = st.failures.saturating_add(1);
    st.last_polled = Some(now);
    st.next_poll = Some(after(now, backoff(st.failures)));
    let known = crate::daemon::same_error(&st.last_error, message);
    message.clone_into(&mut st.last_error);
    if known {
        return (st, Vec::new());
    }
    let title = format!("could not check {}", st.target);
    let event =
        Event { body: message.to_owned(), ..Event::new(now, Kind::Error, &st.target, title) };
    (st, vec![event])
}

/// Grows the retry delay threefold per failure, up to [`MAX_BACKOFF`].
fn backoff(failures: u32) -> SignedDuration {
    let factor = 3_i32.saturating_pow(failures.saturating_sub(1));
    ACTIVE_INTERVAL.saturating_mul(factor).min(MAX_BACKOFF)
}

/// A PR moving between open, draft, merged and closed. The first sighting is not
/// news.
fn lifecycle_event(st: &mut PrState, pr: &Pr, now: Timestamp) -> Vec<Event> {
    let life = pr.lifecycle();
    if life.is_empty() || life == st.lifecycle {
        return Vec::new();
    }
    let previous = std::mem::replace(&mut st.lifecycle, life.to_owned());
    if previous.is_empty() {
        return Vec::new();
    }
    let title = format!("{} is now {life} — {}", st.target, pr.title);
    vec![Event {
        url: pr_url(&st.owner, &st.repo, st.number),
        ..Event::new(now, Kind::PrState, &st.target, title)
    }]
}

/// One workflow run's jobs as a single round saw them. Grouped by attempt, or an
/// old attempt's failures would suppress a re-run's.
#[derive(Default)]
struct RunGroup<'a> {
    run_id: u64,
    workflow: String,
    started: Option<Timestamp>,
    failed: Vec<&'a JobResult>,
    cancelled: Vec<&'a JobResult>,
    running: Vec<&'a RunningJob>,
}

impl RunGroup<'_> {
    /// Whether the run has gone on so long that waiting is no longer a wait.
    fn stalled(&self, now: Timestamp) -> bool {
        self.started.is_some_and(|at| since(now, at) > RUN_STALL_AFTER)
    }

    /// What else the run did that its failures do not cover. A cancelled job is a
    /// check that did not happen, not one that passed.
    fn pending_note(&self) -> Option<String> {
        let mut parts = Vec::new();
        if !self.cancelled.is_empty() {
            let names = names(self.cancelled.iter().map(|j| j.name.as_str()));
            parts.push(format!("{} cancelled ({names})", count(self.cancelled.len(), "job")));
        }
        if !self.running.is_empty() {
            let names = names(self.running.iter().map(|j| j.name.as_str()));
            parts.push(format!("{} still running ({names})", count(self.running.len(), "job")));
        }
        (!parts.is_empty()).then(|| format!("Also in this run: {}.", parts.join("; ")))
    }
}

/// Buckets a round's jobs by run attempt, in a stable order.
fn group_runs(jobs: &Jobs) -> Vec<RunGroup<'_>> {
    fn at<'m, 'a>(
        groups: &'m mut BTreeMap<(u64, u64), RunGroup<'a>>,
        key: (u64, u64),
        workflow: &str,
        started: Option<Timestamp>,
    ) -> &'m mut RunGroup<'a> {
        let group = groups.entry(key).or_default();
        group.run_id = key.0;
        // Any member of the run can supply what the others left blank.
        if group.workflow.is_empty() {
            workflow.clone_into(&mut group.workflow);
        }
        group.started = group.started.or(started);
        group
    }
    let mut groups = BTreeMap::new();
    for j in &jobs.failed {
        at(&mut groups, (j.run_id, j.run_attempt), &j.workflow_name, j.run_started_at)
            .failed
            .push(j);
    }
    for j in &jobs.cancelled {
        at(&mut groups, (j.run_id, j.run_attempt), &j.workflow_name, j.run_started_at)
            .cancelled
            .push(j);
    }
    for j in &jobs.running {
        at(&mut groups, (j.run_id, j.run_attempt), &j.workflow_name, j.run_started_at)
            .running
            .push(j);
    }
    groups.into_values().collect()
}

/// Whether a job went red soon enough to be worth not waiting. Unknown timings
/// read as "not early", which costs promptness rather than accuracy.
fn early_failure(job: &JobResult) -> bool {
    let (Some(start), Some(end)) = (job.run_started_at, job.completed_at) else { return false };
    let took = since(end, start);
    took >= SignedDuration::ZERO && took <= FAST_FAIL_WINDOW
}

/// The moment every check on a head commit has finished, once per commit.
///
/// Nothing in the API says "green": it is inferred from having watched checks
/// run and then stop, or from having watched the push they are for. A commit
/// whose checks were over before the watch began stays silent, which is right:
/// that is a fact, not news.
fn verdict_event(
    st: &mut PrState,
    pr: &Pr,
    jobs: &Jobs,
    other: &[OtherCheck],
    now: Timestamp,
) -> Option<Event> {
    if !jobs.running.is_empty() {
        return None;
    }
    let sha = short_sha(&pr.head_sha);
    // One that went green and red again is news again.
    st.reported_checks.retain(|name| other.iter().any(|c| c.name == *name));
    let other: Vec<&OtherCheck> =
        other.iter().filter(|c| !st.reported_checks.contains(&c.name)).collect();
    if !other.is_empty() {
        // No logs to drill, but the verdict must still say so.
        "failed".clone_into(&mut st.verdict);
        st.reported_checks.extend(other.iter().map(|c| c.name.clone()));
        let title =
            format!("{} failed on {sha} — {}", count(other.len(), "non-Actions check"), pr.title);
        return Some(Event {
            body: render_other_checks(&other),
            url: checks_url(st),
            ..Event::new(now, Kind::CiFailed, &st.target, title)
        });
    }
    let watched = st.announced || st.pushed.is_some_and(|at| since(now, at) >= SETTLED_AFTER);
    if !jobs.failed.is_empty() || !st.failing.is_empty() || !watched || !st.verdict.is_empty() {
        return None;
    }
    // Another app is still at it, and may yet say no.
    if st.pending > 0 {
        return None;
    }
    // A cancelled job is a check that never ran, and so is a run that waits for
    // an approval. "All checks passed" over the top of one is the most
    // misleading thing this could tell an agent about to merge, so the headline
    // says what happened instead.
    let (kind, verdict, title, body) = if st.green {
        let title = format!("all checks passed on {sha} — {}", pr.title);
        (Kind::CiPassed, "passed", title, String::new())
    } else {
        let missing: Vec<&str> = jobs
            .cancelled
            .iter()
            .map(|j| j.name.as_str())
            .chain(jobs.unverified.iter().map(String::as_str))
            .collect();
        if missing.is_empty() {
            return None;
        }
        (
            Kind::CiFinished,
            // Not "passed": the status line and the next round must not take
            // this for green.
            "finished",
            format!(
                "checks finished on {sha} — nothing failed, {} did not run to the end — {}",
                count(missing.len(), "check"),
                pr.title
            ),
            format!("Not verified: {}.\n", names(missing.into_iter())),
        )
    };
    verdict.clone_into(&mut st.verdict);
    Some(Event { body, url: checks_url(st), ..Event::new(now, kind, &st.target, title) })
}

/// Where a query starts for a watermark: [`WATERMARK_SLACK`] before it.
fn query_from(watermark: Timestamp) -> Timestamp {
    after(watermark, -WATERMARK_SLACK)
}

/// Job names for a note, sorted and capped so a matrix does not fill the line.
fn names<'a>(all: impl Iterator<Item = &'a str>) -> String {
    const MOST: usize = 3;
    let mut all: Vec<&str> = all.collect();
    all.sort_unstable();
    let more = all.len().saturating_sub(MOST);
    all.truncate(MOST);
    let listed = all.join(", ");
    if more == 0 { listed } else { format!("{listed} and {more} more") }
}

/// A pull request's page.
#[must_use]
pub fn pr_url(owner: &str, repo: &str, number: u64) -> String {
    format!("https://github.com/{owner}/{repo}/pull/{number}")
}

fn checks_url(st: &PrState) -> String {
    format!("{}/checks", pr_url(&st.owner, &st.repo, st.number))
}

fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn verdict_phrase(verdict: &str) -> &'static str {
    match verdict {
        "approved" => "approved",
        "changes_requested" => "requested changes",
        _ => "commented",
    }
}

/// The non-Actions checks that failed. Their details URL is the whole story.
fn render_other_checks(other: &[&OtherCheck]) -> String {
    let mut lines = Vec::new();
    for check in other {
        lines.push(format!("{}: {}", check.name, check.conclusion));
        if !check.url.is_empty() {
            lines.push(format!("  {}", check.url));
        }
    }
    lines.join("\n")
}

#[cfg(test)]
#[path = "poll_tests.rs"]
mod tests;
