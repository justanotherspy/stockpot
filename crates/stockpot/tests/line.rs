//! `stockpot line` as Claude Code runs it: a payload on stdin, the status
//! line on stdout. Every run has a home, a clock and a seed of its own, so
//! nothing of this machine's is read.
#![allow(clippy::unwrap_used, reason = "a test may fail")]

use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use sous::{Mood, Seed, Sous, Strain, Today, prefs::Prefs};

/// What stands in for the machine's id.
const SEED: &str = "line-test-51c9";

/// 2025-02-01 16:00:00 UTC: the afternoon, and the first second of a count.
const NOW: &str = "1738425600";

/// A session with nothing weighing on it.
const CALM: &str = r#"{"session_id": "s", "model": {"display_name": "Opus"},
    "context_window": {"used_percentage": 12.0}}"#;

/// A session whose context window is nearly full.
const FULL: &str = r#"{"session_id": "s", "model": {"display_name": "Opus"},
    "context_window": {"used_percentage": 93.4}}"#;

/// One run in the home `home`, `columns` wide, with `extra` in its
/// environment. The environment is otherwise empty: the status line needs
/// nothing from it and starts no program.
fn line(home: &Path, payload: &str, columns: &str, extra: &[(&str, &str)]) -> String {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_stockpot"));
    cmd.arg("line")
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("GARLIC_DIR", home.join("garlic"))
        .env("GARNISH_CACHE_DIR", home.join("garnish-cache"))
        .env("GARNISH_MANAGED_SETTINGS", "")
        .env("GARNISH_NO_SPAWN", "1")
        .env("GARNISH_NOW", NOW)
        .env("NO_COLOR", "1")
        .env("TZ", "UTC")
        .env("COLUMNS", columns)
        .env("SOUS_SEED", SEED)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in extra {
        cmd.env(key, value);
    }
    let mut child = cmd.spawn().unwrap();
    // A run that has read enough may close its end first.
    let _ = child.stdin.take().unwrap().write_all(payload.as_bytes());
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The row `stockpot line` adds under garnish's: the last one.
fn last(out: &str) -> &str {
    out.lines().last().unwrap_or("")
}

/// The sous the seed makes, with `choices` as its file would hold them.
fn sous(choices: &str) -> Sous {
    let seed =
        Seed::quiet(&|name| (name == "SOUS_SEED").then(|| SEED.to_owned()), &|_| None).unwrap();
    Sous::of(seed, Prefs::parse(choices))
}

fn face(me: &Sous, frame: sous::Frame) -> String {
    me.face(frame).lines.remove(0)
}

const fn today() -> Today {
    Today::at(jiff::civil::date(2025, 2, 1), 16)
}

/// Write `text` as garnish's config in `home`.
fn configure(home: &Path, text: &str) {
    let file = home.join("config").join("garnish").join("garnish.toml");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// With nothing configured the sous stands at the end of the row, after
/// the day's time: its face alone on a quiet afternoon, and its line with
/// it when the session's context window is nearly full.
#[test]
fn the_row_ends_with_the_sous() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let me = sous("");
    let calm = line(home, CALM, "120", &[]);
    assert!(calm.lines().count() >= 2, "garnish's rows, then ours: {calm}");
    assert_eq!(last(&calm), format!("🧛 0m / 4h 00m · {}", face(&me, Mood::Steady.frame())));

    let said = me.said_of(Strain::Context, &today());
    let full = line(home, FULL, "120", &[]);
    assert_eq!(
        last(&full),
        format!("🧛 0m / 4h 00m · {} {said}", face(&me, Strain::Context.frame()))
    );
    // The seed is in no row.
    assert!(!calm.contains("51c9") && !full.contains("51c9"), "{calm}{full}");
    // Painted, the row is as wide: colour takes no cell.
    let painted = line(home, FULL, "120", &[("NO_COLOR", "")]);
    assert!(last(&painted).contains("\x1b[33m"), "a pressing line is yellow: {painted:?}");
    assert_eq!(
        garnish::ansi::display_width(&garnish::ansi::strip_ansi(last(&painted))),
        garnish::ansi::display_width(last(&full)),
        "{painted:?}"
    );
}

/// The choices `stockpot sous` keeps are the row's too, and
/// `[modules.sous]` in garnish's config decides what the row shows of it.
#[test]
fn garnishs_table_decides_what_the_row_shows() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let choices = r#"{"name": "Roux", "manner": "dry"}"#;
    let file = home.join("config").join("stockpot").join("sous.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, choices).unwrap();
    let me = sous(choices);
    let steady = face(&me, Mood::Steady.frame());
    let time = "🧛 0m / 4h 00m";

    configure(home, "[modules.sous]\nshow_name = true\nsay = \"always\"\n");
    let mood = me.line(Mood::Steady, &today());
    assert_ne!(mood, "");
    assert_eq!(last(&line(home, CALM, "120", &[])), format!("{time} · {steady} Roux {mood}"));

    configure(home, "[modules.sous]\nsay = \"never\"\n");
    let worried = face(&me, Strain::Context.frame());
    assert_eq!(last(&line(home, FULL, "120", &[])), format!("{time} · {worried}"));

    // Switched off: the row is as it was before there was a sous.
    configure(home, "[modules.sous]\nenabled = false\n");
    assert_eq!(last(&line(home, FULL, "120", &[])), time);

    // Placed on one of garnish's own rows: there, and not twice.
    configure(
        home,
        "color = \"never\"\n[frame]\nstyle = \"none\"\nfill = false\n[[row]]\nmodules = [\"sous\"]\n",
    );
    let out = line(home, FULL, "120", &[]);
    let said = me.said_of(Strain::Context, &today());
    assert_eq!(out, format!("{worried} {said}\n{time}\n"));
}

/// The sous is the first thing a tight row gives up, a row is never wider
/// than the footer, and a payload that is no payload still gets a row.
#[test]
fn a_tight_row_gives_up_the_sous_first() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let me = sous("");
    let time = "🧛 0m / 4h 00m";
    let worried = face(&me, Strain::Context.frame());
    // `COLUMNS` less the four cells Claude Code keeps is the row.
    let cells = |text: &str| garnish::ansi::display_width(text);
    let just = cells(time) + cells(" · ") + cells(&worried);
    let fits = line(home, FULL, &(just + 4).to_string(), &[]);
    assert_eq!(last(&fits), format!("{time} · {worried}"), "the line went first");
    let tight = line(home, FULL, &(just + 3).to_string(), &[]);
    assert_eq!(last(&tight), time, "then the face");
    for columns in (14..90).step_by(5) {
        let out = line(home, FULL, &columns.to_string(), &[]);
        assert!(cells(last(&out)) <= columns - 4, "{columns}: {out}");
    }
    // What stands beside the prompt narrows the row like garnish's own
    // (a measured footer counts from half the row up: 18 of these 36).
    assert_eq!(last(&line(home, FULL, "40", &[])), format!("{time} · {worried}"));
    let footer = (just - 1).to_string();
    let narrowed = line(home, FULL, "40", &[("GARNISH_FOOTER_COLUMNS", &footer)]);
    assert_eq!(last(&narrowed), time, "{narrowed}");

    let junk = line(home, "not a payload", "120", &[]);
    assert_eq!(last(&junk), time, "{junk}");
}
