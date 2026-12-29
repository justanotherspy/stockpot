//! The shuck command line: what is wrong with the branch you are on.
//!
//! [`run`] is the command. [`report_for`], [`report_text`], [`pins_report`] and
//! [`action_pin`] are the same answers for the dashboard and the MCP server.
//! Those four write nothing to the terminal, which may be the dashboard's:
//! what went wrong without costing the answer is in the report's `warnings`,
//! and only [`run`] prints it.

mod inspect;
mod security;
mod usage;

use std::{
    ffi::OsString,
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

use color_eyre::eyre::{Result, WrapErr as _, bail};
use inspect::Options;
use serde::Serialize;
use shuck_core::{
    action,
    flags::{self, Kind, Parsed, Spec, Stop, go_duration},
    golang, jsonout,
    model::{Report, SecurityReport},
    pins,
    plain::{one_line, plain},
    render,
};
use shuck_gh::{
    cache,
    gh::Client,
    reviews::{REST_NOTE, resolution_unknown},
    tags::{self, TagResolver},
    target::{self, Target},
    token,
};

/// What `upgrade` and `version --check` say: there is no shuck to upgrade.
const PART_OF: &str = "this shuck is part of stockpot, which Homebrew or cargo upgrades as one";

/// The version of the envelope around `shuck all --json`.
const COMBINED_SCHEMA: u32 = 1;

const JSON: Spec =
    ("json", Kind::Bool, "emit machine-readable JSON (stable schema) instead of text");
const TOKEN: Spec = ("token", Kind::Text(""), "GitHub token (overrides GITHUB_TOKEN/GH_TOKEN)");

/// The flags every report command takes.
const INSPECT: [Spec; 13] = [
    ("context", Kind::Int(10), "lines of context kept around each error match"),
    ("short-threshold", Kind::Int(100), "logs with at most this many lines are shown whole"),
    ("tail", Kind::Int(100), "lines tailed when a long log has no error match"),
    ("pattern", Kind::Text(""), "override the error-matching regexp"),
    ("full", Kind::Bool, "show full, untrimmed logs for failed steps"),
    (
        "max-command-lines",
        Kind::Int(30),
        "max lines of a failed step's command to show (0 = no limit)",
    ),
    ("review-comment-limit", Kind::Int(5), "max comments shown per active review thread"),
    TOKEN,
    ("refresh", Kind::Bool, "ignore and rebuild the cache"),
    ("no-cache", Kind::Bool, "do not read or write the cache"),
    ("offline", Kind::Bool, "render only from cache, without network access"),
    JSON,
    (
        "exit-code",
        Kind::Bool,
        "exit 1 when failing CI checks are found (for CI gating; security alerts never flip it)",
    ),
];

/// The extra flags of the default command.
const DEFAULT: [Spec; 5] = [
    (
        "state",
        Kind::Text("open"),
        "security alert state to include: open|all|dismissed|fixed|resolved",
    ),
    ("version", Kind::Bool, "print the shuck version and exit"),
    ("watch", Kind::Bool, "poll until every check reaches a terminal state, then print the report"),
    ("interval", Kind::Time(Duration::from_secs(15)), "poll interval for --watch"),
    (
        "watch-timeout",
        Kind::Time(Duration::ZERO),
        "give up watching after this long (0 = no limit)",
    ),
];

fn removed(cmd: &str) -> Option<&'static [&'static str]> {
    Some(match cmd {
        "mcp" => &[
            "shuck: the MCP server was removed — every tool it exposed is a subcommand now",
            "  (inspect_logs → `shuck logs`, monitor_events → `shuck monitor events`, check_pins → `shuck pins`, …)",
            "Run `shuck --help` for the full list, and drop the shuck entry from your MCP config:",
            "  claude mcp remove --scope user shuck",
        ],
        "compliance" | "c" => &[
            "shuck: `shuck compliance` was removed — shuck no longer checks repo settings against a policy file.",
            "For branch protection and settings drift, use GitHub's own rulesets, or `gh api` in a workflow.",
        ],
        "dependabot" | "d" => &[
            "shuck: `shuck dependabot` was removed — shuck no longer audits .github/dependabot.yml coverage.",
            "Dependabot *alerts* are still reported: `shuck security` covers them alongside code and secret scanning.",
        ],
        "image" | "i" => &[
            "shuck: `shuck image` was removed — shuck no longer resolves GHCR image digests.",
            "For Action pins, `shuck pins` audits a checkout and `shuck action <ref>` resolves one reference.",
        ],
        _ => return None,
    })
}

/// Runs shuck and answers its exit code: 0 when a report was produced, even one
/// showing failures; 2 for an operational error; 1 only under `--exit-code`.
/// The first argument is the program's name.
#[must_use]
pub fn run(args: Vec<OsString>) -> i32 {
    let words: Vec<String> =
        args.iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let (cmd, rest) = words.split_first().map_or(("", words.as_slice()), |(c, r)| (c.as_str(), r));
    if let Some(note) = removed(cmd) {
        for line in note {
            complain(line);
        }
        return 2;
    }
    let done = match cmd {
        "monitor" | "m" => {
            // The monitor reads what follows its own name.
            return shuck_monitor::cli::run(args.into_iter().skip(2).collect());
        }
        "upgrade" => {
            complain(&format!("shuck: {PART_OF}"));
            return 2;
        }
        "setup" => {
            complain("shuck: `stockpot setup` wires this one into Claude Code");
            return 2;
        }
        "version" => run_version(rest),
        "logs" | "l" => run_logs(rest),
        "reviews" | "r" => run_reviews(rest),
        "pins" | "pin" | "p" => run_pins(rest),
        "action" | "a" => run_action(rest),
        "security" | "s" => run_security(rest),
        "all" => run_default(rest),
        _ => run_default(&words),
    };
    done.unwrap_or_else(|e| {
        // An error quotes what GitHub answered or a file it could not read.
        complain(&format!("shuck: {}", plain(&format!("{e:#}"))));
        2
    })
}

/// Parses flags; on help or a mistake prints the usage and answers the exit
/// code. `help_ok` is what asking for help exits with.
fn parse(
    name: &str,
    usage: &str,
    specs: &[Spec],
    args: &[String],
    help_ok: i32,
) -> Result<Parsed, i32> {
    flags::parse(specs, args).map_err(|stop| {
        let code = match stop {
            Stop::Help => help_ok,
            Stop::Bad(why) => {
                complain(&plain(&why));
                2
            }
        };
        if usage.is_empty() {
            complain(&format!("Usage of {name}:"));
        }
        // The usage ends its own last line. One that cannot be written is
        // dropped, as in `complain`.
        let _ = write!(io::stderr().lock(), "{usage}{}", flags::defaults(specs));
        code
    })
}

/// Unwraps [`parse`] inside a command: a help or usage exit ends it.
macro_rules! parsed {
    ($e:expr) => {
        match $e {
            Ok(p) => p,
            Err(code) => return Ok(code),
        }
    };
}

fn options(p: &Parsed) -> Options {
    Options {
        context: p.int("context"),
        short_threshold: p.int("short-threshold"),
        tail: p.int("tail"),
        pattern: p.text("pattern"),
        full: p.on("full"),
        max_command_lines: p.int("max-command-lines"),
        review_comment_limit: p.int("review-comment-limit"),
        ci_only: false,
        reviews_only: false,
        token: p.text("token"),
        refresh: p.on("refresh"),
        no_cache: p.on("no-cache"),
        offline: p.on("offline"),
    }
}

/// Writes one line to stderr, where the command line says what went wrong or
/// what it is waiting for. A stderr that cannot be written to costs the line
/// and nothing else: there is nowhere left to say so, and no answer or exit
/// code depends on it.
fn complain(line: &str) {
    let _ = say(line);
}

/// [`complain`] for the one caller that must know whether the line arrived:
/// `--watch`, which stops once nobody can read its progress.
fn say(line: &str) -> io::Result<()> {
    writeln!(io::stderr().lock(), "{line}")
}

/// Writes to stdout. A reader that went away is not worth an error.
fn print(write: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    match write(&mut out).and_then(|()| out.flush()) {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e.into()),
        _ => Ok(()),
    }
}

/// [`print`] for text with words from GitHub in it: nothing in those may steer
/// the terminal. JSON escapes them by itself.
fn print_plain(write: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> Result<()> {
    let mut text = Vec::new();
    write(&mut text)?;
    print(|w| w.write_all(plain(&String::from_utf8_lossy(&text)).as_bytes()))
}

/// Says on stderr what a report could not do on the way. Only the command
/// line does: the library hands the warnings back, because its caller may be a
/// dashboard that owns the terminal.
fn tell(warnings: &[String]) {
    for warning in warnings {
        complain(&format!("shuck: warning: {}", one_line(warning)));
    }
}

/// Prints an inspection and answers the exit code.
fn emit(report: &Report, p: &Parsed) -> Result<i32> {
    tell(&report.warnings);
    if p.on("json") {
        note_unknown(report);
        print(|w| jsonout::encode(w, report))?;
    } else {
        print_plain(|w| w.write_all(report_text(report).as_bytes()))?;
    }
    Ok(exit_for(report, p.on("exit-code")))
}

/// Says on stderr, beside a JSON document, that threads may be resolved.
fn note_unknown(report: &Report) {
    if !report.reviews.is_empty() && resolution_unknown(&report.reviews_fingerprint) {
        complain(&format!("shuck: {REST_NOTE}"));
    }
}

fn exit_for(report: &Report, gate: bool) -> i32 {
    i32::from(gate && report.has_failures())
}

fn run_version(args: &[String]) -> Result<i32> {
    let specs = [("check", Kind::Bool, "check for a newer release")];
    let usage = "shuck version: print the installed version.\n";
    let p = parsed!(parse("shuck version", usage, &specs, args, 0));
    print(|w| {
        writeln!(w, "shuck {}", env!("CARGO_PKG_VERSION"))?;
        if p.on("check") {
            writeln!(w, "{PART_OF}")?;
        }
        Ok(())
    })?;
    Ok(0)
}

fn run_logs(args: &[String]) -> Result<i32> {
    let run: Spec = (
        "run",
        Kind::Text(""),
        "inspect a single workflow run by run ID or run/job URL instead of a PR",
    );
    let specs: Vec<Spec> = INSPECT.into_iter().chain([run]).collect();
    let p = parsed!(parse("shuck logs", usage::LOGS, &specs, args, 0));
    let run = p.text("run");
    let tgt = if run.is_empty() { target::resolve(&p.rest)? } else { run_target(&run, &p.rest)? };
    let o = Options { ci_only: true, ..options(&p) };
    emit(&inspect::inspect(&tgt, &o)?, &p)
}

/// The target `--run` names: a run or job URL, or a bare run id with the
/// repository from the arguments or the checkout.
fn run_target(run: &str, rest: &[String]) -> Result<Target> {
    if run.contains(['/', ':']) {
        let tgt = target::resolve(&[run.to_owned()])?;
        if tgt.run_id == 0 {
            bail!("--run {run:?} is not a GitHub Actions run or job URL");
        }
        return Ok(tgt);
    }
    let Some(run_id) = run.parse::<u64>().ok().filter(|n| *n > 0) else {
        bail!("--run must be a run ID or a github.com/.../actions/runs/<id> URL, got {run:?}");
    };
    let (owner, repo) = target::resolve_repo(rest)?;
    Ok(Target { owner, repo, run_id, ..Target::default() })
}

fn run_reviews(args: &[String]) -> Result<i32> {
    let mut specs = INSPECT;
    for s in &mut specs {
        if s.0 == "exit-code" {
            s.2 = "accepted for parity with the other report commands; reviews carry no verdict, so it never changes the exit code";
        }
    }
    let p = parsed!(parse("shuck reviews", usage::REVIEWS, &specs, args, 0));
    let tgt = target::resolve(&p.rest)?;
    if tgt.run_id != 0 {
        bail!("reviews require a PR target, not a run/job URL");
    }
    let o = Options { reviews_only: true, ..options(&p) };
    emit(&inspect::inspect(&tgt, &o)?, &p)
}

fn run_pins(args: &[String]) -> Result<i32> {
    let specs = [
        JSON,
        (
            "exit-code",
            Kind::Bool,
            "exit 1 when an unpinned or stale reference is found (for CI gating)",
        ),
        ("refresh", Kind::Bool, "ignore and rebuild the cached tag lists"),
        ("offline", Kind::Bool, "list the references without resolving their latest releases"),
        TOKEN,
    ];
    let p = parsed!(parse("shuck pins", usage::PINS, &specs, args, 2));
    let root = match p.rest.as_slice() {
        [] => ".",
        [one] => one.as_str(),
        _ => bail!("too many arguments (expected: shuck pins [dir])"),
    };
    let report = audit_pins(Path::new(root), &p.text("token"), p.on("refresh"), p.on("offline"))?;
    tell(&report.warnings);
    if p.on("json") {
        print(|w| pins::encode_json(w, &report))?;
    } else {
        print_plain(|w| pins::render(w, &report))?;
    }
    Ok(i32::from(p.on("exit-code") && report.has_issues()))
}

/// Audits a checkout's workflow files. Without a token public actions still
/// resolve, at the anonymous rate limit.
fn audit_pins(root: &Path, token: &str, refresh: bool, offline: bool) -> Result<pins::Report> {
    if let Err(e) = std::fs::metadata(root) {
        let root = root.display();
        if e.kind() == io::ErrorKind::NotFound {
            bail!("read {root}: stat {root}: no such file or directory");
        }
        bail!("read {root}: {e}");
    }
    if offline {
        return Ok(pins::repository(root, None)?);
    }
    let resolver = TagResolver::new(Client::new(&token::discover(token)), refresh);
    let mut report = pins::repository(root, Some(&resolver))?;
    report.warnings = resolver.take_warnings();
    Ok(report)
}

fn run_action(args: &[String]) -> Result<i32> {
    let specs = [
        ("json", Kind::Bool, "emit machine-readable JSON instead of the text detail"),
        TOKEN,
        ("refresh", Kind::Bool, "ignore the cache and re-fetch the action's tags"),
    ];
    let p = parsed!(parse("shuck action", usage::ACTION, &specs, args, 0));
    let reference = match p.rest.as_slice() {
        [one] => action::parse_ref(one)?,
        [one, _] if one.contains('@') => {
            bail!("specify the version once: either {one} or a separate argument, not both")
        }
        [one, version] => action::parse_ref(&format!("{one}@{version}"))?,
        [] => bail!("missing action (expected: shuck action owner/action[@version])"),
        _ => bail!("too many arguments (expected: shuck action owner/action[@version])"),
    };
    let (found, warning) = resolve_action(reference, &p.text("token"), p.on("refresh"))?;
    tell(warning.as_slice());
    print(
        |w| if p.on("json") { action::encode_json(w, &found) } else { action::render(w, &found) },
    )?;
    Ok(0)
}

/// Selects the latest tag of an action that matches what was asked for, and
/// answers beside it why the tags could not be cached, when they could not.
fn resolve_action(
    reference: action::Ref,
    token: &str,
    refresh: bool,
) -> Result<(action::Resolved, Option<String>)> {
    if let Ok(dir) = cache::action_dir(&reference.owner, &reference.repo) {
        let _ = cache::purge(tags::TTL, dir);
    }
    let client = Client::new(&token::discover(token));
    let tags::Tags { tags: found, warning } =
        tags::load_or_fetch_tags(&client, &reference.owner, &reference.repo, refresh)?;
    if found.is_empty() {
        bail!("{} has no tags to pin", reference.repo_slug());
    }
    let tag =
        action::select(&found, &reference.constraint).wrap_err_with(|| reference.repo_slug())?;
    Ok((action::Resolved { reference, tag: tag.name, sha: tag.sha }, warning))
}

fn run_security(args: &[String]) -> Result<i32> {
    let specs = [
        ("json", Kind::Bool, "emit machine-readable JSON instead of the text summary"),
        TOKEN,
        ("state", Kind::Text("open"), "alert state to show: open|all|dismissed|fixed|resolved"),
        ("refresh", Kind::Bool, "ignore the cache and re-fetch alerts"),
        ("exit-code", Kind::Bool, "exit 1 when open alerts are found (for CI gating)"),
    ];
    let p = parsed!(parse("shuck security", usage::SECURITY, &specs, args, 0));
    let state = p.text("state").trim().to_lowercase();
    if !security::valid_state(&state) {
        bail!("invalid --state {state:?} (want: open|all|dismissed|fixed|resolved)");
    }
    let (owner, repo) = target::resolve_repo(&p.rest)?;
    let token = token::discover(&p.text("token"));
    let report = security::security(&owner, &repo, &state, &token, p.on("refresh"))?;
    if token.is_empty() && !security::any_source_ok(&report) {
        complain(
            "shuck: no GitHub token found (set GITHUB_TOKEN/GH_TOKEN, or run `gh auth login`); security data and private repos usually require one.",
        );
    }
    if p.on("json") {
        print(|w| shuck_core::security::encode_json(w, &report))?;
    } else {
        print_plain(|w| shuck_core::security::render(w, &report))?;
    }
    Ok(i32::from(p.on("exit-code") && security::has_open_alerts(&report)))
}

/// The default command: checks, reviews and, for a pull request, the
/// repository's security alerts.
fn run_default(args: &[String]) -> Result<i32> {
    let specs: Vec<Spec> = INSPECT.into_iter().chain(DEFAULT).collect();
    let p = parsed!(parse("shuck", usage::USAGE, &specs, args, 2));
    if p.on("version") {
        print(|w| writeln!(w, "shuck {}", env!("CARGO_PKG_VERSION")))?;
        return Ok(0);
    }
    let tgt = target::resolve(&p.rest)?;
    let mut o = options(&p);
    // Both halves use one credential, looked up once.
    if !o.offline {
        o.token = token::discover(&o.token);
    }
    let report = if p.on("watch") { watch(&tgt, &o, &p)? } else { inspect::inspect(&tgt, &o)? };
    if tgt.run_id != 0 || o.offline {
        return emit(&report, &p);
    }
    let alerts = security::security(&tgt.owner, &tgt.repo, &p.text("state"), &o.token, o.refresh);
    emit_all(&report, &alerts, &p)
}

#[derive(Serialize)]
struct Combined {
    schema_version: u32,
    inspection: jsonout::Document,
    #[serde(skip_serializing_if = "Option::is_none")]
    security: Option<shuck_core::security::Document>,
    #[serde(skip_serializing_if = "String::is_empty")]
    security_error: String,
}

/// Prints both halves. The alerts never change the exit code, and failing to
/// read them costs one line.
fn emit_all(report: &Report, alerts: &Result<SecurityReport>, p: &Parsed) -> Result<i32> {
    tell(&report.warnings);
    if p.on("json") {
        note_unknown(report);
        let doc = Combined {
            schema_version: COMBINED_SCHEMA,
            inspection: jsonout::new_document(report),
            security: alerts.as_ref().ok().map(shuck_core::security::new_document),
            security_error: alerts.as_ref().err().map_or_default(|e| format!("{e:#}")),
        };
        print(|w| golang::encode_json(w, &doc))?;
    } else {
        print_plain(|w| {
            w.write_all(report_text(report).as_bytes())?;
            writeln!(w)?;
            match alerts {
                Ok(found) => shuck_core::security::render(w, found),
                Err(e) => writeln!(w, "security alerts: unavailable ({e:#})"),
            }
        })?;
    }
    Ok(exit_for(report, p.on("exit-code")))
}

/// How long `--watch` waits for the first check to show up.
const NO_CHECKS: Duration = Duration::from_secs(60);

/// Polls until nothing is running or the time is up, and answers the last
/// report.
fn watch(tgt: &Target, o: &Options, p: &Parsed) -> Result<Report> {
    let (interval, limit) = (p.time("interval"), p.time("watch-timeout"));
    if o.offline {
        bail!(
            "--watch cannot be combined with --offline: the cache does not change while you wait"
        );
    }
    if interval.is_zero() {
        bail!("--interval must be positive, got {}", go_duration(interval));
    }
    let start = Instant::now();
    loop {
        let report = inspect::inspect(tgt, o)?;
        // Right after a push there are no checks yet.
        let too_early = report.has_no_checks() && !o.reviews_only && start.elapsed() < NO_CHECKS;
        if report.is_terminal() && !too_early {
            return Ok(report);
        }
        let running = report.running_jobs.len().saturating_add(report.pending.len());
        let mut wait = interval;
        if !limit.is_zero() {
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero() {
                complain(&format!(
                    "shuck: gave up watching after {} with {running} job(s) still running",
                    go_duration(limit)
                ));
                return Ok(report);
            }
            wait = wait.min(left);
        }
        // The report that is answered has its own said when it is printed.
        tell(&report.warnings);
        // A watch nobody can read would go on asking GitHub, on the token's
        // quota, until every check ends: it stops instead.
        say(&format!(
            "shuck: {running} running, {} failed so far — re-checking in {}",
            report.failed_jobs.len(),
            go_duration(Duration::from_secs(
                wait.saturating_add(Duration::from_millis(500)).as_secs()
            ))
        ))
        .wrap_err("--watch stopped: nobody can read its progress on stderr")?;
        std::thread::sleep(wait);
    }
}

/// The checks of a pull request or run, with the failing steps' logs.
///
/// `target` is what the command line takes (`42`, `owner/repo 42`,
/// `owner/repo#42` or a GitHub URL); without one it is the open pull request
/// of the branch checked out in `dir`.
///
/// Nothing is printed. What could not be done on the way (annotations, the
/// cache) is in the report's `warnings`, oldest first, for the caller to show:
/// through a sanitiser, because GitHub's words may be in them.
///
/// # Errors
/// When the target names nothing, there is no token, or GitHub cannot be read.
pub fn report_for(dir: &Path, target: Option<&str>) -> Result<Report> {
    let words: Vec<String> = match target.map(str::trim).filter(|t| !t.is_empty()) {
        None => Vec::new(),
        Some(t) if t.contains("://") => vec![t.to_owned()],
        Some(t) => t
            .split(|c: char| c.is_whitespace() || c == '#')
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect(),
    };
    let tgt = target::resolve_in(dir, &words)?;
    inspect::inspect(&tgt, &Options { ci_only: true, ..Options::default() })
}

/// The text `shuck` prints for a report.
#[must_use]
pub fn report_text(report: &Report) -> String {
    let mut out = render::report_text(report);
    if !report.reviews.is_empty() && resolution_unknown(&report.reviews_fingerprint) {
        out.push_str(REST_NOTE);
        out.push('\n');
    }
    out
}

/// Audits the workflow action pins of the checkout at `dir`.
///
/// Nothing is printed: a tag list that could not be cached is in the report's
/// `warnings`.
///
/// # Errors
/// When `dir` cannot be read. An action that cannot be resolved is a note on
/// its finding.
pub fn pins_report(dir: &Path) -> Result<pins::Report> {
    audit_pins(dir, "", false, false)
}

/// The line to paste after `uses:` for an action such as `actions/checkout` or
/// `actions/checkout@v4`.
///
/// Nothing is printed, and a tag list that could not be cached costs nothing
/// but the next lookup.
///
/// # Errors
/// When the reference is malformed, or no tag matches.
pub fn action_pin(spec: &str) -> Result<String> {
    Ok(resolve_action(action::parse_ref(spec)?, "", false)?.0.pin_line())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one spelling means to a command: a value, or the mistake's words.
    type Read<T> = Result<T, String>;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(ToOwned::to_owned).collect()
    }

    fn told<T>(parsed: Result<Parsed, Stop>, get: impl Fn(&Parsed) -> T) -> Read<T> {
        match parsed {
            Ok(p) => Ok(get(&p)),
            Err(Stop::Bad(why)) => Err(why),
            Err(Stop::Help) => Err("help".to_owned()),
        }
    }

    /// The same words to a report command and to a monitor subcommand.
    fn both<T>(report: &str, monitor: &str, get: impl Fn(&Parsed) -> T + Copy) -> [Read<T>; 2] {
        let specs: Vec<Spec> = INSPECT.into_iter().chain(DEFAULT).collect();
        [
            told(flags::parse(&specs, &words(report)), get),
            told(shuck_monitor::cli::parse_flags("events", &words(monitor)), get),
        ]
    }

    #[test]
    fn a_flag_means_the_same_to_a_report_and_to_the_monitor() {
        // A switch, in every spelling Go takes and a few it refuses.
        for (spelling, want) in [
            ("--json", Some(true)),
            ("-json", Some(true)),
            ("\u{2014}json", Some(true)),
            ("\u{2013}json", Some(true)),
            ("--json=true", Some(true)),
            ("--json=TRUE", Some(true)),
            ("--json=T", Some(true)),
            ("--json=1", Some(true)),
            ("--json=false", Some(false)),
            ("--json=0", Some(false)),
            ("", Some(false)),
            ("--json=yes", None),
            ("--json=on", None),
            ("--json=", None),
        ] {
            let [report, monitor] = both(spelling, spelling, |p| p.on("json"));
            assert_eq!(report, monitor, "{spelling}");
            assert_eq!(report.clone().ok(), want, "{spelling}: {report:?}");
        }

        // A duration: `--interval` there, `--wait` here.
        for (value, want) in [
            ("1h30m", Some(5_400_000)),
            ("90s", Some(90_000)),
            ("1.5h", Some(5_400_000)),
            ("250ms", Some(250)),
            ("500000us", Some(500)),
            ("+1s", Some(1000)),
            ("0", Some(0)),
            ("5", None),
            ("1x", None),
            ("-1s", None),
        ] {
            let report =
                told(flags::parse(&DEFAULT, &words(&format!("--interval {value}"))), |p| {
                    p.time("interval").as_millis()
                });
            let monitor = told(
                shuck_monitor::cli::parse_flags("events", &words(&format!("--wait={value}"))),
                |p| p.time("wait").as_millis(),
            );
            assert_eq!(report.clone().ok(), want, "{value}: {report:?}");
            assert_eq!(monitor.clone().ok(), want, "{value}: {monitor:?}");
            // The mistake is worded the same but for the flag's name.
            if let (Err(there), Err(here)) = (report, monitor) {
                assert_eq!(there.replace("-interval", "-wait"), here, "{value}");
            }
        }

        // A flag neither has, and one that lost its value.
        for spelling in ["--nope", "--nope=1", "--context", "---json"] {
            let [report, monitor] = both(spelling, &spelling.replace("context", "limit"), |_| ());
            let report = report.map_err(|why| why.replace("-context", "-limit"));
            assert!(report.is_err(), "{spelling}");
            assert_eq!(report, monitor, "{spelling}");
        }
    }
}
