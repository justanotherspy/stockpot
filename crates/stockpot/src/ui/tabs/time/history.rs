//! The History page: the last seven days as bars against the target, and
//! the month's totals, streaks and averages. The figures are the ones
//! `garlic status --week` and `--month` print.

use garlic::history::{Month, Week};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    seen::{Source, Watch, float, fresh, whole},
    shapes::{edge, parts_bar, spread},
};
use crate::{
    theme,
    ui::{
        kit::{
            draw::{self, accent, empty, heading, inset, muted, plain, top, waiting},
            text::minutes,
        },
        tabs,
        view::{Act, Cx, Hint, Tone, View, hint},
    },
};

/// The widest a day's bar gets: past this it says no more.
const WIDEST_BAR: usize = 64;
/// The cells of a day's row that are not its bar: the day, its time, the gaps
/// and the word that marks today.
const AROUND_BAR: usize = 9 + 2 + 7 + 2 + 8;
/// How wide the names of the month's figures are.
const NAMES: usize = 13;

/// The days behind today.
pub struct History {
    watch: Watch,
}

impl History {
    /// The page over `source`.
    pub fn new(source: Source) -> Self {
        Self { watch: Watch::new(source) }
    }

    /// The page over a look already taken, for tests.
    #[cfg(test)]
    fn holding(source: Source, seen: super::seen::Seen) -> Self {
        Self { watch: Watch::holding(source, seen) }
    }
}

/// `count` of a thing, with its plural.
fn count(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// One day's bar, `width` cells: filled up to the target in the tab's
/// colour, a mark where the target is, and what went over it in the warn
/// tone. `scale` is the longest day or the target, whichever is more.
fn day_bar(width: usize, spent: f64, target: f64, scale: f64) -> Vec<Span<'static>> {
    let Some(room) = width.checked_sub(1) else { return Vec::new() };
    let under = edge(room, if scale > 0.0 { target / scale } else { 1.0 });
    let beyond = room - under;
    let over = edge(beyond, (spent - target) / (scale - target));
    let mut bar = parts_bar(under, &[(spent.min(target), theme::accent())], target);
    bar.push(Span::styled("│", Style::new().fg(theme::muted())));
    bar.push(Span::styled("█".repeat(over), Style::new().fg(draw::tone(Tone::Warn))));
    bar.push(Span::raw(" ".repeat(beyond - over)));
    bar
}

/// The seven days, a row each under a heading.
fn week_lines(week: &Week, width: usize) -> Vec<Line<'static>> {
    let target = float(week.target.max(1));
    let longest = week.days.iter().map(|day| day.minutes).fold(0.0, f64::max);
    let scale = longest.max(target);
    let bar = width.saturating_sub(AROUND_BAR).min(WIDEST_BAR);
    let sum = format!(
        "{} in all · {} of 7 days under {}",
        minutes(whole(week.total)),
        week.under_target,
        minutes(week.target)
    );
    let mut lines = vec![
        spread(heading("the last seven days").spans, vec![muted(sum)], width),
        Line::default(),
    ];
    lines.extend(week.days.iter().map(|day| {
        let over = day.minutes >= target;
        let name = format!("{} {}", day.weekday, day.month_day);
        let spent = format!("{:>7}", minutes(whole(day.minutes)));
        let mut row = vec![
            if day.today {
                Span::styled(name, Style::new().fg(theme::text()).add_modifier(Modifier::BOLD))
            } else {
                muted(name)
            },
            Span::raw("  "),
            if over { draw::toned(spent, Tone::Warn) } else { plain(spent) },
            Span::raw("  "),
        ];
        row.extend(day_bar(bar, day.minutes, target, scale));
        if day.today {
            row.push(accent(" ◂ today"));
        }
        Line::from(row)
    }));
    lines
}

/// One figure of the month: its name, the figure, and a few words about it.
fn figure(name: &str, value: String, about: String) -> Line<'static> {
    Line::from(vec![
        muted(format!("{name:<NAMES$}  ")),
        plain(format!("{value:>8}")),
        muted(format!("  {about}")),
    ])
}

/// What is said about the streaks.
fn streak_words(month: &Month) -> String {
    match (month.current_streak, month.longest_streak) {
        (_, 0) => "no day has any time yet".to_owned(),
        (0, longest) => format!("the longest so far was {}", count(longest, "day")),
        (now, longest) if now >= longest => "in a row, and that is the longest so far".to_owned(),
        (_, longest) => format!("in a row · the longest was {}", count(longest, "day")),
    }
}

/// The month's totals, streaks and averages under a heading.
fn month_lines(month: &Month) -> Vec<Line<'static>> {
    let mut lines = vec![heading(&month.label), Line::default()];
    lines.push(figure(
        "This month",
        minutes(whole(month.total)),
        format!("over {}", count(month.active_days, "active day")),
    ));
    if month.active_days > 0 {
        lines.push(figure(
            "Daily average",
            minutes(whole(month.daily_avg)),
            "on the days with any time".to_owned(),
        ));
    }
    if let Some(busiest) = &month.busiest {
        lines.push(figure(
            "Busiest day",
            minutes(whole(busiest.minutes)),
            format!("on {}", busiest.label),
        ));
    }
    lines.push(figure("Streak", count(month.current_streak, "day"), streak_words(month)));
    lines.push(figure(
        "Last 30 days",
        minutes(whole(month.rolling_total)),
        format!("over {}", count(month.rolling_active, "active day")),
    ));
    lines
}

/// The month in one line, for a pane with no room for more.
fn month_line(month: &Month) -> Line<'static> {
    Line::from(vec![
        muted(format!("{}: ", month.label)),
        plain(minutes(whole(month.total))),
        muted(format!(
            " over {} · streak {} · longest {}",
            count(month.active_days, "day"),
            month.current_streak,
            month.longest_streak
        )),
    ])
}

/// The whole page for a pane `width` by `height`: the week first, then as
/// much of the month as there is room for.
fn lines(week: &Week, month: &Month, width: usize, height: usize) -> Vec<Line<'static>> {
    let mut lines = week_lines(week, width);
    let full = month_lines(month);
    let tight = height < lines.len();
    if tight {
        // No room for air: the heading goes straight onto the rows.
        lines.retain(|line| line.width() > 0);
    }
    let left = height.saturating_sub(lines.len());
    if left > full.len() {
        lines.push(Line::default());
        lines.extend(full);
    } else if left >= 2 {
        lines.push(Line::default());
        lines.push(month_line(month));
    } else if left == 1 {
        lines.push(month_line(month));
    }
    lines
}

impl View for History {
    fn title(&self) -> String {
        "History".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        match self.watch.seen() {
            Some(seen) if !seen.tracking => vec![hint("enter", "set tracking up")],
            _ => Vec::new(),
        }
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.watch.drawn();
        let Some(seen) = self.watch.seen() else {
            waiting(f, area, "Reading the days behind you", cx.clock);
            return;
        };
        if !seen.tracking {
            fresh(f, area);
            return;
        }
        let Some(today) = garlic::history::day(&seen.state) else {
            empty(f, area, "No days to show", "garlic's state has no date in it yet.");
            return;
        };
        // Today's bar moves with a turn in flight, like the Today page.
        let so_far = seen.day(self.watch.now()).total;
        let week = garlic::history::week(&seen.state, &seen.config, today, so_far);
        let month = garlic::history::month(&seen.state, today, so_far);
        let area = inset(area, 2);
        let room = usize::from(area.height);
        let roomy = room > week.days.len() + 3;
        let (_, body) = top(area, u16::from(roomy));
        let shown = lines(&week, &month, usize::from(body.width), usize::from(body.height));
        f.render_widget(Paragraph::new(shown), body);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        match (key.code, self.watch.seen()) {
            (KeyCode::Enter, Some(seen)) if !seen.tracking => Act::Go(tabs::CLAUDE),
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.watch.tick() { Act::Redraw } else { Act::None }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        self.watch.shown();
        Act::None
    }

    fn busy(&self) -> bool {
        self.watch.in_sight() && self.watch.seen().is_none()
    }
}

#[cfg(test)]
mod tests {
    use garlic::{
        config::Config,
        state::{HistoryEntry, State},
    };
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::{
        super::seen::{
            Seen,
            testing::{running, source},
        },
        *,
    };
    use crate::snapshot::Snapshot;

    fn seen() -> Seen {
        let history = [
            ("2026-04-13", 300.0),
            ("2026-04-12", 30.0),
            ("2026-04-09", 185.0),
            ("2026-03-30", 61.0),
        ];
        Seen {
            tracking: true,
            state: State {
                date: "2026-04-14".to_owned(),
                accumulated_minutes: 75.0,
                history: history
                    .iter()
                    .map(|(date, minutes)| HistoryEntry {
                        date: (*date).to_owned(),
                        minutes: *minutes,
                    })
                    .collect(),
                ..State::default()
            },
            config: Config::default(),
            config_file: true,
        }
    }

    fn drawn(page: &mut History, width: u16, height: u16) -> String {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), &cx)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect::<String>())
            .map(|row| row.trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_week_is_seven_bars_against_the_target_and_the_month_is_under_it() {
        let (_dir, source) = source();
        let mut page = History::holding(source, seen());
        let text = drawn(&mut page, 100, 24);
        assert!(text.contains("THE LAST SEVEN DAYS"), "{text}");
        assert!(text.contains("9h 50m in all · 6 of 7 days under 4h 00m"), "{text}");
        let rows: Vec<&str> = text.lines().filter(|line| line.contains('│')).collect();
        assert_eq!(rows.len(), 7, "{text}");
        assert!(rows[0].trim_start().starts_with("Wed 04/08       0m"), "{}", rows[0]);
        assert!(rows[5].trim_start().starts_with("Mon 04/13   5h 00m"), "{}", rows[5]);
        assert!(rows[6].trim_start().starts_with("Tue 04/14   1h 15m"), "{}", rows[6]);
        assert!(rows[6].ends_with("◂ today"), "{}", rows[6]);
        // The longest day (300) is the scale: the target's mark sits at four
        // fifths of the bar, and only Monday reaches past it.
        let mark = |row: &str| row.chars().position(|c| c == '│').unwrap();
        assert!(rows.iter().all(|row| mark(row) == mark(rows[0])), "{text}");
        let after = |row: &str| row.chars().skip(mark(row) + 1).filter(|c| *c == '█').count();
        assert_eq!(after(rows[5]), 13, "{}", rows[5]);
        assert!(rows.iter().enumerate().all(|(at, row)| at == 5 || after(row) == 0), "{text}");
        let before = |row: &str| row.chars().take(mark(row)).filter(|c| *c == '█').count();
        assert_eq!(before(rows[5]), 50, "{}", rows[5]);
        assert_eq!(before(rows[0]), 0, "{}", rows[0]);
        // 75 of 240 minutes of the 50 cells up to the mark.
        assert_eq!(before(rows[6]), 16, "{}", rows[6]);

        assert!(text.contains("APRIL 2026"), "{text}");
        assert!(text.contains("This month       9h 50m  over 4 active days"), "{text}");
        assert!(text.contains("Daily average    2h 27m  on the days with any time"), "{text}");
        assert!(text.contains("Busiest day      5h 00m  on Mon Apr 13"), "{text}");
        assert!(
            text.contains("Streak           3 days  in a row, and that is the longest"),
            "{text}"
        );
        assert!(text.contains("Last 30 days    10h 51m  over 5 active days"), "{text}");
    }

    #[test]
    fn todays_bar_moves_with_a_turn_in_flight() {
        let (_dir, source) = source();
        let mut seen = seen();
        seen.state.open.push(running(20.0));
        let mut page = History::holding(source, seen);
        let text = drawn(&mut page, 100, 24);
        assert!(text.contains("Tue 04/14   1h 35m"), "{text}");
        assert!(text.contains("10h 10m in all"), "{text}");
    }

    #[test]
    fn a_short_pane_keeps_the_week_and_says_the_month_in_a_line() {
        let (_dir, source) = source();
        let mut page = History::holding(source, seen());
        let text = drawn(&mut page, 70, 10);
        assert_eq!(text.lines().filter(|line| line.contains('│')).count(), 7, "{text}");
        assert!(text.contains("April 2026: 9h 50m over 4 days · streak 3 · longest 3"), "{text}");
        assert!(!text.contains("Busiest day"), "{text}");
        // Shorter still: the rows win over the air and the month.
        let text = drawn(&mut page, 70, 8);
        assert_eq!(text.lines().filter(|line| line.contains('│')).count(), 7, "{text}");
        for (width, height) in [(1, 1), (12, 2), (30, 5), (34, 4), (220, 60)] {
            drawn(&mut page, width, height);
        }
    }

    #[test]
    fn a_fresh_machine_gets_the_same_friendly_page() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (_dir, source) = source();
        let mut waiting = History::new(source.clone());
        drawn(&mut waiting, 60, 12);
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(waiting.key(enter, &cx), Act::Pass));
        let fresh = Seen { tracking: false, ..seen() };
        let mut page = History::holding(source, fresh);
        let text = drawn(&mut page, 90, 20);
        assert!(text.contains("No time on the clock yet"), "{text}");
        assert!(matches!(page.key(enter, &cx), Act::Go("claude")));
        assert_eq!(page.hints(&cx).len(), 1);
    }

    #[test]
    fn the_streak_is_put_in_words() {
        let month = |now, longest| Month {
            label: String::new(),
            total: 0.0,
            active_days: 0,
            daily_avg: 0.0,
            busiest: None,
            current_streak: now,
            longest_streak: longest,
            rolling_total: 0.0,
            rolling_active: 0,
        };
        assert_eq!(streak_words(&month(0, 0)), "no day has any time yet");
        assert_eq!(streak_words(&month(0, 1)), "the longest so far was 1 day");
        assert_eq!(streak_words(&month(2, 5)), "in a row · the longest was 5 days");
        assert_eq!(streak_words(&month(5, 5)), "in a row, and that is the longest so far");
        assert_eq!(count(1, "day"), "1 day");
        assert_eq!(count(0, "day"), "0 days");
    }

    #[test]
    fn a_days_bar_is_as_wide_as_asked_whatever_the_numbers() {
        for width in [0, 1, 2, 9, 64] {
            for (spent, target, scale) in
                [(0.0, 240.0, 240.0), (500.0, 240.0, 500.0), (10.0, 0.0, 0.0), (f64::NAN, 1.0, 1.0)]
            {
                let bar = day_bar(width, spent, target, scale);
                assert_eq!(super::super::shapes::width_of(&bar), width, "{width} {spent} {scale}");
            }
        }
    }
}
