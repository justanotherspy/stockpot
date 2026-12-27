//! The commands of one tab, as a list to pick from. Every tab ends with one
//! of these, so that whatever a tab does not draw for itself is still one
//! key away, with its options and its dry run.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::Line,
    widgets::Paragraph,
};

use crate::ui::{
    art,
    catalog::{ENTRIES, Entry},
    command::CommandPage,
    kit::{
        draw::{Row, accent, faint, heading, muted, top},
        rows::Rows,
        text::fold,
    },
    view::{Act, Cx, Hint, Tone, View, hint},
};

/// What a tab's mark is worked out from.
pub type Badge = fn(&Cx<'_>) -> Option<(String, Tone)>;

/// The list of a tab's commands.
pub struct Menu {
    title: &'static str,
    about: &'static str,
    scene: usize,
    entries: Vec<&'static Entry>,
    rows: Rows,
    list: Rect,
    badge: Option<Badge>,
}

impl Menu {
    /// The commands the catalogue files under `tab`, under a few words
    /// `about` the tab and the picture numbered `scene`.
    pub fn new(tab: &'static str, about: &'static str, scene: usize) -> Self {
        let entries: Vec<_> = ENTRIES.iter().filter(|entry| entry.tab == tab).collect();
        let mut rows = Rows::default();
        rows.fit(entries.len());
        Self { title: "Commands", about, scene, entries, rows, list: Rect::ZERO, badge: None }
    }

    /// With a mark for the tab, for as long as the tab has no page that
    /// knows better.
    pub const fn with_badge(mut self, badge: Badge) -> Self {
        self.badge = Some(badge);
        self
    }

    fn open(&self) -> Act {
        self.entries
            .get(self.rows.at)
            .map_or(Act::None, |entry| Act::Push(Box::new(CommandPage::new(entry))))
    }
}

impl View for Menu {
    fn title(&self) -> String {
        self.title.to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        vec![hint("↑↓", "move"), hint("enter", "open")]
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let roomy = area.height >= art::HEIGHT + 8 && area.width >= art::WIDTH + 44;
        let (head, rest) = top(area, if roomy { art::HEIGHT + 1 } else { 3 });
        let words = usize::from(head.width).saturating_sub(if roomy {
            usize::from(art::WIDTH) + 6
        } else {
            4
        });
        let mut lines = vec![Line::default()];
        lines.extend(
            fold(self.about, words.min(72))
                .into_iter()
                .map(|line| Line::from(vec![faint("  "), muted(line)])),
        );
        f.render_widget(Paragraph::new(lines), head);
        if roomy {
            let place = Rect::new(
                head.right().saturating_sub(art::WIDTH + 2),
                head.y,
                art::WIDTH,
                art::HEIGHT,
            );
            let since = if cx.motion { cx.clock } else { std::time::Duration::ZERO };
            art::draw(f.buffer_mut(), place, self.scene, since);
        }

        let (name, list) = top(rest, 2);
        let mut title = heading("  commands");
        title.spans.push(faint(format!("  {}", self.rows.place())));
        f.render_widget(Paragraph::new(vec![title]), name);
        self.list = list;
        let width = usize::from(list.width);
        let longest = self.entries.iter().map(|entry| entry.name.chars().count()).max();
        let window = self.rows.window(usize::from(list.height));
        let lines: Vec<Line<'static>> = window
            .filter_map(|at| self.entries.get(at).map(|entry| (at, entry)))
            .map(|(at, entry)| {
                let picked = at == self.rows.at;
                let spelled = if width >= 84 {
                    format!("stockpot {}", entry.words.join(" "))
                } else {
                    String::new()
                };
                Row {
                    mark: if picked { accent("›") } else { faint("·") },
                    name: entry.name,
                    detail: entry.about,
                    right: faint(spelled),
                    picked,
                    name_width: longest.unwrap_or(0),
                }
                .line(width)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.open(),
            _ => Act::Pass,
        }
    }

    fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if !self.list.contains((x, y).into()) {
            return Act::None;
        }
        let before = self.rows.at;
        if !self.rows.click(usize::from(y.saturating_sub(self.list.y))) {
            return Act::None;
        }
        // A click picks a row; a click on the picked row opens it.
        if self.rows.at == before { self.open() } else { Act::Redraw }
    }

    fn busy(&self) -> bool {
        false
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        self.badge.and_then(|badge| badge(cx))
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::*;
    use crate::{snapshot::Snapshot, ui::tabs};

    fn press(menu: &mut Menu, code: KeyCode, cx: &Cx<'_>) -> Act {
        menu.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn every_command_of_the_catalogue_is_on_some_tabs_list() {
        let ids: Vec<_> = tabs::all().iter().map(|tab| tab.id).collect();
        for entry in ENTRIES {
            assert!(ids.contains(&entry.tab), "{} is filed under {}", entry.name, entry.tab);
        }
        let listed: usize = ids.iter().map(|id| Menu::new(id, "", 0).entries.len()).sum();
        assert_eq!(listed, ENTRIES.len());
    }

    #[test]
    fn enter_opens_the_command_under_the_cursor() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut menu = Menu::new("software", "what is installed", 1);
        assert!(menu.entries.len() > 1);
        assert!(matches!(press(&mut menu, KeyCode::Down, &cx), Act::Redraw));
        let Act::Push(page) = press(&mut menu, KeyCode::Enter, &cx) else {
            panic!("enter opens the command");
        };
        assert_eq!(page.title(), menu.entries[1].name);
        assert!(matches!(press(&mut menu, KeyCode::Char('x'), &cx), Act::Pass));
    }

    #[test]
    fn the_list_draws_at_any_size_and_a_second_click_opens() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        for (width, height) in [(34, 8), (60, 14), (100, 30), (160, 50)] {
            let mut menu = Menu::new("repos", "pull requests, CI, pins and alerts", 2);
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| menu.draw(f, f.area(), &cx)).unwrap();
            let text: String =
                terminal.backend().buffer().content.iter().map(|cell| cell.symbol()).collect();
            assert!(text.contains("COMMANDS"), "{width}x{height}");
            let row = menu.list.y + 1;
            if menu.list.height > 1 {
                assert!(matches!(menu.click(menu.list.x + 3, row, &cx), Act::Redraw));
                assert_eq!(menu.rows.at, 1);
                assert!(matches!(menu.click(menu.list.x + 3, row, &cx), Act::Push(_)));
            }
            assert!(matches!(menu.click(0, 0, &cx), Act::None));
        }
    }
}
