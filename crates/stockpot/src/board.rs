//! `stockpot board`: the snapshot, live in the terminal.
//!
//! Drawing is a function of the snapshot alone, so a frame can be tested, or
//! printed with `--frame`. A background thread does the looking.

use std::{
    io::Write,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

use color_eyre::{Result, eyre::eyre};
use garlic::format::format_duration;
use ratatui::{
    Frame, Terminal,
    backend::TestBackend,
    buffer::Buffer,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Bar, BarChart, Block, BorderType, Padding, Paragraph, Wrap},
};

use crate::{
    num,
    snapshot::{self, Snapshot},
    summary::{directory, minutes},
    theme,
};

/// One look costs around ten GitHub calls, of 5000 an hour.
const LOOK_EVERY: Duration = Duration::from_secs(60);

/// Run the board until `q`, or print one frame.
pub(crate) fn run(offline: bool, dir: Option<PathBuf>, frame: Option<&str>) -> Result<()> {
    let dir = directory(dir)?;
    if let Some(size) = frame {
        let (w, h) = size
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .filter(|(w, h): &(u16, u16)| (20..=400).contains(w) && (5..=200).contains(h))
            .ok_or_else(|| eyre!("--frame takes COLUMNSxROWS, such as 100x30"))?;
        let snapshot = snapshot::collect(&dir, offline);
        let buffer = still(&snapshot, w, h)?;
        std::io::stdout().lock().write_all(ansi(&buffer).as_bytes())?;
        return Ok(());
    }

    let (ask, told) = look(dir, offline);
    let mut terminal = ratatui::try_init()?;
    let done = watch(&mut terminal, &ask, &told);
    ratatui::try_restore()?;
    done
}

/// Looks at once, then every minute and whenever asked, on a thread of its own.
pub(crate) fn look(dir: PathBuf, offline: bool) -> (mpsc::Sender<()>, mpsc::Receiver<Snapshot>) {
    let (ask, asked) = mpsc::channel::<()>();
    let (tell, told) = mpsc::channel::<Snapshot>();
    std::thread::spawn(move || {
        while tell.send(snapshot::collect(&dir, offline)).is_ok() {
            if asked.recv_timeout(LOOK_EVERY) == Err(mpsc::RecvTimeoutError::Disconnected) {
                break;
            }
        }
    });
    (ask, told)
}

fn watch(
    terminal: &mut ratatui::DefaultTerminal,
    ask: &mpsc::Sender<()>,
    told: &mpsc::Receiver<Snapshot>,
) -> Result<()> {
    let mut seen: Option<(Snapshot, Instant)> = None;
    loop {
        while let Ok(snapshot) = told.try_recv() {
            seen = Some((snapshot, Instant::now()));
        }
        terminal.draw(|f| match &seen {
            Some((snapshot, at)) => draw(f, snapshot, Some(at.elapsed())),
            None => f.render_widget(
                Paragraph::new("looking...").style(Style::new().fg(theme::muted())),
                f.area(),
            ),
        })?;
        if !event::poll(Duration::from_millis(250))? {
            continue;
        }
        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            match key.code {
                KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(());
                }
                KeyCode::Char('r') => ask.send(())?,
                _ => {}
            }
        }
    }
}

/// One frame of the board in a buffer of its own.
fn still(snapshot: &Snapshot, width: u16, height: u16) -> Result<Buffer> {
    let mut terminal = Terminal::new(TestBackend::new(width, height))?;
    terminal.draw(|f| draw(f, snapshot, None))?;
    Ok(terminal.backend().buffer().clone())
}

pub(crate) fn panel(title: &str) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::faint()))
        .title(Span::styled(format!(" {title} "), Style::new().fg(theme::accent())))
        .padding(Padding::horizontal(1))
}

pub(crate) fn muted(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme::muted()))
}

pub(crate) fn strong(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().add_modifier(Modifier::BOLD))
}

fn draw(f: &mut Frame<'_>, s: &Snapshot, age: Option<Duration>) {
    let [head, body, foot] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(4), Constraint::Length(1)])
            .areas(f.area());
    let name = s.dir.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    f.render_widget(
        Line::from(vec![
            Span::styled(
                " stockpot ",
                Style::new().fg(theme::accent()).add_modifier(Modifier::BOLD),
            ),
            muted(name),
        ]),
        head,
    );
    let looked = age.map_or(String::new(), |a| format!("  looked {}s ago", a.as_secs()));
    f.render_widget(Line::from(muted(format!(" q quit  r look again{looked}"))), foot);
    panels(f, body, s);
}

/// The snapshot itself, in as many columns as fit.
pub(crate) fn panels(f: &mut Frame<'_>, body: Rect, s: &Snapshot) {
    if body.width >= 90 {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(46), Constraint::Percentage(54)])
                .areas(body);
        let [time, week] =
            Layout::vertical([Constraint::Length(9), Constraint::Min(5)]).areas(left);
        let [ci, rest] = Layout::vertical([Constraint::Min(8), Constraint::Length(9)]).areas(right);
        draw_time(f, time, s);
        draw_week(f, week, s);
        draw_ci(f, ci, s);
        draw_rest(f, rest, s);
    } else {
        let [time, ci, rest] =
            Layout::vertical([Constraint::Length(9), Constraint::Min(5), Constraint::Length(9)])
                .areas(body);
        draw_time(f, time, s);
        draw_ci(f, ci, s);
        draw_rest(f, rest, s);
    }
}

pub(crate) fn draw_time(f: &mut Frame<'_>, area: Rect, s: &Snapshot) {
    let t = &s.time;
    let block = panel("time today");
    let inner = block.inner(area);
    let mut head = vec![strong(format_duration(t.minutes))];
    if let Some(target) = t.target_minutes {
        head.push(muted(format!(" of {}", minutes(target))));
    }
    if t.agents_running > 0 {
        head.push(muted(format!("   {} running now", t.agents_running)));
    }
    let nudge = match (t.nudges_paused, t.next_nudge_minutes) {
        (true, _) => "break nudges paused for today".to_owned(),
        (_, Some(next)) => format!("next break nudge at {}", minutes(next)),
        _ => "every break nudge given: call it a day".to_owned(),
    };
    let lines = vec![
        Line::from(head),
        bar(t, inner.width),
        Line::default(),
        legend("█", theme::accent(), "only you", t.only_you),
        legend("█", theme::hue(5), "you and agents", t.both),
        legend("█", theme::muted(), "only agents", t.only_agents),
        Line::from(muted(nudge)),
    ];
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn legend(mark: &'static str, colour: Color, what: &str, value: f64) -> Line<'static> {
    Line::from(vec![
        Span::styled(mark, Style::new().fg(colour)),
        Span::raw(format!(" {what:<16}")),
        muted(format_duration(value)),
    ])
}

/// Today against the target as one bar, split three ways.
fn bar(t: &snapshot::Time, width: u16) -> Line<'static> {
    let width = usize::from(width);
    let whole = t.target_minutes.map_or(0.0, num::i64_to_f64).max(t.minutes).max(1.0);
    let cells =
        |m: f64| num::f64_to_usize(((m / whole) * num::usize_to_f64(width)).round().max(0.0));
    // Rounded from running totals, so the three parts never overflow the bar.
    let you = cells(t.only_you).min(width);
    let both = cells(t.only_you + t.both).clamp(you, width);
    let all = cells(t.only_you + t.both + t.only_agents).clamp(both, width);
    Line::from(vec![
        Span::styled("█".repeat(you), Style::new().fg(theme::accent())),
        Span::styled("█".repeat(both.saturating_sub(you)), Style::new().fg(theme::hue(5))),
        Span::styled("█".repeat(all.saturating_sub(both)), Style::new().fg(theme::muted())),
        Span::styled("░".repeat(width.saturating_sub(all)), Style::new().fg(theme::faint())),
    ])
}

pub(crate) fn draw_week(f: &mut Frame<'_>, area: Rect, s: &Snapshot) {
    let block = panel("seven days");
    if s.time.week.iter().all(|day| day.minutes < 1.0) {
        let text = "Nothing yet. Time counts once Claude Code is connected: stockpot setup.";
        let text = Paragraph::new(muted(text)).wrap(Wrap { trim: true });
        f.render_widget(text.block(block), area);
        return;
    }
    let inner = block.inner(area);
    let days = u16::try_from(s.time.week.len().max(1)).unwrap_or(7);
    let width = inner.width.checked_div(days).unwrap_or(0).saturating_sub(1).clamp(1, 9);
    let last = s.time.week.len().saturating_sub(1);
    let bars: Vec<Bar<'_>> = s
        .time
        .week
        .iter()
        .enumerate()
        .map(|(i, day)| {
            let label = day
                .date
                .parse::<jiff::civil::Date>()
                .map_or_else(|_| day.date.clone(), |d| d.strftime("%a").to_string());
            let colour = if i == last { theme::accent() } else { theme::faint() };
            let text = if day.minutes < 1.0 { String::new() } else { short(day.minutes) };
            Bar::with_label(muted(label), num::f64_to_u64(day.minutes.round()))
                .text_value(text)
                .style(Style::new().fg(colour))
                .value_style(Style::new().fg(theme::text()).bg(colour))
        })
        .collect();
    // An hour at least, so a quiet week does not fill the chart.
    let top =
        s.time.week.iter().map(|d| num::f64_to_u64(d.minutes.round())).max().unwrap_or(0).max(60);
    let chart = BarChart::vertical(bars).max(top).bar_width(width).bar_gap(1).block(block);
    f.render_widget(chart, area);
}

/// Hours to one decimal, short enough for a narrow bar.
fn short(m: f64) -> String {
    if m < 60.0 { format!("{m:.0}m") } else { format!("{:.1}h", m / 60.0) }
}

pub(crate) fn draw_ci(f: &mut Frame<'_>, area: Rect, s: &Snapshot) {
    let ci = &s.ci;
    let (mark, colour) = match ci.verdict.as_str() {
        "failing" => (format!("✗ {} failing", ci.failed.len()), theme::bad()),
        "running" => (format!("… {} running", ci.running), theme::wait()),
        "passing" => ("✓ passing".to_owned(), theme::good()),
        _ => ("? unknown".to_owned(), theme::muted()),
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(mark, Style::new().fg(colour).add_modifier(Modifier::BOLD)),
        muted(ci.target.as_deref().map_or(String::new(), |t| format!("  {t}"))),
    ])];
    lines.extend(ci.title.clone().map(|t| Line::from(Span::raw(t))));
    lines.extend(ci.note.clone().map(|n| Line::from(muted(n))));
    for job in &ci.failed {
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::styled("✗ ", Style::new().fg(theme::bad())),
            strong(job.name.clone()),
            muted(if job.steps.is_empty() {
                String::new()
            } else {
                format!("  {}", job.steps.join(", "))
            }),
        ]));
        lines.extend(job.error.clone().map(|e| Line::from(muted(format!("  {e}")))));
    }
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(panel("pull request")),
        area,
    );
}

pub(crate) fn draw_rest(f: &mut Frame<'_>, area: Rect, s: &Snapshot) {
    let row = |label: &str, value: Vec<Span<'static>>| {
        let mut spans = vec![muted(format!("{label:<11}"))];
        spans.extend(value);
        Line::from(spans)
    };
    let pins = match (s.pins.total, s.pins.unpinned) {
        (0, _) => vec![muted("no workflow actions here")],
        (n, 0) => vec![
            Span::styled("✓ ", Style::new().fg(theme::good())),
            Span::raw(format!("all {n} actions pinned")),
        ],
        (n, bad) => vec![
            Span::styled("✗ ", Style::new().fg(theme::bad())),
            Span::raw(format!("{bad} of {n} actions not pinned")),
        ],
    };
    let k = &s.toolchain;
    let tools = k.note.clone().map_or_else(
        || {
            vec![
                Span::raw(format!("{} to check", k.due.len())),
                muted(format!("  {} fresh", k.fresh)),
            ]
        },
        |n| vec![muted(n)],
    );
    let mail = s.mail.unseen.map_or_else(
        || vec![muted(s.mail.note.clone().unwrap_or_default())],
        |n| vec![Span::raw(format!("{n} unseen in the Imbox"))],
    );
    let mut drops = vec![Span::raw(format!("{} waiting", s.drops.queued))];
    if s.drops.dead > 0 {
        drops.push(Span::styled(
            format!("  {} undelivered", s.drops.dead),
            Style::new().fg(theme::bad()),
        ));
    }
    let lines = vec![
        row("pins", pins),
        row("toolchain", tools),
        row("", vec![muted(listed(&k.due, usize::from(area.width).saturating_sub(15)))]),
        row("firmware", vec![Span::raw(s.laptop.firmware_line())]),
        row("backup", vec![Span::raw(s.laptop.backup.brief.clone())]),
        row("mail", mail),
        row("drops", drops),
    ];
    f.render_widget(Paragraph::new(lines).block(panel("everything else")), area);
}

/// As many names as fit in `width`, then how many more there are.
fn listed(names: &[String], width: usize) -> String {
    let all = names.join(", ");
    if all.chars().count() <= width {
        return all;
    }
    (0..names.len())
        .rev()
        .map(|n| {
            let shown = names.iter().take(n).cloned().collect::<Vec<_>>().join(", ");
            let gap = if n == 0 { "" } else { " " };
            format!("{shown}{gap}+{}", names.len().saturating_sub(n))
        })
        .find(|text| text.chars().count() <= width)
        .unwrap_or_default()
}

/// A buffer as text with ANSI colours.
fn ansi(buffer: &Buffer) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let mut last = (Color::Reset, Color::Reset, false);
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let Some(cell) = buffer.cell((x, y)) else { continue };
            let bold = cell.modifier.contains(Modifier::BOLD);
            if (cell.fg, cell.bg, bold) != last {
                last = (cell.fg, cell.bg, bold);
                out.push_str("\x1b[0");
                if bold {
                    out.push_str(";1");
                }
                // Each side's code for a colour of its own, and the one for white.
                for (base, white, colour) in [(38, 37, cell.fg), (48, 47, cell.bg)] {
                    // Writing to a `String` cannot fail.
                    let _ = match colour {
                        Color::Rgb(r, g, b) => write!(out, ";{base};2;{r};{g};{b}"),
                        Color::White => write!(out, ";{white}"),
                        _ => Ok(()),
                    };
                }
                out.push('m');
            }
            out.push_str(cell.symbol());
        }
        out.push_str("\x1b[0m\n");
        last = (Color::Reset, Color::Reset, false);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{Ci, Day, FailedJob, Time, Toolchain};

    fn sample() -> Snapshot {
        Snapshot {
            dir: "/home/cook/garnish".into(),
            time: Time {
                minutes: 135.0,
                target_minutes: Some(240),
                next_nudge_minutes: Some(150),
                only_you: 45.0,
                both: 30.0,
                only_agents: 60.0,
                agents_running: 1,
                nudges_paused: false,
                week: (19..=25)
                    .map(|d| Day { date: format!("2026-12-{d}"), minutes: f64::from(d) * 6.0 })
                    .collect(),
            },
            ci: Ci {
                verdict: "failing".into(),
                target: Some("justanotherspy/garnish#210".into()),
                title: Some("Bound the ticker".into()),
                failed: vec![FailedJob {
                    name: "linux".into(),
                    steps: vec!["cargo clippy".into()],
                    error: Some("error: this could be a const fn".into()),
                }],
                ..Ci::default()
            },
            toolchain: Toolchain { due: vec!["rust".into(), "uv".into()], ..Toolchain::default() },
            laptop: freezer::Laptop {
                backup: freezer::Backup {
                    brief: "checked 2 days ago".into(),
                    ..freezer::Backup::default()
                },
                ..freezer::Laptop::default()
            },
            ..Snapshot::default()
        }
    }

    fn plain(buffer: &Buffer) -> String {
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect::<String>() + "\n"
            })
            .collect()
    }

    #[test]
    fn a_wide_frame_shows_every_panel() {
        let text = plain(&still(&sample(), 110, 32).unwrap());
        for want in [
            "2h 15m of 4h",
            "1 running now",
            "✗ 1 failing",
            "justanotherspy/garnish#210",
            "linux  cargo clippy",
            "error: this could be a const fn",
            "rust, uv",
            "firmware   nothing waiting",
            "backup     checked 2 days ago",
            "drops      0 waiting",
            "Fri",
            "next break nudge at 2h 30m",
        ] {
            assert!(text.contains(want), "{want:?} missing from\n{text}");
        }
    }

    #[test]
    fn a_long_list_of_names_says_how_many_it_left_out() {
        let names = ["apt", "rust", "go"].map(String::from);
        assert_eq!(listed(&names, 40), "apt, rust, go");
        assert_eq!(listed(&names, 12), "apt, rust +1");
        assert_eq!(listed(&names, 8), "apt +2");
        assert_eq!(listed(&names, 1), "");
    }

    #[test]
    fn no_size_panics() {
        for (w, h) in [(20, 5), (40, 12), (89, 24), (90, 10), (200, 60), (400, 200)] {
            still(&sample(), w, h).unwrap();
            still(&Snapshot::default(), w, h).unwrap();
        }
    }

    #[test]
    fn the_bar_is_exactly_as_wide_as_asked() {
        for width in 0..80 {
            for minutes in [0.0, 0.4, 135.0, 999.0] {
                let t = Time {
                    minutes,
                    target_minutes: Some(240),
                    only_you: minutes / 3.0,
                    both: minutes / 3.0,
                    only_agents: minutes / 3.0,
                    ..Time::default()
                };
                assert_eq!(bar(&t, width).width(), usize::from(width));
            }
        }
    }
}
