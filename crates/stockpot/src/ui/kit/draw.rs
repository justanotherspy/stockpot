//! The few shapes every page is made of: a titled box, a row in a list, a
//! bar, a mark, a message for an empty page.

use std::time::Duration;

use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Padding, Paragraph},
};

use super::text::{cells, clip, fold};
use crate::{
    num, theme,
    ui::view::{Risk, Tone},
};

/// The colour a tone is drawn in.
pub(crate) fn tone(tone: Tone) -> Color {
    match tone {
        Tone::Plain => theme::muted(),
        Tone::Good => theme::good(),
        Tone::Warn => theme::wait(),
        Tone::Bad => theme::bad(),
    }
}

/// The mark in front of something with a tone.
pub(crate) const fn mark(tone: Tone) -> &'static str {
    match tone {
        Tone::Plain => "·",
        Tone::Good => "✓",
        Tone::Warn => "!",
        Tone::Bad => "✗",
    }
}

/// The colour that says how much is at stake.
pub(crate) fn risk(risk: Risk) -> Color {
    match risk {
        Risk::Reads => theme::good(),
        Risk::Changes => theme::wait(),
        Risk::Destroys => theme::bad(),
    }
}

/// Text in the ordinary colour.
pub(crate) fn plain(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme::text()))
}

/// Text that matters.
pub(crate) fn strong(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme::text()).add_modifier(Modifier::BOLD))
}

/// Text that explains.
pub(crate) fn muted(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme::muted()))
}

/// Text that is barely there: rules, placeholders.
pub(crate) fn faint(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme::faint()))
}

/// Text in the tab's own colour.
pub(crate) fn accent(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(theme::accent()).add_modifier(Modifier::BOLD))
}

/// Text in a tone's colour.
pub(crate) fn toned(text: impl Into<String>, of: Tone) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(tone(of)))
}

/// A key as it is shown wherever a key is named.
pub(crate) fn key(name: &str) -> Span<'static> {
    Span::styled(name.to_owned(), Style::new().fg(theme::accent()).add_modifier(Modifier::BOLD))
}

/// A small label on a coloured ground.
pub(crate) fn chip(text: &str, of: Tone) -> Span<'static> {
    let ground = if of == Tone::Plain { theme::faint() } else { tone(of) };
    let ink = if of == Tone::Plain { theme::text() } else { theme::back() };
    Span::styled(format!(" {text} "), Style::new().fg(ink).bg(ground).add_modifier(Modifier::BOLD))
}

/// A rounded box with a title, for one part of a page.
pub(crate) fn panel(title: &str) -> Block<'static> {
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::faint()))
        .padding(Padding::horizontal(1));
    if title.is_empty() {
        block
    } else {
        block.title(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                title.to_owned(),
                Style::new().fg(theme::accent()).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]))
    }
}

/// A box like [`panel`] whose border says it has the keys.
pub(crate) fn panel_on(title: &str, focus: bool) -> Block<'static> {
    let colour = if focus { theme::accent() } else { theme::faint() };
    panel(title).border_style(Style::new().fg(colour))
}

/// A frame that turns, for something under way.
pub(crate) fn spinner(clock: Duration) -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    let turns = usize::try_from(clock.as_millis() / 90).unwrap_or(0);
    let at = turns.checked_rem(FRAMES.len()).unwrap_or(0);
    FRAMES.get(at).copied().unwrap_or("⠋")
}

/// A bar `width` cells long, `share` of it filled.
pub(crate) fn bar(width: usize, share: f64, colour: Color) -> Vec<Span<'static>> {
    let share = if share.is_finite() { share.clamp(0.0, 1.0) } else { 0.0 };
    let full = num::f64_to_usize((num::usize_to_f64(width) * share).round());
    let full = full.min(width);
    vec![
        Span::styled("█".repeat(full), Style::new().fg(colour)),
        Span::styled("░".repeat(width.saturating_sub(full)), Style::new().fg(theme::faint())),
    ]
}

/// A rectangle of at most `width` by `height` in the middle of `area`.
pub(crate) fn centred(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x.saturating_add(area.width.saturating_sub(width) / 2),
        y: area.y.saturating_add(area.height.saturating_sub(height) / 2),
        width,
        height,
    }
}

/// `area` without `by` cells at its left and right.
pub(crate) fn inset(area: Rect, by: u16) -> Rect {
    let by = by.min(area.width / 2);
    Rect {
        x: area.x.saturating_add(by),
        width: area.width.saturating_sub(by.saturating_mul(2)),
        ..area
    }
}

/// The first `height` lines of `area`, and what is left under them.
pub(crate) fn top(area: Rect, height: u16) -> (Rect, Rect) {
    let height = height.min(area.height);
    let under = Rect {
        y: area.y.saturating_add(height),
        height: area.height.saturating_sub(height),
        ..area
    };
    (Rect { height, ..area }, under)
}

/// What is left of `area` above its last `height` lines, and those lines.
pub(crate) fn bottom(area: Rect, height: u16) -> (Rect, Rect) {
    let height = height.min(area.height);
    let rest = area.height.saturating_sub(height);
    (Rect { height: rest, ..area }, Rect { y: area.y.saturating_add(rest), height, ..area })
}

/// A page with nothing on it yet: a title, a few lines saying why and what
/// to press, in the middle.
pub(crate) fn empty(f: &mut Frame<'_>, area: Rect, title: &str, why: &str) {
    let width = usize::from(area.width.saturating_sub(4)).clamp(1, 64);
    let mut lines = vec![Line::from(strong(title)), Line::default()];
    lines.extend(fold(why, width).into_iter().map(|row| Line::from(muted(row))));
    let height = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let width = u16::try_from(width).unwrap_or(u16::MAX);
    let place = centred(area, width, height);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center), place);
}

/// Something under way, in the middle of a page.
pub(crate) fn waiting(f: &mut Frame<'_>, area: Rect, what: &str, clock: Duration) {
    let line = Line::from(vec![accent(spinner(clock)), Span::raw(" "), muted(what.to_owned())]);
    let place = centred(area, area.width, 1);
    f.render_widget(Paragraph::new(line).alignment(Alignment::Center), place);
}

/// One row of a list: a mark, a name, what there is to say about it, and
/// something at the right edge. The row the cursor is on is lit.
pub(crate) struct Row<'a> {
    /// The mark at the left: a check, a box, a dot.
    pub mark: Span<'static>,
    /// What it is.
    pub name: &'a str,
    /// A few words more, drawn muted after the name.
    pub detail: &'a str,
    /// At the right edge: a count, a size, an age.
    pub right: Span<'static>,
    /// Whether the cursor is on it.
    pub picked: bool,
    /// How wide the name's column is; 0 for as wide as the name.
    pub name_width: usize,
}

impl Row<'_> {
    /// The row as a line `width` cells wide.
    pub(crate) fn line(self, width: usize) -> Line<'static> {
        let ground = if self.picked { theme::picked() } else { theme::back() };
        let pointer = if self.picked { accent("▌") } else { Span::raw(" ") };
        let name_width = if self.name_width == 0 { cells(self.name) } else { self.name_width };
        let right = cells(self.right.content.as_ref());
        // The pointer, the mark, a space, what is at the right and the two spaces after it.
        let fixed = cells(self.mark.content.as_ref()).saturating_add(right).saturating_add(4);
        let room = width.saturating_sub(fixed);
        let name = clip(self.name, name_width.min(room));
        let name_cells = cells(&name).max(name_width.min(room));
        let left = room.saturating_sub(name_cells.saturating_add(2));
        let detail = if left > 3 { clip(self.detail, left) } else { String::new() };
        let gap = room.saturating_sub(name_cells).saturating_sub(cells(&detail));
        let name_style = if self.picked {
            Style::new().fg(theme::text()).add_modifier(Modifier::BOLD)
        } else {
            Style::new().fg(theme::text())
        };
        let pad = name_cells.saturating_sub(cells(&name));
        Line::from(vec![
            pointer,
            self.mark,
            Span::raw(" "),
            Span::styled(name, name_style),
            Span::raw(" ".repeat(pad.saturating_add(if detail.is_empty() { 0 } else { 2 }))),
            muted(detail.clone()),
            Span::raw(" ".repeat(gap.saturating_sub(if detail.is_empty() { 0 } else { 2 }))),
            self.right,
            Span::raw("  "),
        ])
        .style(Style::new().bg(ground))
    }
}

/// A heading inside a list or a page.
pub(crate) fn heading(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_uppercase(),
        Style::new().fg(theme::muted()).add_modifier(Modifier::BOLD),
    ))
}

/// `name  value` with the names in one column.
pub(crate) fn fact(name: &str, value: impl Into<String>, name_width: usize) -> Line<'static> {
    Line::from(vec![muted(format!("{name:<name_width$}  ")), plain(value)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line<'_>) -> String {
        line.spans.iter().map(|span| span.content.as_ref()).collect()
    }

    #[test]
    fn a_bar_is_as_wide_as_asked_whatever_the_share() {
        for share in [-1.0, 0.0, 0.33, 1.0, 7.0, f64::NAN] {
            let bar = bar(10, share, Color::Red);
            let width: usize = bar.iter().map(|span| cells(span.content.as_ref())).sum();
            assert_eq!(width, 10, "{share}");
        }
        let half = bar(10, 0.5, Color::Red);
        assert_eq!(cells(half[0].content.as_ref()), 5);
    }

    #[test]
    fn a_rectangle_in_the_middle_stays_inside() {
        let area = Rect::new(2, 3, 20, 10);
        assert_eq!(centred(area, 10, 4), Rect::new(7, 6, 10, 4));
        assert_eq!(centred(area, 99, 99), area);
        assert_eq!(inset(area, 2), Rect::new(4, 3, 16, 10));
        assert_eq!(inset(Rect::new(0, 0, 3, 1), 9).width, 1);
        assert_eq!(top(area, 3), (Rect::new(2, 3, 20, 3), Rect::new(2, 6, 20, 7)));
        assert_eq!(bottom(area, 3), (Rect::new(2, 3, 20, 7), Rect::new(2, 10, 20, 3)));
        assert_eq!(top(area, 99).1.height, 0);
    }

    #[test]
    fn a_row_is_exactly_as_wide_as_the_list() {
        for width in [0, 5, 12, 30, 80] {
            for (name, detail, right) in [
                ("rust", "1.90 to 1.91", "12 MB"),
                ("a very long name indeed", "", ""),
                ("", "x", "y"),
            ] {
                let row = Row {
                    mark: Span::raw("✓"),
                    name,
                    detail,
                    right: Span::raw(right.to_owned()),
                    picked: width % 2 == 0,
                    name_width: 10,
                };
                let line = row.line(width);
                let fixed = 5 + cells(right);
                if width >= fixed {
                    assert_eq!(cells(&text(&line)), width, "{width} {name:?}: {:?}", text(&line));
                }
            }
        }
    }

    #[test]
    fn a_row_shows_its_parts_in_order() {
        let row = Row {
            mark: Span::raw("✓"),
            name: "rust",
            detail: "1.90 to 1.91",
            right: Span::raw("12 MB"),
            picked: false,
            name_width: 8,
        };
        assert_eq!(text(&row.line(40)), " ✓ rust      1.90 to 1.91        12 MB  ");
    }
}
