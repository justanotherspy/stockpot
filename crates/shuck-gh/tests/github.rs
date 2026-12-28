//! The client against a local HTTP server: paging, errors, redirects, the
//! GraphQL path and its REST fallback.

// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    fmt::Write as _,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

use shuck_core::model::{AuthorType, SecuritySeverity, SourceStatus};
use shuck_gh::{
    gh::{Client, file_not_found, is_forbidden, is_no_open_pr, is_not_found},
    reviews::resolution_unknown,
};

/// One request as the server saw it.
#[derive(Debug, Clone)]
struct Seen {
    line: String,
    auth: Option<String>,
    body: String,
}

struct Mock {
    base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

type Reply = (u16, Vec<(&'static str, String)>, String);

/// Serves `route(method and path, body, base)` until the test ends.
fn serve(route: impl Fn(&str, &str, &str) -> Reply + Send + 'static) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, at) = (Arc::clone(&seen), base.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let (mut auth, mut len) = (None, 0);
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                let Some((k, v)) = h.trim().split_once(':') else { break };
                match k.to_lowercase().as_str() {
                    "authorization" => auth = Some(v.trim().to_owned()),
                    "content-length" => len = v.trim().parse().unwrap(),
                    _ => {}
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let line = line.trim().trim_end_matches(" HTTP/1.1").to_owned();
            let (status, headers, reply) = route(&line, &body, &at);
            log.lock().unwrap().push(Seen { line, auth, body });
            let mut out = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                reply.len()
            );
            for (k, v) in headers {
                let _ = write!(out, "{k}: {v}\r\n");
            }
            let _ = write!(stream, "{out}\r\n{reply}");
        }
    });
    Mock { base, seen }
}

fn json(body: &str) -> Reply {
    (200, vec![("Content-Type", "application/json".to_owned())], body.to_owned())
}

fn status(code: u16, body: &str) -> Reply {
    (code, Vec::new(), body.to_owned())
}

#[test]
fn a_listing_follows_every_page_on_the_api_host_only() {
    let m = serve(|line, _, base| match line {
        "GET /repos/o/r/tags?per_page=100" => (
            200,
            vec![(
                "Link",
                format!(
                    "<{base}/repos/o/r/tags?per_page=100&page=2>; rel=\"next\", <x>; rel=\"last\""
                ),
            )],
            r#"[{"name":"v1","commit":{"sha":"a"}},{"name":"","commit":{"sha":"b"}}]"#.to_owned(),
        ),
        _ => (
            200,
            vec![("Link", "<http://elsewhere.invalid/tags?page=3>; rel=\"next\"".to_owned())],
            r#"[{"name":"v2","commit":{"sha":"c"}}]"#.to_owned(),
        ),
    });
    let tags = Client::with_base("t", &m.base).list_action_tags("o", "r").unwrap();
    let names: Vec<_> = tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["v1", "v2"]);
    let seen = m.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(seen.iter().all(|s| s.auth.as_deref() == Some("Bearer t")));
    drop(seen);
}

/// A server whose every page names another.
fn endless() -> Mock {
    serve(|line, _, base| {
        let path = line.trim_start_matches("GET ");
        let (path, page) = path.split_once("&page=").unwrap_or((path, "1"));
        let page: usize = page.parse().unwrap();
        let body = if path.contains("/tags") {
            format!(r#"[{{"name":"v{page}","commit":{{"sha":"a"}}}}]"#)
        } else {
            r#"{"check_runs":[{"name":"fine","status":"completed","conclusion":"success","app":{"slug":"x"}}]}"#.to_owned()
        };
        (
            200,
            vec![("Link", format!("<{base}{path}&page={}>; rel=\"next\"", page.saturating_add(1)))],
            body,
        )
    })
}

#[test]
fn tags_that_never_end_are_the_first_twenty_pages() {
    let m = endless();
    let tags = Client::with_base("t", &m.base).list_action_tags("o", "r").unwrap();
    assert_eq!(tags.len(), 20);
    assert_eq!((tags[0].name.as_str(), tags[19].name.as_str()), ("v1", "v20"));
    assert_eq!(m.seen.lock().unwrap().len(), 20);
}

#[test]
fn checks_that_never_end_are_an_error_and_never_a_shorter_answer() {
    // A commit's checks are a verdict, and the part not read could hold the
    // red one. The jobs of a run are listed through the same call.
    let m = endless();
    let checks = Client::with_base("t", &m.base).other_checks("o", "r", "abc").unwrap_err();
    assert!(format!("{checks:#}").contains("goes on past 100 pages"), "{checks:#}");
    assert_eq!(m.seen.lock().unwrap().len(), 100);
}

#[test]
fn a_path_that_walks_never_leaves_the_machine() {
    // The parsers refuse such names; this holds for a caller with its own.
    let m = serve(|_, _, _| json("[]"));
    let c = Client::with_base("t", &m.base);
    let e = c.list_action_tags("..", "..").unwrap_err();
    assert!(format!("{e:#}").contains("/repos/../../tags"), "it says what was refused: {e:#}");
    assert!(c.get_pr("o", "r/../../user", 1).is_err());
    assert!(c.get_pr("o", "r?x=", 1).is_err());
    assert!(c.get_pr("", "r", 1).is_err());
    assert!(c.default_branch_sha("o", ".").is_err());
    assert!(c.job_log("o/..", "r", 1).is_err());
    assert!(c.list_action_tags("o", "%2e%2e").is_err());
    assert!(c.file_content("o", "r", "src/../../../../user", "main").is_err());
    assert!(c.file_content("o", "r#x", "src/a.rs", "").is_err());
    assert_eq!(m.seen.lock().unwrap().len(), 0, "{:?}", m.seen.lock().unwrap());
    // What GitHub names is asked for as before.
    assert_eq!(c.list_action_tags("my_org", "my.repo-1").unwrap(), []);
    assert_eq!(m.seen.lock().unwrap().len(), 1);
}

#[test]
fn errors_keep_their_status_and_githubs_words() {
    let m = serve(|line, _, _| match line {
        l if l.contains("/pulls/1") => status(404, r#"{"message":"Not Found"}"#),
        l if l.contains("/pulls/2") => status(403, r#"{"message":"no"}"#),
        l if l.contains("/pulls?") => json("[]"),
        _ => status(500, "404 is only in this text"),
    });
    let c = Client::with_base("", &m.base);
    let e = c.get_pr("o", "r", 1).unwrap_err();
    assert!(is_not_found(&e) && file_not_found(&e));
    assert_eq!(
        format!("{e:#}"),
        format!("get PR o/r#1: GET {}/repos/o/r/pulls/1: 404 Not Found []", m.base)
    );
    assert!(is_forbidden(&c.get_pr("o", "r", 2).unwrap_err()));
    let e = c.find_open_pr("o", "r", "o", "fix/a b").unwrap_err();
    assert!(is_no_open_pr(&e));
    assert_eq!(format!("{e:#}"), "no open pull request for this branch: \"fix/a b\" in o/r");
    // A server error is never a missing file, even with "404" in its URL.
    let e = c.file_content("o", "r", "404.md", "main").unwrap_err();
    assert!(!file_not_found(&e) && !is_no_open_pr(&e));
    let seen = m.seen.lock().unwrap();
    assert!(seen.iter().all(|s| s.auth.is_none()), "an empty token is not sent");
    assert!(seen.iter().any(|s| s.line.contains("head=o%3Afix%2Fa%20b")));
    drop(seen);
}

#[test]
fn a_job_log_is_fetched_without_the_token_from_the_other_host() {
    let blob = serve(|_, _, _| status(200, "2026-01-01T00:00:00Z hello\n"));
    let link = format!("{}/log?sig=x", blob.base);
    let api = serve(move |line, _, base| match line {
        "GET /repos/o/old/actions/jobs/7/logs" => (
            301,
            vec![("Location", format!("{base}/repos/o/new/actions/jobs/7/logs"))],
            String::new(),
        ),
        "GET /repos/o/new/actions/jobs/7/logs" => {
            (302, vec![("Location", link.clone())], String::new())
        }
        _ => status(410, ""),
    });
    let c = Client::with_base("secret", &api.base);
    assert_eq!(c.job_log("o", "old", 7).unwrap(), "2026-01-01T00:00:00Z hello\n");
    assert!(api.seen.lock().unwrap().iter().all(|s| s.auth.is_some()));
    assert_eq!(blob.seen.lock().unwrap()[0].auth, None);
    let e = c.job_log("o", "new", 8).unwrap_err();
    assert_eq!(format!("{e:#}"), "get log URL for job 8: unexpected status code: 410 Gone");
}

#[test]
fn jobs_sort_into_failed_cancelled_and_running() {
    let m = serve(|line, _, _| {
        if line.contains("/actions/runs?head_sha=abc") {
            json(
                r#"{"workflow_runs":[{"id":5,"path":".github/workflows/ci.yml","run_started_at":"2026-01-02T03:04:05Z"}]}"#,
            )
        } else {
            json(
                r#"{"jobs":[
                {"id":1,"name":"lint","status":"completed","conclusion":"failure","run_attempt":2,"check_run_url":"https://x/check-runs/99","steps":[{"number":3,"name":"run","status":"completed","conclusion":"failure"}]},
                {"id":2,"name":"ok","status":"completed","conclusion":"success"},
                {"id":3,"name":"stop","status":"completed","conclusion":"cancelled"},
                {"id":4,"name":"late","status":"in_progress","conclusion":null}]}"#,
            )
        }
    });
    let jobs = Client::with_base("t", &m.base).list_jobs("o", "r", "abc").unwrap();
    assert_eq!((jobs.failed.len(), jobs.cancelled.len(), jobs.running.len()), (1, 1, 1));
    let j = &jobs.failed[0];
    assert_eq!((j.id, j.run_id, j.run_attempt, j.check_run_id), (1, 5, 2, 99));
    assert_eq!((j.workflow_path.as_str(), j.steps[0].number), (".github/workflows/ci.yml", 3));
    assert!(j.run_started_at.is_some());
}

#[test]
fn a_run_counts_even_without_a_job_to_show() {
    let m = serve(|line, _, _| {
        if line.contains("/actions/runs?head_sha=abc") {
            json(
                r#"{"workflow_runs":[
                {"id":5,"name":"release","status":"in_progress","conclusion":null,"run_attempt":1},
                {"id":6,"name":"broken","status":"completed","conclusion":"startup_failure","html_url":"u"},
                {"id":7,"name":"fine","status":"completed","conclusion":"success"}]}"#,
            )
        } else if line.contains("/runs/6/") {
            json(r#"{"jobs":[]}"#)
        } else {
            json(r#"{"jobs":[{"id":2,"name":"ok","status":"completed","conclusion":"success"}]}"#)
        }
    });
    let jobs = Client::with_base("t", &m.base).list_jobs("o", "r", "abc").unwrap();
    assert_eq!(jobs.passed, 2);
    let running: Vec<_> = jobs.running.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(running, ["release"], "its next job is not listed yet");
    let broken: Vec<_> = jobs.broken.iter().map(|b| (b.name.as_str(), b.url.as_str())).collect();
    assert_eq!(broken, [("broken", "u")]);
}

#[test]
fn a_run_that_a_newer_one_replaced_does_not_count() {
    let m = serve(|line, _, _| {
        if line.contains("/actions/runs?head_sha=abc") {
            json(
                r#"{"workflow_runs":[
                {"id":5,"workflow_id":1,"event":"push","run_number":7,"status":"completed","conclusion":"failure"},
                {"id":6,"workflow_id":1,"event":"push","run_number":8,"status":"completed","conclusion":"success"},
                {"id":7,"workflow_id":1,"event":"push","run_number":9,"status":"completed","conclusion":"skipped"},
                {"id":8,"workflow_id":2,"event":"push","run_number":1,"status":"completed","conclusion":"success"}]}"#,
            )
        } else if line.contains("/runs/5/") {
            json(r#"{"jobs":[{"id":1,"name":"t","status":"completed","conclusion":"failure"}]}"#)
        } else if line.contains("/runs/7/") {
            json(r#"{"jobs":[{"id":3,"name":"t","status":"completed","conclusion":"skipped"}]}"#)
        } else {
            json(r#"{"jobs":[{"id":2,"name":"t","status":"completed","conclusion":"success"}]}"#)
        }
    });
    let jobs = Client::with_base("t", &m.base).list_jobs("o", "r", "abc").unwrap();
    assert_eq!((jobs.failed.len(), jobs.passed), (0, 2));
}

#[test]
fn a_single_run_is_judged_like_those_of_a_commit() {
    let run = |state: &'static str| {
        serve(
            move |line, _, _| {
                if line.contains("/jobs") { json(r#"{"jobs":[]}"#) } else { json(state) }
            },
        )
    };
    let jobs =
        |state| Client::with_base("t", &run(state).base).run_report("o", "r", 5, 0, 0).unwrap().1;
    let broken =
        jobs(r#"{"id":5,"name":"CI","status":"completed","conclusion":"startup_failure"}"#);
    assert_eq!(broken.broken.len(), 1);
    assert_eq!(jobs(r#"{"id":5,"name":"CI","status":"in_progress"}"#).running.len(), 1);
    let waits = jobs(r#"{"id":5,"name":"CI","status":"completed","conclusion":"action_required"}"#);
    assert_eq!(waits.unverified, ["CI (waits for approval)"]);
}

#[test]
fn a_job_log_sent_straight_back_is_the_log() {
    let m = serve(|_, _, _| status(200, "2026-01-01T00:00:00Z hello\n"));
    let log = Client::with_base("t", &m.base).job_log("o", "r", 7).unwrap();
    assert_eq!(log, "2026-01-01T00:00:00Z hello\n");
}

#[test]
fn other_checks_leave_actions_out_and_include_old_statuses() {
    let m = serve(|line, _, _| {
        if line.contains("/check-runs") {
            json(
                r#"{"check_runs":[
                {"id":5,"name":"ci","status":"completed","conclusion":"failure","details_url":"https://github.com/o/r/actions/runs/9/job/5","app":{"slug":"github-actions"}},
                {"id":6,"name":"Test report","status":"completed","conclusion":"failure","details_url":"https://github.com/o/r/runs/6","app":{"slug":"github-actions"}},
                {"id":7,"name":"Summary","status":"completed","conclusion":"failure","details_url":"https://github.com/o/r/actions/runs/9/job/5","app":{"slug":"github-actions"}},
                {"id":8,"name":"Lint report","status":"in_progress","conclusion":null,"app":{"slug":"github-actions"}},
                {"name":"cov","status":"completed","conclusion":"failure","details_url":"u","app":{"slug":"codecov"}},
                {"name":"slow","status":"queued","conclusion":null,"app":{"slug":"x"}},
                {"name":"fine","status":"completed","conclusion":"success","app":{"slug":"x"}}]}"#,
            )
        } else {
            json(
                r#"{"statuses":[{"context":"old","state":"error","target_url":"t"},{"context":"late","state":"pending"},{"context":"good","state":"success"}]}"#,
            )
        }
    });
    let got = Client::with_base("t", &m.base).other_checks("o", "r", "abc").unwrap();
    let names: Vec<_> =
        got.failed.iter().map(|c| (c.name.as_str(), c.conclusion.as_str())).collect();
    // A job is left to the jobs listing. A check run a workflow posted by
    // itself is no job, whatever page it points at.
    assert_eq!(
        names,
        [("Test report", "failure"), ("Summary", "failure"), ("cov", "failure"), ("old", "error")]
    );
    let pending = ["Lint report", "slow", "late"].map(str::to_owned).to_vec();
    assert_eq!((got.pending, got.passed), (pending, 2));
}

#[test]
fn reviews_come_from_graphql_with_resolution() {
    let m = serve(|_, body, _| {
        if body.contains("resolvedBy") {
            json(
                r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"pageInfo":{"hasNextPage":false},"nodes":[
                {"isResolved":true,"isOutdated":false,"path":"a.go","line":5,"resolvedBy":{"login":"bob"},"comments":{"nodes":[{"body":"x","author":{"login":"bob"},"pullRequestReview":{"id":"R1"}}]}},
                {"isResolved":false,"isOutdated":false,"path":"b.go","line":6,"resolvedBy":null,"comments":{"nodes":[
                    {"body":"1","author":null,"pullRequestReview":{"id":"R1"}},{"body":"2","author":{"login":"c"}},{"body":"3","author":{"login":"c"}}]}}
                ]}}}}}"#,
            )
        } else if body.contains("submittedAt") && body.contains("\"after\":null") {
            json(
                r#"{"data":{"repository":{"pullRequest":{"reviews":{"pageInfo":{"hasNextPage":true,"endCursor":"C2"},"nodes":[
                {"id":"R1","state":"CHANGES_REQUESTED","body":"fix","submittedAt":"2026-01-02T03:04:05Z","author":{"login":"coderabbitai","__typename":"Bot"}},
                {"id":"R0","state":"PENDING","body":"draft","author":{"login":"me"}}]}}}}}"#,
            )
        } else if body.contains("submittedAt") {
            json(
                r#"{"data":{"repository":{"pullRequest":{"reviews":{"pageInfo":{"hasNextPage":false},"nodes":[
                {"id":"R2","state":"COMMENTED","body":"","author":{"login":"empty"}},
                {"id":"R3","state":"APPROVED","body":"","author":{"login":"renovate[bot]","__typename":"User"}}]}}}}}"#,
            )
        } else {
            json(
                r#"{"data":{"repository":{"pullRequest":{"updatedAt":"T","reviews":{"totalCount":4},"reviewThreads":{"totalCount":2,"nodes":[{"isResolved":true,"isOutdated":true},{"isResolved":false,"isOutdated":true}]}}}}}"#,
            )
        }
    });
    let c = Client::with_base("t", &m.base);
    let fp = c.reviews_fingerprint("o", "r", 1).unwrap();
    assert_eq!(fp, "T|r4|t2|res1|out2");
    assert!(!resolution_unknown(&fp));
    let got = c.pr_reviews("o", "r", 1, 2).unwrap();
    assert_eq!(got.len(), 2, "the pending and the empty comment reviews are dropped");
    assert_eq!((got[0].author_type, got[1].author_type), (AuthorType::Ai, AuthorType::Bot));
    let [resolved, open] = got[0].threads.as_slice() else { panic!("two threads") };
    assert_eq!(resolved.collapse_reason, "resolved by bob");
    assert_eq!(resolved.comments, []);
    assert_eq!((open.comments.len(), open.hidden_comments, open.total_comments), (2, 1, 3));
    assert!(m.seen.lock().unwrap().iter().any(|s| s.body.contains("\"after\":\"C2\"")));
}

#[test]
fn reviews_that_never_end_are_an_error_and_never_a_shorter_answer() {
    // GraphQL pages by cursor, and a server that always has another page held
    // the report for ever. The part not read could hold the review that asks
    // for changes, so a cut listing is not answered, from REST either.
    let m = serve(|_, _, _| {
        json(
            r#"{"data":{"repository":{"pullRequest":{"reviews":{"pageInfo":{"hasNextPage":true,"endCursor":"more"},"nodes":[
            {"id":"R1","state":"APPROVED","body":"fine","submittedAt":"2026-01-02T03:04:05Z","author":{"login":"bob"}}]}}}}}"#,
        )
    });
    let e = Client::with_base("t", &m.base).pr_reviews("o", "r", 1, 5).unwrap_err();
    let said = format!("{e:#}");
    assert!(said.starts_with("graphql: the reviews of o/r#1 go on past 100 pages"), "{said}");
    let seen = m.seen.lock().unwrap();
    assert_eq!(seen.len(), 100);
    assert!(seen.iter().all(|s| s.line == "POST /graphql"), "REST is not asked");
    drop(seen);
}

#[test]
fn a_graphql_error_is_an_error_and_not_a_refusal() {
    let m = serve(|_, _, _| json(r#"{"data":null,"errors":[{"message":"Could not resolve"}]}"#));
    let e = Client::with_base("t", &m.base).pr_reviews("o", "r", 1, 5).unwrap_err();
    assert_eq!(format!("{e:#}"), "graphql: Could not resolve");
    assert_eq!(m.seen.lock().unwrap().len(), 1, "REST is not asked");
}

#[test]
fn refused_graphql_falls_back_to_rest_and_says_so() {
    let m = serve(|line, _, _| match line {
        "POST /graphql" => status(403, r#"{"message":"blocked"}"#),
        "GET /repos/o/r/pulls/1" => json(r#"{"updated_at":"T","review_comments":3,"comments":1}"#),
        l if l.contains("/reviews") => json(
            r#"[{"id":10,"state":"CHANGES_REQUESTED","body":"no","user":{"login":"bob","type":"User"},"submitted_at":"2026-01-02T03:04:05Z"}]"#,
        ),
        _ => json(
            r#"[{"id":1,"pull_request_review_id":10,"path":"a.rs","line":4,"body":"why","user":{"login":"bob"}},
                {"id":2,"pull_request_review_id":11,"in_reply_to_id":1,"path":"a.rs","line":4,"body":"because","user":{"login":"me"}},
                {"id":3,"pull_request_review_id":10,"path":"b.rs","line":null,"body":"gone","user":{"login":"bob"}}]"#,
        ),
    });
    let c = Client::with_base("t", &m.base);
    let fp = c.reviews_fingerprint("o", "r", 1).unwrap();
    assert_eq!(fp, "rest|T|rc3|c1");
    assert!(resolution_unknown(&fp));
    let got = c.pr_reviews("o", "r", 1, 5).unwrap();
    assert_eq!(got.len(), 1);
    let [open, outdated] = got[0].threads.as_slice() else { panic!("two threads") };
    assert_eq!(
        open.comments.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(),
        ["why", "because"]
    );
    assert_eq!(outdated.collapse_reason, "outdated");
}

#[test]
fn review_feeds_filter_by_time_and_thread() {
    let m = serve(|line, _, _| {
        if line.contains("/reviews") {
            json(
                r#"[{"id":1,"state":"APPROVED","submitted_at":"2026-01-01T00:00:00Z"},
                    {"id":2,"state":"APPROVED","submitted_at":"2026-01-02T00:00:00Z"},{"id":3,"state":"PENDING"}]"#,
            )
        } else {
            json(r#"[{"id":1},{"id":2,"in_reply_to_id":1},{"id":3}]"#)
        }
    });
    let c = Client::with_base("t", &m.base);
    let since = "2026-01-01T00:00:00Z".parse().ok();
    let ids = |v: Vec<shuck_gh::gh::PrReview>| v.iter().map(|r| r.id).collect::<Vec<_>>();
    assert_eq!(ids(c.pr_reviews_since("o", "r", 1, None).unwrap()), [1, 2]);
    assert_eq!(ids(c.pr_reviews_since("o", "r", 1, since).unwrap()), [2]);
    c.pr_review_comments_since("o", "r", 1, since).unwrap();
    let last = m.seen.lock().unwrap().last().unwrap().line.clone();
    assert!(last.contains("sort=created&direction=asc&since=2026-01-01T00%3A00%3A00Z&"), "{last}");
    assert_eq!(c.pr_comment_thread("o", "r", 1, 1).unwrap().len(), 2);
}

#[test]
fn security_sources_degrade_on_their_own() {
    let m = serve(|line, _, _| match line {
        l if l.contains("/locations") => json(
            r#"[{"type":"commit","details":{"path":"a.env","start_line":2,"end_line":2}},{"type":"issue_title","details":{}}]"#,
        ),
        l if l.contains("code-scanning") => status(404, r#"{"message":"no analysis found"}"#),
        l if l.contains("dependabot") => status(403, r#"{"message":"no"}"#),
        _ => json(r#"[{"number":4,"state":"open","secret_type":"aws","secret":"AKIA"}]"#),
    });
    let c = Client::with_base("t", &m.base);
    assert_eq!(c.list_code_scanning_alerts("o", "r", "open").1.status, SourceStatus::Disabled);
    assert_eq!(c.list_dependabot_alerts("o", "r", "open").1.status, SourceStatus::Forbidden);
    let (secrets, source) = c.list_secret_scanning_alerts("o", "r", "open");
    assert_eq!(source.status, SourceStatus::Ok);
    assert_eq!((secrets[0].locations.len(), secrets[0].locations[0].start_line), (1, 2));
    assert!(!format!("{secrets:?}").contains("AKIA"));
    let (none, source) = c.list_secret_scanning_alerts("o", "r", "fixed");
    assert_eq!(none, []);
    assert_eq!(source.message, "state \"fixed\" not applicable to this source");
}

#[test]
fn alerts_map_onto_one_severity_scale() {
    let m = serve(|line, _, _| {
        if line.contains("code-scanning") {
            json(
                r#"[{"number":1,"state":"open","rule":{"id":"go/x","severity":"error","description":"d"},"tool":{"name":"CodeQL"},"most_recent_instance":{"location":{"path":"a.go","start_line":3,"end_line":4},"message":{"text":"m"}}}]"#,
            )
        } else {
            json(
                r#"[{"number":2,"state":"open","dependency":{"package":{"ecosystem":"npm","name":"left"},"manifest_path":"p"},"security_advisory":{"ghsa_id":"G","cve_id":null,"severity":"moderate"},"security_vulnerability":{"vulnerable_version_range":"< 2","first_patched_version":{"identifier":"2.0"}}}]"#,
            )
        }
    });
    let c = Client::with_base("t", &m.base);
    let (code, _) = c.list_code_scanning_alerts("o", "r", "all");
    assert_eq!(
        (code[0].severity, code[0].rule_id.as_str(), code[0].start_line),
        (SecuritySeverity::High, "go/x", 3)
    );
    let (deps, _) = c.list_dependabot_alerts("o", "r", "open");
    assert_eq!(
        (deps[0].severity, deps[0].fixed_version.as_str()),
        (SecuritySeverity::Medium, "2.0")
    );
}

#[test]
fn file_content_is_raw_and_a_directory_is_not_a_file() {
    let m = serve(|line, _, _| match line {
        "GET /repos/o/r/contents/src/a%20b.rs?ref=abc" => (
            200,
            vec![("Content-Type", "application/vnd.github.raw+json".to_owned())],
            "fn x() {}\n".to_owned(),
        ),
        _ => json("[]"),
    });
    let c = Client::with_base("t", &m.base);
    assert_eq!(c.file_content("o", "r", "src/a b.rs", "abc").unwrap(), b"fn x() {}\n");
    assert_eq!(
        format!("{:#}", c.file_content("o", "r", "src", "").unwrap_err()),
        "src in o/r is not a file"
    );
}
