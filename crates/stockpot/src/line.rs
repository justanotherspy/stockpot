//! `stockpot line`: Claude Code's status line. garnish's rows, then one row
//! with today's time (garlic) and where the pull request stands (shuck).
//!
//! It runs once a second, so it starts no process and uses no network: the
//! CI part is the background monitor's last look, read from a file. It never
//! fails, because a non-zero exit clears the status line.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

use garnish::{ansi::display_width, config::Overlay, render::Request};

use crate::{
    snapshot::{self, Ci},
    summary::Paint,
};

/// Render the payload on stdin to stdout.
pub fn run(config: Option<&Path>) {
    std::panic::set_hook(Box::new(|info| {
        let mut out = std::io::stdout();
        let _ = out.write_all("⚠ stockpot: internal error\n".as_bytes());
        let _ = writeln!(std::io::stderr(), "stockpot line: {info}");
        std::process::exit(0);
    }));
    let mut bytes = Vec::new();
    // A payload cut short still renders what it can.
    let _ = std::io::stdin().read_to_end(&mut bytes);
    let payload = String::from_utf8_lossy(&bytes);
    let columns = garnish::cli::env_columns();
    let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());

    // One tick: garnish finds and reads its config once, under its own rules
    // (a relative `--config` is not followed), and says how wide it drew.
    let tick = garnish::render::tick(&Request {
        payload_json: &payload,
        config_path: config,
        overlay: Overlay::default(),
        columns,
        footer: garnish::cli::env_footer(),
        no_color,
        dim: false,
        workers: true,
    });
    let mut text = tick.text;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    let dir = directory(&payload);
    let ci = dir.as_deref().map(snapshot::ci_last_known).unwrap_or_default();
    text.push_str(&row(&time(), &ci, tick.width, Paint(tick.color)));
    text.push('\n');
    // A closed stdout is Claude Code moving on, not an error.
    let _ = std::io::stdout().lock().write_all(text.as_bytes());
}

/// The directory the session is in.
fn directory(payload: &str) -> Option<PathBuf> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    value
        .pointer("/workspace/current_dir")
        .or_else(|| value.get("cwd"))?
        .as_str()
        .map(PathBuf::from)
}

/// garlic's own status line text.
fn time() -> String {
    let mut out = Vec::new();
    garlic::commands::cmd_statusline(&garlic::paths::Paths::resolve(), &mut out);
    String::from_utf8_lossy(&out).trim().to_owned()
}

/// Time and CI on one row at most `width` cells wide. A row that does not
/// fit loses the job names first, then the time split.
fn row(time: &str, ci: &Ci, width: usize, paint: Paint) -> String {
    let short_time = time.split(" · ").next().unwrap_or(time);
    let number = ci
        .target
        .as_deref()
        .and_then(|t| t.rsplit_once('#'))
        .map_or(String::new(), |(_, n)| format!(" #{n}"));
    let names = || ci.failed.iter().map(|j| j.name.as_str()).collect::<Vec<_>>().join(", ");
    let (brief, full) = match ci.verdict.as_str() {
        "failing" => {
            let brief = format!("✗ {} failing{number}", ci.failed.len());
            let full = format!("{brief}: {}", names());
            (brief, full)
        }
        "running" => {
            let s = format!("… CI running{number}");
            (s.clone(), s)
        }
        "passing" => {
            let s = format!("✓ CI{number}");
            (s.clone(), s)
        }
        _ => (String::new(), String::new()),
    };
    let colour = |s: &str| match ci.verdict.as_str() {
        "failing" => paint.red(s),
        "running" => paint.yellow(s),
        _ => paint.green(s),
    };
    for (t, c) in [(time, &full), (time, &brief), (short_time, &full), (short_time, &brief)] {
        let gap = if c.is_empty() || t.is_empty() { "" } else { " · " };
        if display_width(t) + display_width(gap) + display_width(c) <= width {
            let c = if c.is_empty() { String::new() } else { colour(c) };
            return format!("{t}{gap}{c}");
        }
    }
    let mut cut = String::new();
    for ch in short_time.chars() {
        cut.push(ch);
        if display_width(&cut) >= width {
            break;
        }
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::FailedJob;

    fn failing() -> Ci {
        Ci {
            verdict: "failing".into(),
            target: Some("o/r#42".into()),
            failed: ["lint", "test (linux)"]
                .map(|n| FailedJob { name: n.into(), ..FailedJob::default() })
                .to_vec(),
            ..Ci::default()
        }
    }

    const TIME: &str = "🧛 2h 15m / 4h · agent 1h 30m · user 45m";

    #[test]
    fn a_wide_row_says_it_all() {
        assert_eq!(
            row(TIME, &failing(), 120, Paint(false)),
            format!("{TIME} · ✗ 2 failing #42: lint, test (linux)")
        );
    }

    #[test]
    fn a_narrow_row_never_overflows_and_keeps_the_verdict() {
        for width in 20..120 {
            let row = row(TIME, &failing(), width, Paint(false));
            assert!(display_width(&row) <= width, "{width}: {row}");
        }
        assert_eq!(row(TIME, &failing(), 40, Paint(false)), "🧛 2h 15m / 4h · ✗ 2 failing #42");
    }

    #[test]
    fn an_unwatched_checkout_shows_only_the_time() {
        assert_eq!(row(TIME, &Ci::default(), 120, Paint(true)), TIME);
    }

    #[test]
    fn the_directory_comes_from_the_workspace_then_cwd() {
        let both = r#"{"cwd":"/a","workspace":{"current_dir":"/b"}}"#;
        assert_eq!(directory(both), Some(PathBuf::from("/b")));
        assert_eq!(directory(r#"{"cwd":"/a"}"#), Some(PathBuf::from("/a")));
        assert_eq!(directory("junk"), None);
    }
}
