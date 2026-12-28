//! `shuck monitor`: a thin client over the daemon, plus the daemon itself.

use std::{
    ffi::OsString,
    io::{Write, stderr, stdin, stdout},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use color_eyre::{
    Result,
    eyre::{bail, eyre},
};
use jiff::{SignedDuration, Timestamp};
use serde::Serialize;
use shuck_core::{
    flags::{self, Kind, Parsed, Spec, Stop, go_duration},
    plain::{self, one_line, plain},
};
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
struct Document<T> {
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
    let run: fn(&Parsed) -> Result<()> = match sub.as_str() {
        "" | "status" => status,
        "watch" => watch,
        "unwatch" => unwatch,
        "events" => events,
        "stream" => stream,
        "poke" => poke,
        "stop" => stop,
        "run" | "start" => run_daemon,
        "log" | "logs" => log,
        "hook" => return hook(&args),
        "help" => return help(),
        other => {
            let other = one_line(other);
            let _ = writeln!(stderr(), "shuck monitor: unknown subcommand \"{other}\"\n");
            let _ = write!(stderr(), "{USAGE}");
            return 2;
        }
    };
    let flags = match parse_flags(&sub, &args) {
        Ok(flags) => flags,
        Err(Stop::Help) => return help(),
        // A flag that cannot be read is never guessed at: `--json=yes` taken
        // for "off" would print text to a program that asked for JSON.
        Err(Stop::Bad(why)) => {
            let _ = writeln!(stderr(), "shuck: {}", plain(&why));
            return 2;
        }
    };
    match run(&flags) {
        Ok(()) => 0,
        // The reader hung up: `| head` is not an error.
        Err(err) if is_broken_pipe(&err) => 0,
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

const JSON: Spec = ("json", Kind::Bool, "JSON with schema_version");

/// What a subcommand takes: its flags, and how many words beside them.
type Takes = (&'static [Spec], usize);

/// A target is one word, or `owner/repo 42`.
const TARGET: usize = 2;

/// The flags and words of each subcommand that has any; `None` for a name
/// that is not one.
fn takes(sub: &str) -> Option<Takes> {
    Some(match sub {
        "" | "status" => {
            (&[JSON, ("no-start", Kind::Bool, "do not start the monitor if it is not running")], 0)
        }
        "watch" => (&[JSON], TARGET),
        "unwatch" | "poke" => (&[], TARGET),
        "events" => (
            &[
                JSON,
                ("all", Kind::Bool, "the whole retained journal, not just what is new"),
                ("follow", Kind::Bool, "keep printing events as they arrive"),
                ("consumer", Kind::Text(READER), "the identity whose cursor advances"),
                ("limit", Kind::Int(0), "at most this many (0 = no limit)"),
                ("wait", Kind::Time(Duration::ZERO), "block up to this long when nothing is new"),
            ],
            0,
        ),
        "stream" => (&[JSON], 0),
        "run" | "start" => (
            &[
                ("detached", Kind::Bool, "log to the monitor's log file and exit when idle"),
                ("stay", Kind::Bool, "keep running even with nothing left to watch"),
                ("no-pins", Kind::Bool, "do not audit workflow files for stale action pins"),
                ("watch-ttl", Kind::Time(Duration::ZERO), "drop watches nobody asks about"),
                ("token", Kind::Text(""), "GitHub token (overrides GITHUB_TOKEN/GH_TOKEN)"),
            ],
            0,
        ),
        "stop" | "log" | "logs" => (&[], 0),
        _ => return None,
    })
}

/// Reads the flags of `shuck monitor <sub>` the way [`run`] does.
///
/// The parser is the one every other shuck command uses: the same spellings of
/// a flag, of a switch's value and of a duration mean the same here as there.
///
/// # Errors
/// [`Stop::Help`] for `-h`; [`Stop::Bad`] for a flag the subcommand does not
/// have, a value that cannot be read, a word where none is taken, or a name
/// that is no subcommand.
pub fn parse_flags(sub: &str, args: &[String]) -> Result<Parsed, Stop> {
    let Some((specs, words)) = takes(sub) else {
        return Err(Stop::Bad(format!("unknown subcommand {sub:?}")));
    };
    let parsed = flags::parse(specs, args)?;
    if let Some(extra) = parsed.rest.get(words) {
        return Err(Stop::Bad(format!("unexpected argument {extra:?}")));
    }
    Ok(parsed)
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

fn status(flags: &Parsed) -> Result<()> {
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

/// The status as text. A watch's folder, branch and note, a target and its
/// last error were all named by someone else, so each goes in on one line with
/// nothing that steers a terminal.
pub(crate) fn render_status(st: &Status, now: Timestamp) -> String {
    let mut lines = vec![format!(
        "shuck monitor {} — running (pid {}, up {})",
        one_line(&st.version),
        st.pid,
        go_duration(Duration::from_secs(st.uptime / 1_000_000_000))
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
                let secs = Duration::from_secs(ms.saturating_add(500) / 1000);
                format!("next check in {}", go_duration(secs))
            }
            _ => "checking now".to_owned(),
        });
    }
    if !t.last_error.is_empty() {
        parts.push(format!("error: {}", one_line(&t.last_error)));
    }
    parts.join(" · ")
}

fn watch(flags: &Parsed) -> Result<()> {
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

fn unwatch(flags: &Parsed) -> Result<()> {
    let spec = spec(&flags.rest)?;
    passive()?.unwatch(&spec.id)?;
    say(&format!("stopped watching {}", one_line(&spec.id)))
}

fn poke(flags: &Parsed) -> Result<()> {
    let id = if flags.rest.is_empty() { String::new() } else { spec(&flags.rest)?.id };
    say(&one_line(&passive()?.poke(&id)?))
}

fn stop(_: &Parsed) -> Result<()> {
    let stopped = passive()?.stop().is_ok();
    say(if stopped { "shuck monitor: stopped" } else { "shuck monitor: not running" })
}

/// Prints the daemon's log. It holds titles and error texts written by others,
/// and lines from before the daemon kept them clean, so it is never copied to
/// the terminal as it is.
fn log(_: &Parsed) -> Result<()> {
    show_log(&Paths::new(&dir()?).log, &mut stdout().lock())
}

/// Writes the log at `path` to `out`, without whatever in it steers a terminal.
fn show_log(path: &Path, out: &mut impl Write) -> Result<()> {
    let Ok(file) = std::fs::File::open(path) else {
        writeln!(out, "shuck monitor: no log yet")?;
        return Ok(());
    };
    plain::copy(file, out)?;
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

fn events(flags: &Parsed) -> Result<()> {
    let wait = flags.time("wait");
    let follow = flags.on("follow");
    if follow && !wait.is_zero() {
        bail!(
            "--wait cannot be combined with --follow: a follow already blocks until you interrupt \
             it"
        );
    }
    let limit = usize::try_from(flags.int("limit")).map_err(|_| {
        eyre!("invalid value \"{}\" for flag -limit: not a count", flags.int("limit"))
    })?;
    let request = Request {
        consumer: flags.text("consumer"),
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
    // What is left of the wait is counted from its start, so no deadline has
    // to fit on the clock.
    let began = Instant::now();
    let mut backoff = Duration::from_millis(10);
    loop {
        let ask = wait.saturating_sub(began.elapsed()).min(MAX_WAIT);
        request.wait_ms = millis(ask);
        let started = Instant::now();
        let (events, _) = client.events(&request)?;
        let left = wait.saturating_sub(began.elapsed());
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
fn stream(flags: &Parsed) -> Result<()> {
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
fn run_daemon(flags: &Parsed) -> Result<()> {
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
        let token = token::resolve(&flags.text("token"))?;
        let watch_ttl = match flags.time("watch-ttl") {
            // Zero on the command line means never, and never is negative below.
            d if d.is_zero() && flags.given("watch-ttl") => SignedDuration::from_secs(-1),
            d => SignedDuration::try_from(d)?,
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
        let flags = parse_flags("events", &words("--json -limit=3 --wait 1h30m")).unwrap();
        assert!(flags.on("json") && !flags.on("all"));
        assert_eq!((flags.int("limit"), flags.time("wait")), (3, Duration::from_mins(90)));
        assert_eq!(flags.text("consumer"), READER);
        let flags = parse_flags("watch", &words("o/r --json 7")).unwrap();
        assert!(flags.on("json"));
        assert_eq!(flags.rest, ["o/r", "7"]);
        // No subcommand is the status.
        assert!(parse_flags("", &words("-no-start")).unwrap().on("no-start"));
        // Zero asked for is not the zero nobody asked for.
        assert!(parse_flags("run", &words("--watch-ttl 0")).unwrap().given("watch-ttl"));
        assert!(!parse_flags("run", &[]).unwrap().given("watch-ttl"));
        assert_eq!(parse_flags("stop", &words("-h")).unwrap_err(), Stop::Help);
    }

    #[test]
    fn what_cannot_be_read_is_a_usage_error_and_never_a_guess() {
        let bad = |sub: &str, line: &str| match parse_flags(sub, &words(line)) {
            Err(Stop::Bad(why)) => why,
            other => format!("{other:?}"),
        };
        // These used to mean "off", and the caller got text for JSON.
        assert_eq!(
            bad("status", "--json=yes"),
            "invalid boolean value \"yes\" for -json: parse error"
        );
        assert!(parse_flags("status", &words("--json=TRUE")).unwrap().on("json"));
        // A dash a phone or a chat window wrote is the flag it was meant as,
        // not a word to follow as a folder.
        assert!(parse_flags("watch", &words("\u{2014}json")).unwrap().on("json"));
        assert_eq!(bad("status", "--nope"), "flag provided but not defined: -nope");
        assert_eq!(bad("events", "--wait"), "flag needs an argument: -wait");
        assert_eq!(bad("events", "--wait 5"), "invalid value \"5\" for flag -wait: parse error");
        assert_eq!(bad("events", "--limit x"), "invalid value \"x\" for flag -limit: parse error");
        // A word where none is taken was dropped without a word.
        assert_eq!(bad("status", "o/r"), "unexpected argument \"o/r\"");
        assert_eq!(bad("events", "--json later"), "unexpected argument \"later\"");
        assert_eq!(bad("log", "--follow"), "flag provided but not defined: -follow");
        assert_eq!(bad("watch", "o/r 7 8"), "unexpected argument \"8\"");
        assert_eq!(bad("hook", ""), "unknown subcommand \"hook\"");

        // And the command answers 2 before it has asked the monitor anything.
        let run_with = |line: &str| run(words(line).into_iter().map(OsString::from).collect());
        assert_eq!(run_with("status --json=yes"), 2);
        assert_eq!(run_with("stop now"), 2);
        assert_eq!(run_with("stream --jsno"), 2);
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
                "shuck monitor 1.2{clean} \u{2014} running (pid 0, up 0s)\n\nWatching (1):\n  \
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
    fn a_log_from_before_it_was_kept_clean_is_shown_clean() {
        // What an older monitor wrote: a title as GitHub sent it. The forged
        // line stays a line, as in any log, but nothing in it reaches the
        // terminal as a command.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("daemon.log");
        let raw = "2026-07-24T12:00:00Z event 1 ci.failed o/r#7: \u{1b}]52;c;ZXZpbA==\u{7}\u{1b}[2K\n\
                   2026-07-24T12:00:01Z event 2 \u{9b}31mci.passed\n";
        std::fs::write(&path, raw).unwrap();
        let mut out = Vec::new();
        show_log(&path, &mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "2026-07-24T12:00:00Z event 1 ci.failed o/r#7: ]52;c;ZXZpbA==[2K\n\
             2026-07-24T12:00:01Z event 2 31mci.passed\n"
        );
        // No log is said, not an error.
        let mut out = Vec::new();
        show_log(&tmp.path().join("none"), &mut out).unwrap();
        assert_eq!(out, b"shuck monitor: no log yet\n");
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
