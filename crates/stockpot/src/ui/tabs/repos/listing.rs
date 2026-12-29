//! A list with lines between its rows that the cursor skips: headings,
//! blank lines, a row's second line. The kit's `Rows` counts rows and takes
//! every line for one, so a list with headings needs its own window.

use ratatui::{
    Frame,
    crossterm::event::KeyEvent,
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::ui::kit::{
    draw::{bottom, faint, muted, top},
    rows::Rows,
    text::fold,
};

/// One line of a list: the row it belongs to, when the cursor can be on it.
pub(super) type Lined = (Option<usize>, Line<'static>);

/// A cursor over rows, and the window over the lines they are drawn as.
#[derive(Debug, Default)]
pub(super) struct Listing {
    rows: Rows,
    top: usize,
    /// Which row each line on screen belongs to, for the mouse.
    hit: Vec<(u16, usize)>,
    area: Rect,
}

impl Listing {
    /// The row the cursor is on.
    pub(super) const fn at(&self) -> usize {
        self.rows.at
    }

    /// Puts the cursor on `row`.
    #[cfg(test)]
    pub(super) const fn go(&mut self, row: usize) {
        self.rows.at = row;
    }

    /// Up, down, top, bottom, a page either way. Whether the key was one of those.
    pub(super) fn key(&mut self, key: KeyEvent) -> bool {
        self.rows.key(key)
    }

    /// The wheel moves the cursor.
    pub(super) fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    /// Draws the lines in sight, moved so that the cursor's row is among
    /// them, with what stands right above it when that fits.
    pub(super) fn draw(&mut self, f: &mut Frame<'_>, area: Rect, lines: Vec<Lined>) {
        let rows =
            lines.iter().filter_map(|(row, _)| *row).max().map_or(0, |last| last.saturating_add(1));
        self.rows.fit(rows);
        let height = usize::from(area.height);
        // Sets how far a page key goes.
        let _ = self.rows.window(height);
        self.area = area;
        self.hit.clear();
        if height == 0 {
            return;
        }
        let at = self.rows.at;
        let first = lines.iter().position(|(row, _)| *row == Some(at)).unwrap_or(0);
        let last = lines.iter().rposition(|(row, _)| *row == Some(at)).unwrap_or(first);
        // The heading over a row belongs with it. The blank line that sets
        // one group apart from the last does not.
        let after_last_row = lines
            .iter()
            .take(first)
            .rposition(|(row, _)| row.is_some())
            .map_or(0, |before| before.saturating_add(1));
        let lead = (after_last_row..first)
            .find(|line| lines.get(*line).is_some_and(|(_, text)| text.width() > 0))
            .unwrap_or(first);
        if last >= self.top.saturating_add(height) {
            self.top = last.saturating_add(1).saturating_sub(height);
        }
        if lead < self.top && last.saturating_sub(lead) < height {
            self.top = lead;
        }
        if first < self.top {
            self.top = first;
        }
        self.top = self.top.min(lines.len().saturating_sub(height));
        let mut shown = Vec::with_capacity(height);
        for (line, (row, text)) in lines.into_iter().skip(self.top).take(height).enumerate() {
            if let (Some(row), Ok(line)) = (row, u16::try_from(line)) {
                self.hit.push((area.y.saturating_add(line), row));
            }
            shown.push(text);
        }
        f.render_widget(Paragraph::new(shown), area);
    }

    /// A click: puts the cursor on the row under it. `Some(true)` when the
    /// cursor was there already, `None` when no row was hit.
    pub(super) fn click(&mut self, x: u16, y: u16) -> Option<bool> {
        if !self.area.contains((x, y).into()) {
            return None;
        }
        let row = self.hit.iter().find(|(line, _)| *line == y).map(|(_, row)| *row)?;
        let same = self.rows.at == row;
        self.rows.at = row;
        Some(same)
    }
}

/// The page's own heading: two lines at the top of `area`, a title in
/// capitals and a note after it. What is left of `area` comes back.
pub(super) fn head(f: &mut Frame<'_>, area: Rect, title: &str, note: &str) -> Rect {
    let (name, rest) = top(area, 2);
    let mut line = crate::ui::kit::draw::heading(&format!("  {title}"));
    if !note.is_empty() {
        line.spans.push(faint(format!("  {note}")));
    }
    f.render_widget(Paragraph::new(vec![Line::default(), line]), name);
    rest
}

/// Splits `area` into a list and a foot of at most `most` lines, leaving
/// the list `least` lines when there is room for them.
pub(super) fn with_foot(area: Rect, most: u16, least: u16) -> (Rect, Rect) {
    bottom(area, most.min(area.height.saturating_sub(least)))
}

/// A foot: a blank line, then `text` folded into what is left of `area`.
pub(super) fn foot(f: &mut Frame<'_>, area: Rect, text: &[String]) {
    let width = usize::from(area.width).saturating_sub(4);
    let mut lines = vec![Line::default()];
    lines.extend(
        text.iter()
            .flat_map(|part| fold(part, width))
            .take(usize::from(area.height.saturating_sub(1)))
            .map(|row| Line::from(vec![Span::raw("  "), muted(row)])),
    );
    f.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{KeyCode, KeyModifiers},
    };

    use super::*;

    fn lines() -> Vec<Lined> {
        let mut lines = Vec::new();
        for group in 0..4_usize {
            lines.push((None, Line::from(format!("GROUP {group}"))));
            for row in 0..3_usize {
                let at = group.saturating_mul(3).saturating_add(row);
                lines.push((Some(at), Line::from(format!("row {at}"))));
            }
            lines.push((None, Line::default()));
        }
        lines
    }

    fn drawn(listing: &mut Listing, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(20, height)).unwrap();
        terminal.draw(|f| listing.draw(f, f.area(), lines())).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..20).map(|x| buffer[(x, y)].symbol()).collect::<String>().trim().to_owned())
            .collect()
    }

    #[test]
    fn the_cursor_stays_in_sight_whatever_stands_between_the_rows() {
        let mut listing = Listing::default();
        assert_eq!(drawn(&mut listing, 6)[0], "GROUP 0");
        for at in 0..12 {
            listing.go(at);
            let text = drawn(&mut listing, 6);
            assert!(text.contains(&format!("row {at}")), "{at}: {text:?}");
        }
        // Going back up, the heading over the first row of a group comes with it.
        listing.go(3);
        let text = drawn(&mut listing, 6);
        assert_eq!(text[0], "GROUP 1", "{text:?}");
        // A page key goes by the height of the list.
        listing.key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
        assert_eq!(listing.at(), 8);
        // Nothing to draw in, nothing drawn.
        drawn(&mut listing, 0);
    }

    #[test]
    fn a_click_finds_the_row_and_not_the_heading() {
        let mut listing = Listing::default();
        drawn(&mut listing, 6);
        assert_eq!(listing.click(2, 0), None, "a heading is no row");
        assert_eq!(listing.click(2, 2), Some(false));
        assert_eq!(listing.at(), 1);
        assert_eq!(listing.click(2, 2), Some(true));
        assert_eq!(listing.click(2, 40), None);
    }
}
