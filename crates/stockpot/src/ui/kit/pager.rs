//! Text to read: a log, a diff, a report. It scrolls, wraps and can be searched.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    draw::{bottom, key, muted},
    input::Input,
    text::wrap,
};
use crate::{theme, ui::view::Hint};

/// Lines of text with a place in them.
#[derive(Debug, Default)]
pub(crate) struct Pager {
    lines: Vec<Line<'static>>,
    /// The lines cut to the width they were last drawn at, and which line each row is of.
    rows: Vec<(usize, Line<'static>)>,
    width: usize,
    top: usize,
    height: usize,
    /// Whether the view stays at the end as text is added.
    pub follow: bool,
    find: Option<Input>,
    needle: String,
}

impl Pager {
    /// A pager over `lines`, at the top.
    pub(crate) fn new(lines: Vec<Line<'static>>) -> Self {
        Self { lines, ..Self::default() }
    }

    /// Replaces the text. The place is kept when it still exists.
    pub(crate) fn set(&mut self, lines: Vec<Line<'static>>) {
        self.lines = lines;
        self.width = 0;
    }

    /// Adds a line at the end.
    pub(crate) fn push(&mut self, line: Line<'static>) {
        self.lines.push(line);
        self.width = 0;
    }

    /// How many lines there are, before wrapping.
    pub(crate) const fn len(&self) -> usize {
        self.lines.len()
    }

    /// The text without its colours.
    pub(crate) fn text(&self) -> String {
        let mut text = String::new();
        for line in &self.lines {
            text.extend(line.spans.iter().map(|span| span.content.as_ref()));
            text.push('\n');
        }
        text
    }

    /// Whether the search field is open, so that letters are text.
    pub(crate) const fn typing(&self) -> bool {
        self.find.is_some()
    }

    /// Text pasted into the search field.
    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(find) = &mut self.find {
            find.paste(text);
        }
    }

    /// The keys it takes, for the bottom row.
    pub(crate) fn hints(&self) -> Vec<Hint> {
        use crate::ui::view::hint;
        if self.typing() {
            return vec![hint("enter", "find"), hint("esc", "cancel")];
        }
        let mut hints = vec![hint("↑↓", "scroll"), hint("/", "find")];
        if !self.needle.is_empty() {
            hints.push(hint("n N", "next, previous"));
        }
        hints
    }

    fn last_top(&self) -> usize {
        self.rows.len().saturating_sub(self.height.max(1))
    }

    /// The rows of each line at this width, made once per width.
    fn lay_out(&mut self, width: usize) {
        if self.width == width && width != 0 {
            return;
        }
        // The line at the top stays at the top.
        let line = self.rows.get(self.top).map(|(line, _)| *line);
        self.rows = self
            .lines
            .iter()
            .enumerate()
            .flat_map(|(at, line)| wrap(line, width).into_iter().map(move |row| (at, row)))
            .collect();
        self.width = width;
        if let Some(line) = line {
            self.top = self.rows.iter().position(|(at, _)| *at >= line).unwrap_or(0);
        }
    }

    /// The first row at or after `from` (or before it, going `back`) that
    /// holds the search text.
    fn seek(&self, from: usize, back: bool) -> Option<usize> {
        let needle = self.needle.to_lowercase();
        if needle.is_empty() {
            return None;
        }
        let holds = |(_, row): &(usize, Line<'static>)| {
            let text: String = row.spans.iter().map(|span| span.content.as_ref()).collect();
            text.to_lowercase().contains(&needle)
        };
        let count = self.rows.len();
        let order: Box<dyn Iterator<Item = usize>> = if back {
            Box::new((0..count).rev().cycle().skip(count.saturating_sub(from)).take(count))
        } else {
            Box::new((0..count).cycle().skip(from).take(count))
        };
        order.into_iter().find(|at| self.rows.get(*at).is_some_and(holds))
    }

    /// A key. Whether it was used.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        if let Some(find) = &mut self.find {
            match key.code {
                KeyCode::Esc => self.find = None,
                KeyCode::Enter => {
                    self.needle = find.value();
                    self.find = None;
                    if let Some(at) = self.seek(self.top, false) {
                        self.top = at.min(self.last_top());
                        self.follow = false;
                    }
                }
                _ => {
                    find.key(key);
                }
            }
            return true;
        }
        let page = self.height.max(2).saturating_sub(1);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let top = match key.code {
            KeyCode::Up | KeyCode::Char('k') if !ctrl => self.top.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') if !ctrl => self.top.saturating_add(1),
            KeyCode::PageUp | KeyCode::Char('b') if !ctrl => self.top.saturating_sub(page),
            KeyCode::PageDown | KeyCode::Char(' ' | 'f') if !ctrl => self.top.saturating_add(page),
            KeyCode::Char('u') if ctrl => self.top.saturating_sub(page / 2),
            KeyCode::Char('d') if ctrl => self.top.saturating_add(page / 2),
            KeyCode::Home | KeyCode::Char('g') if !ctrl => 0,
            KeyCode::End | KeyCode::Char('G') if !ctrl => usize::MAX,
            KeyCode::Char('/') if !ctrl => {
                self.find = Some(Input::default());
                return true;
            }
            KeyCode::Char('n') if !ctrl && !self.needle.is_empty() => {
                self.seek(self.top.saturating_add(1), false).unwrap_or(self.top)
            }
            KeyCode::Char('N') if !ctrl && !self.needle.is_empty() => {
                self.seek(self.top, true).unwrap_or(self.top)
            }
            _ => return false,
        };
        self.top = top.min(self.last_top());
        self.follow = self.top == self.last_top();
        true
    }

    /// The wheel scrolls three rows.
    pub(crate) fn wheel(&mut self, down: bool) {
        self.top = if down {
            self.top.saturating_add(3).min(self.last_top())
        } else {
            self.top.saturating_sub(3)
        };
        self.follow = self.top == self.last_top();
    }

    /// Draws the part in sight, a mark where there is more, and the search field.
    pub(crate) fn draw(&mut self, f: &mut Frame<'_>, area: Rect) {
        let (area, field) = if self.find.is_some() { bottom(area, 1) } else { (area, Rect::ZERO) };
        self.height = usize::from(area.height);
        self.lay_out(usize::from(area.width).max(1));
        if self.follow {
            self.top = self.last_top();
        }
        self.top = self.top.min(self.last_top());
        let needle = self.needle.to_lowercase();
        let shown: Vec<Line<'static>> = self
            .rows
            .iter()
            .skip(self.top)
            .take(self.height)
            .map(|(_, row)| if needle.is_empty() { row.clone() } else { lit(row, &needle) })
            .collect();
        f.render_widget(Paragraph::new(shown), area);
        let more = self.rows.len().saturating_sub(self.top.saturating_add(self.height));
        if more > 0 && area.width > 12 && area.height > 0 {
            let note = format!(" ↓ {more} more ");
            let width = u16::try_from(note.chars().count()).unwrap_or(0).min(area.width);
            let place = Rect {
                x: area.x.saturating_add(area.width).saturating_sub(width),
                y: area.y.saturating_add(area.height).saturating_sub(1),
                width,
                height: 1,
            };
            let style = Style::new().fg(theme::back()).bg(theme::muted());
            f.render_widget(Paragraph::new(Span::styled(note, style)), place);
        }
        if let Some(find) = &self.find {
            let mut line = vec![key("/"), Span::raw(" ")];
            line.extend(find.line(usize::from(field.width).saturating_sub(2), true).spans);
            f.render_widget(Paragraph::new(Line::from(line)), field);
        } else if self.rows.is_empty() && area.height > 0 {
            f.render_widget(Paragraph::new(Line::from(muted("nothing to show"))), area);
        }
    }
}

/// `row` with the rows that hold `needle` marked.
fn lit(row: &Line<'static>, needle: &str) -> Line<'static> {
    let text: String = row.spans.iter().map(|span| span.content.as_ref()).collect();
    if text.to_lowercase().contains(needle) {
        row.clone().style(Style::new().bg(theme::picked()).add_modifier(Modifier::BOLD))
    } else {
        row.clone()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    fn pager(lines: usize) -> Pager {
        Pager::new((0..lines).map(|at| Line::from(format!("line {at}"))).collect())
    }

    fn drawn(pager: &mut Pager, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| pager.draw(f, f.area())).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_owned())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn press(pager: &mut Pager, code: KeyCode) -> bool {
        pager.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn it_scrolls_and_stops_at_both_ends() {
        let mut pager = pager(10);
        assert_eq!(drawn(&mut pager, 20, 3), ["line 0", "line 1", "line 2     ↓ 7 more"]);
        press(&mut pager, KeyCode::Up);
        press(&mut pager, KeyCode::Down);
        assert_eq!(drawn(&mut pager, 20, 3)[0], "line 1");
        press(&mut pager, KeyCode::Char('G'));
        assert_eq!(drawn(&mut pager, 20, 3), ["line 7", "line 8", "line 9"]);
        press(&mut pager, KeyCode::PageDown);
        assert_eq!(drawn(&mut pager, 20, 3)[2], "line 9");
        press(&mut pager, KeyCode::Char('g'));
        assert_eq!(drawn(&mut pager, 20, 3)[0], "line 0");
        assert!(!press(&mut pager, KeyCode::Char('x')));
    }

    #[test]
    fn it_follows_the_end_until_someone_scrolls_up() {
        let mut pager = pager(5);
        pager.follow = true;
        assert_eq!(drawn(&mut pager, 20, 2), ["line 3", "line 4"]);
        pager.push(Line::from("line 5"));
        assert_eq!(drawn(&mut pager, 20, 2), ["line 4", "line 5"]);
        press(&mut pager, KeyCode::Up);
        pager.push(Line::from("line 6"));
        assert_eq!(drawn(&mut pager, 20, 2)[0], "line 3");
        assert_eq!(pager.len(), 7);
    }

    #[test]
    fn a_narrower_screen_keeps_the_place() {
        let mut pager = Pager::new(vec![
            Line::from("aaaa bbbb cccc dddd"),
            Line::from("second"),
            Line::from("third"),
        ]);
        drawn(&mut pager, 40, 2);
        press(&mut pager, KeyCode::Down);
        assert_eq!(drawn(&mut pager, 40, 2)[0], "second");
        assert_eq!(drawn(&mut pager, 10, 2)[0], "second");
        assert_eq!(pager.text(), "aaaa bbbb cccc dddd\nsecond\nthird\n");
    }

    #[test]
    fn a_search_jumps_to_what_was_typed_and_on_to_the_next() {
        let mut pager = pager(30);
        drawn(&mut pager, 20, 4);
        assert!(press(&mut pager, KeyCode::Char('/')));
        assert!(pager.typing());
        pager.paste("LINE 2");
        assert_eq!(drawn(&mut pager, 20, 4)[3], "/ LINE 2");
        press(&mut pager, KeyCode::Enter);
        assert!(!pager.typing());
        assert_eq!(drawn(&mut pager, 20, 4)[0], "line 2");
        press(&mut pager, KeyCode::Char('n'));
        assert_eq!(drawn(&mut pager, 20, 4)[0], "line 20");
        press(&mut pager, KeyCode::Char('N'));
        assert_eq!(drawn(&mut pager, 20, 4)[0], "line 2");
        press(&mut pager, KeyCode::Char('N'));
        assert_eq!(drawn(&mut pager, 20, 4)[3], "line 29");
        // Esc leaves the field and keeps the last search.
        press(&mut pager, KeyCode::Char('/'));
        press(&mut pager, KeyCode::Esc);
        assert!(!pager.typing());
    }

    #[test]
    fn an_empty_pager_says_so() {
        let mut pager = Pager::default();
        assert_eq!(drawn(&mut pager, 20, 2)[0], "nothing to show");
        assert!(press(&mut pager, KeyCode::Down));
    }
}
