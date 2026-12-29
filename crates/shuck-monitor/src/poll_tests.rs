//! What a poll round reports, when it waits, and what it costs.

use shuck_core::model::{JobResult, OtherCheck, Pr, RunningJob};

use super::*;
use crate::{
    event::Severity,
    github::{Review, ReviewComment},
    testing::Fake,
};

fn now() -> Timestamp {
    "2026-07-24T12:00:00Z".parse().unwrap()
}

fn at(secs: i64) -> Timestamp {
    now().checked_add(SignedDuration::from_secs(secs)).unwrap()
}

fn open_pr() -> Pr {
    Pr {
        owner: "o".into(),
        repo: "r".into(),
        number: 7,
        title: "Add the thing".into(),
        head_sha: "abc1234def".into(),
        state: "open".into(),
        ..Pr::default()
    }
}

/// A target seen before, whose checks were green.
fn seen() -> PrState {
    PrState {
        target: "o/r#7".into(),
        owner: "o".into(),
        repo: "r".into(),
        number: 7,
        head_sha: "abc1234def".into(),
        announced: true,
        verdict: "passed".into(),
        lifecycle: "open".into(),
        review_fingerprint: "fp-1".into(),
        reviews_since: Some(at(-3600)),
        comments_since: Some(at(-3600)),
        ..PrState::default()
    }
}

/// The same with its run in flight.
fn going() -> PrState {
    PrState { verdict: String::new(), ..seen() }
}

fn fake() -> Fake {
    let fake = Fake::new();
    fake.set(|c| {
        c.pr = open_pr();
        c.fingerprint = "fp-1".into();
        c.job_log = "2026-07-24T12:00:00.0000000Z ##[group]Run make\n\
                     2026-07-24T12:00:00.0000000Z ##[endgroup]\n\
                     2026-07-24T12:00:01.0000000Z ##[error]it broke\n"
            .into();
    });
    fake
}

fn poll(fake: &Fake, st: PrState, when: Timestamp) -> (PrState, Vec<Event>) {
    let poller = Poller {
        client: Box::new(fake.clone()),
        context_lines: 0,
        save_log: |_, _, _| None,
        log: crate::daemon::Log::default(),
    };
    poller.poll(st, when)
}

/// A job of run `run` that went red `after` seconds into it.
fn failed(id: u64, run: u64, name: &str, after: i64) -> JobResult {
    JobResult {
        id,
        run_id: run,
        name: name.into(),
        status: "completed".into(),
        conclusion: "failure".into(),
        run_attempt: 1,
        workflow_name: "CI".into(),
        run_started_at: Some(now()),
        completed_at: Some(at(after)),
        ..JobResult::default()
    }
}

fn cancelled(id: u64, run: u64, name: &str) -> JobResult {
    JobResult { conclusion: "cancelled".into(), ..failed(id, run, name, 300) }
}

fn running(run: u64, name: &str) -> RunningJob {
    RunningJob {
        name: name.into(),
        status: "in_progress".into(),
        workflow_name: "CI".into(),
        run_id: run,
        run_attempt: 1,
        run_started_at: Some(now()),
    }
}

fn of(events: &[Event], kind: Kind) -> Vec<&Event> {
    events.iter().filter(|e| e.kind == kind).collect()
}

#[test]
fn a_runs_failures_wait_for_the_rest_of_their_run() {
    let fake = fake();
    fake.set(|c| {
        c.failed = vec![failed(1, 99, "test", 300), failed(2, 99, "build", 360)];
        c.running = vec![running(99, "docs")];
    });
    let (st, events) = poll(&fake, going(), at(420));
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(fake.calls("job_log"), 0, "a held failure must not cost a log");

    fake.set(|c| c.running.clear());
    let (_, events) = poll(&fake, st, at(480));
    let red = of(&events, Kind::CiFailed);
    assert_eq!(red.len(), 1);
    assert!(red[0].title.contains("2 jobs failed"), "{}", red[0].title);
    assert!(red[0].body.contains("test") && red[0].body.contains("build"));
    assert_eq!(red[0].severity(), Severity::Action);
}

#[test]
fn an_early_failure_does_not_wait_and_is_not_repeated() {
    let fake = fake();
    fake.set(|c| {
        c.failed = vec![failed(1, 99, "lint", 40)];
        c.running = vec![running(99, "test")];
    });
    let (st, events) = poll(&fake, going(), at(60));
    let red = of(&events, Kind::CiFailed);
    assert_eq!(red.len(), 1);
    assert!(red[0].title.contains("lint failed"), "{}", red[0].title);
    assert!(red[0].body.contains("still running"), "{}", red[0].body);

    fake.set(|c| {
        c.failed.push(failed(2, 99, "test", 360));
        c.running.clear();
    });
    let (_, events) = poll(&fake, st, at(420));
    let red = of(&events, Kind::CiFailed);
    assert_eq!(red.len(), 1);
    assert!(!red[0].title.contains("lint"), "{}", red[0].title);
    assert_eq!(fake.calls("job_log"), 2, "each log is downloaded once");
}

#[test]
fn a_slow_run_does_not_hold_another_runs_failures() {
    let fake = fake();
    fake.set(|c| {
        c.failed = vec![failed(1, 99, "test", 300)];
        c.running = vec![running(100, "Analyze")];
    });
    let (_, events) = poll(&fake, going(), at(360));
    assert_eq!(of(&events, Kind::CiFailed).len(), 1, "{events:?}");
}

#[test]
fn cancelled_jobs_are_a_note_and_not_an_event() {
    let fake = fake();
    fake.set(|c| {
        c.failed = vec![failed(1, 99, "test", 300)];
        c.cancelled = vec![cancelled(2, 99, "build"), cancelled(3, 99, "docs")];
    });
    let (_, events) = poll(&fake, going(), at(360));
    let red = of(&events, Kind::CiFailed);
    assert_eq!(red.len(), 1);
    assert!(red[0].body.contains("cancelled"), "{}", red[0].body);
    assert!(red[0].body.contains("build") && red[0].body.contains("docs"));
}

#[test]
fn a_cancelled_run_is_never_called_passing() {
    let fake = fake();
    fake.set(|c| c.cancelled = vec![cancelled(2, 99, "build")]);
    let (st, events) = poll(&fake, going(), at(360));
    assert_eq!(of(&events, Kind::CiFailed), Vec::<&Event>::new());
    for event in &events {
        assert!(!event.title.contains("all checks passed"), "{}", event.title);
    }
    assert_eq!(of(&events, Kind::CiFinished).len(), 1, "{events:?}");
    assert!(events[0].body.contains("build"), "{events:?}");
    assert_eq!((st.verdict.as_str(), st.green), ("finished", false));
    let (st, again) = poll(&fake, st, at(420));
    assert!(again.is_empty(), "a verdict is said once: {again:?}");

    // Another app going red after it is still news.
    fake.set(|c| c.other = vec![vercel()]);
    let (st, events) = poll(&fake, st, at(480));
    assert_eq!(of(&events, Kind::CiFailed).len(), 1, "{events:?}");
    assert_eq!(st.verdict, "failed");
}

#[test]
fn a_cancelled_job_that_is_run_again_and_passes_is_news() {
    let fake = fake();
    fake.set(|c| {
        c.passed = 1;
        c.cancelled = vec![cancelled(2, 99, "build")];
    });
    let (st, _) = poll(&fake, going(), at(360));
    assert_eq!(st.verdict, "finished");
    fake.set(|c| {
        c.passed = 2;
        c.cancelled.clear();
    });
    let (st, events) = poll(&fake, st, at(420));
    assert_eq!(of(&events, Kind::CiPassed).len(), 1, "{events:?}");
    assert_eq!((st.verdict.as_str(), st.green), ("passed", true));
    assert!(poll(&fake, st, at(480)).1.is_empty(), "once");
}

#[test]
fn a_stalled_run_reports_what_it_has() {
    let fake = fake();
    fake.set(|c| {
        c.failed = vec![failed(1, 99, "test", 300)];
        c.running = vec![running(99, "wedged")];
    });
    let (st, events) = poll(&fake, going(), at(29 * 60));
    assert!(events.is_empty(), "{events:?}");
    let (_, events) = poll(&fake, st, at(31 * 60));
    assert_eq!(of(&events, Kind::CiFailed).len(), 1);
}

#[test]
fn unknown_timings_wait() {
    let fake = fake();
    fake.set(|c| {
        let bare = JobResult { run_started_at: None, completed_at: None, ..failed(1, 99, "t", 1) };
        c.failed = vec![bare];
        c.running = vec![RunningJob { run_started_at: None, ..running(99, "docs") }];
    });
    let (st, events) = poll(&fake, going(), at(60));
    assert!(events.is_empty(), "{events:?}");
    fake.set(|c| c.running.clear());
    assert_eq!(of(&poll(&fake, st, at(120)).1, Kind::CiFailed).len(), 1);
}

#[test]
fn a_re_run_is_judged_on_its_own_attempt() {
    let fake = fake();
    fake.set(|c| c.failed = vec![failed(1, 99, "test", 300)]);
    let (st, events) = poll(&fake, going(), at(360));
    assert_eq!(of(&events, Kind::CiFailed).len(), 1);
    // The second attempt is its own run: the same job failing again is news.
    fake.set(|c| {
        c.failed = vec![JobResult { run_attempt: 2, ..failed(1, 99, "test", 900) }];
    });
    let (_, events) = poll(&fake, st, at(960));
    assert_eq!(of(&events, Kind::CiFailed).len(), 1, "{events:?}");
}

#[test]
fn already_green_at_first_sight_is_known_and_not_said() {
    let fake = fake();
    fake.set(|c| c.passed = 3);
    let first = PrState {
        target: "o/r#7".into(),
        owner: "o".into(),
        repo: "r".into(),
        number: 7,
        ..PrState::default()
    };
    let (st, events) = poll(&fake, first, at(60));
    assert!(of(&events, Kind::CiPassed).is_empty(), "{events:?}");
    assert!(st.green);
    fake.set(|c| c.cancelled = vec![failed(1, 99, "test", 60)]);
    assert!(!poll(&fake, st.clone(), at(120)).0.green, "a cancelled check did not pass");
    fake.set(|c| {
        c.cancelled.clear();
        c.running = vec![running(100, "test")];
    });
    assert!(!poll(&fake, st.clone(), at(120)).0.green, "one in flight has not passed");
    fake.set(|c| {
        c.running.clear();
        c.passed = 0;
    });
    assert!(!poll(&fake, st, at(120)).0.green, "no checks at all is not a pass");
}

fn vercel() -> OtherCheck {
    OtherCheck { name: "vercel".into(), conclusion: "failure".into(), url: String::new() }
}

#[test]
fn an_outside_check_that_goes_red_late_is_still_said() {
    let fake = fake();
    fake.set(|c| c.running = vec![running(99, "test")]);
    let (st, _) = poll(&fake, going(), at(60));
    fake.set(|c| {
        c.running.clear();
        c.passed = 1;
    });
    let (st, events) = poll(&fake, st, at(120));
    assert_eq!(of(&events, Kind::CiPassed).len(), 1, "{events:?}");
    fake.set(|c| c.other = vec![vercel()]);
    let (st, events) = poll(&fake, st, at(240));
    assert_eq!(of(&events, Kind::CiFailed).len(), 1, "{events:?}");
    assert_eq!(st.verdict, "failed");
    let (st, events) = poll(&fake, st, at(360));
    assert!(events.is_empty(), "once");
    // Another one is news of its own.
    fake.set(|c| c.other.push(OtherCheck { name: "codecov".into(), ..vercel() }));
    let (st, events) = poll(&fake, st, at(480));
    assert_eq!(of(&events, Kind::CiFailed).len(), 1, "{events:?}");
    assert!(events[0].body.contains("codecov") && !events[0].body.contains("vercel"));
    assert!(poll(&fake, st, at(600)).1.is_empty(), "once");
}

#[test]
fn a_run_that_never_ran_a_job_is_not_a_pass() {
    let fake = fake();
    fake.set(|c| {
        c.passed = 1;
        c.unverified = vec!["CI (waits for approval)".into()];
    });
    let (st, events) = poll(&fake, going(), at(60));
    assert!(of(&events, Kind::CiPassed).is_empty(), "{events:?}");
    assert_eq!(of(&events, Kind::CiFinished).len(), 1, "{events:?}");
    assert!(events[0].body.contains("approval"), "{events:?}");
    assert!(!st.green);
    assert_eq!(st.verdict, "finished");
}

#[test]
fn another_app_still_at_it_holds_the_verdict() {
    let fake = fake();
    fake.set(|c| {
        c.passed = 1;
        c.pending = vec!["vercel".into()];
    });
    let (st, events) = poll(&fake, going(), at(60));
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(crate::Standing::of(&st).verdict, "running");
    fake.set(|c| c.pending.clear());
    assert_eq!(of(&poll(&fake, st, at(120)).1, Kind::CiPassed).len(), 1);
}

#[test]
fn checks_that_cannot_be_read_are_not_passing_nor_just_checked() {
    let fake = fake();
    fake.set(|c| c.passed = 1);
    let (st, _) = poll(&fake, seen(), at(60));
    assert_eq!(crate::Standing::of(&st).verdict, "passing");
    fake.set(|c| c.jobs_err = Some("502".into()));
    let (st, events) = poll(&fake, st, at(120));
    assert!(events.is_empty(), "{events:?}");
    let standing = crate::Standing::of(&st);
    assert_eq!((standing.verdict.as_str(), standing.checked_at), ("unknown", Some(at(60))));
    assert!(st.last_error.contains("502"), "{}", st.last_error);
    fake.set(|c| c.jobs_err = None);
    let (st, _) = poll(&fake, st, at(180));
    assert_eq!((st.green, st.checked, st.last_error.as_str()), (true, Some(at(180)), ""));
}

#[test]
fn checks_that_end_between_two_looks_after_a_push_are_said() {
    let fake = fake();
    fake.set(|c| c.pr.head_sha = "fff0000aaa".into());
    let (st, events) = poll(&fake, seen(), now());
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(st.next_poll, Some(now() + ACTIVE_INTERVAL), "its checks start any moment");
    fake.set(|c| c.passed = 1);
    let (st, events) = poll(&fake, st, at(12));
    assert!(events.is_empty(), "the next workflow may not be listed yet: {events:?}");
    let (st, events) = poll(&fake, st, at(72));
    assert_eq!(of(&events, Kind::CiPassed).len(), 1, "{events:?}");
    assert_eq!(st.next_poll, Some(at(72) + IDLE_INTERVAL));
    // Without any checks the looking stops by itself.
    let (st, _) = poll(&fake, PrState { verdict: String::new(), ..st }, at(400));
    assert_eq!(st.next_poll, Some(at(400) + IDLE_INTERVAL));
}

#[test]
fn nothing_passes_while_the_outside_checks_cannot_be_read() {
    let fake = fake();
    fake.set(|c| {
        c.running = vec![running(99, "test")];
        c.other = vec![vercel()];
    });
    let (st, _) = poll(&fake, going(), at(60));
    fake.set(|c| {
        c.running.clear();
        c.passed = 1;
        c.other_err = Some("502".into());
    });
    let (st, events) = poll(&fake, st, at(120));
    assert!(of(&events, Kind::CiPassed).is_empty(), "{events:?}");
    assert!(!st.green);
    assert_eq!(st.failing, ["vercel"]);
    fake.set(|c| c.other_err = None);
    assert_eq!(of(&poll(&fake, st, at(240)).1, Kind::CiFailed).len(), 1);
}

#[test]
fn a_run_with_no_job_to_show_is_a_failure() {
    let fake = fake();
    fake.set(|c| c.broken = vec![OtherCheck { name: "ci".into(), ..vercel() }]);
    let (st, events) = poll(&fake, going(), at(60));
    assert_eq!(of(&events, Kind::CiFailed).len(), 1, "{events:?}");
    assert_eq!(st.failing, ["ci"]);
}

#[test]
fn a_rerun_that_turned_green_between_rounds_is_seen() {
    let fake = fake();
    fake.set(|c| c.failed = vec![failed(1, 99, "test", 60)]);
    let (st, _) = poll(&fake, going(), at(900));
    assert_eq!(st.verdict, "failed");
    fake.set(|c| {
        c.failed.clear();
        c.passed = 1;
    });
    let (st, events) = poll(&fake, st, at(1000));
    assert_eq!(of(&events, Kind::CiPassed).len(), 1, "{events:?}");
    assert_eq!(st.verdict, "passed");
}

#[test]
fn a_rate_limit_is_said_once_whatever_its_request_id() {
    let fake = fake();
    let refuse = |id: &str| Some(format!("API rate limit exceeded, include the request ID {id}"));
    fake.set(|c| c.pr_err = refuse("AB:1"));
    let (st, events) = poll(&fake, seen(), at(60));
    assert_eq!(of(&events, Kind::Error).len(), 1, "{events:?}");
    fake.set(|c| c.pr_err = refuse("CD:2"));
    let (st, events) = poll(&fake, st, at(120));
    assert!(events.is_empty(), "{events:?}");
    assert!(st.last_error.contains("CD:2"));
}

#[test]
fn green_after_running_is_said_once() {
    let fake = fake();
    fake.set(|c| c.running = vec![running(99, "test")]);
    let (st, events) = poll(&fake, going(), at(60));
    assert!(events.is_empty(), "{events:?}");
    assert_eq!(st.running, 1);
    fake.set(|c| {
        c.running.clear();
        c.passed = 1;
    });
    let (st, events) = poll(&fake, st, at(120));
    assert_eq!(of(&events, Kind::CiPassed).len(), 1, "{events:?}");
    assert_eq!(st.verdict, "passed");
    assert_eq!(poll(&fake, st, at(240)).1, Vec::<Event>::new());
}

#[test]
fn the_first_sighting_says_nothing_about_the_past() {
    let fake = fake();
    fake.set(|c| {
        c.failed = vec![failed(1, 99, "test", -7200)];
        c.reviews = vec![Review {
            id: 5,
            user_login: "ada".into(),
            state: "CHANGES_REQUESTED".into(),
            submitted_at: Some(at(-3600)),
            ..Review::default()
        }];
    });
    let new = PrState {
        target: "o/r#7".into(),
        owner: "o".into(),
        repo: "r".into(),
        number: 7,
        ..PrState::default()
    };
    let (st, events) = poll(&fake, new, now());
    for kind in [Kind::ReviewComment, Kind::ReviewSubmitted] {
        assert!(of(&events, kind).is_empty(), "{events:?}");
    }
    assert_eq!(st.title, "Add the thing");
    let (_, events) = poll(&fake, st, at(90));
    assert!(events.is_empty(), "{events:?}");
}

#[test]
fn a_quiet_round_costs_no_review_listing_and_no_log() {
    let fake = fake();
    let (st, events) = poll(&fake, seen(), now());
    assert!(events.is_empty(), "{events:?}");
    for call in ["pr_reviews_since", "pr_review_comments_since", "job_log"] {
        assert_eq!(fake.calls(call), 0, "{call}");
    }
    assert_eq!(st.next_poll, Some(now() + IDLE_INTERVAL));
}

#[test]
fn a_review_comment_is_reported_once_even_in_the_watermarks_own_second() {
    let fake = fake();
    let comment = |id| ReviewComment {
        id,
        user_login: "ada".into(),
        body: "rename this".into(),
        path: "src/lib.rs".into(),
        created_at: Some(at(10)),
        updated_at: Some(at(10)),
        ..ReviewComment::default()
    };
    fake.set(|c| {
        c.fingerprint = "fp-2".into();
        c.comments = vec![comment(1)];
    });
    let (st, events) = poll(&fake, seen(), at(20));
    assert_eq!(of(&events, Kind::ReviewComment).len(), 1, "{events:?}");
    assert!(events[0].body.contains("rename this"));
    fake.set(|c| {
        c.fingerprint = "fp-3".into();
        c.comments = vec![comment(1), comment(2)];
    });
    let (_, events) = poll(&fake, st, at(40));
    assert_eq!(of(&events, Kind::ReviewComment).len(), 1, "{events:?}");
}

#[test]
fn an_error_is_said_once_and_backed_off_from() {
    let fake = fake();
    fake.set(|c| c.pr_err = Some("boom".into()));
    let (st, events) = poll(&fake, seen(), now());
    assert_eq!(of(&events, Kind::Error).len(), 1, "{events:?}");
    let first = st.next_poll.unwrap();
    let (st, events) = poll(&fake, st, first);
    assert!(events.is_empty(), "{events:?}");
    let second = st.next_poll.unwrap();
    assert!(second.duration_since(first) > first.duration_since(now()));
    fake.set(|c| c.pr_err = None);
    let (st, _) = poll(&fake, st, second);
    assert_eq!((st.failures, st.last_error.as_str()), (0, ""));
}

#[test]
fn cadence_follows_what_is_happening() {
    let fake = fake();
    fake.set(|c| c.running = vec![running(99, "test")]);
    assert_eq!(poll(&fake, going(), now()).0.next_poll, Some(now() + ACTIVE_INTERVAL));
    fake.set(|c| c.rate_remaining = 10);
    assert_eq!(poll(&fake, going(), now()).0.next_poll, Some(now() + ACTIVE_INTERVAL * 2));
    fake.set(|c| {
        c.rate_remaining = 4000;
        c.running.clear();
        c.pr.merged = true;
        c.pr.state = "closed".into();
    });
    let (st, events) = poll(&fake, seen(), now());
    assert_eq!(st.next_poll, Some(now() + DORMANT_INTERVAL));
    assert_eq!(of(&events, Kind::PrState).len(), 1, "{events:?}");
}

#[test]
fn a_new_commit_forgets_the_old_ones_failures() {
    let fake = fake();
    fake.set(|c| c.failed = vec![failed(1, 99, "test", 300)]);
    let (st, _) = poll(&fake, going(), at(360));
    assert_eq!(st.failing, ["test"]);
    fake.set(|c| {
        c.pr.head_sha = "fff0000aaa".into();
        c.failed.clear();
        c.running = vec![running(120, "test")];
        c.other = vec![OtherCheck { name: "codecov".into(), ..OtherCheck::default() }];
    });
    let (st, _) = poll(&fake, st, at(400));
    assert_eq!(st.head_sha, "fff0000aaa");
    assert_eq!(st.verdict, "");
    assert!(!st.failing.contains(&"test".to_owned()), "{:?}", st.failing);
}

#[test]
fn watermarks_come_from_github_and_not_from_this_clock() {
    let fake = fake();
    let review = |id, state: &str, when| Review {
        id,
        state: state.into(),
        body: "one blocker".into(),
        user_login: "bob".into(),
        submitted_at: Some(when),
        association: "MEMBER".into(),
    };
    let yesterday = at(-86_400);
    fake.set(|c| c.reviews = vec![review(1, "APPROVED", yesterday)]);
    let new = PrState {
        target: "o/r#7".into(),
        owner: "o".into(),
        repo: "r".into(),
        number: 7,
        ..PrState::default()
    };
    // This machine runs a minute fast.
    let (st, _) = poll(&fake, new, at(60));
    assert_eq!(st.reviews_since, Some(yesterday));
    fake.set(|c| {
        c.fingerprint = "fp-2".into();
        c.reviews.push(review(2, "CHANGES_REQUESTED", at(1)));
    });
    let (_, events) = poll(&fake, st, at(70));
    let found = of(&events, Kind::ReviewSubmitted);
    assert_eq!(found.len(), 1, "{events:?}");
    assert_eq!(found[0].severity(), Severity::Action);
}
