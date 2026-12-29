//! `--watch` says on stderr what it is waiting for. Once nobody reads that,
//! the watch stops: it would otherwise go on asking GitHub, unseen, until
//! every check ends. The address is an environment variable of the whole
//! process, so the test runs itself again in a child and walks away from that
//! child's stderr.

// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// How long the child gets to notice. It looks again every second.
const PATIENCE: Duration = Duration::from_secs(20);

/// A pull request whose one job never finishes.
fn route(path: &str) -> (u16, &'static str) {
    match path.split('?').next().unwrap() {
        "/repos/o/r/pulls/7" => (
            200,
            r#"{"title":"Fix it","state":"open","head":{"sha":"abcdef1234567","ref":"fix"},"updated_at":"2026-01-01T00:00:00Z","review_comments":0}"#,
        ),
        "/repos/o/r/pulls/7/reviews" | "/repos/o/r/pulls/7/comments" => (200, "[]"),
        "/repos/o/r/actions/runs" => (200, r#"{"workflow_runs":[{"id":5}]}"#),
        "/repos/o/r/actions/runs/5/jobs" => (
            200,
            r#"{"jobs":[{"id":11,"name":"test","workflow_name":"CI","status":"in_progress","conclusion":null,"run_attempt":1,"steps":[]}]}"#,
        ),
        "/repos/o/r/commits/abcdef1234567/check-runs" => (200, r#"{"check_runs":[]}"#),
        "/repos/o/r/commits/abcdef1234567/status" => (200, r#"{"statuses":[]}"#),
        _ => (404, r#"{"message":"Not Found"}"#),
    }
}

fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut r = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let mut line = String::new();
            if r.read_line(&mut first).is_err() {
                continue;
            }
            while r.read_line(&mut line).unwrap_or(0) > 2 {
                line.clear();
            }
            let (status, body) = route(first.split(' ').nth(1).unwrap_or("/"));
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    base
}

#[test]
fn watch_stops_once_nobody_reads_its_progress() {
    const NAME: &str = "watch_stops_once_nobody_reads_its_progress";
    if std::env::var_os("SHUCK_WATCH_CHILD").is_some() {
        let args = ["shuck", "o/r", "7", "--watch", "--interval", "1s"];
        let code = shuck::run(args.into_iter().map(OsString::from).collect());
        assert_eq!(code, 2, "a watch nobody can read ends as an error");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture"])
        .env("SHUCK_WATCH_CHILD", "1")
        .env("SHUCK_API_URL", serve())
        .env("STOCKPOT_CACHE_DIR", tmp.path().join("cache"))
        .env("GITHUB_TOKEN", "t")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Reads up to the first progress line, as `head -1` would, and leaves.
    let mut progress = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while !line.contains("re-checking") {
        line.clear();
        let read = progress.read_line(&mut line).unwrap();
        assert_ne!(read, 0, "the watch ended before it had anything to wait for");
    }
    drop(progress);

    let left = Instant::now();
    let ended = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if left.elapsed() > PATIENCE {
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if ended.is_none() {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    let status = ended.expect("the watch went on asking GitHub with nobody reading it");
    assert!(status.success(), "the child's own check failed: {status}");
}
