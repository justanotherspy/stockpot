//! `shuck monitor`: a thin client over the daemon, plus the daemon itself.

use std::{
    ffi::OsString,
    io::{Write, stderr, stdin, stdout},
    path::PathBuf,
    time::{Duration, Instant},
};

use color_eyre::{
    Result,
    eyre::{bail, eyre},
};
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use shuck_core::plain::{self, one_line, plain};
use shuck_gh::token;

use crate::{
    client::{Client, NotRunning},
    daemon::{self, Log, Options},
    event::{Event, format_feed},
    hook::run_hook,
    protocol::{Op, Request, Status, TargetStatus, millis},
    server::AlreadyRunning,
    store::{MAX_WAIT, Paths, dir, ensure_dir, open_append},
    stream::{Stream, stream_identity},
    watch::{Watch, parse_watch_spec},
};

/// The help text shared by every subcommand.
const USAGE: &str = include_str!("usage.txt");

/// The version of the JSON documents printed here. It versions the output only,
/// never the daemon's wire format or the journal.
const SCHEMA_VERSION: u32 = 1;
/// How long a following read blocks before asking again.
const FOLLOW_WAIT: Duration = Duration::from_secs(30);
/// The most events one notification carries.
const STREAM_BATCH: usize = 20;

/// A JSON document: the schema handle first, then the payload's own fields.
#[derive(Serialize)]
struct Document<T: Serialize> {
    schema_version: u32,
    #[serde(flatten)]
    body: T,
}

const fn document<T: Serialize>(body: T) -> Document<T> {
    Document { schema_version: SCHEMA_VERSION, body }
}

/// Runs `shuck monitor <args>` and returns the exit code: 0 when it did what was
/// asked, 2 when it could not.
#[must_use]
pub fn run(args: Vec<OsString>) -> i32 {
    let mut args: Vec<String> =
        args.into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let sub = if args.first().is_some_and(|a| !a.starts_with('-')) {
        args.remove(0)
    } else {
        String::new()
    };
    let result = match sub.as_str() {
        "" | "status" => status(&args),
        "watch" => watch(&args),
        "unwatch" => unwatch(&args),
        "events" => events(&args),
        "stream" => stream(&args),
        "poke" => poke(&args),
        "stop" => stop(&args),
        "run" | "start" => run_daemon(&args),
        "log" | "logs" => log(),
        "hook" => return hook(&args),
        "help" => return help(),
        other => {
            let other = one_line(other);
            let _ = writeln!(stderr(), "shuck monitor: unknown subcommand \"{other}\"\n");
            let _ = write!(stderr(), "{USAGE}");
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        // The reader hung up: `| head` is not an error.
        Err(err) if is_broken_pipe(&err) => 0,
        Err(err) if err.downcast_ref::<Help>().is_some() => help(),
        Err(err) => {
            // An error quotes what it could not read or what GitHub answered.
            let _ = writeln!(stderr(), "shuck: {}", plain(&format!("{err:#}")));
            2
        }
    }
}

fn is_broken_pipe(err: &color_eyre::Report) -> bool {
    err.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
}

fn help() -> i32 {
    let _ = write!(stdout(), "{USAGE}");
    0
}

/// `-h` was given.
#[derive(Debug)]
struct Help;

impl std::fmt::Display for Help {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("help requested")
    }
}

impl std::error::Error for Help {}

/// Parsed flags: `-name` or `--name`, a value after `=` or as the next word,
/// anywhere among the arguments.
#[derive(Debug, Default)]
struct Flags {
    given: Vec<(String, String)>,
    rest: Vec<String>,
}

impl Flags {
    fn parse(args: &[String], switches: &[&str], values: &[&str]) -> Result<Self> {
        let mut flags = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                flags.rest.extend(args.by_ref().cloned());
                break;
            }
            let Some(flag) = arg.strip_prefix('-').filter(|f| !f.is_empty()) else {
                flags.rest.push(arg.clone());
                continue;
            };
            let flag = flag.strip_prefix('-').unwrap_or(flag);
            let (name, inline) =
                flag.split_once('=').map_or((flag, None), |(n, v)| (n, Some(v.to_owned())));
            if matches!(name, "h" | "help") {
                return Err(Help.into());
            }
            let value = if switches.contains(&name) {
                inline.unwrap_or_else(|| "true".to_owned())
            } else if values.contains(&name) {
                inline
                    .or_else(|| args.next().cloned())
                    .ok_or_else(|| eyre!("flag needs an argument: -{name}"))?
            } else {
                bail!("flag provided but not defined: -{name}");
            };
            flags.given.push((name.to_owned(), value));
        }
        Ok(flags)
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.given.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn on(&self, name: &str) -> bool {
        self.value(name).is_some_and(|v| matches!(v, "true" | "1" | "t"))
    }

    fn duration(&self, name: &str) -> Result<Option<Duration>> {
        let Some(raw) = self.value(name) else { return Ok(None) };
        parse_duration(raw)
            .map(Some)
            .ok_or_else(|| eyre!("invalid value \"{raw}\" for flag -{name}: not a duration"))
    }
}

/// Go's duration syntax: `90s`, `1h30m`, `1.5h`, `250ms`, or a bare `0`.
fn parse_duration(raw: &str) -> Option<Duration> {
    if raw == "0" {
        return Some(Duration::ZERO);
    }
    let mut rest = raw;
    let mut total = Duration::ZERO;
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let (number, tail) = rest.split_at_checked(digits)?;
        let unit = tail.find(|c: char| c.is_ascii_digit()).unwrap_or(tail.len());
        let (unit, tail) = tail.split_at_checked(unit)?;
        let scale = match unit {
            "h" => 3600.0,
            "m" => 60.0,
            "s" => 1.0,
            "ms" => 1e-3,
            _ => return None,
        };
        let part = Duration::try_from_secs_f64(number.parse::<f64>().ok()? * scale).ok()?;
        total = total.checked_add(part)?;
        rest = tail;
    }
    (!raw.is_empty()).then_some(total)
}

/// The words after the subcommand's flags as something to follow.
fn spec(args: &[String]) -> Result<Watch> {
    parse_watch_spec(args, &std::env::current_dir()?)
}

/// A client that only ever talks to a daemon that is already up.
fn passive() -> Result<Client> {
    let mut client = Client::new()?;
    client.auto_start = false;
    Ok(client)
}

fn say(line: &str) -> Result<()> {
    writeln!(stdout(), "{line}")?;
    Ok(())
}

fn say_json<T: Serialize>(body: T) -> Result<()> {
    say(&serde_json::to_string_pretty(&document(body))?)
}

/// Who reads the journal when nothing else is named: what is waiting is what
/// `events` would show.
const READER: &str = "cli";

fn status(args: &[String]) -> Result<()> {
    let flags = Flags::parse(args, &["json", "no-start"], &[])?;
    let (json, no_start) = (flags.on("json"), flags.on("no-start"));
    let mut client = Client::new()?;
    client.auto_start = !no_start;
    let fetched = if no_start { client.status(READER) } else { status_starting(&mut client) };
    match fetched {
        Ok(status) if json => say_json(status),
        Ok(status) => {
            write!(stdout(), "{}", render_status(&status, Timestamp::now()))?;
            Ok(())
        }
        // Not running is an answer, not a failure, in either format.
        Err(err) if no_start && err.downcast_ref::<NotRunning>().is_some() => {
            if json {
                say_json(Status::default())
            } else {
                say("shuck monitor: not running")
            }
        }
        Err(err) => Err(err),
    }
}

/// Asks for the status, starting a daemon with a token when there is none.
fn status_starting(client: &mut Client) -> Result<Status> {
    with_token(client, |c| c.status(READER))
}

/// Tries a call against a running daemon first and finds a token only when one
/// has to be started: the token belongs to the daemon, and a running one uses
/// its own.
fn with_token<T>(client: &mut Client, call: impl Fn(&Client) -> Result<T>) -> Result<T> {
    let auto_start = std::mem::replace(&mut client.auto_start, false);
    let first = call(client);
    client.auto_start = auto_start;
    match first {
        Err(err) if auto_start && err.downcast_ref::<NotRunning>().is_some() => {
            client.token = token::resolve("")?;
            call(client)
        }
        answered => answered,
    }
}

/// `1h2m3s`, the way Go prints a duration of whole seconds.
fn go_duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    match (h, m) {
        (0, 0) => format!("{s}s"),
        (0, _) => format!("{m}m{s}s"),
        _ => format!("{h}h{m}m{s}s"),
    }
}

/// The status as text. A watch's folder, branch and note, a target and its
/// last error were all named by someone else, so each goes in on one line with
/// nothing that steers a terminal.
pub(crate) fn render_status(st: &Status, now: Timestamp) -> String {
    let mut lines = vec![format!(
        "shuck monitor {} — running (pid {}, up {})",
        one_line(&st.version),
        st.pid,
        go_duration(st.uptime / 1_000_000_000)
    )];
    if st.rate_limit > 0 {
        lines.push(format!("GitHub quota: {}/{} remaining", st.rate_remaining, st.rate_limit));
    }
    lines.push(format!("\nWatching ({}):", st.watches.len()));
    if st.watches.is_empty() {
        lines.push("  nothing — run `shuck monitor watch` in a repository".to_owned());
    }
    lines.extend(st.watches.iter().map(|w| format!("  {}", w.describe())));
    if !st.targets.is_empty() {
        lines.push(format!("\nPull requests ({}):", st.targets.len()));
    }
    let target = |t: &TargetStatus| format!("  {}  {}", one_line(&t.target), target_line(t, now));
    lines.extend(st.targets.iter().map(target));
    let waiting =
        if st.pending > 0 { format!(", {} waiting for you", st.pending) } else { String::new() };
    lines.push(format!("\n{} event(s) recorded{waiting}\n", st.events));
    lines.join("\n")
}

fn target_line(t: &TargetStatus, now: Timestamp) -> String {
    // Green is what the last poll saw, never what a verdict was once called: a
    // run with a cancelled job is over and is not green, and a daemon older
    // than the "finished" verdict stored it as "passed".
    let verdict = match t.verdict.as_str() {
        "failed" => "CI FAILING",
        _ if t.green => "CI green",
        "passed" | "finished" => "CI finished, not verified",
        _ => "CI running or not started",
    };
    let mut parts = vec![verdict.to_owned()];
    if !matches!(t.lifecycle.as_str(), "" | "open") {
        parts.push(one_line(&t.lifecycle));
    }
    if let Some(next) = t.next_poll {
        let left = next.duration_since(now).as_millis();
        parts.push(match u64::try_from(left) {
            Ok(ms) if ms > 0 => {
                format!("next check in {}", go_duration(ms.saturating_add(500) / 1000))
            }
            _ => "checking now".to_owned(),
        });
    }
    if !t.last_error.is_empty() {
        parts.push(format!("error: {}", one_line(&t.last_error)));
    }
    parts.join(" · ")
}

fn watch(args: &[String]) -> Result<()> {
    let flags = Flags::parse(args, &["json"], &[])?;
    let spec = spec(&flags.rest)?;
    let stored = with_token(&mut Client::new()?, |c| c.watch(spec.clone()))?;
    match stored {
        Some(watch) if flags.on("json") => say_json(watch),
        Some(watch) => say(&format!("watching {}", watch.describe())),
        None if flags.on("json") => {
            bail!("the monitor registered the watch but returned no record of it")
        }
        None => say("watching"),
    }
}

fn unwatch(args: &[String]) -> Result<()> {
    let flags = Flags::parse(args, &[], &[])?;
    let spec = spec(&flags.rest)?;
    passive()?.unwatch(&spec.id)?;
    say(&format!("stopped watching {}", one_line(&spec.id)))
}

fn poke(args: &[String]) -> Result<()> {
    let flags = Flags::parse(args, &[], &[])?;
    let id = if flags.rest.is_empty() { String::new() } else { spec(&flags.rest)?.id };
    say(&one_line(&passive()?.poke(&id)?))
}

fn stop(args: &[String]) -> Result<()> {
    Flags::parse(args, &[], &[])?;
    let stopped = passive()?.stop().is_ok();
    say(if stopped { "shuck monitor: stopped" } else { "shuck monitor: not running" })
}

/// Prints the daemon's log. It holds titles and error texts written by others,
/// and lines from before the daemon kept them clean, so it is never copied to
/// the terminal as it is.
fn log() -> Result<()> {
    let Ok(file) = std::fs::File::open(Paths::new(&dir()?).log) else {
        return say("shuck monitor: no log yet");
    };
    plain::copy(file, &mut stdout().lock())?;
    Ok(())
}

fn hook(args: &[String]) -> i32 {
    let Some(event) = args.first() else {
        let _ = writeln!(
            stderr(),
            "shuck monitor hook: which hook? (session-start, user-prompt-submit, post-tool-use, \
             stop, session-end)"
        );
        return 2;
    };
    run_hook(event, stdin(), &mut stdout());
    0
}

fn events(args: &[String]) -> Result<()> {
    let flags = Flags::parse(args, &["json", "all", "follow"], &["consumer", "limit", "wait"])?;
    let wait = flags.duration("wait")?.unwrap_or_default();
    let follow = flags.on("follow");
    if follow && !wait.is_zero() {
        bail!(
            "--wait cannot be combined with --follow: a follow already blocks until you interrupt \
             it"
        );
    }
    let limit = flags.value("limit").map_or(Ok(0), |raw| {
        raw.parse().map_err(|_| eyre!("invalid value \"{raw}\" for flag -limit: not a number"))
    })?;
    let request = Request {
        consumer: flags.value("consumer").unwrap_or(READER).to_owned(),
        limit,
        all: flags.on("all"),
        ..Request::default()
    };
    let client = passive()?;
    let json = flags.on("json");
    if follow {
        return follow_events(&client, request, |events| emit_events(events, json));
    }
    let events = events_within(&client, request, wait)?;
    if events.is_empty() && !json { say("nothing new") } else { emit_events(&events, json) }
}

/// Reads once, re-asking until the whole wait has passed. The daemon caps a
/// single blocking read, and that cap must not leak into what `--wait 30m`
/// promises.
fn events_within(client: &Client, mut request: Request, wait: Duration) -> Result<Vec<Event>> {
    let deadline = Instant::now() + wait;
    let mut backoff = Duration::from_millis(10);
    loop {
        let ask = deadline.saturating_duration_since(Instant::now()).min(MAX_WAIT);
        request.wait_ms = millis(ask);
        let started = Instant::now();
        let (events, _) = client.events(&request)?;
        let left = deadline.saturating_duration_since(Instant::now());
        if !events.is_empty() || request.all || left.is_zero() {
            return Ok(events);
        }
        // Answered early: pace the next ask, so an odd daemon is not a busy loop.
        if started.elapsed() < ask {
            std::thread::sleep(backoff.min(left));
            backoff = backoff.saturating_mul(2).min(MAX_WAIT);
        }
    }
}

/// Hands over batch after batch, empty ones included, until something fails.
fn follow_events(
    client: &Client,
    mut request: Request,
    mut emit: impl FnMut(&[Event]) -> Result<()>,
) -> Result<()> {
    request.all = false;
    request.wait_ms = millis(FOLLOW_WAIT);
    loop {
        let (events, _) = client.events(&request)?;
        emit(&events)?;
    }
}

fn emit_events(events: &[Event], json: bool) -> Result<()> {
    let mut out = String::new();
    for event in events {
        if json {
            out.push_str(&serde_json::to_string(&document(event))?);
            out.push('\n');
        } else {
            out.push_str(&event.text());
            out.push_str("\n\n");
        }
    }
    let mut stdout = stdout().lock();
    stdout.write_all(out.as_bytes())?;
    stdout.flush()?;
    Ok(())
}

/// What a plugin monitor runs: registers the session's tree and prints every
/// event for it. A stream that cannot run says so once and exits 0, because a
/// failure in a notification is a problem the session cannot act on.
fn stream(args: &[String]) -> Result<()> {
    let flags = Flags::parse(args, &["json"], &[])?;
    if std::env::var_os("SHUCK_MONITOR_DISABLE").is_some_and(|v| !v.is_empty()) {
        return Ok(());
    }
    let json = flags.on("json");
    match stream_events(json) {
        Err(err) if !is_broken_pipe(&err) => stand_down(&err, json),
        done => done,
    }
}

fn stream_events(json: bool) -> Result<()> {
    let session = std::env::var("CLAUDE_CODE_SESSION_ID").unwrap_or_default();
    let mut spec = spec(&[])?;
    spec.add_session_scope(&session);
    let mut client = Client::new()?;
    with_token(&mut client, |c| c.watch(spec.clone()))?;
    // From here on a daemon that goes away is the end of the feed: starting
    // another would make `shuck monitor stop` impossible to mean.
    client.auto_start = false;

    // Chosen before the marker is written, so it sees a sibling and not itself.
    let consumer = std::env::var("SHUCK_MONITOR_CONSUMER")
        .ok()
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| stream_identity(client.state_dir(), &spec));
    let marker = Stream::begin(client.state_dir(), &spec, &consumer)?;
    // An identity nobody has used starts now, not at yesterday's failures.
    if let Ok(cursor) = client.seek_new(&consumer) {
        marker.set_origin(cursor);
    }
    let request = Request {
        consumer,
        limit: STREAM_BATCH,
        scope: spec.path.clone(),
        session,
        ..Request::default()
    };
    follow_events(&client, request, |events| {
        marker.beat();
        if events.is_empty() || json {
            return emit_events(events, json);
        }
        // One write, so the batch arrives as one notification.
        let mut stdout = stdout().lock();
        stdout.write_all(format!("{}\n", format_feed(events)).as_bytes())?;
        stdout.flush()?;
        Ok(())
    })
}

fn stand_down(err: &color_eyre::Report, json: bool) -> Result<()> {
    if json {
        let body = serde_json::json!({ "streaming": false, "reason": format!("{err:#}") });
        return say(&serde_json::to_string(&document(body))?);
    }
    // The reason names a folder or quotes GitHub, and this line is handed to
    // the session as a notification.
    let why = one_line(&format!("{err:#}"));
    say(&format!(
        "The shuck monitor is not streaming into this session ({why}). Nothing will tell you \
         about CI failures or review comments as they happen; run `shuck <pr>` or `shuck logs \
         <pr>` when you need to know."
    ))
}

/// Runs the daemon in this process.
fn run_daemon(args: &[String]) -> Result<()> {
    let flags = Flags::parse(args, &["detached", "stay", "no-pins"], &["watch-ttl", "token"])?;
    let detached = flags.on("detached");
    // The log is opened before anything can fail: a detached daemon has no other
    // way to say why it did not start.
    let log = if detached {
        let state = dir()?;
        ensure_dir(&state)?;
        let path: PathBuf = Paths::new(&state).log;
        Log::to(Box::new(open_append(&path)?))
    } else {
        Log::to(Box::new(stderr()))
    };
    let run = || -> Result<()> {
        // Before the token, which can take a moment: each session start asks.
        if passive()?.call(&Request { op: Op::Ping, ..Request::default() }).is_ok() {
            return Err(AlreadyRunning.into());
        }
        let token = token::resolve(flags.value("token").unwrap_or(""))?;
        let watch_ttl = match flags.duration("watch-ttl")? {
            // Zero on the command line means never, and never is negative below.
            Some(d) if d.is_zero() => SignedDuration::from_secs(-1),
            Some(d) => SignedDuration::try_from(d)?,
            None => SignedDuration::ZERO,
        };
        let client = shuck_gh::gh::Client::new(&token);
        let opts = Options {
            watch_ttl,
            exit_when_idle: detached && !flags.on("stay"),
            no_pins: flags.on("no-pins"),
            pin_resolver: Some(Box::new(move || {
                Box::new(shuck_gh::tags::TagResolver::new(shuck_gh::gh::Client::new(&token), false))
            })),
            log: log.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            ..Options::default()
        };
        daemon::run(opts, Box::new(client))
    };
    match run() {
        // Two clients racing to start one is normal.
        Err(err) if err.downcast_ref::<AlreadyRunning>().is_some() => {
            say("shuck monitor: already running")
        }
        Err(err) => {
            if detached {
                log.line(&format!("shuck: {err:#}"));
            }
            Err(err)
        }
        Ok(()) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(ToOwned::to_owned).collect()
    }

    #[test]
    fn flags_are_read_the_way_go_reads_them_and_anywhere() {
        let args = words("--json o/r 7 -limit=3 --wait 1h30m");
        let flags = Flags::parse(&args, &["json"], &["limit", "wait"]).unwrap();
        assert!(flags.on("json"));
        assert_eq!(flags.rest, ["o/r", "7"]);
        assert_eq!(flags.value("limit"), Some("3"));
        assert_eq!(flags.duration("wait").unwrap(), Some(Duration::from_secs(5400)));
        assert!(Flags::parse(&words("--nope"), &[], &[]).is_err());
        assert!(Flags::parse(&words("--wait"), &[], &["wait"]).is_err());
    }

    #[test]
    fn durations_follow_go() {
        for (raw, ms) in [("0", 0), ("90s", 90_000), ("1.5h", 5_400_000), ("250ms", 250)] {
            assert_eq!(parse_duration(raw), Some(Duration::from_millis(ms)), "{raw}");
        }
        for raw in ["", "5", "h", "5x", "1.2.3s"] {
            assert_eq!(parse_duration(raw), None, "{raw}");
        }
        assert_eq!(go_duration(59), "59s");
        assert_eq!(go_duration(3600), "1h0m0s");
    }

    #[test]
    fn the_status_text_is_the_one_people_know() {
        let now: Timestamp = "2026-07-24T12:00:00Z".parse().unwrap();
        let target = |name: &str, verdict: &str, lifecycle: &str| TargetStatus {
            target: name.to_owned(),
            verdict: verdict.to_owned(),
            lifecycle: lifecycle.to_owned(),
            next_poll: Some(now + SignedDuration::from_secs(12)),
            ..TargetStatus::default()
        };
        let status = Status {
            version: "1.2".to_owned(),
            pid: 7,
            uptime: 61_000_000_000,
            rate_remaining: 10,
            rate_limit: 5000,
            targets: vec![target("o/r#1", "failed", "open"), target("o/r#2", "", "draft")],
            events: 3,
            ..Status::default()
        };
        assert_eq!(
            render_status(&status, now),
            "shuck monitor 1.2 — running (pid 7, up 1m1s)\nGitHub quota: 10/5000 remaining\n\n\
             Watching (0):\n  nothing — run `shuck monitor watch` in a repository\n\n\
             Pull requests (2):\n  o/r#1  CI FAILING · next check in 12s\n  o/r#2  CI running or \
             not started · draft · next check in 12s\n\n3 event(s) recorded\n"
        );
    }

    #[test]
    fn nothing_in_a_status_or_a_watch_line_steers_the_terminal() {
        let now: Timestamp = "2026-07-24T12:00:00Z".parse().unwrap();
        // An escape, an OSC that sets the window title, and a line of its own.
        let bad = "\u{1b}[2J\u{1b}]0;owned\u{7}\nPull requests (9):";
        let watch = Watch {
            path: format!("/work/{bad}"),
            owner: "o".to_owned(),
            repo: "r".to_owned(),
            branch: format!("topic{bad}"),
            note: format!("no open pull request{bad}"),
            ..Watch::default()
        };
        let target = TargetStatus {
            target: format!("o/r#7{bad}"),
            lifecycle: format!("draft{bad}"),
            last_error: format!("GitHub said{bad}"),
            ..TargetStatus::default()
        };
        let status = Status {
            version: format!("1.2{bad}"),
            watches: vec![watch.clone()],
            targets: vec![target],
            ..Status::default()
        };
        let clean = "[2J]0;owned Pull requests (9):";
        let said = render_status(&status, now);
        assert!(!said.contains(['\u{1b}', '\u{7}']), "{said:?}");
        assert_eq!(
            said,
            format!(
                "shuck monitor 1.2{clean} — running (pid 0, up 0s)\n\nWatching (1):\n  \
                 /work/{clean} → o/r on topic{clean} [no open pull request{clean}]\n\nPull \
                 requests (1):\n  o/r#7{clean}  CI running or not started · draft{clean} · \
                 error: GitHub said{clean}\n\n0 event(s) recorded\n"
            )
        );
        // The line `shuck monitor watch` answers with.
        let watching = format!("watching {}", watch.describe());
        assert!(!watching.contains(['\u{1b}', '\u{7}', '\n']), "{watching:?}");
    }

    #[test]
    fn only_a_green_poll_is_called_green() {
        let now: Timestamp = "2026-07-24T12:00:00Z".parse().unwrap();
        let line = |verdict: &str, green: bool| {
            let t = TargetStatus { verdict: verdict.to_owned(), green, ..TargetStatus::default() };
            target_line(&t, now)
        };
        assert_eq!(line("passed", true), "CI green");
        assert_eq!(line("", true), "CI green");
        assert_eq!(line("finished", false), "CI finished, not verified");
        // What a daemon older than the "finished" verdict stored for the same run.
        assert_eq!(line("passed", false), "CI finished, not verified");
        assert_eq!(line("failed", false), "CI FAILING");
        assert_eq!(line("failed", true), "CI FAILING");
        assert_eq!(line("", false), "CI running or not started");
    }

    #[test]
    fn a_json_document_leads_with_its_schema() {
        let raw = serde_json::to_string(&document(Status::default())).unwrap();
        assert!(raw.starts_with(r#"{"schema_version":1,"running":false,"#), "{raw}");
    }
}
