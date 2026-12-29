//! The Today page: the day against its target, who put the minutes in, and
//! the nudges. It moves while a turn runs.

use std::time::Duration;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    hours::{self, Hours},
    seen::{Backend, Day, Seen, Source, Watch, float, fresh, whole},
    shapes::{marks, parts_bar, spread},
};
use crate::{
    theme,
    ui::{
        kit::{
            draw::{
                self, accent, fact, faint, heading, inset, muted, plain, spinner, strong, top,
                waiting,
            },
            text::{clip, minutes},
        },
        tabs,
        view::{Act, Ask, Cx, Hint, Reply, Risk, Tone, View, hint},
    },
};

/// The question before nudges are paused or resumed, and the command after it.
const PAUSE: &str = "time.today.pause";
/// The question before the day is zeroed, and the command after it.
const RESET: &str = "time.today.reset";
/// What has to be typed before the day is zeroed.
const WORD: &str = "reset";

/// The day so far.
pub(super) struct Today {
    watch: Watch,
}

impl Today {
    /// The page over `source`.
    pub(super) fn new(source: Source) -> Self {
        Self { watch: Watch::new(source) }
    }

    /// The page over a look already taken, for tests.
    #[cfg(test)]
    pub(super) fn looked(source: Source) -> Self {
        Self { watch: Watch::looked(source) }
    }

    /// What is known, once garlic has counted anything here.
    fn tracked(&self) -> Option<&Seen> {
        self.watch.seen().filter(|seen| seen.tracking)
    }

    fn day(&self) -> Option<Day> {
        self.tracked().map(|seen| seen.day(self.watch.now()))
    }

    fn pause(&self) -> Act {
        let Some((seen, day)) = self.tracked().zip(self.day()) else { return Act::Pass };
        Act::Ask(pause_ask(&day, seen.config.reset_hour))
    }

    fn reset(&self) -> Act {
        let Some(day) = self.day() else { return Act::Pass };
        if day.total <= 0.0 && day.given.is_empty() && !day.paused && day.agents_running == 0 {
            return Act::Say("Today is at zero already".to_owned(), Tone::Plain);
        }
        Act::Ask(reset_ask(&day, self.watch.backend()))
    }
}

/// The question before `garlic ignore`, which flips nudges for the day.
fn pause_ask(day: &Day, reset_hour: i64) -> Ask {
    let (title, lines, yes) = if day.paused {
        (
            "Turn nudges back on?",
            vec![
                "Nudges are paused for today. This turns them on again.".to_owned(),
                format!(
                    "Next: {}.",
                    next_words(&Day { paused: false, ..day.clone() })
                        .trim_start_matches("▲ ")
                        .trim_end_matches('.')
                ),
            ],
            "Resume",
        )
    } else {
        (
            "Pause nudges for today?",
            vec![
                format!("No break nudges until the day starts over at {}.", hour(reset_hour)),
                "The time is still counted.".to_owned(),
            ],
            "Pause",
        )
    };
    let mut lines = lines;
    lines.push("Runs: stockpot garlic ignore".to_owned());
    Ask {
        title: title.to_owned(),
        lines,
        risk: Risk::Changes,
        yes: yes.to_owned(),
        word: None,
        tag: PAUSE,
    }
}

/// The question before `garlic reset`, which cannot be undone.
fn reset_ask(day: &Day, backend: &Backend) -> Ask {
    // Each line is short enough for the sheet that asks: see `ASK_WIDTH`.
    let mut lines = vec![
        format!("Today's {} is forgotten, and who put it in.", minutes(whole(day.total))),
        "So are the nudges already given today.".to_owned(),
        "The days before today stay in the history.".to_owned(),
    ];
    if day.agents_running > 0 {
        lines.push("A turn that is running counts from now on.".to_owned());
    }
    // Only a backend garlic will contact: one it refuses is left alone.
    if let Backend::Set { host, refused: None } = backend {
        lines.push(format!("Zeroed too: the backend at {}.", clip(host, 28)));
    }
    lines.push("Runs: stockpot garlic reset --yes".to_owned());
    Ask {
        title: "Set today back to zero?".to_owned(),
        lines,
        risk: Risk::Destroys,
        yes: "Reset".to_owned(),
        word: Some(WORD.to_owned()),
        tag: RESET,
    }
}

/// An hour of the day as a clock shows it.
pub(super) fn hour(hour: i64) -> String {
    format!("{:02}:00", hour.clamp(0, 23))
}

/// When the next nudge comes, in words.
fn next_words(day: &Day) -> String {
    match (day.paused, day.next, day.until_next()) {
        (true, ..) => "none today: nudges are paused".to_owned(),
        (false, Some(next), Some(left)) if left > 0.0 => {
            format!("▲ at {}, in {}", minutes(next), minutes(whole(left.ceil())))
        }
        (false, Some(next), _) => {
            format!("▲ the one at {} is due at your next prompt", minutes(next))
        }
        (false, None, _) if day.thresholds.is_empty() => "none are set".to_owned(),
        (false, None, _) => "none left today. The pot can come off the heat.".to_owned(),
    }
}

/// The date of a day as a person says it: `Tue 14 Apr`.
fn date_words(date: &str) -> String {
    date.parse::<jiff::civil::Date>()
        .ok()
        .map_or_default(|date| date.strftime("%a %-d %b").to_string())
}

/// The mark for the tab: the day's total once it is past the last nudge, or
/// a word when nudges are paused.
fn badge_of(total: f64, target: i64, paused: bool) -> Option<(String, Tone)> {
    if target > 0 && total >= float(target) {
        Some((minutes(whole(total)), Tone::Warn))
    } else if paused {
        Some(("paused".to_owned(), Tone::Plain))
    } else {
        None
    }
}

/// The colours of the three ways the day is split: only you, both, only agents.
fn split_colours() -> [Color; 3] {
    [theme::accent(), theme::text(), theme::muted()]
}

/// The page as lines `width` cells wide. Lines that only make room come
/// with `true`, so that a short pane can leave them out.
fn lines(
    day: &Day,
    date: &str,
    reset_hour: i64,
    width: usize,
    clock: Duration,
    motion: bool,
) -> Vec<(Line<'static>, bool)> {
    let [you, both, agents] = split_colours();
    let target = float(day.target.max(1));
    let over = day.over();
    let mut out: Vec<(Line<'static>, bool)> = Vec::new();
    let gap = |out: &mut Vec<(Line<'static>, bool)>| out.push((Line::default(), true));

    // Whose day it is, and whether anything is cooking right now.
    let mut title = heading("today").spans;
    title.push(faint(format!("  {}", date_words(date))));
    let live = match day.agents_running {
        0 => vec![faint("no agent running")],
        count => vec![
            accent(if motion { spinner(clock) } else { "●" }),
            muted(format!(" {count} agent{} at work", if count == 1 { "" } else { "s" })),
        ],
    };
    out.push((spread(title, live, width), false));
    gap(&mut out);

    // The total against the target.
    let total = minutes(whole(day.total));
    let figure = if over {
        Span::styled(total, Style::new().fg(draw::tone(Tone::Warn)).add_modifier(Modifier::BOLD))
    } else {
        strong(total)
    };
    let left = vec![figure, muted(format!(" of {}", minutes(day.target)))];
    let right = if over {
        vec![draw::toned(format!("{} over", minutes(whole(day.total - target))), Tone::Warn)]
    } else {
        vec![muted(format!("{}%", whole(day.total / target * 100.0)))]
    };
    out.push((spread(left, right, width), false));

    // The bar: who put the minutes in, against the target or the total,
    // whichever is longer.
    let scale = day.total.max(target);
    let rest = (day.total - day.only_you - day.both - day.only_agents).max(0.0);
    let parts = [
        (day.only_you, you),
        (day.both, both),
        (day.only_agents, agents),
        // Time a merged total has and this machine's spans do not explain.
        (rest, theme::faint()),
    ];
    out.push((Line::from(parts_bar(width, &parts, scale)), false));
    let ticks: Vec<(f64, &'static str, Color)> = day
        .thresholds
        .iter()
        .map(|&at| {
            let (mark, colour) = if day.given.contains(&at) {
                ("▴", theme::muted())
            } else if day.next == Some(at) && !day.paused {
                ("▲", theme::accent())
            } else {
                ("▵", theme::faint())
            };
            (float(at) / scale, mark, colour)
        })
        .collect();
    out.push((marks(width, &ticks), true));

    // The three-way split, on one line when it fits.
    let part = |colour: Color, name: &str, amount: f64| {
        vec![
            Span::styled("■ ", Style::new().fg(colour)),
            muted(format!("{name} ")),
            plain(minutes(whole(amount))),
        ]
    };
    let split = [
        part(you, "only you", day.only_you),
        part(both, "you and agents at once", day.both),
        part(agents, "only agents", day.only_agents),
    ];
    let one_line: usize =
        split.iter().map(|part| super::shapes::width_of(part).saturating_add(3)).sum();
    if one_line <= width {
        let mut spans = Vec::new();
        for part in split {
            spans.extend(part);
            spans.push(Span::raw("   "));
        }
        out.push((Line::from(spans), false));
    } else {
        out.extend(split.into_iter().map(|part| (Line::from(part), false)));
    }
    gap(&mut out);

    // What comes next.
    let names = 14;
    let running = match day.agents_running {
        0 => "none right now".to_owned(),
        count => format!("{count} right now"),
    };
    let nudges = if day.paused {
        "paused for today, the time is still counted".to_owned()
    } else {
        format!("on, {} of {} given today", day.given.len(), day.thresholds.len())
    };
    out.push((fact("Next nudge", next_words(day), names), false));
    out.push((fact("Nudges", nudges, names), false));
    out.push((fact("Agents running", running, names), false));
    out.push((fact("New day", format!("at {}", hour(reset_hour)), names), false));
    if day.total <= 0.0 && day.agents_running == 0 {
        gap(&mut out);
        let words = "Nothing yet today. The clock starts with your first prompt.";
        out.push((Line::from(muted(words)), false));
    }
    out
}

impl View for Today {
    fn title(&self) -> String {
        "Today".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        match self.watch.seen() {
            None => Vec::new(),
            Some(seen) if !seen.tracking => vec![hint("enter", "set tracking up")],
            Some(seen) => vec![
                hint("p", if seen.state.ignored { "resume nudges" } else { "pause nudges" }),
                hint("z", "reset today"),
            ],
        }
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.watch.drawn();
        let Some(seen) = self.watch.seen() else {
            waiting(f, area, "Reading the clock", cx.clock);
            return;
        };
        if !seen.tracking {
            fresh(f, area);
            return;
        }
        let now = self.watch.now();
        let day = seen.day(now);
        let area = inset(area, 2);
        let width = usize::from(area.width);
        let all = lines(&day, &seen.state.date, seen.config.reset_hour, width, cx.clock, cx.motion);
        let room = usize::from(area.height);
        // A short pane keeps what says something and drops the air.
        let roomy = all.len() < room;
        let mut shown: Vec<Line<'static>> =
            all.into_iter().filter(|(_, air)| roomy || !air).map(|(line, _)| line).collect();
        // The hours of the day come last, and whole or not at all.
        let [you, _, agents] = split_colours();
        let strip = hours::lines(
            &Hours::of(&seen.state, &seen.config, now),
            now,
            seen.offset,
            width,
            [you, agents],
        );
        if roomy
            && !strip.is_empty()
            && shown.len().saturating_add(1).saturating_add(strip.len()) < room
        {
            shown.push(Line::default());
            shown.extend(strip);
        }
        let (_, body) = top(area, u16::from(roomy));
        f.render_widget(Paragraph::new(shown), body);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        let Some(seen) = self.watch.seen() else { return Act::Pass };
        match key.code {
            KeyCode::Enter if !seen.tracking => Act::Go(tabs::CLAUDE),
            KeyCode::Char('p') => self.pause(),
            KeyCode::Char('z') => self.reset(),
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.watch.tick() { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(PAUSE) => {
                let paused = self.tracked().is_some_and(|seen| seen.state.ignored);
                let title = if paused { "Resume nudges" } else { "Pause nudges" };
                Act::Run(super::quiet(title, &["garlic", "ignore"], PAUSE))
            }
            Reply::Yes(RESET) => {
                Act::Run(super::quiet("Reset today", &["garlic", "reset", "--yes"], RESET))
            }
            Reply::Ran(PAUSE | RESET, _) => {
                self.watch.again();
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        self.watch.shown();
        Act::None
    }

    fn busy(&self) -> bool {
        // Only a turn in flight on a page in sight needs drawing often.
        self.watch.in_sight()
            && (self.watch.seen().is_none() || self.day().is_some_and(|day| day.agents_running > 0))
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        match self.watch.seen() {
            Some(seen) if seen.tracking => {
                let day = seen.day(self.watch.now());
                badge_of(day.total, day.target, day.paused)
            }
            Some(_) => None,
            // Before this page has looked for itself: what the screen saw.
            None => {
                let time = &cx.snapshot.time;
                badge_of(time.minutes, time.target_minutes.unwrap_or(240), time.nudges_paused)
            }
        }
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            (
                "Pause or resume nudges".to_owned(),
                "turn today's break nudges off, or on again".to_owned(),
            ),
            ("Reset today".to_owned(), "set today's time back to zero".to_owned()),
        ]
    }

    fn command(&mut self, index: usize, _cx: &Cx<'_>) -> Act {
        let act = if index == 0 { self.pause() } else { self.reset() };
        match act {
            Act::Pass if self.watch.seen().is_none() => {
                Act::Say("Still reading the clock: ask again in a moment".to_owned(), Tone::Plain)
            }
            // Nothing tracked: there is nothing to act on.
            Act::Pass => {
                Act::Say("garlic has not counted anything here yet".to_owned(), Tone::Plain)
            }
            act => act,
        }
    }
}

#[cfg(test)]
mod tests {
    use garlic::config::Config;
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::{
        super::{
            seen::{
                look,
                testing::{NOW, running, save, source, state},
            },
            shapes::fits,
        },
        *,
    };
    use crate::snapshot::Snapshot;

    fn drawn(page: &mut Today, width: u16, height: u16, cx: &Cx<'_>) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect::<String>())
            .map(|row| row.trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press(page: &mut Today, code: KeyCode, cx: &Cx<'_>) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn the_day_is_drawn_against_its_target_with_its_split() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        let mut day = state(45.0, 30.0, &[]);
        day.nudges_given = vec![30, 60];
        save(&source, &day);
        let mut page = Today::looked(source);
        let text = drawn(&mut page, 100, 20, &cx);
        assert!(text.contains("TODAY"), "{text}");
        assert!(text.contains("1h 15m of 4h 00m"), "{text}");
        assert!(text.contains("31%"), "{text}");
        assert!(text.contains("■ only you 45m"), "{text}");
        assert!(text.contains("■ you and agents at once 0m"), "{text}");
        assert!(text.contains("■ only agents 30m"), "{text}");
        assert!(text.contains("▲ at 1h 30m, in 15m"), "{text}");
        assert!(text.contains("on, 2 of 8 given today"), "{text}");
        assert!(text.contains("none right now"), "{text}");
        assert!(text.contains("at 02:00"), "{text}");
        // 75 of 240 minutes is 30 of the bar's 96 cells.
        let bar = text.lines().find(|line| line.contains('█')).unwrap();
        assert_eq!(bar.matches('█').count(), 30, "{bar}");
        assert_eq!(bar.matches('░').count(), 66, "{bar}");
        // A mark for each nudge, given, next and still to come.
        let ticks = text.lines().find(|line| line.contains('▲')).unwrap();
        assert_eq!(ticks.matches('▴').count(), 2, "{ticks}");
        assert_eq!(ticks.matches('▵').count(), 5, "{ticks}");
        assert_eq!(page.badge(&cx), None);
    }

    #[test]
    fn a_running_turn_moves_the_page_and_keeps_it_drawn_often() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, mut source) = source();
        let mut day = state(10.0, 0.0, &[]);
        day.open.push(running(5.0));
        save(&source, &day);
        source.now = || NOW + 180.0;
        let mut later = Today::looked(source.clone());
        source.now = || NOW;
        let mut page = Today::looked(source);
        let text = drawn(&mut page, 90, 20, &cx);
        assert!(text.contains("1 agent at work"), "{text}");
        assert!(text.contains("15m of 4h 00m"), "{text}");
        assert!(text.contains("1 right now"), "{text}");
        assert!(page.busy());
        // The same file three minutes on, with nothing written in between.
        let text = drawn(&mut later, 90, 20, &cx);
        assert!(text.contains("18m of 4h 00m"), "{text}");
    }

    #[test]
    fn past_the_last_nudge_the_tab_wears_the_total_in_the_warn_tone() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        let mut day = state(200.0, 55.0, &[]);
        day.nudges_given = Config::default().nudge_thresholds_minutes;
        save(&source, &day);
        let mut page = Today::looked(source);
        assert_eq!(page.badge(&cx), Some(("4h 15m".to_owned(), Tone::Warn)));
        let text = drawn(&mut page, 90, 20, &cx);
        assert!(text.contains("4h 15m of 4h 00m"), "{text}");
        assert!(text.contains("15m over"), "{text}");
        assert!(text.contains("none left today"), "{text}");
        // The bar is full: the total is the scale now.
        let bar = text.lines().find(|line| line.contains('█')).unwrap();
        assert_eq!(bar.matches('█').count(), 86, "{bar}");
    }

    #[test]
    fn the_badge_falls_back_on_the_screens_own_look_until_the_page_has_one() {
        let mut snapshot = Snapshot::default();
        let (_dir, source) = source();
        let page = Today::new(source);
        assert_eq!(page.badge(&tabs::test_cx(&snapshot)), None);
        snapshot.time.nudges_paused = true;
        assert_eq!(page.badge(&tabs::test_cx(&snapshot)), Some(("paused".to_owned(), Tone::Plain)));
        snapshot.time.minutes = 250.0;
        snapshot.time.target_minutes = Some(240);
        assert_eq!(page.badge(&tabs::test_cx(&snapshot)), Some(("4h 10m".to_owned(), Tone::Warn)));
    }

    #[test]
    fn pausing_asks_first_and_then_runs_the_real_command_out_of_sight() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        save(&source, &state(20.0, 0.0, &[]));
        let mut page = Today::looked(source.clone());
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('p'), &cx) else { panic!("it asks") };
        assert_eq!(ask.title, "Pause nudges for today?");
        assert_eq!(ask.risk, Risk::Changes);
        assert_eq!(ask.word, None);
        assert!(ask.lines.iter().any(|line| line.contains("02:00")), "{:?}", ask.lines);
        assert_eq!(ask.lines.last().unwrap(), "Runs: stockpot garlic ignore");
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        // Nothing happens on a no.
        assert!(matches!(page.reply(&Reply::No(ask.tag), &cx), Act::None));
        let Act::Run(run) = page.reply(&Reply::Yes(ask.tag), &cx) else { panic!("it runs") };
        assert_eq!(run.args, ["garlic", "ignore"]);
        assert_eq!(run.title, "Pause nudges");
        assert!(run.quiet && run.program.is_none());

        // Once paused, the same key offers the way back and says so.
        let mut paused = state(20.0, 0.0, &[]);
        paused.ignored = true;
        save(&source, &paused);
        assert!(matches!(page.reply(&Reply::Ran(PAUSE, Some(0)), &cx), Act::Redraw));
        while !matches!(page.tick(&cx), Act::Redraw) {
            std::thread::yield_now();
        }
        assert_eq!(page.badge(&cx), Some(("paused".to_owned(), Tone::Plain)));
        assert_eq!(page.hints(&cx).first().unwrap().does, "resume nudges");
        let text = drawn(&mut page, 90, 20, &cx);
        assert!(text.contains("none today: nudges are paused"), "{text}");
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('p'), &cx) else { panic!("it asks") };
        assert_eq!(ask.title, "Turn nudges back on?");
        assert_eq!(ask.lines[1], "Next: at 30m, in 10m.");
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        let Act::Run(run) = page.reply(&Reply::Yes(ask.tag), &cx) else { panic!("it runs") };
        assert_eq!(run.title, "Resume nudges");
    }

    #[test]
    fn resetting_the_day_wants_a_typed_word() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, mut source) = source();
        source.backend = Backend::Set { host: "garlic.example.com".to_owned(), refused: None };
        save(&source, &state(90.0, 30.0, &[]));
        let mut page = Today::looked(source);
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('z'), &cx) else { panic!("it asks") };
        assert_eq!(ask.risk, Risk::Destroys);
        assert_eq!(ask.word.as_deref(), Some("reset"));
        assert!(ask.lines.first().unwrap().contains("2h 00m"), "{:?}", ask.lines);
        assert!(ask.lines.iter().any(|line| line.contains("garlic.example.com")));
        assert_eq!(ask.lines.last().unwrap(), "Runs: stockpot garlic reset --yes");
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        let Act::Run(run) = page.reply(&Reply::Yes(ask.tag), &cx) else { panic!("it runs") };
        assert_eq!(run.args, ["garlic", "reset", "--yes"]);
        assert!(run.quiet);
    }

    #[test]
    fn every_line_of_a_question_fits_the_sheet_that_asks_it() {
        let (_dir, source) = source();
        let host = "a-very-long-name-for-a-backend.kitchen.example.com:8443".to_owned();
        let backend = Backend::Set { host, refused: None };
        save(&source, &state(600.0, 100.0, &[]));
        let mut day = look(&source.paths, source.zone).day(NOW);
        let ask = reset_ask(&day, &backend);
        assert!(fits(&ask.lines), "{:?}", ask.lines);
        assert!(ask.lines.iter().any(|line| line.starts_with("Zeroed too: the backend at a-very")));
        // A backend garlic refuses to contact is not said to be zeroed.
        let refused =
            Backend::Set { host: "far.example.com".to_owned(), refused: Some("no".into()) };
        assert!(!reset_ask(&day, &refused).lines.iter().any(|line| line.contains("Zeroed")));
        assert!(fits(&pause_ask(&day, 2).lines));
        // Paused, with each thing the next nudge can be.
        day.paused = true;
        for (next, total) in [(Some(690), 700.0), (Some(720), 700.0), (None, 700.0)] {
            let day = Day { total, next, ..day.clone() };
            let ask = pause_ask(&day, 2);
            assert!(fits(&ask.lines), "{:?}", ask.lines);
            assert!(!ask.lines[1].ends_with(".."), "{:?}", ask.lines);
        }
    }

    #[test]
    fn a_day_at_zero_has_nothing_to_reset() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        save(&source, &state(0.0, 0.0, &[]));
        let mut page = Today::looked(source);
        assert!(matches!(press(&mut page, KeyCode::Char('z'), &cx), Act::Say(..)));
        let text = drawn(&mut page, 90, 20, &cx);
        assert!(text.contains("Nothing yet today"), "{text}");
        assert!(text.contains("0m of 4h 00m"), "{text}");
    }

    #[test]
    fn a_fresh_machine_gets_a_friendly_page_and_a_way_to_start() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        let mut page = Today::looked(source);
        let text = drawn(&mut page, 90, 20, &cx);
        assert!(text.contains("No time on the clock yet"), "{text}");
        assert!(text.contains("The Claude tab"), "{text}");
        assert!(!text.to_lowercase().contains("error"), "{text}");
        assert_eq!(page.hints(&cx).first().unwrap().keys, "enter");
        assert!(matches!(press(&mut page, KeyCode::Enter, &cx), Act::Go("claude")));
        // Nothing to pause or reset yet, so those keys are not this page's.
        assert!(matches!(press(&mut page, KeyCode::Char('p'), &cx), Act::Pass));
        assert!(matches!(press(&mut page, KeyCode::Char('z'), &cx), Act::Pass));
        assert_eq!(page.badge(&cx), None);
        let Act::Say(why, _) = page.command(1, &cx) else { panic!("it says why not") };
        assert_eq!(why, "garlic has not counted anything here yet");
        // Before the page has looked it does not claim to know that.
        let (_dir, unread) = super::super::seen::testing::source();
        let Act::Say(why, _) = Today::new(unread).command(0, &cx) else { panic!("it says") };
        assert_eq!(why, "Still reading the clock: ask again in a moment");
    }

    #[test]
    fn keys_that_are_not_its_own_pass_and_it_draws_at_any_size() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        let mut day = state(45.0, 30.0, &[]);
        day.open.push(running(3.0));
        save(&source, &day);
        let mut before = Today::new(source.clone());
        let mut page = Today::looked(source);
        for code in
            [KeyCode::Left, KeyCode::Right, KeyCode::Char('h'), KeyCode::Char('r'), KeyCode::Esc]
        {
            assert!(matches!(press(&mut page, code, &cx), Act::Pass), "{code:?}");
            assert!(matches!(press(&mut before, code, &cx), Act::Pass), "{code:?}");
        }
        for (width, height) in [(1, 1), (20, 3), (34, 4), (50, 9), (70, 12), (132, 40), (220, 60)] {
            drawn(&mut before, width, height, &cx);
            let text = drawn(&mut page, width, height, &cx);
            if width >= 50 && height >= 9 {
                assert!(text.contains("of 4h 00m"), "{width}x{height}\n{text}");
                assert!(text.contains("Next nudge"), "{width}x{height}\n{text}");
            }
        }
    }

    #[test]
    fn a_tall_pane_shows_the_day_hour_by_hour_and_a_short_one_does_without() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        // You from 10:35 to 11:20, an agent until 11:50, and one at it since
        // 11:57. The clock stands at noon, on UTC.
        let mut day = state(45.0, 30.0, &[]);
        day.open.push(running(3.0));
        save(&source, &day);
        let mut page = Today::looked(source);
        let text = drawn(&mut page, 100, 24, &cx);
        assert!(text.contains("HOUR BY HOUR"), "{text}");
        let row = |name: &str| {
            let line = text.lines().find(|line| line.starts_with(name)).unwrap_or_default();
            line.trim_start_matches(name).to_owned()
        };
        // Two hours over 88 cells: your 45 minutes are 34 of them.
        let you = row("  you     ");
        assert_eq!(you.chars().count(), 88, "{text}");
        assert_eq!(you.matches('━').count(), 34, "{text}");
        assert!(you.starts_with('─') && you.ends_with('─'), "{text}");
        // The agent's half hour, and the turn that is still running at the end.
        let agents = row("  agents  ");
        assert_eq!(agents.matches('━').count(), 26, "{text}");
        assert!(agents.ends_with("─━━━"), "{text}");
        let clock = row("          10:00");
        assert!(clock.contains("11:00") && clock.ends_with("now"), "{text}");
        // What the page is for still comes first, and stays above the strip.
        assert!(text.find("New day").unwrap() < text.find("HOUR BY HOUR").unwrap(), "{text}");

        let short = drawn(&mut page, 100, 14, &cx);
        assert!(!short.contains("HOUR BY HOUR"), "{short}");
        assert!(short.contains("Next nudge") && short.contains("New day"), "{short}");
    }

    #[test]
    fn the_words_for_the_next_nudge_cover_every_case() {
        let day = |total: f64, next: Option<i64>, paused: bool| Day {
            total,
            target: 240,
            thresholds: vec![30, 60, 240],
            next,
            paused,
            ..Day::default()
        };
        assert_eq!(next_words(&day(10.2, Some(30), false)), "▲ at 30m, in 20m");
        assert_eq!(
            next_words(&day(45.0, Some(30), false)),
            "▲ the one at 30m is due at your next prompt"
        );
        assert!(next_words(&day(300.0, None, false)).starts_with("none left today"));
        assert_eq!(next_words(&day(10.0, Some(30), true)), "none today: nudges are paused");
        assert_eq!(next_words(&Day::default()), "none are set");
        assert_eq!(date_words("2026-04-04"), "Sat 4 Apr");
        assert_eq!(date_words("soon"), "");
        assert_eq!(hour(2), "02:00");
        assert_eq!(hour(99), "23:00");
    }
}
