//! `stockpot line`: Claude Code's status line. garnish's rows, then one row
//! with today's time (garlic), where the pull request stands (shuck) and,
//! when there is room left over, the machine's sous.
//!
//! It runs once a second, so it starts no process and uses no network: the
//! CI part is the background monitor's last look, read from a file, and the
//! sous is two small reads (the machine's id and its person's choices). It
//! never fails, because a non-zero exit clears the status line.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use garnish::{
    ansi::{Color, display_width},
    config::Overlay,
    modules::sous::{Aside, Shown, Whose, ansi_of, session_of},
    render::{Request, Tick},
};
use sous::{Facts, Session, Sous};

use crate::{
    snapshot::{self, Ci},
    summary::Paint,
};

/// What stands between two parts of the row.
const GAP: &str = " · ";

/// Render the payload on stdin to stdout.
pub(crate) fn run(config: Option<&Path>) {
    std::panic::set_hook(Box::new(|info| {
        let mut out = std::io::stdout();
        let _ = out.write_all("⚠ stockpot: internal error\n".as_bytes());
        let _ = writeln!(std::io::stderr(), "stockpot line: {info}");
        // A status line that leaves with anything but 0 is cleared, so even a panic leaves with 0.
        #[allow(clippy::exit)]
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
    let dir = directory(&payload);
    let ci = dir.as_deref().map_or_default(snapshot::ci_last_known);
    let time = time();
    // The sous is read only when the config lets this row show one.
    let company = tick.sous.and_then(|aside| {
        let me = Whose::Machine.find()?;
        Company::of(&me, &aside, &ci, &time, &session(&tick))
    });
    let mut text = tick.text;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&row(&time, &ci, company.as_ref(), tick.width, Paint(tick.color)));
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

/// What the payload says about its session, for the sous to react to.
fn session(tick: &Tick) -> Session {
    tick.payload.as_ref().map_or_default(session_of)
}

/// Minutes of a duration as garlic prints one (`45m`, `2h 15m`), whatever
/// follows it; `None` for text that does not start with one.
fn minutes(text: &str) -> Option<u32> {
    let mut words = text.split_whitespace();
    let first = words.next()?;
    let Some(hours) = first.strip_suffix('h') else {
        return first.strip_suffix('m')?.parse().ok();
    };
    let hours: u32 = hours.parse().ok()?;
    let rest = words.next().and_then(|w| w.strip_suffix('m')).and_then(|m| m.parse().ok());
    Some(hours.saturating_mul(60).saturating_add(rest.unwrap_or(0)))
}

/// The minutes worked today and the day's target, read back from garlic's
/// own status line text (`<icon> 2h 15m / 4h 00m · …`), so that the state
/// file is read once a tick.
fn worked_of(time: &str) -> (Option<u32>, Option<u32>) {
    let head = time.split(GAP).next().unwrap_or(time);
    let figures = head.split_once(' ').map_or("", |(_icon, rest)| rest);
    match figures.split_once(" / ") {
        Some((done, target)) => (minutes(done), minutes(target)),
        None => (minutes(figures), None),
    }
}

/// What this row knows about the day, for the sous: the hour, how the
/// checks stand and the time worked against its target. The backup, the
/// updates and the days away are the Home tab's to know.
fn facts(hour: u8, ci: &Ci, time: &str) -> Facts {
    let (worked, target) = worked_of(time);
    Facts {
        hour,
        ci: match ci.verdict.as_str() {
            "passing" => sous::Ci::Passing,
            "failing" => sous::Ci::Failing,
            "running" => sous::Ci::Running,
            _ => sous::Ci::Unknown,
        },
        worked,
        target,
        ..Facts::default()
    }
}

/// The sous as this row shows it: what garnish's rule makes of it, and the
/// colour code of its face.
struct Company {
    shown: Shown,
    /// The SGR code of the face's colour; `None` leaves it the text's.
    colour: Option<String>,
}

impl Company {
    /// `me` at the tick's moment, told the day's time and checks and what
    /// the payload says of the session, with `[modules.sous]`'s options.
    fn of(me: &Sous, aside: &Aside, ci: &Ci, time: &str, session: &Session) -> Option<Self> {
        let facts = facts(aside.today.hour, ci, time);
        // The face holds still here: the row is read at a glance.
        let shown = Shown::of(
            me,
            &facts,
            session,
            &aside.today,
            Duration::ZERO,
            aside.say,
            aside.show_name,
        )?;
        let colour = ansi_of(shown.colour).filter(|_| aside.own_color).and_then(|c| match c {
            Color::Ansi(n @ 0..=7) => Some(format!("3{n}")),
            Color::Ansi(n @ 8..=15) => Some(format!("9{}", n.saturating_sub(8))),
            _ => None,
        });
        Some(Self { shown, colour })
    }

    /// The most of it that fits in `room` cells after a row that has
    /// `before` in it: the face, its name and its line; without the line;
    /// the face alone; or nothing.
    fn fitted(&self, room: usize, before: bool, paint: Paint) -> String {
        let gap = if before { GAP } else { "" };
        let name = self.shown.name.as_deref();
        let line = self.shown.line;
        [(name, line), (name, None), (None, None)]
            .into_iter()
            .find(|(name, line)| {
                let cells = [Some(gap), Some(self.shown.face.as_str()), *name, *line]
                    .into_iter()
                    .flatten()
                    .map(display_width)
                    .sum::<usize>()
                    .saturating_add(usize::from(name.is_some()))
                    .saturating_add(usize::from(line.is_some()));
                cells <= room
            })
            .map_or_else(String::new, |(name, line)| {
                let face = match (&self.colour, paint.0) {
                    (Some(code), true) => format!("\x1b[{code}m{}\x1b[0m", self.shown.face),
                    _ => self.shown.face.clone(),
                };
                let name = name.map_or_else(String::new, |name| format!(" {name}"));
                let line = line.map_or_else(String::new, |line| {
                    let said =
                        if self.shown.pressing { paint.yellow(line) } else { paint.dim(line) };
                    format!(" {said}")
                });
                format!("{gap}{face}{name}{line}")
            })
    }
}

/// Time and CI on one row at most `width` cells wide, then the sous in
/// whatever room that leaves. A row that does not fit loses the job names
/// first, then the time split; the sous never costs either a cell, so it
/// is the first to go: its line, then its name, then its face.
fn row(time: &str, ci: &Ci, company: Option<&Company>, width: usize, paint: Paint) -> String {
    let short_time = time.split(GAP).next().unwrap_or(time);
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
        let gap = if c.is_empty() || t.is_empty() { "" } else { GAP };
        let used =
            display_width(t).saturating_add(display_width(gap)).saturating_add(display_width(c));
        if used <= width {
            let c = if c.is_empty() { String::new() } else { colour(c) };
            let aside = company.map_or_else(String::new, |company| {
                company.fitted(width.saturating_sub(used), used > 0, paint)
            });
            return format!("{t}{gap}{c}{aside}");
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
    use garnish::modules::sous::Say;
    use sous::{Mood, Today};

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
            row(TIME, &failing(), None, 120, Paint(false)),
            format!("{TIME} · ✗ 2 failing #42: lint, test (linux)")
        );
    }

    #[test]
    fn a_narrow_row_never_overflows_and_keeps_the_verdict() {
        for width in 20..120 {
            let row = row(TIME, &failing(), None, width, Paint(false));
            assert!(display_width(&row) <= width, "{width}: {row}");
        }
        assert_eq!(
            row(TIME, &failing(), None, 40, Paint(false)),
            "🧛 2h 15m / 4h · ✗ 2 failing #42"
        );
    }

    #[test]
    fn an_unwatched_checkout_shows_only_the_time() {
        assert_eq!(row(TIME, &Ci::default(), None, 120, Paint(true)), TIME);
    }

    fn passing() -> Ci {
        Ci { verdict: "passing".into(), target: Some("o/r#42".into()), ..Ci::default() }
    }

    /// A sous of a fixed seed with a name, a colour and a manner chosen.
    fn roux() -> Sous {
        Sous::of(
            sous::Seed::of("stockpot line: the sous of the tests"),
            sous::prefs::Prefs::parse(r#"{"name": "Roux", "colour": "mint", "manner": "warm"}"#),
        )
    }

    /// What `[modules.sous]` asks for by default, at an hour of a fixed day.
    fn aside(hour: u8) -> Aside {
        Aside {
            say: Say::Strained,
            show_name: false,
            own_color: true,
            today: Today::at(jiff::civil::date(2026, 3, 4), hour),
        }
    }

    fn face(me: &Sous, frame: sous::Frame) -> String {
        me.face(frame).lines.remove(0)
    }

    /// The sous stands at the end of the row: its face alone on a quiet
    /// day, and its line with it when a check has failed.
    #[test]
    fn the_sous_stands_at_the_end_of_the_row() {
        let me = roux();
        let aside = aside(14);
        let calm = Session::default();
        let company = Company::of(&me, &aside, &passing(), TIME, &calm).unwrap();
        // 2h 15m of 4h with the checks passing: proud, and nothing to say.
        let proud = face(&me, Mood::Proud.frame());
        assert_eq!(
            row(TIME, &passing(), Some(&company), 120, Paint(false)),
            format!("{TIME} · ✓ CI #42 · {proud}")
        );
        let company = Company::of(&me, &aside, &failing(), TIME, &calm).unwrap();
        let alarmed = face(&me, Mood::Alarmed.frame());
        let said = me.line(Mood::Alarmed, &aside.today);
        assert_ne!(said, "");
        assert_eq!(
            row(TIME, &failing(), Some(&company), 160, Paint(false)),
            format!("{TIME} · ✗ 2 failing #42: lint, test (linux) · {alarmed} {said}")
        );
        // With nothing else to show, it is the row.
        let alone = Company::of(&me, &aside, &Ci::default(), "", &calm).unwrap();
        assert_eq!(row("", &Ci::default(), Some(&alone), 80, Paint(false)), alone.shown.face);
    }

    /// The sous never costs the time or the checks a cell: at every width
    /// the row with it starts with the row without it. As the row narrows
    /// it loses its line, then its name, then its face, and each is whole
    /// or gone.
    #[test]
    fn the_sous_gives_way_first() {
        let me = roux();
        let named = Aside { show_name: true, ..aside(14) };
        let company = Company::of(&me, &named, &failing(), TIME, &Session::default()).unwrap();
        let said = me.line(Mood::Alarmed, &named.today);
        let whole = format!("{} Roux {said}", company.shown.face);
        let mut seen = Vec::new();
        for width in 10..200 {
            let bare = row(TIME, &failing(), None, width, Paint(false));
            let with = row(TIME, &failing(), Some(&company), width, Paint(false));
            assert!(display_width(&with) <= width, "{width}: {with}");
            let rest =
                with.strip_prefix(bare.as_str()).unwrap_or_else(|| panic!("{width}: {with}"));
            let rest = rest.strip_prefix(GAP).unwrap_or(rest);
            assert!(
                rest.is_empty()
                    || rest == whole
                    || rest == format!("{} Roux", company.shown.face)
                    || rest == company.shown.face,
                "{width}: {rest:?}"
            );
            if seen.last() != Some(&rest.to_owned()) {
                seen.push(rest.to_owned());
            }
        }
        // Wide enough for everything at the end, and every step on the way.
        assert_eq!(seen.last(), Some(&whole));
        assert!(seen.contains(&company.shown.face) && seen.contains(&String::new()), "{seen:?}");
        // The job names and the time split are worth more than the face.
        let tight = display_width(TIME) + display_width(GAP) + display_width("✗ 2 failing #42");
        assert_eq!(
            row(TIME, &failing(), Some(&company), tight, Paint(false)),
            row(TIME, &failing(), None, tight, Paint(false))
        );
    }

    /// The row tells the sous the hour, the checks and the time worked
    /// against its target, read back from garlic's own text.
    #[test]
    fn the_row_tells_the_sous_about_the_day() {
        let day = facts(14, &failing(), TIME);
        assert_eq!(
            day,
            Facts {
                hour: 14,
                ci: sous::Ci::Failing,
                worked: Some(135),
                target: Some(240),
                ..Facts::default()
            }
        );
        assert_eq!(Mood::of(&day), Mood::Alarmed);
        assert_eq!(facts(3, &failing(), TIME).hour, 3);
        assert_eq!(Mood::of(&facts(3, &failing(), TIME)), Mood::Asleep);
        for (verdict, ci) in [
            ("passing", sous::Ci::Passing),
            ("running", sous::Ci::Running),
            ("unknown", sous::Ci::Unknown),
            ("", sous::Ci::Unknown),
        ] {
            let ci_now = Ci { verdict: verdict.into(), ..Ci::default() };
            assert_eq!(facts(14, &ci_now, "").ci, ci, "{verdict:?}");
        }
        // The day's work done: spent, whatever the checks say but failing.
        let done = "🧛 4h 05m / 4h 00m · agent 3h 00m · user 1h 05m";
        assert_eq!(Mood::of(&facts(14, &passing(), done)), Mood::Spent);
        // garlic's text in each of its shapes.
        for (text, want) in [
            ("🧛 0m / 4h 00m", (Some(0), Some(240))),
            ("🧄 59m / 30m", (Some(59), Some(30))),
            ("🧛 1h 00m", (Some(60), None)),
            ("🧛 2h 15m / 4h 00m ⇄ (paused)", (Some(135), Some(240))),
            ("🧛 12m (paused)", (Some(12), None)),
            ("🧛 2h 15m / 4h · agent 1h 30m · user 45m", (Some(135), Some(240))),
            ("", (None, None)),
            ("🧛", (None, None)),
            ("🧛 soon / later", (None, None)),
            ("🧛 99999999999h 00m / 4h 00m", (None, Some(240))),
        ] {
            assert_eq!(worked_of(text), want, "{text:?}");
        }
    }

    /// Every duration garlic can print reads back as its whole minutes, and
    /// a real status line of its own (an empty day) reads as nothing worked
    /// against the default target.
    #[test]
    fn garlics_own_text_reads_back() {
        for whole in (0..3000_u32).chain([59_999, 600_000]) {
            let text = garlic::format::format_duration(f64::from(whole) + 0.9);
            assert_eq!(minutes(&text), Some(whole), "{text}");
        }
        let dir = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        garlic::commands::cmd_statusline(&garlic::paths::Paths::with_dir(dir.path()), &mut out);
        let text = String::from_utf8(out).unwrap();
        let (done, target) = worked_of(text.trim());
        assert_eq!(done, Some(0), "{text}");
        assert!(target.is_some_and(|t| t > 0), "{text}");
    }

    /// The face takes the colour its person chose only where the row is
    /// painted and the table lets it; a pressing line is yellow and a
    /// mood's dim; the name is the text's own.
    #[test]
    fn the_face_is_in_its_own_colour_where_the_row_is_painted() {
        let me = roux();
        assert_eq!(me.colour, sous::Colour::Mint);
        let calm = Session::default();
        let loud = Aside { say: Say::Always, show_name: true, ..aside(14) };
        let company = Company::of(&me, &loud, &Ci::default(), TIME, &calm).unwrap();
        let said = company.shown.line.unwrap();
        let face = &company.shown.face;
        assert_eq!(
            company.fitted(200, true, Paint(true)),
            format!(" · \x1b[36m{face}\x1b[0m Roux \x1b[2m{said}\x1b[0m")
        );
        assert_eq!(company.fitted(200, false, Paint(false)), format!("{face} Roux {said}"));
        let themed = Aside { own_color: false, ..loud };
        let plain = Company::of(&me, &themed, &Ci::default(), TIME, &calm).unwrap();
        assert!(plain.fitted(200, true, Paint(true)).starts_with(&format!(" · {face} Roux ")));
        let pressed = Company::of(&me, &loud, &failing(), TIME, &calm).unwrap();
        let why = pressed.shown.line.unwrap();
        assert!(
            pressed.fitted(200, true, Paint(true)).ends_with(&format!(" \x1b[33m{why}\x1b[0m")),
            "{:?}",
            pressed.fitted(200, true, Paint(true))
        );
        // A cream sous is the colour of the text around it.
        let cream =
            Sous::of(sous::Seed::of("cream"), sous::prefs::Prefs::parse(r#"{"colour": "cream"}"#));
        let company = Company::of(&cream, &aside(14), &Ci::default(), TIME, &calm).unwrap();
        assert_eq!(company.fitted(200, false, Paint(true)), company.shown.face);
        // Rhubarb is one of the bright eight.
        let rhubarb = Sous::of(
            sous::Seed::of("rhubarb"),
            sous::prefs::Prefs::parse(r#"{"colour": "rhubarb"}"#),
        );
        let company = Company::of(&rhubarb, &aside(14), &Ci::default(), TIME, &calm).unwrap();
        assert_eq!(company.colour.as_deref(), Some("95"));
    }

    /// What the payload says of the session reaches the sous: a context
    /// window nearly full is said before a failing check.
    #[test]
    fn a_strained_session_is_said_first() {
        let me = roux();
        let aside = aside(14);
        let full = Session { context: Some(91), ..Session::default() };
        let company = Company::of(&me, &aside, &failing(), TIME, &full).unwrap();
        assert_eq!(company.shown.line, Some(me.said_of(sous::Strain::Context, &aside.today)));
        assert!(company.shown.pressing);
        // `say = "never"` keeps the face and drops the line.
        let hushed = Aside { say: Say::Never, ..aside };
        let company = Company::of(&me, &hushed, &failing(), TIME, &full).unwrap();
        assert_eq!(company.shown.line, None);
        assert_eq!(company.fitted(200, false, Paint(false)), company.shown.face);
    }

    #[test]
    fn the_directory_comes_from_the_workspace_then_cwd() {
        let both = r#"{"cwd":"/a","workspace":{"current_dir":"/b"}}"#;
        assert_eq!(directory(both), Some(PathBuf::from("/b")));
        assert_eq!(directory(r#"{"cwd":"/a"}"#), Some(PathBuf::from("/a")));
        assert_eq!(directory("junk"), None);
    }
}
