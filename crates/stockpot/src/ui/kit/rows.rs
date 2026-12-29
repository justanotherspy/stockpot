//! Where the cursor is in a list, and which part of the list is in sight.

use std::ops::Range;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// A cursor over `len` rows, with the window that keeps it in sight.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Rows {
    /// The row the cursor is on.
    pub at: usize,
    top: usize,
    len: usize,
    page: usize,
}

impl Rows {
    /// How many rows there are now. The cursor stays on its row when it can.
    pub(crate) fn fit(&mut self, len: usize) {
        self.len = len;
        self.at = self.at.min(len.saturating_sub(1));
    }

    /// How many rows there are.
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    /// Up, down, top, bottom, a page either way. Whether the key was one of those.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        let page = self.page.max(2).saturating_sub(1);
        let last = self.len.saturating_sub(1);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        self.at = match key.code {
            KeyCode::Up | KeyCode::Char('k') if !ctrl => self.at.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') if !ctrl => self.at.saturating_add(1),
            KeyCode::Home | KeyCode::Char('g') if !ctrl => 0,
            KeyCode::End | KeyCode::Char('G') if !ctrl => last,
            KeyCode::PageUp => self.at.saturating_sub(page),
            KeyCode::PageDown => self.at.saturating_add(page),
            KeyCode::Char('u') if ctrl => self.at.saturating_sub(page / 2),
            KeyCode::Char('d') if ctrl => self.at.saturating_add(page / 2),
            _ => return false,
        }
        .min(last);
        true
    }

    /// The wheel moves the cursor three rows.
    pub(crate) fn wheel(&mut self, down: bool) {
        let last = self.len.saturating_sub(1);
        self.at =
            if down { self.at.saturating_add(3).min(last) } else { self.at.saturating_sub(3) };
    }

    /// The rows to draw in `height` lines, moved so that the cursor is among them.
    pub(crate) fn window(&mut self, height: usize) -> Range<usize> {
        self.page = height;
        if height == 0 {
            return 0..0;
        }
        if self.at < self.top {
            self.top = self.at;
        }
        if self.at >= self.top.saturating_add(height) {
            self.top = self.at.saturating_add(1).saturating_sub(height);
        }
        self.top = self.top.min(self.len.saturating_sub(height));
        self.top..self.top.saturating_add(height).min(self.len)
    }

    /// Puts the cursor on the row drawn `line` lines below the first in sight.
    /// Whether there is such a row.
    pub(crate) const fn click(&mut self, line: usize) -> bool {
        let row = self.top.saturating_add(line);
        if row < self.len {
            self.at = row;
        }
        row < self.len
    }

    /// `3/12`, for a corner.
    pub(crate) fn place(&self) -> String {
        if self.len == 0 {
            String::new()
        } else {
            format!("{}/{}", self.at.saturating_add(1), self.len)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(rows: &mut Rows, code: KeyCode) -> bool {
        rows.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn the_cursor_stays_inside_the_list() {
        let mut rows = Rows::default();
        rows.fit(3);
        assert!(press(&mut rows, KeyCode::Up));
        assert_eq!(rows.at, 0);
        for _ in 0..5 {
            press(&mut rows, KeyCode::Char('j'));
        }
        assert_eq!(rows.at, 2);
        assert!(press(&mut rows, KeyCode::Char('g')));
        assert_eq!(rows.at, 0);
        assert!(press(&mut rows, KeyCode::Char('G')));
        assert_eq!(rows.at, 2);
        assert!(!press(&mut rows, KeyCode::Char('x')));
        rows.fit(1);
        assert_eq!(rows.at, 0);
        rows.fit(0);
        assert!(press(&mut rows, KeyCode::Down));
        assert_eq!((rows.at, rows.place()), (0, String::new()));
    }

    #[test]
    fn the_window_follows_the_cursor() {
        let mut rows = Rows::default();
        rows.fit(20);
        assert_eq!(rows.window(5), 0..5);
        rows.at = 7;
        assert_eq!(rows.window(5), 3..8);
        rows.at = 4;
        assert_eq!(rows.window(5), 3..8);
        rows.at = 1;
        assert_eq!(rows.window(5), 1..6);
        press(&mut rows, KeyCode::PageDown);
        assert_eq!(rows.at, 5);
        rows.at = 19;
        assert_eq!(rows.window(5), 15..20);
        // A list that got shorter is not scrolled past its end.
        rows.fit(4);
        assert_eq!(rows.window(5), 0..4);
        assert_eq!(rows.window(0), 0..0);
    }

    #[test]
    fn a_click_lands_on_the_row_under_it() {
        let mut rows = Rows::default();
        rows.fit(20);
        rows.at = 10;
        rows.window(5);
        assert!(rows.click(2));
        assert_eq!(rows.at, 8);
        rows.fit(3);
        rows.window(5);
        assert!(!rows.click(4));
        assert_eq!(rows.place(), "3/3");
    }
}
