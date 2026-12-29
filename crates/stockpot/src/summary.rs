//! `stockpot status`: the snapshot as a dozen lines of text, or as JSON.

use std::{
    fmt::Write as _,
    io::{IsTerminal, Write},
    path::PathBuf,
};

use color_eyre::{Result, eyre::bail};
use garlic::format::format_duration;

use crate::{
    num,
    snapshot::{self, Snapshot},
};

/// Print the summary for `dir` (the current directory by default).
pub(crate) fn run(json: bool, offline: bool, dir: Option<PathBuf>) -> Result<()> {
    let dir = directory(dir)?;
    let snapshot = snapshot::collect(&dir, offline);
    let mut out = std::io::stdout().lock();
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(&snapshot)?)?;
    } else {
        let paint = Paint(out.is_terminal() && std::env::var_os("NO_COLOR").is_none());
        out.write_all(text(&snapshot, paint).as_bytes())?;
    }
    Ok(())
}

/// The directory asked for, or the current one, as an absolute path.
pub(crate) fn directory(dir: Option<PathBuf>) -> Result<PathBuf> {
    let dir = std::path::absolute(dir.map_or_else(std::env::current_dir, Ok)?)?;
    if !dir.is_dir() {
        bail!("{} is not a directory", dir.display());
    }
    Ok(dir)
}

/// ANSI colour, or none.
#[derive(Clone, Copy)]
pub(crate) struct Paint(pub bool);

impl Paint {
    fn with(self, code: &str, text: &str) -> String {
        if self.0 { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_owned() }
    }
    /// The stamp red.
    pub(crate) fn red(self, t: &str) -> String {
        self.with("31", t)
    }
    pub(crate) fn green(self, t: &str) -> String {
        self.with("32", t)
    }
    pub(crate) fn yellow(self, t: &str) -> String {
        self.with("33", t)
    }
    pub(crate) fn dim(self, t: &str) -> String {
        self.with("2", t)
    }
    pub(crate) fn bold(self, t: &str) -> String {
        self.with("1", t)
    }
}

/// The verdict with its mark, coloured.
pub(crate) fn verdict(ci: &snapshot::Ci, paint: Paint) -> String {
    match ci.verdict.as_str() {
        "failing" => paint.red(&format!("✗ {} failing", ci.failed.len())),
        "running" => paint.yellow(&format!("… {} running", ci.running)),
        "passing" => paint.green("✓ passing"),
        _ => paint.dim("? unknown"),
    }
}

fn text(s: &Snapshot, paint: Paint) -> String {
    let mut out = String::new();
    let mut row = |label: &str, value: String| {
        let _ = writeln!(out, "{} {value}", paint.bold(&format!("{label:<10}")));
    };

    let t = &s.time;
    let target = t.target_minutes.map_or(String::new(), |m| format!(" of {}", minutes(m)));
    row("time", format!("{}{target} today", format_duration(t.minutes)));
    if t.minutes > 0.0 {
        row(
            "",
            paint.dim(&format!(
                "only you {} · you and agents {} · only agents {}",
                format_duration(t.only_you),
                format_duration(t.both),
                format_duration(t.only_agents)
            )),
        );
    }
    if t.nudges_paused {
        row("", paint.dim("break nudges paused for today"));
    }

    let about = s.ci.target.as_deref().map_or(String::new(), |t| format!(" {t}"));
    row("ci", format!("{}{about}", verdict(&s.ci, paint)));
    if let Some(title) = &s.ci.title {
        row("", paint.dim(title));
    }
    for job in &s.ci.failed {
        let steps = if job.steps.is_empty() {
            String::new()
        } else {
            format!(": {}", job.steps.join(", "))
        };
        row("", format!("{} {}{steps}", paint.red("✗"), job.name));
        if let Some(error) = &job.error {
            row("", paint.dim(&format!("  {error}")));
        }
    }
    if let Some(note) = &s.ci.note {
        row("", paint.dim(note));
    }

    row(
        "pins",
        match (s.pins.total, s.pins.unpinned) {
            (0, _) => paint.dim("no workflow actions here"),
            (n, 0) => format!("{} all {n} workflow actions pinned", paint.green("✓")),
            (n, bad) => format!(
                "{} {bad} of {n} workflow actions not pinned {}",
                paint.red("✗"),
                paint.dim("(stockpot shuck pins)")
            ),
        },
    );

    let k = &s.toolchain;
    row(
        "toolchain",
        k.note.clone().map_or_else(
            || {
                format!(
                    "{} to check for updates · {} checked lately · {} not installed",
                    k.due.len(),
                    k.fresh,
                    k.missing
                )
            },
            |n| paint.dim(&n),
        ),
    );
    if !k.due.is_empty() {
        row("", paint.dim(&k.due.join(", ")));
    }
    let l = &s.laptop;
    let hint = |waiting: bool, command: &str| {
        if waiting { format!(" {}", paint.dim(command)) } else { String::new() }
    };
    let firmware = hint(!l.firmware.is_empty(), "(stockpot stove)");
    row("firmware", format!("{}{firmware}", l.firmware_line()));
    let backup = hint(!l.backup.recent, "(stockpot freeze)");
    row("backup", format!("{}{backup}", l.backup.brief));
    row(
        "mail",
        s.mail.unseen.map_or_else(
            || paint.dim(s.mail.note.as_deref().unwrap_or("not checked")),
            |n| format!("{n} unseen in the Imbox"),
        ),
    );
    let dead = if s.drops.dead > 0 {
        paint.red(&format!(" · {} undelivered (stockpot drop retry)", s.drops.dead))
    } else {
        String::new()
    };
    row("drops", format!("{} waiting{dead}", s.drops.queued));
    out
}

/// Whole minutes as garlic writes a duration, a round hour without its `00m`.
pub(crate) fn minutes(m: i64) -> String {
    let text = format_duration(num::i64_to_f64(m));
    text.strip_suffix(" 00m").map_or_else(|| text.clone(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{Ci, FailedJob, Pins, Time};

    #[test]
    fn a_red_build_names_the_job_the_step_and_the_error() {
        let s = Snapshot {
            time: Time { minutes: 135.0, target_minutes: Some(240), ..Time::default() },
            ci: Ci {
                verdict: "failing".into(),
                target: Some("o/r#7".into()),
                failed: vec![FailedJob {
                    name: "test".into(),
                    steps: vec!["go test".into()],
                    error: Some("--- FAIL: TestX".into()),
                }],
                ..Ci::default()
            },
            pins: Pins { total: 9, unpinned: 2 },
            ..Snapshot::default()
        };
        let text = text(&s, Paint(false));
        assert!(text.contains("2h 15m of 4h today"), "{text}");
        assert!(text.contains("✗ 1 failing o/r#7"), "{text}");
        assert!(text.contains("✗ test: go test"), "{text}");
        assert!(text.contains("--- FAIL: TestX"), "{text}");
        assert!(text.contains("2 of 9 workflow actions not pinned"), "{text}");
        assert!(!text.contains('\u{1b}'), "no colour asked for: {text}");
    }
}
