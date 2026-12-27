//! The library answers and the exit codes, against a local GitHub and a cache
//! of their own. The addresses are environment variables of the whole process,
//! so the test runs itself again in a child that has them set.

// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
};

const LOG: &str = "2026-01-01T00:00:00.0000000Z ##[group]Run make test\n2026-01-01T00:00:00.0000000Z make test\n2026-01-01T00:00:00.0000000Z ##[endgroup]\n2026-01-01T00:00:01.0000000Z main_test.go:9: want 1, got 2\n2026-01-01T00:00:01.0000000Z ##[error]Process completed with exit code 2.\n";

fn route(path: &str, base: &str) -> (u16, String, String) {
    let ok = |body: &str| (200, String::new(), body.to_owned());
    match path.split('?').next().unwrap() {
        "/repos/o/r/pulls" => ok(r#"[{"number":7}]"#),
        "/repos/o/r/pulls/7" => ok(
            r#"{"title":"Fix it","state":"open","head":{"sha":"abcdef1234567","ref":"fix"},"updated_at":"2026-01-01T00:00:00Z","review_comments":0}"#,
        ),
        "/repos/o/r/pulls/9" | "/repos/o/r/pulls/10" | "/repos/o/r/pulls/11" => ok(
            r#"{"title":"New","state":"open","head":{"sha":"9999999999999","ref":"new"},"updated_at":"2026-01-01T00:00:00Z","review_comments":0}"#,
        ),
        "/repos/o/r/pulls/10/reviews"
        | "/repos/o/r/pulls/10/comments"
        | "/repos/o/r/pulls/9/reviews"
        | "/repos/o/r/pulls/9/comments" => ok("[]"),
        "/repos/o/r/actions/runs" if path.contains("head_sha=999") => ok(r#"{"workflow_runs":[]}"#),
        "/repos/o/r/commits/9999999999999/check-runs" => ok(r#"{"check_runs":[]}"#),
        "/repos/o/r/commits/9999999999999/status" => ok(r#"{"statuses":[]}"#),
        "/repos/o/r/actions/runs" => ok(r#"{"workflow_runs":[{"id":5}]}"#),
        "/repos/o/r/actions/runs/5/jobs" => ok(
            r#"{"jobs":[{"id":11,"name":"test","workflow_name":"CI","status":"completed","conclusion":"failure","run_attempt":1,"steps":[{"number":2,"name":"Run make test","status":"completed","conclusion":"failure"}]}]}"#,
        ),
        "/repos/o/r/actions/jobs/11/logs" => {
            (302, format!("Location: {base}/blob\r\n"), String::new())
        }
        "/blob" => ok(LOG),
        "/repos/o/r/pulls/7/reviews" => ok(
            r#"[{"id":1,"state":"CHANGES_REQUESTED","body":"please","user":{"login":"bob"},"submitted_at":"2026-01-01T00:00:00Z"}]"#,
        ),
        "/repos/o/r/pulls/7/comments" | "/repos/actions/checkout/commits/HEAD" => ok("[]"),
        "/repos/actions/checkout/tags" => ok(
            r#"[{"name":"v4.2.0","commit":{"sha":"1111111111111111111111111111111111111111"}},{"name":"v5.0.0","commit":{"sha":"2222222222222222222222222222222222222222"}}]"#,
        ),
        "/repos/o/r/commits/abcdef1234567/check-runs" => ok(r#"{"check_runs":[]}"#),
        "/repos/o/r/commits/abcdef1234567/status" => ok(r#"{"statuses":[]}"#),
        _ => (404, String::new(), r#"{"message":"Not Found"}"#.to_owned()),
    }
}

/// Answers GitHub's part and records each path asked for.
fn serve() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, at) = (Arc::clone(&seen), base.clone());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let mut line = String::new();
            r.read_line(&mut first).unwrap();
            while r.read_line(&mut line).unwrap_or(0) > 2 {
                line.clear();
            }
            let path = first.split(' ').nth(1).unwrap_or("/").to_owned();
            let (status, head, body) = route(&path, &at);
            log.lock().unwrap().push(path);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\n{head}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, seen)
}

fn shuck(args: &[&str]) -> i32 {
    shuck::run(std::iter::once("shuck").chain(args.iter().copied()).map(OsString::from).collect())
}

/// What runs in the child, with the environment set.
fn child(root: &Path) {
    let report = shuck::report_for(root, None).unwrap();
    let text = shuck::report_text(&report);
    assert!(text.contains("PR #7") && text.contains("want 1, got 2"), "{text}");
    assert_eq!(report.failed_jobs.len(), 1);
    // The second look reads the log from the cache.
    assert_eq!(shuck::report_for(root, Some("o/r#7")).unwrap().failed_jobs, report.failed_jobs);

    assert_eq!(shuck(&["logs", "o/r", "7"]), 0);
    assert_eq!(shuck(&["logs", "o/r", "7", "--exit-code"]), 1);
    assert_eq!(shuck(&["logs", "\u{2014}exit-code", "o/r", "7"]), 1, "a smart dash is a flag");
    assert_eq!(shuck(&["l", "o/r", "8"]), 2);

    // Nothing has run on 9: that is not a pass.
    let none = shuck::report_for(root, Some("o/r#9")).unwrap();
    assert_eq!(none.verdict(), "unknown");
    assert!(!shuck::report_text(&none).contains("passing"));
    // One half of an entry does not stand in for the other.
    assert_eq!(shuck(&["reviews", "o/r", "10"]), 0);
    assert_eq!(shuck(&["logs", "--offline", "o/r", "10", "--exit-code"]), 2);
    assert_eq!(shuck(&["reviews", "--offline", "o/r", "9"]), 2);
    // Reviews that cannot be read are not "no reviews".
    assert_eq!(shuck(&["reviews", "o/r", "11"]), 2);
    assert_eq!(shuck(&["reviews", "o/r", "7", "--exit-code"]), 0);
    assert_eq!(shuck(&["logs", "--offline", "o/r", "7", "--exit-code"]), 1);
    assert_eq!(shuck(&["logs", "--no-such-flag"]), 2);
    assert_eq!(shuck(&["logs", "--help"]), 0);
    assert_eq!(shuck(&["security", "o/none"]), 2, "a missing repository is no all-clear");
    for gone in ["compliance", "d", "image", "upgrade", "setup"] {
        assert_eq!(shuck(&[gone]), 2, "{gone}");
    }

    // The monitor gets the words after its own name, not its name.
    assert_eq!(shuck(&["monitor", "help"]), 0);
    assert_eq!(shuck(&["m", "no-such-command"]), 2);

    assert_eq!(
        shuck::action_pin("actions/checkout@v4").unwrap(),
        "actions/checkout@1111111111111111111111111111111111111111 # v4.2.0"
    );
    let pins = shuck::pins_report(root).unwrap();
    assert_eq!((pins.unpinned, pins.findings.len()), (1, 1));
    assert_eq!(shuck(&["pins", root.to_str().unwrap(), "--exit-code"]), 1);

    // An owner or a repository that could choose another path names nothing.
    assert!(shuck::action_pin("../..@v1").is_err());
    assert!(shuck::action_pin("actions/..@v1").is_err());
    assert!(shuck::report_for(root, Some("../.. 7")).is_err());
    assert!(shuck::report_for(root, Some("o/r?x= 7")).is_err());
    assert_eq!(shuck(&["logs", "o/r/../../user", "7"]), 2);
    assert_eq!(shuck(&["action", "../..@v1"]), 2);
    assert_eq!(shuck(&["security", "o/.."]), 2);
}

#[test]
fn reports_come_from_github_then_from_the_cache() {
    if let Some(root) = std::env::var_os("SHUCK_TEST_ROOT") {
        return child(Path::new(&root));
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    std::fs::create_dir_all(root.join(".git/refs/heads")).unwrap();
    std::fs::create_dir_all(root.join(".github/workflows")).unwrap();
    std::fs::write(
        root.join(".github/workflows/ci.yml"),
        "jobs:\n  a:\n    steps:\n      - uses: actions/checkout@v4\n",
    )
    .unwrap();
    std::fs::write(root.join(".git/HEAD"), "ref: refs/heads/fix\n").unwrap();
    std::fs::write(root.join(".git/refs/heads/fix"), "a\n").unwrap();
    std::fs::write(
        root.join(".git/config"),
        "[remote \"origin\"]\n\turl = https://github.com/o/r\n",
    )
    .unwrap();
    let (base, seen) = serve();
    let out = Command::new(std::env::current_exe().unwrap())
        .arg("--nocapture")
        .env("SHUCK_TEST_ROOT", &root)
        .env("SHUCK_API_URL", base)
        .env("STOCKPOT_CACHE_DIR", tmp.path().join("cache"))
        .env("GITHUB_TOKEN", "t")
        .output()
        .unwrap();
    let (stdout, stderr) =
        (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("resolved threads are shown as open"),
        "the REST fallback says so: {stdout}"
    );
    assert!(stderr.contains("repository o/none not found"), "{stderr}");
    assert!(stderr.contains("part of stockpot"), "{stderr}");
    assert!(
        stderr.contains("shuck monitor: ") && stderr.contains("\"no-such-command\""),
        "{stderr}"
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.iter().filter(|p| *p == "/blob").count(), 1, "one log download: {seen:?}");
    assert!(!seen.iter().any(|p| p.contains("..") || p.contains("x=")), "{seen:?}");
}
