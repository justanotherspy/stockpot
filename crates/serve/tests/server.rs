//! The real server, in a process of its own, against a fake Slack.
//!
//! The crate has no binary, so the child is this test binary again: run with
//! `SERVE_CHILD_ARGS` set, the test [`child`] is `stockpot serve`.
#![cfg(unix)]
// Helpers here are not `#[test]` functions, which is all clippy.toml excuses.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

const CHILD_ARGS: &str = "SERVE_CHILD_ARGS";

/// Not a test: the body of the child process.
// As the child, this process is the server and has to end with its exit code.
#[allow(clippy::exit)]
#[test]
fn child() {
    if let Ok(args) = std::env::var(CHILD_ARGS) {
        let args = std::iter::once("serve").chain(args.split('\n')).map(Into::into).collect();
        std::process::exit(serve::run(args));
    }
}

struct Server {
    child: Child,
    addr: String,
    log: Arc<Mutex<String>>,
}

/// `stockpot serve` on `data` as a child, with only `env` of the server's own
/// variables.
fn serve_command(data: &Path, env: &[(&str, &str)], more: &[&str]) -> Command {
    let mut args = vec!["--listen", "127.0.0.1:0", "--data-dir", data.to_str().unwrap()];
    args.extend(more);
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["child", "--exact", "--nocapture"])
        .env(CHILD_ARGS, args.join("\n"))
        .env_remove("SLACK_BOT_TOKEN")
        .env_remove("SLACK_CHANNEL_ID")
        .env_remove("GARLIC_AUTH_TOKENS")
        .env_remove("GARLIC_TZ")
        .env_remove("GLOBAL_HOURLY_CEILING")
        .envs(env.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    command
}

impl Server {
    fn start(data: &Path, env: &[(&str, &str)], more: &[&str]) -> Self {
        let mut child = serve_command(data, env, more).spawn().unwrap();
        let stderr = BufReader::new(child.stderr.take().unwrap());
        let log = Arc::new(Mutex::new(String::new()));
        let (tx, rx) = mpsc::channel();
        std::thread::spawn({
            let log = Arc::clone(&log);
            move || {
                for line in stderr.lines().map_while(Result::ok) {
                    if let Some((_, addr)) = line.split_once("listening on http://") {
                        let _ = tx.send(addr.to_owned());
                    }
                    let mut log = log.lock().unwrap();
                    log.push_str(&line);
                    log.push('\n');
                }
            }
        });
        let addr = rx.recv_timeout(Duration::from_secs(20)).expect("the server did not start");
        Self { child, addr, log }
    }

    fn log(&self) -> String {
        self.log.lock().unwrap().clone()
    }

    /// SIGTERM or SIGINT, and the exit code.
    fn stop(mut self, signal: &str) -> i32 {
        let pid = self.child.id().to_string();
        assert!(Command::new("kill").args(["-s", signal, &pid]).status().unwrap().success());
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(20) {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap_or(-1);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the server did not stop on SIG{signal}");
    }

    /// SIGKILL: a crash.
    fn crash(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    fn post(&self, path: &str, headers: &str, body: &Value) -> (u16, String) {
        self.request("POST", path, headers, &body.to_string())
    }

    /// The status and the whole answer, headers included.
    fn request(&self, method: &str, path: &str, headers: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(&self.addr).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{headers}\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        (answer.split(' ').nth(1).unwrap().parse().unwrap(), answer)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What the fake answers next: a status, extra headers and a body.
type Answer = (u16, &'static str, &'static str);
const OK: Answer = (200, "", r#"{"ok":true}"#);

/// A `chat.postMessage` that records what it gets.
struct Slack {
    url: String,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Slack {
    /// Gives `answers` in turn, then OK for ever.
    fn start(answers: Vec<Answer>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/api", listener.local_addr().unwrap());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&calls);
        std::thread::spawn(move || {
            let mut answers = answers.into_iter();
            for stream in listener.incoming() {
                let mut reader = BufReader::new(stream.unwrap());
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut head).unwrap() == 0 {
                        break;
                    }
                }
                let length = head
                    .lines()
                    .find_map(|l| l.to_lowercase().strip_prefix("content-length: ")?.parse().ok())
                    .unwrap_or(0_usize);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                record.lock().unwrap().push((head, serde_json::from_slice(&body).unwrap()));
                let (status, headers, body) = answers.next().unwrap_or(OK);
                let _ = write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status} X\r\n{headers}Content-Type: application/json\r\n\
                     Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { url, calls }
    }

    fn env(&self) -> Vec<(&str, &str)> {
        vec![
            ("SLACK_BOT_TOKEN", "xoxb-test"),
            ("SLACK_CHANNEL_ID", "C0123456789"),
            ("SLACK_API_URL", &self.url),
        ]
    }

    /// The texts posted once there are at least `count`.
    fn texts(&self, count: usize) -> Vec<String> {
        eventually(|| self.calls.lock().unwrap().len() >= count);
        let calls = self.calls.lock().unwrap();
        calls.iter().map(|(_, body)| body["text"].as_str().unwrap().to_owned()).collect()
    }
}

fn eventually(mut done: impl FnMut() -> bool) {
    let began = Instant::now();
    while !done() {
        assert!(began.elapsed() < Duration::from_secs(20), "it never happened");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn counts(data: &Path) -> (usize, usize) {
    serve::queue_counts(Some(data))
}

#[test]
fn a_drop_is_posted_once_and_the_fourth_in_a_minute_is_refused() {
    let data = tempfile::tempdir().unwrap();
    let slack = Slack::start(vec![]);
    let server = Server::start(data.path(), &slack.env(), &[]);

    let body = json!({"message": " <!channel> & co\nline 2 ", "anonymous": false, "alias": "Spy"});
    let (status, answer) = server.post("/drop", "", &body);
    assert_eq!(status, 202);
    assert!(answer.ends_with(r#"{"ok":true}"#));
    let bot = json!({"message": "buy now", "company": "Acme"});
    assert_eq!(server.post("/", "", &bot).0, 202);
    assert_eq!(server.post("/", "", &json!({"message": "second"})).0, 202);
    let (status, answer) = server.post("/", "", &json!({"message": "fourth"}));
    assert_eq!(status, 429);
    assert!(answer.contains("retry-after: 60\r\n"), "{answer}");
    assert!(answer.contains("access-control-allow-origin: https://justanotherspy.com\r\n"));

    assert_eq!(slack.texts(2).len(), 2);
    eventually(|| counts(data.path()) == (0, 0));
    // Time for a duplicate, the honeypot hit or the refused one to turn up.
    std::thread::sleep(Duration::from_millis(500));
    let texts = slack.texts(2);
    assert_eq!(texts.len(), 2);
    assert!(texts[0].contains("· *Spy*\n> &lt;!channel&gt; &amp; co\n> line 2"), "{}", texts[0]);
    assert!(texts[1].ends_with("· _anonymous_\n> second"), "{}", texts[1]);
    let calls = slack.calls.lock().unwrap().clone();
    let (head, body) = &calls[0];
    assert!(head.starts_with("POST /api/chat.postMessage HTTP/1.1\r\n"), "{head}");
    assert!(head.to_lowercase().contains("authorization: bearer xoxb-test\r\n"));
    assert_eq!(body["channel"], "C0123456789");
    assert_eq!(body["unfurl_links"], false);
    assert_eq!(body["blocks"].as_array().unwrap().len(), 2);

    let log = server.log();
    for secret in ["second", "line 2", "Spy", "buy now", "xoxb", "127.0.0.1:4"] {
        assert!(!log.lines().any(|l| l.contains(secret) && !l.contains("listening")), "{log}");
    }
    assert_eq!(server.stop("TERM"), 0);
}

#[test]
fn a_queued_drop_survives_a_crash_and_is_delivered_after_the_restart() {
    let data = tempfile::tempdir().unwrap();
    let slack = Slack::start(vec![]);
    let server = Server::start(data.path(), &[], &[]);
    assert!(server.log().contains("SLACK_BOT_TOKEN"), "{}", server.log());
    assert_eq!(server.post("/", "", &json!({"message": "patience"})).0, 202);
    server.crash();
    assert_eq!(counts(data.path()), (1, 0));

    let server = Server::start(data.path(), &slack.env(), &[]);
    assert!(slack.texts(1)[0].ends_with("> patience"));
    eventually(|| counts(data.path()) == (0, 0));
    assert_eq!(server.stop("INT"), 0);

    // A third start finds nothing to do, and a copy of the file changes that not.
    let id = std::fs::read_dir(data.path().join("posted")).unwrap().next().unwrap().unwrap();
    let id = id.file_name().into_string().unwrap();
    let copy = json!({"id": id, "ts": "2026-05-25T14:02:00.000Z", "message": "patience",
        "anonymous": true});
    std::fs::write(data.path().join(format!("queue/{id}.json")), copy.to_string()).unwrap();
    let _server = Server::start(data.path(), &slack.env(), &[]);
    eventually(|| counts(data.path()) == (0, 0));
    assert_eq!(slack.texts(1).len(), 1);
}

#[test]
fn a_rate_limited_delivery_is_retried_when_slack_says() {
    let data = tempfile::tempdir().unwrap();
    let slack = Slack::start(vec![
        (429, "Retry-After: 2\r\n", r#"{"ok":false,"error":"ratelimited"}"#),
        (200, "Retry-After: 1\r\n", r#"{"ok":false,"error":"internal_error"}"#),
    ]);
    let server = Server::start(data.path(), &slack.env(), &[]);
    let start = Instant::now();
    assert_eq!(server.post("/", "", &json!({"message": "again"})).0, 202);
    assert_eq!(slack.texts(3).len(), 3);
    // Whole seconds on both sides: two waits of 2 and 1 take at least 1.
    assert!(start.elapsed() >= Duration::from_secs(1), "{:?}", start.elapsed());
    eventually(|| counts(data.path()) == (0, 0));
    let log = server.log();
    assert!(log.contains("try 1 of 6, next in 2 s): slack answered 429: ratelimited"), "{log}");
    assert!(!log.contains("again"));
}

#[test]
fn a_dead_drop_is_retried_by_hand_beside_the_running_server() {
    let data = tempfile::tempdir().unwrap();
    let dead = data.path().join("dead");
    std::fs::create_dir_all(&dead).unwrap();
    let entry = json!({"id": "abc", "ts": "2026-05-25T14:02:00.000Z", "message": "lazarus",
        "anonymous": true, "attempts": 6});
    std::fs::write(dead.join("abc.json"), entry.to_string()).unwrap();
    let slack = Slack::start(vec![]);
    let _server = Server::start(data.path(), &slack.env(), &[]);
    assert_eq!(counts(data.path()), (0, 1));
    let dir = data.path().to_str().unwrap();
    let drop = |args: &[&str]| serve::drop_cli(args.iter().map(Into::into).collect());
    assert_eq!(drop(&["drop", "queue", "--data-dir", dir]), 0);
    assert_eq!(drop(&["drop", "retry", "--data-dir", dir]), 0);
    assert!(slack.texts(1)[0].ends_with("> lazarus"));
    eventually(|| counts(data.path()) == (0, 0));
}

#[test]
fn a_second_server_on_the_same_data_is_refused() {
    let data = tempfile::tempdir().unwrap();
    let _server = Server::start(data.path(), &[], &[]);
    let dir = data.path().to_str().unwrap();
    let args = ["serve", "--listen", "127.0.0.1:0", "--data-dir", dir];
    assert_eq!(serve::run(args.iter().map(Into::into).collect()), 1);
}

#[test]
fn a_garlic_body_without_a_token_is_not_waited_for() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::start(data.path(), &[("GARLIC_AUTH_TOKENS", "right")], &[]);
    let answer = |token: &str| {
        let mut stream = TcpStream::connect(&server.addr).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        // The body is announced and never sent.
        write!(
            stream,
            "POST /v1/reset HTTP/1.1\r\nhost: x\r\nauthorization: Bearer {token}\r\n\
             content-length: 2000000\r\n\r\n"
        )
        .unwrap();
        let mut head = [0_u8; 12];
        stream.read_exact(&mut head).map(|()| String::from_utf8_lossy(&head).into_owned())
    };
    assert_eq!(answer("wrong").unwrap(), "HTTP/1.1 401");
    assert!(answer("right").is_err(), "a known client's body is waited for");
}

#[test]
fn only_a_trusted_header_changes_the_address_counted() {
    let data = tempfile::tempdir().unwrap();
    let body = json!({"message": "hi"});
    let from = |server: &Server, ip: u8| {
        server.post("/", &format!("CF-Connecting-IP: 9.9.9.{ip}\r\n"), &body).0
    };
    let server = Server::start(data.path(), &[], &[]);
    assert_eq!([0, 1, 2, 3].map(|ip| from(&server, ip)), [202, 202, 202, 429]);
    server.crash();
    let server = Server::start(data.path(), &[], &["--trust-proxy", "cf-connecting-ip"]);
    assert_eq!([0, 1, 2, 3].map(|ip| from(&server, ip)), [202; 4]);
    assert_eq!([0, 0, 0].map(|ip| from(&server, ip)), [202, 202, 429]);
}

#[test]
fn garlic_state_is_shared_by_token_and_survives_a_restart() {
    let data = tempfile::tempdir().unwrap();
    let env = [("GARLIC_AUTH_TOKENS", "one,two")];
    let auth = |token: &str| format!("Authorization: Bearer {token}\r\n");
    let server = Server::start(data.path(), &env, &["--no-drop"]);
    assert_eq!(server.request("GET", "/health", "", "").0, 200);
    assert_eq!(server.post("/drop", "", &json!({"message": "hi"})).0, 404);
    assert_eq!(server.request("GET", "/v1/state", &auth("three"), "").0, 401);
    // Not before now, or part of it could be yesterday's.
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs_f64();
    let day = json!({"intervals": [
        {"session_id": "a", "kind": "agent", "start": now, "end": now + 300.0}]});
    assert_eq!(server.post("/v1/intervals", &auth("one"), &day).0, 200);
    assert_eq!(server.stop("TERM"), 0);

    let server = Server::start(data.path(), &env, &[]);
    let (_, one) = server.request("GET", "/v1/state", &auth("one"), "");
    assert!(one.contains(r#""accumulated_minutes":5.0"#), "{one}");
    let (_, two) = server.request("GET", "/v1/state", &auth("two"), "");
    assert!(two.contains(r#""accumulated_minutes":0.0"#), "{two}");
}

/// How far east of UTC, in hours, a clock reads `hour` right now.
fn east_where_it_is(hour: i64) -> i64 {
    let utc_hour = i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() / 3600 % 24);
    let east = hour.saturating_sub(utc_hour.unwrap()).rem_euclid(24);
    if east > 12 { east.saturating_sub(24) } else { east }
}

/// Three hours of work that end now, and what the server made of the day.
fn three_hours(server: &Server, token: &str, east: Option<i64>) -> f64 {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs_f64();
    let mut day = json!({"intervals": [
        {"session_id": "a", "kind": "agent", "start": now - 10_800.0, "end": now}]});
    if let Some(east) = east {
        day["utc_offset_seconds"] = json!(east.saturating_mul(3600));
    }
    let (status, answer) =
        server.post("/v1/intervals", &format!("Authorization: Bearer {token}\r\n"), &day);
    assert_eq!(status, 200, "{answer}");
    let body: Value = serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap();
    body["state"]["accumulated_minutes"].as_f64().unwrap()
}

#[test]
fn garlics_day_is_the_senders_unless_the_server_holds_one_zone() {
    // The server's clock reads three something at night, an hour or two into
    // its day. The client's reads noon. Hours that fall on an earlier day are
    // not counted, so the total says whose day it was.
    let (night, noon) = (east_where_it_is(3), east_where_it_is(12));
    // As rules, which need no zone files; a rule's sign is the other way round.
    let (night_rule, noon_rule) = (format!("NGT{}", -night), format!("NON{}", -noon));
    let whole = |minutes: f64| (minutes - 180.0).abs() < 0.01;
    let cut = |minutes: f64| (60.0..179.0).contains(&minutes);

    let data = tempfile::tempdir().unwrap();
    let env = [("GARLIC_AUTH_TOKENS", "one,two"), ("TZ", night_rule.as_str())];
    let server = Server::start(data.path(), &env, &["--no-drop"]);
    assert!(
        server.log().contains("follows the clock of the machine that sends"),
        "{}",
        server.log()
    );
    let theirs = three_hours(&server, "one", Some(noon));
    assert!(whole(theirs), "the sender's day: {theirs}");
    let ours = three_hours(&server, "two", None);
    assert!(cut(ours), "a sender that does not say goes by the server's zone: {ours}");
    drop(server);

    // One zone for everyone: GARLIC_TZ, whatever the server's own zone is.
    let data = tempfile::tempdir().unwrap();
    let zone = format!("Etc/GMT{:+}", -night);
    let env = [("GARLIC_AUTH_TOKENS", "one"), ("TZ", noon_rule.as_str()), ("GARLIC_TZ", &zone)];
    let server = Server::start(data.path(), &env, &["--no-drop"]);
    let line = format!("one time zone for every machine: {zone}");
    assert!(server.log().contains(&line), "{}", server.log());
    let held = three_hours(&server, "one", Some(noon));
    assert!(cut(held), "the server's one zone: {held}");
}

#[test]
fn a_garlic_tz_that_names_no_zone_stops_the_server_from_starting() {
    let data = tempfile::tempdir().unwrap();
    let env = [("GARLIC_AUTH_TOKENS", "one"), ("GARLIC_TZ", "Mars/Olympus_Mons")];
    let output = serve_command(data.path(), &env, &[]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("stockpot serve: GARLIC_TZ is not a time zone"), "{said}");
    assert!(!said.contains("Olympus") && !said.contains("listening"), "{said}");
    // With garlic off the variable is not read.
    let server = Server::start(data.path(), &env, &["--no-garlic"]);
    assert_eq!(server.post("/drop", "", &json!({"message": "hi"})).0, 202);
}

#[test]
fn a_tz_that_names_no_zone_is_said_at_start() {
    let data = tempfile::tempdir().unwrap();
    let env = [("GARLIC_AUTH_TOKENS", "one"), ("TZ", "Mars/Olympus_Mons")];
    let server = Server::start(data.path(), &env, &["--no-drop"]);
    let line = "this server's time zone (not found, so UTC: is TZ a zone this machine knows?)";
    assert!(server.log().contains(line), "{}", server.log());
    // A rule is a zone, though it has no name.
    let data = tempfile::tempdir().unwrap();
    let env = [("GARLIC_AUTH_TOKENS", "one"), ("TZ", "NGT-3")];
    let server = Server::start(data.path(), &env, &["--no-drop"]);
    assert!(server.log().contains("this server's time zone (its own)"), "{}", server.log());
}

#[test]
fn the_client_reports_what_the_server_said() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::start(data.path(), &[], &[]);
    let url = format!("http://{}/drop", server.addr);
    let drop = |args: &[&str]| {
        let all = [&["drop", "--endpoint", &url], args].concat();
        serve::drop_cli(all.iter().map(Into::into).collect())
    };
    assert_eq!(drop(&["--alias", "Spy", "meet", "at", "noon"]), 0);
    assert_eq!(drop(&["  "]), 2);
    assert_eq!(drop(&["--nonsense"]), 2);
    assert_eq!(drop(&[&"a".repeat(2001)]), 1);
    assert_eq!(drop(&["third"]), 0);
    assert_eq!(drop(&["fourth"]), 1);
    let ids = serve::dropbox::queue::Queue::at(data.path()).waiting();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0].payload.message, "meet at noon");
    assert_eq!(ids[0].payload.alias.as_deref(), Some("Spy"));
    let nobody = ["drop", "--endpoint", "http://127.0.0.1:9/drop", "hi"];
    assert_eq!(serve::drop_cli(nobody.iter().map(Into::into).collect()), 1);
}

/// Answers every request with `answer`; gives its address.
fn web_page(answer: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut line = String::new();
            let mut length = 0;
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some(value) = line.to_lowercase().strip_prefix("content-length: ") {
                    length = value.trim().parse().unwrap();
                }
                line.clear();
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            let _ = reader.get_mut().write_all(answer.as_bytes());
        }
    });
    format!("http://{addr}/")
}

#[test]
fn only_a_drop_that_was_taken_is_reported_as_dropped() {
    let send = |url: &str| {
        let args = ["drop", "--endpoint", url, "hi"];
        serve::drop_cli(args.iter().map(Into::into).collect())
    };
    let page = web_page("HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n<h1>hello</h1>");
    assert_eq!(send(&page), 1);
    let taken = web_page("HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{\"ok\":true}");
    assert_eq!(send(&taken), 0);
    // A page that takes anything is where a redirect would lead.
    let moved = "HTTP/1.1 301 Moved\r\nconnection: close\r\ncontent-length: 0\r\nlocation: ";
    let moved: &str = Box::leak(format!("{moved}{taken}\r\n\r\n").into_boxed_str());
    assert_eq!(send(&web_page(moved)), 1);
}

#[test]
fn a_data_directory_that_is_not_there_is_an_error() {
    let data = tempfile::tempdir().unwrap();
    let typo = data.path().join("typo");
    for action in ["queue", "retry"] {
        let args = ["drop", action, "--data-dir", typo.to_str().unwrap()];
        assert_eq!(serve::drop_cli(args.iter().map(Into::into).collect()), 2);
    }
    assert!(!typo.exists());
}

#[test]
fn a_badly_encoded_body_is_invalid_not_too_large() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::start(data.path(), &[], &[]);
    let mut stream = TcpStream::connect(&server.addr).unwrap();
    write!(stream, "POST / HTTP/1.1\r\nhost: x\r\ntransfer-encoding: chunked\r\n\r\nzz\r\n")
        .unwrap();
    let mut head = [0_u8; 12];
    stream.read_exact(&mut head).unwrap();
    assert_eq!(&head, b"HTTP/1.1 400");
}
