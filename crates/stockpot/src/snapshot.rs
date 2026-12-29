//! Everything the dashboard shows, gathered once: a plain value, so the text
//! summary, the live board, `--json` and the MCP server all say the same.

use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use devup::PlanState;
use garlic::{commands::status_json, config::read_config, paths::Paths, state::load_state};
use serde::Serialize;
use shuck_core::plain::one_line;

/// One look at everything.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Snapshot {
    /// The checkout the CI and pin lines are about.
    pub dir: PathBuf,
    pub time: Time,
    pub ci: Ci,
    pub pins: Pins,
    pub toolchain: Toolchain,
    pub laptop: freezer::Laptop,
    pub mail: Mail,
    pub drops: Drops,
}

/// Today in Claude Code, from garlic's state.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Time {
    pub minutes: f64,
    /// The last break threshold: the day's budget.
    pub target_minutes: Option<i64>,
    pub next_nudge_minutes: Option<i64>,
    pub only_you: f64,
    pub both: f64,
    pub only_agents: f64,
    pub agents_running: u64,
    pub nudges_paused: bool,
    /// The last seven days, oldest first, today last.
    pub week: Vec<Day>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Day {
    pub date: String,
    pub minutes: f64,
}

/// Where a pull request stands.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Ci {
    /// `passing`, `failing`, `running`, or `unknown` with `note` saying why.
    pub verdict: String,
    pub target: Option<String>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub failed: Vec<FailedJob>,
    pub running: usize,
    pub note: Option<String>,
    /// `github` when asked just now, `monitor` when it is the background
    /// monitor's last look.
    pub source: Option<&'static str>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct FailedJob {
    pub name: String,
    pub steps: Vec<String>,
    /// The most telling line of the first failing step.
    pub error: Option<String>,
}

/// The checkout's workflow action pins, from its own files.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Pins {
    pub total: usize,
    pub unpinned: usize,
}

/// What `restock` would do.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Toolchain {
    pub due: Vec<String>,
    pub fresh: usize,
    pub missing: usize,
    pub note: Option<String>,
}

/// The HEY Imbox, by count only.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Mail {
    pub unseen: Option<usize>,
    pub note: Option<String>,
}

/// The dead-drop queue on this machine.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Drops {
    pub queued: usize,
    pub dead: usize,
}

/// Look at everything. The slow parts run side by side; `offline` leaves out
/// the ones that need a network.
pub(crate) fn collect(dir: &Path, offline: bool) -> Snapshot {
    std::thread::scope(|s| {
        let ci = s.spawn(|| if offline { ci_last_known(dir) } else { ci_now(dir) });
        let mail = s.spawn(|| if offline { offline_mail() } else { mail() });
        let toolchain = s.spawn(toolchain);
        let laptop = s.spawn(freezer::laptop);
        Snapshot {
            dir: dir.to_path_buf(),
            time: time(),
            pins: pins(dir),
            drops: drops(),
            ci: ci.join().unwrap_or_default(),
            mail: mail.join().unwrap_or_default(),
            toolchain: toolchain.join().unwrap_or_default(),
            laptop: laptop.join().unwrap_or_default(),
        }
    })
}

/// Today's time and the week behind it.
pub(crate) fn time() -> Time {
    let paths = Paths::resolve();
    let config = read_config(&paths);
    let state = load_state(&paths, config.reset_hour);
    let status = status_json(&state, &config, garlic::cli::unix_now());
    let number =
        |key: &str| status.get(key).and_then(serde_json::Value::as_f64).unwrap_or_default();
    let minutes = number("accumulated_minutes");
    let mut week: Vec<Day> = state
        .history
        .iter()
        .filter(|h| h.date != state.date)
        .map(|h| Day { date: h.date.clone(), minutes: h.minutes })
        .collect();
    week.sort_by(|a, b| a.date.cmp(&b.date));
    let week = fill_week(&week, &state.date, minutes);
    Time {
        minutes,
        target_minutes: config.nudge_thresholds_minutes.iter().copied().max(),
        next_nudge_minutes: status.get("next_threshold").and_then(serde_json::Value::as_i64),
        only_you: number("user_only_minutes"),
        both: number("both_minutes"),
        only_agents: number("agent_only_minutes"),
        agents_running: status
            .get("agents_running")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default(),
        nudges_paused: state.ignored,
        week,
    }
}

/// Seven days ending today, a day without a record being zero.
fn fill_week(history: &[Day], today: &str, minutes: f64) -> Vec<Day> {
    let Ok(today) = today.parse::<jiff::civil::Date>() else {
        return vec![Day { date: today.to_owned(), minutes }];
    };
    (0..7_i64)
        .rev()
        .filter_map(|back| today.checked_sub(jiff::Span::new().days(back)).ok())
        .map(|date| {
            let label = date.to_string();
            let minutes = if date == today {
                minutes
            } else {
                history.iter().find(|d| d.date == label).map_or(0.0, |d| d.minutes)
            };
            Day { date: label, minutes }
        })
        .collect()
}

/// Ask GitHub where this checkout's pull request stands, falling back to
/// what the monitor last saw.
fn ci_now(dir: &Path) -> Ci {
    match shuck::report_for(dir, None) {
        Ok(report) => ci_of(&report),
        Err(e) => {
            let last = ci_last_known(dir);
            if last.verdict == "unknown" {
                Ci { note: Some(first_line(&format!("{e:#}"))), ..last }
            } else {
                last
            }
        }
    }
}

fn ci_of(report: &shuck_core::model::Report) -> Ci {
    let pr = &report.pr;
    let failed: Vec<FailedJob> = report
        .failed_jobs
        .iter()
        .map(|job| FailedJob {
            name: one_line(&job.name),
            steps: job.failed_steps.iter().map(|s| one_line(&s.name)).collect(),
            error: job.failed_steps.first().and_then(|s| telling_line(&s.excerpt)),
        })
        .chain(
            report
                .other_checks
                .iter()
                .map(|c| FailedJob { name: one_line(&c.name), ..FailedJob::default() }),
        )
        .collect();
    let mut notes = Vec::new();
    if !report.cancelled_jobs.is_empty() {
        notes.push(format!("{} cancelled", report.cancelled_jobs.len()));
    }
    notes.extend(report.unverified.iter().map(|run| one_line(run)));
    if report.has_no_checks() {
        notes.push("no check has run on this commit".to_owned());
    }
    notes.extend(report.warnings.first().map(|warning| one_line(warning)));
    Ci {
        verdict: report.verdict().to_owned(),
        target: Some(format!("{}/{}#{}", pr.owner, pr.repo, pr.number)),
        title: Some(one_line(&pr.title)),
        url: Some(format!("https://github.com/{}/{}/pull/{}", pr.owner, pr.repo, pr.number)),
        failed,
        running: report.running_jobs.len().saturating_add(report.pending.len()),
        note: (!notes.is_empty()).then(|| notes.join(", ")),
        source: Some("github"),
    }
}

/// The line of an excerpt that names the problem: the first with an error
/// word in it, else the last one that is not blank.
fn telling_line(excerpt: &str) -> Option<String> {
    let mut lines = excerpt.lines().map(str::trim).filter(|l| !l.is_empty());
    let loud = |l: &&str| {
        let l = l.to_ascii_lowercase();
        ["error", "fail", "panic", "fatal"].iter().any(|w| l.contains(w))
    };
    let found = lines.clone().find(loud).or_else(|| lines.next_back())?;
    let found = one_line(found.trim_start_matches("##[error]").trim());
    Some(found.chars().take(200).collect())
}

/// Older than this, the monitor is not running: it looks more often than this
/// also when GitHub has asked it to slow down.
const LAST_LOOK: jiff::SignedDuration = jiff::SignedDuration::from_mins(20);

/// Why what the monitor saw no longer says how things are, if so.
fn outdated(s: &shuck_monitor::Standing, now: jiff::Timestamp) -> Option<String> {
    if s.moved_on {
        return Some("there are commits here that the monitor has not seen checked".to_owned());
    }
    let age = s.checked_at.map(|at| now.duration_since(at));
    age.is_none_or(|age| age > LAST_LOOK)
        .then(|| "the monitor has stopped looking (stockpot shuck monitor watch)".to_owned())
}

/// What the background monitor saw on its last look: no network.
pub(crate) fn ci_last_known(dir: &Path) -> Ci {
    let Some(s) = shuck_monitor::last_known(dir) else {
        return Ci {
            verdict: "unknown".to_owned(),
            note: Some("not watched (stockpot shuck monitor watch)".to_owned()),
            ..Ci::default()
        };
    };
    let target = Some(format!("{}/{}#{}", s.owner, s.repo, s.number));
    if let note @ Some(_) = outdated(&s, jiff::Timestamp::now()) {
        return Ci {
            verdict: "unknown".to_owned(),
            target,
            title: Some(one_line(&s.title)),
            note,
            ..Ci::default()
        };
    }
    Ci {
        verdict: s.verdict,
        url: Some(format!("https://github.com/{}/{}/pull/{}", s.owner, s.repo, s.number)),
        target,
        title: Some(one_line(&s.title)),
        failed: s
            .failed
            .into_iter()
            .map(|name| FailedJob { name: one_line(&name), ..FailedJob::default() })
            .collect(),
        running: s.running,
        note: None,
        source: Some("monitor"),
    }
}

fn pins(dir: &Path) -> Pins {
    let Ok(report) = shuck_core::pins::repository(dir, None) else { return Pins::default() };
    let remote = |f: &&shuck_core::pins::Finding| f.kind == shuck_core::pins::UseKind::Remote;
    Pins { total: report.findings.iter().filter(remote).count(), unpinned: report.unpinned }
}

fn toolchain() -> Toolchain {
    if !devup::supported() {
        let note = Some(devup::ELSEWHERE.to_owned());
        return Toolchain { note, ..Toolchain::default() };
    }
    match devup::plan() {
        Ok(items) => {
            let count = |state| items.iter().filter(|i| i.state == state).count();
            Toolchain {
                due: items
                    .iter()
                    .filter(|i| i.state == PlanState::Due)
                    .map(|i| i.name.clone())
                    .collect(),
                fresh: count(PlanState::Fresh),
                missing: count(PlanState::Missing),
                note: None,
            }
        }
        Err(e) => Toolchain { note: Some(first_line(&format!("{e:#}"))), ..Toolchain::default() },
    }
}

fn drops() -> Drops {
    let (queued, dead) = serve::queue_counts(None);
    Drops { queued, dead }
}

fn offline_mail() -> Mail {
    Mail { unseen: None, note: Some("not checked (offline)".to_owned()) }
}

/// Unseen threads in the HEY Imbox, through the `hey` CLI: only the count is
/// kept. hey-cli is Basecamp's and stays its own program.
fn mail() -> Mail {
    let note = |n: &str| Mail { unseen: None, note: Some(n.to_owned()) };
    let mut command = Command::new("hey");
    command.args(["box", "view", "imbox", "--json"]).env("HEY_NONINTERACTIVE", "1");
    match output_within(&mut command, Duration::from_secs(8)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => note("hey is not installed"),
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => note("hey took too long"),
        Err(_) => note("hey did not run"),
        Ok((3, _)) => note("not signed in (hey auth login)"),
        Ok((0, out)) => unseen(&out).map_or_else(
            || note("hey answered something unexpected"),
            |n| Mail { unseen: Some(n), note: None },
        ),
        Ok((n, _)) => note(&format!("hey exited {n}")),
    }
}

/// Count the threads a `hey box view --json` answer marks as not seen.
fn unseen(json: &str) -> Option<usize> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let data = value.get("data")?;
    let threads = data.as_array().or_else(|| data.get("postings")?.as_array())?;
    Some(threads.iter().filter(|t| t.get("seen") == Some(&serde_json::Value::Bool(false))).count())
}

/// How long the output of a command that has ended may still take to arrive.
const LEFTOVER: Duration = Duration::from_millis(300);

/// Run a command for at most `limit`, returning its exit code and stdout.
/// It is killed when the time is up.
pub(crate) fn output_within(
    command: &mut Command,
    limit: Duration,
) -> std::io::Result<(i32, String)> {
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let (tell, told) = mpsc::channel();
    if let Some(mut pipe) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut part = vec![0; 1 << 16];
            // What arrived before an error is still the answer to judge.
            while let Ok(n @ 1..) = pipe.read(&mut part) {
                if tell.send(part.get(..n).unwrap_or_default().to_vec()).is_err() {
                    break;
                }
            }
        });
    } else {
        drop(tell);
    }
    let start = Instant::now();
    let mut out = Vec::new();
    loop {
        while let Ok(part) = told.try_recv() {
            out.extend(part);
        }
        if let Some(status) = child.try_wait()? {
            // It may have left a child behind that holds the output open. What
            // the command itself wrote is there by now.
            while let Ok(part) = told.recv_timeout(LEFTOVER.min(limit)) {
                out.extend(part);
            }
            let out = String::from_utf8_lossy(&out).into_owned();
            return Ok((status.code().unwrap_or(-1), out));
        }
        if start.elapsed() > limit {
            child.kill()?;
            child.wait()?;
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The first line of an error, safe to print: it can quote a branch name
/// or a server's answer, which are not ours.
fn first_line(s: &str) -> String {
    one_line(s.lines().next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_week_is_seven_days_ending_today() {
        let history = vec![Day { date: "2026-12-23".into(), minutes: 90.0 }];
        let week = fill_week(&history, "2026-12-25", 30.0);
        assert_eq!(week.len(), 7);
        assert_eq!(week[0].date, "2026-12-19");
        assert!((week[4].minutes - 90.0).abs() < 1e-9);
        assert!((week[5].minutes).abs() < 1e-9);
        assert!((week[6].minutes - 30.0).abs() < 1e-9);
    }

    #[test]
    fn the_telling_line_is_the_error_not_the_noise() {
        let excerpt = "running 3 tests\n##[error]assertion failed: a == b\nnote: run with x";
        assert_eq!(telling_line(excerpt).as_deref(), Some("assertion failed: a == b"));
        assert_eq!(telling_line("one\ntwo\n\n").as_deref(), Some("two"));
        assert_eq!(telling_line("\n"), None);
    }

    #[test]
    fn unseen_counts_only_what_is_marked_unseen() {
        let flat = r#"{"ok":true,"data":[{"seen":false},{"seen":true},{"seen":false},{}]}"#;
        assert_eq!(unseen(flat), Some(2));
        let nested = r#"{"data":{"postings":[{"seen":false}]}}"#;
        assert_eq!(unseen(nested), Some(1));
        assert_eq!(unseen("nope"), None);
    }

    #[test]
    fn a_child_left_behind_is_not_waited_for() {
        let start = Instant::now();
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 5 & echo answer"]);
        let (code, out) = output_within(&mut command, Duration::from_secs(8)).unwrap();
        assert_eq!((code, out.as_str()), (0, "answer\n"));
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn an_old_verdict_is_no_verdict() {
        let now: jiff::Timestamp = "2026-12-26T12:00:00Z".parse().unwrap();
        let seen = |minutes: i64, moved_on| shuck_monitor::Standing {
            checked_at: Some(now - jiff::SignedDuration::from_mins(minutes)),
            moved_on,
            ..Default::default()
        };
        assert_eq!(outdated(&seen(5, false), now), None);
        assert!(outdated(&seen(60, false), now).unwrap().contains("stopped"));
        assert!(outdated(&seen(5, true), now).unwrap().contains("commits"));
        assert!(outdated(&shuck_monitor::Standing::default(), now).is_some());
    }

    #[test]
    fn a_job_name_cannot_steer_the_terminal() {
        assert_eq!(one_line("a\u{1b}[2J\nb"), "a[2J b");
        assert_eq!(telling_line("error: \u{1b}]0;x\u{7}").as_deref(), Some("error: ]0;x"));
    }

    #[test]
    fn an_error_note_cannot_steer_the_terminal_either() {
        // The error quotes the branch from `.git/HEAD` and the server's body.
        let e = "list PRs for o/r head o:a\u{1b}]0;x\u{7}\u{1b}[31m: 404\nmore";
        assert_eq!(first_line(e), "list PRs for o/r head o:a]0;x[31m: 404");
    }

    #[test]
    fn a_command_that_hangs_is_killed() {
        let start = Instant::now();
        let err = output_within(Command::new("sleep").arg("5"), Duration::from_millis(100));
        assert_eq!(err.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
