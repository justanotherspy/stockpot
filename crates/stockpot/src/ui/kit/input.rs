//! One line of text being typed.

use ratatui::{
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthChar as _;

use crate::theme;

/// A line of text with a cursor in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Input {
    text: Vec<char>,
    at: usize,
    /// Whether dots are shown in place of the text.
    pub secret: bool,
}

impl Input {
    /// A field that starts with `value`, the cursor at its end.
    pub(crate) fn new(value: &str) -> Self {
        let text: Vec<char> = value.chars().filter(|c| !c.is_control()).collect();
        Self { at: text.len(), text, secret: false }
    }

    /// What has been typed.
    pub(crate) fn value(&self) -> String {
        self.text.iter().collect()
    }

    /// Whether nothing has been typed.
    pub(crate) const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Empties the field.
    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.at = 0;
    }

    /// Text pasted in at the cursor, as one line.
    pub(crate) fn paste(&mut self, text: &str) {
        for c in text.chars().map(|c| if c == '\n' || c == '\t' { ' ' } else { c }) {
            if !c.is_control() {
                self.text.insert(self.at.min(self.text.len()), c);
                self.at = self.at.saturating_add(1);
            }
        }
    }

    /// A key while typing. Whether it changed the text or moved the cursor;
    /// Enter, Esc and Tab are never taken.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let len = self.text.len();
        self.at = self.at.min(len);
        match key.code {
            KeyCode::Char('a') if ctrl => self.at = 0,
            KeyCode::Char('e') if ctrl => self.at = len,
            KeyCode::Char('u') if ctrl => {
                self.text.drain(..self.at);
                self.at = 0;
            }
            KeyCode::Char('k') if ctrl => self.text.truncate(self.at),
            KeyCode::Char('w') if ctrl => self.rub_word(),
            KeyCode::Backspace if alt || ctrl => self.rub_word(),
            KeyCode::Char(c) if !ctrl && !alt && !c.is_control() => {
                self.text.insert(self.at, c);
                self.at = self.at.saturating_add(1);
            }
            KeyCode::Backspace if self.at > 0 => {
                self.at = self.at.saturating_sub(1);
                self.text.remove(self.at);
            }
            KeyCode::Delete if self.at < len => {
                self.text.remove(self.at);
            }
            KeyCode::Left if self.at > 0 => self.at = self.at.saturating_sub(1),
            KeyCode::Right if self.at < len => self.at = self.at.saturating_add(1),
            KeyCode::Home => self.at = 0,
            KeyCode::End => self.at = len,
            _ => return false,
        }
        true
    }

    /// Takes out the word before the cursor.
    fn rub_word(&mut self) {
        let before = self.text.get(..self.at).unwrap_or_default();
        let word_end =
            before.iter().rposition(|c| !c.is_whitespace()).map_or(0, |at| at.saturating_add(1));
        let start = before
            .get(..word_end)
            .unwrap_or_default()
            .iter()
            .rposition(|c| c.is_whitespace())
            .map_or(0, |at| at.saturating_add(1));
        self.text.drain(start..self.at);
        self.at = start;
    }

    /// The field as it is drawn in `width` cells: the part around the cursor,
    /// and the cursor itself when `focus`.
    pub(crate) fn line(&self, width: usize, focus: bool) -> Line<'static> {
        let shown: Vec<char> =
            if self.secret { vec!['•'; self.text.len()] } else { self.text.clone() };
        let cells = |c: &char| c.width().unwrap_or(0);
        let room = width.saturating_sub(1).max(1);
        // The start moves right until the cursor fits.
        let mut start = 0;
        let mut used: usize = shown.get(..self.at).unwrap_or_default().iter().map(cells).sum();
        while used > room {
            used = used.saturating_sub(shown.get(start).map_or(0, cells));
            start = start.saturating_add(1);
        }
        let mut before = String::new();
        let mut under = ' ';
        let mut after = String::new();
        let mut used: usize = 0;
        for (at, c) in shown.iter().enumerate().skip(start) {
            used = used.saturating_add(cells(c));
            if used > width {
                break;
            }
            match at.cmp(&self.at) {
                std::cmp::Ordering::Less => before.push(*c),
                std::cmp::Ordering::Equal => under = *c,
                std::cmp::Ordering::Greater => after.push(*c),
            }
        }
        let text = Style::new().fg(theme::text());
        let cursor = if focus {
            Style::new().fg(theme::back()).bg(theme::accent()).add_modifier(Modifier::BOLD)
        } else {
            text
        };
        Line::from(vec![
            Span::styled(before, text),
            Span::styled(under.to_string(), cursor),
            Span::styled(after, text),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(input: &mut Input, code: KeyCode, modifiers: KeyModifiers) -> bool {
        input.key(KeyEvent::new(code, modifiers))
    }

    fn typed(text: &str) -> Input {
        let mut input = Input::default();
        for c in text.chars() {
            press(&mut input, KeyCode::Char(c), KeyModifiers::NONE);
        }
        input
    }

    fn drawn(input: &Input, width: usize) -> String {
        input.line(width, true).spans.iter().map(|span| span.content.as_ref()).collect()
    }

    #[test]
    fn typing_edits_at_the_cursor() {
        let mut input = typed("helo");
        press(&mut input, KeyCode::Left, KeyModifiers::NONE);
        press(&mut input, KeyCode::Char('l'), KeyModifiers::NONE);
        assert_eq!(input.value(), "hello");
        press(&mut input, KeyCode::Home, KeyModifiers::NONE);
        press(&mut input, KeyCode::Delete, KeyModifiers::NONE);
        press(&mut input, KeyCode::End, KeyModifiers::NONE);
        press(&mut input, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(input.value(), "ell");
        assert!(!press(&mut input, KeyCode::Enter, KeyModifiers::NONE));
        assert!(!press(&mut input, KeyCode::Esc, KeyModifiers::NONE));
        assert!(!press(&mut input, KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert_eq!(input.value(), "ell");
    }

    #[test]
    fn whole_words_and_lines_can_go() {
        let mut input = typed("one two  three ");
        press(&mut input, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(input.value(), "one two  ");
        press(&mut input, KeyCode::Backspace, KeyModifiers::ALT);
        assert_eq!(input.value(), "one ");
        press(&mut input, KeyCode::Char('u'), KeyModifiers::CONTROL);
        assert!(input.is_empty());
        let mut input = typed("keep cut");
        for _ in 0..4 {
            press(&mut input, KeyCode::Left, KeyModifiers::NONE);
        }
        press(&mut input, KeyCode::Char('k'), KeyModifiers::CONTROL);
        assert_eq!(input.value(), "keep");
    }

    #[test]
    fn a_paste_is_one_line_without_control_characters() {
        let mut input = typed("ab");
        press(&mut input, KeyCode::Left, KeyModifiers::NONE);
        input.paste("x\ny\x1b[2J");
        assert_eq!(input.value(), "ax y[2Jb");
        assert_eq!(Input::new("a\x07b").value(), "ab");
    }

    #[test]
    fn a_long_line_shows_the_part_with_the_cursor() {
        let input = typed("0123456789");
        assert_eq!(drawn(&input, 6), "56789 ");
        let mut input = typed("0123456789");
        press(&mut input, KeyCode::Home, KeyModifiers::NONE);
        assert_eq!(drawn(&input, 6), "012345");
    }

    #[test]
    fn a_secret_is_never_drawn() {
        let mut input = typed("hunter2");
        input.secret = true;
        assert_eq!(drawn(&input, 20), "••••••• ");
        assert_eq!(input.value(), "hunter2");
    }
}
