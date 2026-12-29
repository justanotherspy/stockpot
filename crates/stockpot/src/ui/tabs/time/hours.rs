//! The day hour by hour: when you were at it and when agents were, as two
//! thin rows over a line of clock times.

use garlic::{config::Config, engine::is_live, intervals::Kind, state::State};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use super::seen::{float, whole};
use crate::{
    theme,
    ui::kit::draw::{faint, heading, muted},
};

/// How wide the names in front of the two rows are.
const NAMES: usize = 8;
/// An hour in seconds.
const HOUR: i64 = 3600;
/// The narrowest the rows may be and still say something.
const NARROWEST: usize = 24;
/// The longest stretch of hours that gets a clock time each. A day is 24.
const MOST_HOURS: i64 = 48;

/// When there was work today: stretches from and to, in Unix seconds.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Hours {
    /// When the person was reading, thinking or typing.
    pub you: Vec<(f64, f64)>,
    /// When an agent was generating.
    pub agents: Vec<(f64, f64)>,
}

impl Hours {
    /// The day's stretches as of `now`: the finished ones, and those in
    /// flight that garlic still counts, up to this moment.
    pub(super) fn of(state: &State, config: &Config, now: f64) -> Self {
        let closed = state.intervals.iter().map(|span| (span.kind, span.start, span.end));
        let open = state
            .open
            .iter()
            .filter(|cursor| is_live(cursor, config, now))
            .map(|cursor| (cursor.kind, cursor.start, now));
        let mut hours = Self::default();
        for (kind, from, to) in closed.chain(open) {
            let to = to.min(now);
            if from.is_finite() && to > from {
                match kind {
                    Kind::User => hours.you.push((from, to)),
                    Kind::Agent => hours.agents.push((from, to)),
                }
            }
        }
        hours
    }

    /// When the first work of the day began.
    pub(super) fn first(&self) -> Option<f64> {
        self.you.iter().chain(&self.agents).map(|&(from, _)| from).reduce(f64::min)
    }
}

/// A count of cells as a number to do sums with.
fn wide(width: usize) -> f64 {
    float(i64::try_from(width).unwrap_or(i64::MAX))
}

/// The cell a position along a row falls in, counted from its start.
fn cell(along: f64) -> usize {
    usize::try_from(whole(along)).unwrap_or(usize::MAX)
}

/// The start of the clock hour `at` lies in, in Unix seconds, on a clock
/// `offset` seconds east of UTC.
const fn hour_of(at: f64, offset: i64) -> i64 {
    whole(at).saturating_add(offset).div_euclid(HOUR).saturating_mul(HOUR).saturating_sub(offset)
}

/// Which of `width` cells between `from` and `to` any of `spans` reaches
/// into. A stretch shorter than a cell still fills the one it is in: a short
/// turn is not lost.
pub(super) fn row(spans: &[(f64, f64)], from: f64, to: f64, width: usize) -> Vec<bool> {
    let mut cells = vec![false; width];
    let whole_row = to - from;
    if !(whole_row.is_finite() && whole_row > 0.0) {
        return cells;
    }
    let per_second = wide(width) / whole_row;
    for &(start, end) in spans {
        if !(end > from && start < to && end > start) {
            continue;
        }
        let first = cell((start - from) * per_second);
        let last = cell(((end.min(to) - from) * per_second).ceil()).max(first.saturating_add(1));
        for cell in cells.iter_mut().take(last).skip(first) {
            *cell = true;
        }
    }
    cells
}

/// The clock times under the rows: every whole hour from `from` to `to` at
/// the cell it falls on, unless it would run into the one before it, and
/// `now` at the end when there is room left.
fn clock(from: f64, to: f64, offset: i64, width: usize) -> String {
    let mut line = vec![' '; width];
    let whole_row = to - from;
    if !(whole_row.is_finite() && whole_row > 0.0) {
        return String::new();
    }
    let mut write = |at: usize, label: &str| {
        for (cell, c) in line.iter_mut().skip(at).zip(label.chars()) {
            *cell = c;
        }
    };
    let first = hour_of(from, offset);
    let mut free = 0;
    let hours = (0..=MOST_HOURS)
        .map(|n| first.saturating_add(n.saturating_mul(HOUR)))
        .filter(|&hour| float(hour) >= from)
        .take_while(|&hour| float(hour) <= to);
    for hour in hours {
        let at = cell((float(hour) - from) / whole_row * wide(width));
        let label =
            format!("{:02}:00", hour.saturating_add(offset).div_euclid(HOUR).rem_euclid(24));
        if at >= free && at.saturating_add(label.len()) <= width {
            write(at, &label);
            free = at.saturating_add(label.len()).saturating_add(2);
        }
    }
    let now = "now";
    if free.saturating_add(now.len()) <= width {
        write(width.saturating_sub(now.len()), now);
    }
    line.into_iter().collect::<String>().trim_end().to_owned()
}

/// The strip as lines `width` cells wide: a heading, a row for the person,
/// a row for the agents, and the clock times under them. It runs from the
/// hour the day's first work began in up to `now`. Nothing comes back when
/// the day has no work in it yet, or the pane is too narrow to show it.
pub(super) fn lines(
    hours: &Hours,
    now: f64,
    offset: i64,
    width: usize,
    colours: [Color; 2],
) -> Vec<Line<'static>> {
    let Some(first) = hours.first() else { return Vec::new() };
    let cells = width.saturating_sub(NAMES);
    let from = float(hour_of(first, offset));
    if cells < NARROWEST || !(now.is_finite() && now > from) {
        return Vec::new();
    }
    let [you, agents] = colours;
    let drawn = |name: &str, spans: &[(f64, f64)], colour: Color| {
        let mut line = vec![muted(format!("{name:<NAMES$}"))];
        // A run of cells of one kind is one span.
        for run in row(spans, from, now, cells).chunk_by(|a, b| a == b) {
            let at_work = run.first().copied().unwrap_or(false);
            line.push(if at_work {
                Span::styled("━".repeat(run.len()), Style::new().fg(colour))
            } else {
                Span::styled("─".repeat(run.len()), Style::new().fg(theme::faint()))
            });
        }
        Line::from(line)
    };
    vec![
        heading("hour by hour"),
        drawn("you", &hours.you, you),
        drawn("agents", &hours.agents, agents),
        Line::from(vec![Span::raw(" ".repeat(NAMES)), faint(clock(from, now, offset, cells))]),
    ]
}

#[cfg(test)]
// The sums stay as written: `mul_add` rounds once, and these floats are compared bit for bit.
#[allow(clippy::suboptimal_flops)]
mod tests {
    use garlic::intervals::{Interval, OpenCursor};

    use super::*;

    /// 14 April 2026, 09:00 UTC.
    const NINE: f64 = 1_776_157_200.0;
    const MINUTE: f64 = 60.0;

    fn text(line: &Line<'_>) -> String {
        line.spans.iter().map(|span| span.content.as_ref()).collect()
    }

    fn on(cells: &[bool]) -> Vec<usize> {
        cells.iter().enumerate().filter(|(_, on)| **on).map(|(at, _)| at).collect()
    }

    #[test]
    fn a_stretch_fills_the_cells_it_reaches_into_and_a_short_one_is_not_lost() {
        // Ten cells of ten seconds each.
        assert_eq!(on(&row(&[(10.0, 30.0)], 0.0, 100.0, 10)), [1, 2]);
        assert_eq!(on(&row(&[(15.0, 31.0)], 0.0, 100.0, 10)), [1, 2, 3]);
        assert_eq!(on(&row(&[(41.0, 41.5)], 0.0, 100.0, 10)), [4]);
        assert_eq!(on(&row(&[(95.0, 100.0), (0.0, 1.0)], 0.0, 100.0, 10)), [0, 9]);
        // What began before the row or runs past its end is cut to it.
        assert_eq!(on(&row(&[(-50.0, 12.0), (88.0, 500.0)], 0.0, 100.0, 10)), [0, 1, 8, 9]);
        // What lies outside it, or is no stretch at all, fills nothing.
        let outside = [(-9.0, -1.0), (100.0, 120.0), (40.0, 40.0), (50.0, 20.0), (f64::NAN, 3.0)];
        assert_eq!(on(&row(&outside, 0.0, 100.0, 10)), [0_usize; 0]);
    }

    #[test]
    fn a_row_is_as_wide_as_asked_whatever_the_numbers() {
        for width in [0, 1, 7, 40] {
            for (from, to) in
                [(0.0, 100.0), (5.0, 5.0), (9.0, 2.0), (0.0, f64::NAN), (0.0, f64::INFINITY)]
            {
                let cells = row(&[(1.0, 3.0), (f64::NEG_INFINITY, f64::INFINITY)], from, to, width);
                assert_eq!(cells.len(), width, "{from} {to}");
            }
        }
    }

    #[test]
    fn the_days_stretches_are_the_finished_ones_and_those_still_counted() {
        let span = |session: &str, kind, start, end| Interval {
            session_id: session.to_owned(),
            kind,
            start,
            end,
        };
        let open =
            |session: &str, kind, start| OpenCursor { session_id: session.to_owned(), kind, start };
        let now = NINE + 200.0 * MINUTE;
        let state = State {
            intervals: vec![
                span("one", Kind::User, NINE, NINE + 20.0 * MINUTE),
                span("one", Kind::Agent, NINE + 20.0 * MINUTE, NINE + 50.0 * MINUTE),
                // A stretch that ends after now is cut at now.
                span("two", Kind::User, now - MINUTE, now + 5.0 * MINUTE),
            ],
            open: vec![
                // A turn in flight counts up to now.
                open("two", Kind::Agent, now - 10.0 * MINUTE),
                // A pause longer than the longest that counts is a step away.
                open("three", Kind::User, now - 41.0 * MINUTE),
                // A turn past the longest turn most likely crashed.
                open("four", Kind::Agent, now - 121.0 * MINUTE),
            ],
            ..State::default()
        };
        let hours = Hours::of(&state, &Config::default(), now);
        assert_eq!(hours.you, [(NINE, NINE + 20.0 * MINUTE), (now - MINUTE, now)]);
        assert_eq!(
            hours.agents,
            [(NINE + 20.0 * MINUTE, NINE + 50.0 * MINUTE), (now - 10.0 * MINUTE, now)]
        );
        assert_eq!(hours.first(), Some(NINE));
        assert_eq!(Hours::default().first(), None);
    }

    #[test]
    fn each_whole_hour_gets_its_time_where_it_falls_and_now_closes_the_line() {
        // 09:00 to 12:30 over 70 cells: an hour is 20 cells.
        let line = clock(NINE, NINE + 210.0 * MINUTE, 0, 70);
        assert_eq!(line.find("09:00"), Some(0), "{line}");
        assert_eq!(line.find("10:00"), Some(20), "{line}");
        assert_eq!(line.find("11:00"), Some(40), "{line}");
        assert_eq!(line.find("12:00"), Some(60), "{line}");
        assert!(line.ends_with("now"), "{line}");
        assert_eq!(line.chars().count(), 70, "{line}");
        // The same moments on a clock two hours east of UTC.
        let east = clock(NINE, NINE + 210.0 * MINUTE, 7200, 70);
        assert_eq!(east.find("11:00"), Some(0), "{east}");
        assert_eq!(east.find("14:00"), Some(60), "{east}");
        // A clock that is not on the hour when UTC is: the hours fall elsewhere.
        let half = clock(NINE, NINE + 210.0 * MINUTE, 1800, 70);
        assert_eq!(half.find("10:00"), Some(10), "{half}");
        // Past midnight the hours start over.
        let night = clock(NINE + 14.0 * 60.0 * MINUTE, NINE + 17.0 * 60.0 * MINUTE, 0, 70);
        assert!(night.starts_with("23:00"), "{night}");
        assert!(night.contains("00:00") && night.contains("01:00"), "{night}");
    }

    #[test]
    fn clock_times_never_run_into_one_another() {
        // Eighteen hours in forty cells: no room for every hour.
        for width in [0, 3, 8, 24, 40, 41, 97] {
            let line = clock(NINE, NINE + 18.0 * 60.0 * MINUTE, 0, width);
            assert!(line.chars().count() <= width, "{width}: {line}");
            for label in line.split_whitespace() {
                assert!(label == "now" || (label.len() == 5 && label.ends_with(":00")), "{line}");
            }
            // After a time comes the end of the line, or a gap of two at least.
            let gaps = line.split(":00").skip(1);
            assert!(gaps.clone().all(|rest| rest.is_empty() || rest.starts_with("  ")), "{line}");
        }
        assert_eq!(clock(NINE, NINE, 0, 40), "");
    }

    #[test]
    fn the_strip_shows_who_was_at_it_and_when() {
        let hours = Hours {
            you: vec![(NINE + 30.0 * MINUTE, NINE + 60.0 * MINUTE)],
            agents: vec![(NINE + 60.0 * MINUTE, NINE + 120.0 * MINUTE)],
        };
        let colours = [Color::Red, Color::Blue];
        // 09:00 to 11:00 over 40 cells: a cell is three minutes.
        let lines = lines(&hours, NINE + 120.0 * MINUTE, 0, 48, colours);
        let texts: Vec<String> = lines.iter().map(text).collect();
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert!(texts[0].contains("HOUR BY HOUR"), "{texts:?}");
        assert_eq!(
            texts[1],
            format!("you     {}{}{}", "─".repeat(10), "━".repeat(10), "─".repeat(20))
        );
        assert_eq!(texts[2], format!("agents  {}{}", "─".repeat(20), "━".repeat(20)));
        assert!(texts[3].starts_with("        09:00"), "{texts:?}");
        assert!(texts[3].ends_with("now"), "{texts:?}");
        // The work is in the colour it was given, the rest stays faint.
        let colour_of = |line: &Line<'_>| {
            line.spans.iter().find(|span| span.content.contains('━')).and_then(|span| span.style.fg)
        };
        assert_eq!(colour_of(&lines[1]), Some(Color::Red));
        assert_eq!(colour_of(&lines[2]), Some(Color::Blue));
    }

    #[test]
    fn a_day_without_work_or_a_pane_too_narrow_gets_no_strip() {
        let colours = [Color::Red, Color::Blue];
        let hours = Hours { you: vec![(NINE, NINE + 600.0)], agents: Vec::new() };
        let nothing = Vec::<Line<'_>>::new();
        assert_eq!(lines(&Hours::default(), NINE + 900.0, 0, 80, colours), nothing);
        assert_eq!(lines(&hours, NINE + 900.0, 0, NAMES + NARROWEST - 1, colours), nothing);
        assert_eq!(lines(&hours, NINE + 900.0, 0, NAMES + NARROWEST, colours).len(), 4);
        // A clock that says the day's work has not begun yet draws nothing.
        assert_eq!(lines(&hours, NINE - 60.0, 0, 80, colours), nothing);
        assert_eq!(lines(&hours, f64::NAN, 0, 80, colours), nothing);
    }
}
