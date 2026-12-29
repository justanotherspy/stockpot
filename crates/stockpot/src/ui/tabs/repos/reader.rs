//! A page of text to read: a pull request's description, why a check
//! failed, a review in full. The text comes from GitHub, so every line of
//! it is made plain before it is drawn.

use ratatui::{Frame, crossterm::event::KeyEvent, layout::Rect, text::Line};

use crate::ui::{
    kit::{
        draw::{inset, muted, plain as ink, strong},
        pager::Pager,
        text::plain,
    },
    view::{Act, Cx, Hint, View},
};

/// What kind of line this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// A heading of ours.
    Head,
    /// Text from outside.
    Text,
    /// A note of ours about the text.
    Note,
}

/// Text from outside as lines for a reader: one for each line of it,
/// control characters gone, tabs as spaces.
pub(super) fn text_lines(text: &str) -> Vec<(Kind, String)> {
    text.lines().map(|line| (Kind::Text, plain(&line.replace('\t', "    ")))).collect()
}

/// A log's text without the colour codes a runner wrote into it: `ESC [`,
/// its parameters and its last byte go as one. Whatever is left is still
/// text from outside, and goes through `plain` like any other.
pub(super) fn uncoloured(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' || chars.peek() != Some(&'[') {
            out.push(c);
            continue;
        }
        chars.next();
        loop {
            match chars.peek() {
                Some(next) if ('\u{20}'..='\u{3f}').contains(next) => {
                    chars.next();
                }
                Some(next) if ('\u{40}'..='\u{7e}').contains(next) => {
                    chars.next();
                    break;
                }
                _ => break,
            }
        }
    }
    out
}

/// A page that shows `lines` and scrolls.
pub(super) struct Reader {
    title: String,
    pager: Pager,
}

impl Reader {
    /// A reader called `title` over `lines`.
    pub(super) fn new(title: impl Into<String>, lines: Vec<(Kind, String)>) -> Self {
        let lines = lines
            .into_iter()
            .map(|(kind, text)| match kind {
                Kind::Head => Line::from(strong(text)),
                Kind::Text => Line::from(ink(text)),
                Kind::Note => Line::from(muted(text)),
            })
            .collect();
        Self { title: title.into(), pager: Pager::new(lines) }
    }

    /// The text, for a test to read.
    #[cfg(test)]
    pub(super) fn text(&self) -> String {
        self.pager.text()
    }
}

impl View for Reader {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        self.pager.hints()
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, _cx: &Cx<'_>) {
        self.pager.draw(f, inset(area, 2));
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if self.pager.key(key) { Act::Redraw } else { Act::Pass }
    }

    fn typing(&self) -> bool {
        self.pager.typing()
    }

    fn paste(&mut self, text: &str) {
        self.pager.paste(text);
    }

    fn wheel(&mut self, down: bool) {
        self.pager.wheel(down);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_outside_is_made_plain_line_by_line() {
        let lines = text_lines("one\n\ttwo \u{1b}[31mred\u{7}\n\nfour");
        let said: Vec<&str> = lines.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(said, ["one", "    two [31mred", "", "four"]);
        let reader = Reader::new("Description", lines);
        assert_eq!(reader.title(), "Description");
        assert!(reader.text().contains("two [31mred"));
        assert!(!reader.text().contains('\u{1b}'));
    }

    #[test]
    fn a_runners_colour_codes_go_whole_and_nothing_else_does() {
        assert_eq!(uncoloured("\u{1b}[36;1mnpm ci\u{1b}[0m"), "npm ci");
        assert_eq!(uncoloured("a\u{1b}[2Kb\u{1b}[?25lc"), "abc");
        // Text in brackets is text, and a lone escape is left for `plain`.
        assert_eq!(uncoloured("see [1] and [m]"), "see [1] and [m]");
        assert_eq!(uncoloured("x\u{1b}]0;title\u{7}y"), "x\u{1b}]0;title\u{7}y");
        assert_eq!(plain(&uncoloured("x\u{1b}]0;title\u{7}y")), "x]0;titley");
        // A sequence that the text ends inside takes nothing after it.
        assert_eq!(uncoloured("end\u{1b}[3"), "end");
        assert_eq!(uncoloured("tab\u{1b}[\there"), "tab\there");
    }
}
