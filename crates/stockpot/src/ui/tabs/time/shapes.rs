//! Shapes the kit does not have yet: a bar in several colours, a row of
//! marks under it, a line with something at each end, a count with its
//! plural, and the command at the end of a question, kept as wide as the
//! question's sheet.

use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::{
    num, theme,
    ui::kit::text::{cells, fold, quoted},
};

/// The cell a share of `width` ends at.
pub(crate) fn edge(width: usize, share: f64) -> usize {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    num::f64_to_usize((num::usize_to_f64(width) * share).round()).min(width)
}

/// A bar `width` cells long. Each part is filled in its colour, one after
/// the other, as its share of `whole`; what is left stays empty. The bar is
/// `width` cells whatever the numbers are.
pub(crate) fn parts_bar(width: usize, parts: &[(f64, Color)], whole: f64) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut used = 0;
    let mut sum = 0.0;
    for &(amount, colour) in parts {
        if amount.is_finite() && amount > 0.0 {
            sum += amount;
        }
        let to = if whole > 0.0 { edge(width, sum / whole) } else { 0 };
        if to > used {
            spans.push(Span::styled("█".repeat(to.saturating_sub(used)), Style::new().fg(colour)));
            used = to;
        }
    }
    spans.push(Span::styled(
        "░".repeat(width.saturating_sub(used)),
        Style::new().fg(theme::faint()),
    ));
    spans
}

/// A row `width` cells long with a mark under each share of a bar above it.
/// A later mark takes the cell of an earlier one.
pub(crate) fn marks(width: usize, marks: &[(f64, &'static str, Color)]) -> Line<'static> {
    let mut row: Vec<Option<(&'static str, Color)>> = vec![None; width];
    for &(share, mark, colour) in marks {
        let at = edge(width, share).saturating_sub(1);
        if let Some(cell) = row.get_mut(at) {
            *cell = Some((mark, colour));
        }
    }
    Line::from(
        row.into_iter()
            .map(|cell| match cell {
                Some((mark, colour)) => Span::styled(mark, Style::new().fg(colour)),
                None => Span::raw(" "),
            })
            .collect::<Vec<_>>(),
    )
}

/// `count` of a thing, with its plural: `1 day`, `3 days`.
pub(crate) fn count(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

/// How wide a line of a question may be: the sheet that asks cuts a longer
/// one short instead of folding it.
pub(crate) const ASK_WIDTH: usize = 56;

/// `line` as lines of a question, none wider than [`ASK_WIDTH`]. A line too
/// long breaks at its spaces, and a word too long for a line of its own is
/// cut where the line ends: all of it is there, on indented lines.
pub(crate) fn asked(line: &str) -> Vec<String> {
    if cells(line) <= ASK_WIDTH {
        return vec![line.to_owned()];
    }
    let mut rows = Vec::new();
    for (at, row) in fold(line, ASK_WIDTH - 2).into_iter().enumerate() {
        let lead = if at == 0 && !line.starts_with(' ') { "" } else { "  " };
        let mut held = lead.to_owned();
        for c in row.chars() {
            if cells(&held).saturating_add(cells(c.encode_utf8(&mut [0; 4]))) > ASK_WIDTH {
                rows.push(std::mem::replace(&mut held, "  ".to_owned()));
            }
            held.push(c);
        }
        rows.push(held);
    }
    rows
}

/// `Runs: stockpot <words>` as the last lines of a question. A command too
/// long for one line goes on, indented, on the next: broken between its
/// words, and inside one only when it is longer than a line.
pub(crate) fn runs(words: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = "Runs: stockpot".to_owned();
    for word in words {
        let word = quoted(std::slice::from_ref(word));
        // A line that has a word on it is full when the next does not fit.
        if !line.trim().is_empty()
            && cells(&line).saturating_add(1).saturating_add(cells(&word)) > ASK_WIDTH
        {
            lines.push(std::mem::replace(&mut line, " ".to_owned()));
        }
        line.push(' ');
        line.push_str(&word);
    }
    lines.push(line);
    lines.iter().flat_map(|line| asked(line)).collect()
}

/// Whether every line of a question fits its sheet, for the pages' tests.
#[cfg(test)]
pub(crate) fn fits(lines: &[String]) -> bool {
    lines.iter().all(|line| cells(line) <= ASK_WIDTH)
}

/// How many cells some spans take.
pub(crate) fn width_of(spans: &[Span<'_>]) -> usize {
    spans.iter().map(|span| cells(span.content.as_ref())).sum()
}

/// `left` at the start of a line `width` cells long and `right` at its end.
/// When both do not fit with a gap between them, only `left` is drawn.
pub(crate) fn spread(
    mut left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    width: usize,
) -> Line<'static> {
    let taken = width_of(&left).saturating_add(width_of(&right));
    if !right.is_empty() && taken.saturating_add(2) <= width {
        left.push(Span::raw(" ".repeat(width.saturating_sub(taken))));
        left.extend(right);
    }
    Line::from(left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(spans: &[Span<'_>]) -> String {
        spans.iter().map(|span| span.content.as_ref()).collect()
    }

    #[test]
    fn a_bar_in_parts_is_as_wide_as_asked_whatever_the_numbers() {
        let cases: [(&[(f64, Color)], f64); 6] = [
            (&[(1.0, Color::Red), (1.0, Color::Blue)], 4.0),
            (&[(10.0, Color::Red), (10.0, Color::Blue)], 4.0),
            (&[(f64::NAN, Color::Red), (-3.0, Color::Blue)], 4.0),
            (&[(1.0, Color::Red)], 0.0),
            (&[(1.0, Color::Red)], f64::INFINITY),
            (&[], 1.0),
        ];
        for width in [0, 1, 7, 40] {
            for (parts, whole) in cases {
                assert_eq!(width_of(&parts_bar(width, parts, whole)), width, "{parts:?} {whole}");
            }
        }
    }

    #[test]
    fn each_part_gets_its_share_in_turn() {
        let bar =
            parts_bar(20, &[(60.0, Color::Red), (30.0, Color::Blue), (30.0, Color::Green)], 240.0);
        let lengths: Vec<(usize, Option<Color>)> =
            bar.iter().map(|span| (cells(span.content.as_ref()), span.style.fg)).collect();
        assert_eq!(
            lengths,
            [
                (5, Some(Color::Red)),
                (3, Some(Color::Blue)),
                (2, Some(Color::Green)),
                (10, Some(theme::faint())),
            ]
        );
        assert_eq!(text(&bar), format!("{}{}", "█".repeat(10), "░".repeat(10)));
    }

    #[test]
    fn a_command_in_a_question_breaks_between_its_words_and_stays_in_the_sheet() {
        let words = |words: &[&str]| words.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(runs(&words(&["garlic", "ignore"])), ["Runs: stockpot garlic ignore"]);
        assert_eq!(runs(&[]), ["Runs: stockpot"]);
        let long = "nudge_thresholds_minutes=30,60,90,120,150,180,210,240";
        assert_eq!(
            runs(&words(&["garlic", "set", long])),
            ["Runs: stockpot garlic set".to_owned(), format!("  {long}")]
        );
        // A word with a space in it stays one word, in its quotes.
        assert_eq!(
            runs(&words(&[
                "drop",
                "--alias",
                "Ada Lovelace",
                "--",
                "Meet me by the walk-in at four"
            ])),
            ["Runs: stockpot drop --alias 'Ada Lovelace' --", "  'Meet me by the walk-in at four'"]
        );
        // Whatever comes, no line is wider than the sheet shows, and nothing is lost.
        let endless = "x".repeat(200);
        let lines = runs(&words(&[&endless, "a", &endless, &endless]));
        assert!(fits(&lines), "{lines:?}");
        assert_eq!(lines.concat().matches('x').count(), 600, "{lines:?}");
        assert!(lines.iter().skip(1).all(|line| line.starts_with("  ")), "{lines:?}");
        let nine = "nudge_thresholds_minutes=30,60,90,120,150,180,210,240,300";
        assert_eq!(
            runs(&words(&["garlic", "set", nine])),
            [
                "Runs: stockpot garlic set",
                "  nudge_thresholds_minutes=30,60,90,120,150,180,210,240,",
                "  300"
            ]
        );
    }

    #[test]
    fn a_long_line_of_a_question_folds_and_a_short_one_is_left_alone() {
        assert_eq!(asked("Written to ~/.garlic/config.toml"), ["Written to ~/.garlic/config.toml"]);
        let long = format!("and then: {} min", "30 60 90 120 150 180 210 240 ".repeat(3).trim());
        let lines = asked(&long);
        assert!(fits(&lines) && lines.len() == 2, "{lines:?}");
        assert!(lines[0].starts_with("and then: 30 60") && lines[1].starts_with("  "), "{lines:?}");
        assert_eq!(lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" "), long);
        assert_eq!(asked(""), [""]);
    }

    #[test]
    fn marks_sit_under_the_cell_their_share_ends_in() {
        let row =
            marks(10, &[(0.5, "a", Color::Red), (1.0, "b", Color::Red), (7.0, "c", Color::Red)]);
        assert_eq!(text(&row.spans), "    a    c");
        assert_eq!(text(&marks(0, &[(0.5, "a", Color::Red)]).spans), "");
        assert_eq!(text(&marks(3, &[(0.0, "a", Color::Red)]).spans), "a  ");
    }

    #[test]
    fn the_right_end_is_dropped_before_it_crowds_the_left() {
        let left = || vec![Span::raw("left")];
        let right = || vec![Span::raw("right")];
        assert_eq!(text(&spread(left(), right(), 14).spans), "left     right");
        assert_eq!(text(&spread(left(), right(), 11).spans), "left  right");
        assert_eq!(text(&spread(left(), right(), 10).spans), "left");
        assert_eq!(text(&spread(left(), Vec::new(), 10).spans), "left");
    }
}
