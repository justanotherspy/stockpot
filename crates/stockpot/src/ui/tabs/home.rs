//! The Home tab: what needs you, and the day at a glance.
//!
//! At the top, the things worth doing something about, worst first, each
//! leading to the tab that deals with it. Under that, the board: time, the
//! pull request, and everything else in a line each.

use std::time::Duration;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Alignment, Rect},
    text::Line,
    widgets::Paragraph,
};

use super::station::{self, Step};
use crate::{
    board,
    snapshot::Snapshot,
    ui::{
        art,
        kit::{
            draw::{Row, centred, faint, heading, mark, muted, spinner, toned, top},
            rows::Rows,
            task::Task,
        },
        view::{Act, Cx, Hint, Tone, View, hint},
    },
};

/// How long a look at the set-up stays good enough.
const FRESH: Duration = Duration::from_secs(30);

/// One thing worth doing something about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Need {
    /// How badly.
    pub tone: Tone,
    /// What it is.
    pub text: String,
    /// The tab that deals with it.
    pub tab: &'static str,
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// What the machine asks for, worst first.
pub fn needs(s: &Snapshot, looked: bool, steps: &[Step]) -> Vec<Need> {
    let mut found = Vec::new();
    let mut add = |tone, tab, text: String| found.push(Need { tone, text, tab });
    if looked {
        if s.ci.verdict == "failing" {
            let jobs = count(s.ci.failed.len().max(1), "CI job is failing", "CI jobs are failing");
            add(Tone::Bad, super::REPOS, jobs);
        }
        if s.drops.dead > 0 {
            let drops = count(s.drops.dead, "drop was not delivered", "drops were not delivered");
            add(Tone::Bad, super::DROPS, drops);
        }
    }
    for step in steps.iter().filter(|step| !step.ready) {
        match step.name {
            station::CLAUDE_CODE => {
                add(Tone::Warn, super::CLAUDE, "Claude Code is not connected yet".to_owned());
            }
            "GitHub" => add(Tone::Bad, super::STATION, "No GitHub token".to_owned()),
            "Short names" => {
                add(Tone::Plain, super::STATION, format!("Short names: {}", step.detail));
            }
            // The snapshot says these better, or nothing here can change them.
            _ => {}
        }
    }
    if looked {
        if !s.laptop.firmware.is_empty() {
            let waiting = s.laptop.firmware.len();
            let text = count(waiting, "firmware update waits", "firmware updates wait");
            add(Tone::Warn, super::HARDWARE, text);
        }
        if !s.laptop.backup.recent {
            let text = format!("No recent backup: {}", s.laptop.backup.brief);
            add(Tone::Warn, super::BACKUPS, text);
        }
        if !s.toolchain.due.is_empty() {
            let due = s.toolchain.due.len();
            let text = count(due, "module is due an update", "modules are due an update");
            add(Tone::Warn, super::SOFTWARE, text);
        }
        if s.pins.unpinned > 0 {
            let text = count(s.pins.unpinned, "action is not pinned", "actions are not pinned");
            add(Tone::Warn, super::REPOS, text);
        }
    }
    let rank = |tone: Tone| match tone {
        Tone::Bad => 0,
        Tone::Warn => 1,
        Tone::Plain | Tone::Good => 2,
    };
    found.sort_by_key(|need| rank(need.tone));
    found
}

/// The tab's first page.
pub fn page() -> Box<dyn View> {
    Box::new(Home::default())
}

/// The page itself.
#[derive(Default)]
struct Home {
    steps: Task<Vec<Step>>,
    rows: Rows,
    list: Rect,
}

impl Home {
    fn needs(&self, cx: &Cx<'_>) -> Vec<Need> {
        needs(cx.snapshot, cx.looked, self.steps.get().map_or(&[], Vec::as_slice))
    }

    fn go(&self, cx: &Cx<'_>) -> Act {
        self.needs(cx).get(self.rows.at).map_or(Act::None, |need| Act::Go(need.tab))
    }

    /// Whether everything that is looked at has been.
    fn known(&self, cx: &Cx<'_>) -> bool {
        cx.looked && self.steps.get().is_some()
    }
}

impl View for Home {
    fn title(&self) -> String {
        "Home".to_owned()
    }

    fn hints(&self, cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = Vec::new();
        if !self.needs(cx).is_empty() {
            hints.push(hint("↑↓", "move"));
            hints.push(hint("enter", "go there"));
        }
        hints.push(hint("r", "look again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let needs = self.needs(cx);
        self.rows.fit(needs.len());
        let since = if cx.motion { cx.clock } else { Duration::ZERO };

        // The name in big letters, when there is room to be generous.
        let tall = area.height >= 30 && area.width >= art::TITLE.0 + 4;
        let (banner, rest) = top(area, if tall { art::TITLE.1 + 3 } else { 1 });
        if tall {
            let place = centred(
                Rect::new(banner.x, banner.y + 1, banner.width, art::TITLE.1),
                art::TITLE.0,
                art::TITLE.1,
            );
            art::title(f.buffer_mut(), place, since);
            let under = Rect::new(banner.x, banner.y + art::TITLE.1 + 1, banner.width, 1);
            let line = Line::from(muted("the machine you work on, on one screen"));
            f.render_widget(Paragraph::new(line).alignment(Alignment::Center), under);
        }

        // What needs you: as many rows as there are, within reason.
        let wanted = u16::try_from(needs.len().clamp(1, 7)).unwrap_or(7);
        let (block, below) = top(rest, wanted + 2);
        let (name, list) = top(block, 1);
        let mut title = heading("  what needs you");
        if !self.known(cx) || cx.looking || self.steps.running() {
            title.spans.push(faint(format!("  {} looking", spinner(cx.clock))));
        } else if !needs.is_empty() {
            title.spans.push(faint(format!("  {}", needs.len())));
        }
        f.render_widget(Paragraph::new(title), name);
        self.list = Rect { height: list.height.min(wanted), ..list };
        let width = usize::from(list.width);
        if needs.is_empty() {
            let line = if self.known(cx) {
                Line::from(vec![
                    faint("  "),
                    toned("✓ ", Tone::Good),
                    muted("Nothing. Go and cook."),
                ])
            } else {
                Line::from(vec![faint("  "), muted("Looking at the machine")])
            };
            f.render_widget(Paragraph::new(line), self.list);
        } else {
            let window = self.rows.window(usize::from(self.list.height));
            let lines: Vec<Line<'static>> = window
                .filter_map(|at| needs.get(at).map(|need| (at, need)))
                .map(|(at, need)| {
                    Row {
                        mark: toned(mark(need.tone), need.tone),
                        name: &need.text,
                        detail: "",
                        right: faint(need.tab),
                        picked: at == self.rows.at,
                        name_width: 0,
                    }
                    .line(width)
                })
                .collect();
            f.render_widget(Paragraph::new(lines), self.list);
        }

        // The day at a glance.
        if below.height >= 14 && cx.looked {
            board::panels(f, below, cx.snapshot);
        } else if below.height >= art::HEIGHT && below.width >= art::WIDTH {
            let place = centred(below, art::WIDTH, art::HEIGHT);
            art::draw(f.buffer_mut(), place, 0, since);
        }
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        if self.rows.len() > 0 && self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.go(cx),
            KeyCode::Char('r') => {
                self.steps.start(station::look);
                Act::Refresh
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.steps.poll() { Act::Redraw } else { Act::None }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        self.steps.refresh(FRESH, station::look);
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, cx: &Cx<'_>) -> Act {
        if !self.list.contains((x, y).into()) {
            return Act::None;
        }
        let before = self.rows.at;
        if !self.rows.click(usize::from(y.saturating_sub(self.list.y))) {
            return Act::None;
        }
        if self.rows.at == before { self.go(cx) } else { Act::Redraw }
    }

    fn busy(&self) -> bool {
        self.steps.running()
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        let needs = self.needs(cx);
        let worst = needs.first()?.tone;
        (worst != Tone::Plain).then(|| (needs.len().to_string(), worst))
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::*;
    use crate::ui::tabs;

    fn step(name: &'static str, ready: bool) -> Step {
        Step {
            ready,
            broken: false,
            name,
            detail: "shuck do not run this yet".to_owned(),
            fix: None,
        }
    }

    fn busy() -> Snapshot {
        let mut s = Snapshot::default();
        s.ci.verdict = "failing".into();
        s.ci.failed = vec![Default::default()];
        s.laptop.backup.recent = true;
        s.toolchain.due = vec!["go".into(), "uv".into()];
        s
    }

    #[test]
    fn what_needs_you_is_listed_worst_first_and_leads_to_its_tab() {
        let steps = [
            step(station::CLAUDE_CODE, false),
            step("Short names", false),
            step("Mail count", false),
        ];
        let all: Vec<_> =
            needs(&busy(), true, &steps).into_iter().map(|n| (n.tone, n.text, n.tab)).collect();
        assert_eq!(
            all,
            [
                (Tone::Bad, "1 CI job is failing".to_owned(), "repos"),
                (Tone::Warn, "Claude Code is not connected yet".to_owned(), "claude"),
                (Tone::Warn, "2 modules are due an update".to_owned(), "software"),
                (Tone::Plain, "Short names: shuck do not run this yet".to_owned(), "station"),
            ]
        );
        let ids: Vec<_> = tabs::all().iter().map(|tab| tab.id).collect();
        let mut everything = busy();
        everything.drops.dead = 2;
        everything.laptop.backup.recent = false;
        everything.pins.unpinned = 1;
        everything.laptop.firmware = vec![Default::default()];
        let steps =
            [step(station::CLAUDE_CODE, false), step("GitHub", false), step("Short names", false)];
        let all = needs(&everything, true, &steps);
        assert_eq!(all.len(), 9);
        assert!(all.iter().all(|need| ids.contains(&need.tab)));
    }

    #[test]
    fn nothing_is_claimed_before_the_first_look() {
        // An empty snapshot says "no recent backup", which nobody knows yet.
        assert_eq!(needs(&Snapshot::default(), false, &[]), []);
        assert_eq!(needs(&Snapshot::default(), true, &[]).len(), 1);
        let ready = [step(station::CLAUDE_CODE, true), step("GitHub", true)];
        assert_eq!(needs(&busy(), false, &ready), []);
    }

    #[test]
    fn enter_goes_to_the_tab_of_the_need_under_the_cursor() {
        let snapshot = busy();
        let cx = tabs::test_cx(&snapshot);
        let mut home = Home::default();
        let press = |home: &mut Home, code| home.key(KeyEvent::new(code, KeyModifiers::NONE), &cx);
        let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
        terminal.draw(|f| home.draw(f, f.area(), &cx)).unwrap();
        assert_eq!(home.badge(&cx), Some(("2".to_owned(), Tone::Bad)));
        assert!(matches!(press(&mut home, KeyCode::Enter), Act::Go("repos")));
        assert!(matches!(press(&mut home, KeyCode::Down), Act::Redraw));
        assert!(matches!(press(&mut home, KeyCode::Enter), Act::Go("software")));
        assert!(matches!(press(&mut home, KeyCode::Char('x')), Act::Pass));
        // A click picks, a second one goes.
        let (x, y) = (home.list.x + 4, home.list.y);
        assert!(matches!(home.click(x, y, &cx), Act::Redraw));
        assert!(matches!(home.click(x, y, &cx), Act::Go("repos")));
    }

    #[test]
    fn the_page_draws_at_any_size() {
        let empty = Snapshot::default();
        let full = busy();
        for snapshot in [&empty, &full] {
            let mut cx = tabs::test_cx(snapshot);
            for looked in [false, true] {
                cx.looked = looked;
                for (width, height) in [(34, 6), (60, 14), (80, 24), (120, 40), (200, 60)] {
                    let mut home = Home::default();
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| home.draw(f, f.area(), &cx)).unwrap();
                    let text: String =
                        terminal.backend().buffer().content.iter().map(|c| c.symbol()).collect();
                    assert!(text.contains("WHAT NEEDS YOU"), "{width}x{height}");
                }
            }
        }
    }
}
