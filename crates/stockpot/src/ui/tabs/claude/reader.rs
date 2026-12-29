//! A page of text to read: what a row means, or what a skill says.

use ratatui::{Frame, crossterm::event::KeyEvent, layout::Rect, text::Line};

use crate::ui::{
    kit::{
        draw::{inset, muted, plain as text, strong},
        pager::Pager,
        text::{fold, plain},
    },
    view::{Act, Cx, Hint, View},
};

/// The most of a file that is read into a page.
const MOST: u64 = 512 * 1024;

/// The width sentences are folded to before the page has been drawn.
const WIDE: usize = 100;

/// Text under a title, to scroll and search.
pub(super) struct Reader {
    title: String,
    pager: Pager,
    /// Sentences that are folded at words to the width they are drawn in.
    /// Empty for text that keeps its own lines, such as a file.
    sentences: Vec<String>,
    /// The width the sentences were last folded to.
    folded: usize,
}

impl Reader {
    /// A page of these lines. `lines` are drawn as they are: pass what came
    /// from outside through [`plain`] first.
    pub(super) fn new(title: impl Into<String>, lines: Vec<Line<'static>>) -> Self {
        Self { title: title.into(), pager: Pager::new(lines), sentences: Vec::new(), folded: 0 }
    }

    /// A page of sentences: a heading in bold where a line ends in a colon,
    /// the rest folded at words to the width of the page. A line that
    /// starts with spaces keeps them on every row it is folded into.
    pub(super) fn of(title: impl Into<String>, lines: &[String]) -> Self {
        let mut page = Self::new(title, Vec::new());
        page.sentences = lines.to_vec();
        page.fold_to(WIDE);
        page
    }

    /// Lays the sentences out again for a page `width` cells wide.
    fn fold_to(&mut self, width: usize) {
        if self.sentences.is_empty() || self.folded == width {
            return;
        }
        self.folded = width;
        let mut lines = Vec::new();
        for sentence in &self.sentences {
            if sentence.trim().is_empty() {
                lines.push(Line::default());
                continue;
            }
            let lead: String = sentence.chars().take_while(|c| *c == ' ').collect();
            let heading = sentence.ends_with(':') && lead.is_empty();
            let room = width.saturating_sub(lead.chars().count()).max(8);
            for row in fold(sentence, room) {
                let row = format!("{lead}{row}");
                lines.push(Line::from(if heading { strong(row) } else { text(row) }));
            }
        }
        self.pager.set(lines);
    }

    /// The text of a file, as data: every line through [`plain`], so that
    /// nothing in it moves the cursor or changes a colour.
    ///
    /// # Errors
    ///
    /// A sentence when the file cannot be read as text.
    pub(super) fn file(title: impl Into<String>, path: &std::path::Path) -> Result<Self, String> {
        use std::io::Read as _;
        let file = std::fs::File::open(path).map_err(|e| format!("cannot be opened: {e}"))?;
        if !file.metadata().is_ok_and(|about| about.is_file()) {
            return Err("is not a file".to_owned());
        }
        let mut bytes = Vec::new();
        file.take(MOST).read_to_end(&mut bytes).map_err(|e| format!("cannot be read: {e}"))?;
        let cut = u64::try_from(bytes.len()).unwrap_or(u64::MAX) >= MOST;
        let whole = String::from_utf8_lossy(&bytes);
        let mut lines: Vec<Line<'static>> =
            whole.lines().map(|line| Line::from(text(plain(line)))).collect();
        if cut {
            lines.push(Line::from(muted("(the rest of the file is left out)")));
        }
        Ok(Self::new(title, lines))
    }

    /// What the page says, without its colours.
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
        let area = if area.width > 8 && area.height > 4 { inset(area, 1) } else { area };
        self.fold_to(usize::from(area.width).min(WIDE));
        self.pager.draw(f, area);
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
    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{KeyCode, KeyModifiers},
    };

    use super::*;
    use crate::{snapshot::Snapshot, ui::tabs};

    #[test]
    fn a_file_is_read_as_data_and_what_is_not_one_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("SKILL.md");
        std::fs::write(&file, "# Whisk\n\u{1b}[2J\u{1b}[31mred\u{1b}[0m \u{7}bell\n").unwrap();
        let page = Reader::file("whisk", &file).unwrap();
        assert_eq!(page.title(), "whisk");
        let text = page.text();
        assert!(text.starts_with("# Whisk\n"), "{text:?}");
        assert!(!text.contains('\u{1b}') && !text.contains('\u{7}'), "{text:?}");
        assert!(text.contains("red") && text.contains("bell"), "{text:?}");
        assert!(Reader::file("x", tmp.path()).is_err(), "a folder is not text");
        assert!(Reader::file("x", &tmp.path().join("gone.md")).is_err());
    }

    #[test]
    fn sentences_are_folded_at_words_to_the_width_they_are_drawn_in() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let lines = vec![
            "What it is:".to_owned(),
            "The stockpot plugin counts the time of every session and makes the kitchen warm."
                .to_owned(),
            String::new(),
            "  run stockpot setup --apply and then restart Claude Code to see it".to_owned(),
        ];
        let mut page = Reader::of("Time", &lines);
        for width in [30_u16, 44, 80] {
            let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
            terminal.draw(|f| page.draw(f, f.area(), &cx)).unwrap();
            let text = page.text();
            let words: Vec<&str> = text.split_whitespace().collect();
            let want: Vec<&str> = lines.iter().flat_map(|line| line.split_whitespace()).collect();
            assert_eq!(words, want, "no word is cut in two at {width}");
            let room = usize::from(width) - 2;
            assert!(text.lines().all(|row| row.chars().count() <= room), "{width}: {text}");
            assert!(text.lines().any(|row| row.starts_with("  ")), "the indent stays: {text}");
        }
        assert!(page.text().starts_with("What it is:\n"));
    }

    #[test]
    fn it_scrolls_and_leaves_the_rest_of_the_keys_to_the_screen() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let lines: Vec<String> = (0..60).map(|at| format!("line {at}")).collect();
        let mut page = Reader::of("Long", &lines);
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), &cx)).unwrap();
        let press =
            |page: &mut Reader, code| page.key(KeyEvent::new(code, KeyModifiers::NONE), &cx);
        assert!(matches!(press(&mut page, KeyCode::Down), Act::Redraw));
        assert!(matches!(press(&mut page, KeyCode::Esc), Act::Pass));
        assert!(matches!(press(&mut page, KeyCode::Char('q')), Act::Pass));
        assert!(!page.typing());
        press(&mut page, KeyCode::Char('/'));
        assert!(page.typing(), "the search field takes letters");
        for (width, height) in [(6, 3), (34, 6), (120, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| page.draw(f, f.area(), &cx)).unwrap();
        }
    }
}
