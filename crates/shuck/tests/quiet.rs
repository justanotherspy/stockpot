//! The library hands its warnings back and writes nothing to the terminal: the
//! dashboard that calls it owns the screen. Only the command line says them.
//! The addresses are environment variables of the whole process, so the test
//! runs itself again in a child that has them set.

// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::Command,
};

/// What the child writes to stderr between its library half and its command
/// line half.
const DONE: &str = "== the library is done ==";

const LOG: &str = "2026-01-01T00:00:00.0000000Z ##[group]Run make test\n2026-01-01T00:00:00.0000000Z make test\n2026-01-01T00:00:00.0000000Z ##[endgroup]\n2026-01-01T00:00:01.0000000Z main_test.go:9: want 1, got 2\n2026-01-01T00:00:01.0000000Z ##[error]Process completed with exit code 2.\n";

fn route(path: &str, base: &str) -> (u16, String, String) {
    let ok = |body: &str| (200, String::new(), body.to_owned());
    match path.split('?').next().unwrap() {
        "/repos/o/r/pulls" => ok(r#"[{"number":7}]"#),
        "/repos/o/r/pulls/7" => ok(
            r#"{"title":"Fix it","state":"open","head":{"sha":"abcdef1234567","ref":"fix"},"updated_at":"2026-01-01T00:00:00Z","review_comments":0}"#,
        ),
        "/repos/o/r/actions/runs" => ok(r#"{"workflow_runs":[{"id":5}]}"#),
        "/repos/o/r/actions/runs/5/jobs" => ok(
            r#"{"jobs":[{"id":11,"name":"test","workflow_name":"CI","status":"completed","conclusion":"failure","run_attempt":1,"check_run_url":"https://api.github.com/repos/o/r/check-runs/11","steps":[{"number":2,"name":"Run make test","status":"completed","conclusion":"failure"}]}]}"#,
        ),
        "/repos/o/r/actions/jobs/11/logs" => {
            (302, format!("Location: {base}/blob\r\n"), String::new())
        }
        "/blob" => ok(LOG),
        // The annotations cannot be read, and the answer tries to steer.
        "/repos/o/r/check-runs/11/annotations" => {
            (500, String::new(), r#"{"message":"down \u001b[2Jfor\nthe day"}"#.to_owned())
        }
        "/repos/o/r/commits/abcdef1234567/check-runs" => ok(r#"{"check_runs":[]}"#),
        "/repos/o/r/commits/abcdef1234567/status" => ok(r#"{"statuses":[]}"#),
        "/repos/actions/checkout/commits/HEAD" => ok("[]"),
        "/repos/actions/checkout/tags" => {
            ok(r#"[{"name":"v4.2.0","commit":{"sha":"1111111111111111111111111111111111111111"}}]"#)
        }
        _ => (404, String::new(), r#"{"message":"Not Found"}"#.to_owned()),
    }
}

fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let at = base.clone();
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
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\n{head}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

fn shuck(args: &[&str]) -> i32 {
    shuck::run(std::iter::once("shuck").chain(args.iter().copied()).map(OsString::from).collect())
}

/// What runs in the child, with the environment set: the library first, then
/// the same questions on the command line.
fn child(root: &Path) {
    let report = shuck::report_for(root, None).unwrap();
    assert_eq!(report.failed_jobs.len(), 1, "the report is whole");
    assert_eq!(report.warnings.len(), 1, "{:?}", report.warnings);
    let first = report.warnings.first().unwrap();
    assert!(first.starts_with("could not fetch annotations: "), "{first}");
    assert!(first.contains("the day"), "the reason is in it: {first}");

    let pins = shuck::pins_report(root).unwrap();
    assert_eq!((pins.unpinned, pins.findings.len()), (1, 1), "the audit is whole");
    assert_eq!(pins.warnings.len(), 1, "{:?}", pins.warnings);
    assert!(pins.warnings[0].starts_with("could not write action cache: "), "{:?}", pins.warnings);
    assert_eq!(
        shuck::action_pin("actions/checkout@v4").unwrap(),
        "actions/checkout@1111111111111111111111111111111111111111 # v4.2.0"
    );

    std::io::stderr().write_all(format!("{DONE}\n").as_bytes()).unwrap();
    assert_eq!(shuck(&["logs", "o/r", "7"]), 0);
    assert_eq!(shuck(&["pins", root.to_str().unwrap()]), 0);
    assert_eq!(shuck(&["action", "actions/checkout@v4"]), 0);
}

#[test]
fn the_library_hands_its_warnings_back_and_only_the_command_line_says_them() {
    if let Some(root) = std::env::var_os("SHUCK_QUIET_ROOT") {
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
    // A file where the action's cache entry would go: its tags are read from
    // GitHub every time, and can never be kept.
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(cache.join("actions/actions")).unwrap();
    std::fs::write(cache.join("actions/actions/checkout"), "in the way").unwrap();

    let out = Command::new(std::env::current_exe().unwrap())
        .arg("--nocapture")
        .env("SHUCK_QUIET_ROOT", &root)
        .env("SHUCK_API_URL", serve())
        .env("STOCKPOT_CACHE_DIR", &cache)
        .env("GITHUB_TOKEN", "t")
        .output()
        .unwrap();
    let (stdout, stderr) =
        (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{stdout}\n{stderr}");
    let (library, command) = stderr.split_once(DONE).expect("the child got to its second half");
    assert!(!library.contains("shuck"), "the library wrote to the terminal: {library:?}");
    assert!(!library.contains("could not"), "the library wrote to the terminal: {library:?}");

    let said: Vec<&str> = command.lines().filter(|l| l.contains("warning")).collect();
    assert_eq!(said.len(), 3, "one for the report, one for each look at the tags: {command}");
    assert!(said[0].starts_with("shuck: warning: could not fetch annotations: "), "{}", said[0]);
    assert!(said[0].contains(": 500 down [2Jfor the day"), "one line, no escape: {:?}", said[0]);
    assert!(said[1].starts_with("shuck: warning: could not write action cache: "), "{}", said[1]);
    assert!(said[2].starts_with("shuck: warning: could not write action cache: "), "{}", said[2]);
    assert!(!command.contains('\u{1b}'), "{command:?}");
}
