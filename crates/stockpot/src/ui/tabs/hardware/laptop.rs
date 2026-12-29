//! The This laptop page: what the machine is. Model, firmware and BIOS
//! version, battery, disks, memory and kernel, as `/sys`, `/proc` and `df`
//! give them. A fact that cannot be read is not on the page. Nothing here
//! changes anything.

use std::{sync::Arc, time::Duration};

use freezer::{Fact, Mark};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::source::Machine;
use crate::ui::{
    kit::{
        draw::{self, bar, empty, faint, heading, muted, toned, waiting},
        rows::Rows,
        task::Task,
        text::{cells, clip, pad, plain},
    },
    view::{Act, Cx, Hint, Tone, View, hint},
};

/// How long what was read stays good enough: a battery moves.
const FRESH: Duration = Duration::from_secs(30);

/// The widest a name's column gets.
const NAMES: usize = 20;

/// How many cells a bar takes, and the narrowest page that has room for one.
const BAR: usize = 16;
const BAR_FROM: usize = 72;

/// The page.
pub(super) struct Facts {
    source: Arc<dyn Machine>,
    found: Task<Vec<Fact>>,
    /// The first line shown, when there are more than fit.
    scroll: Rows,
    /// How many lines fitted the last time it was drawn.
    room: usize,
}

impl Facts {
    /// The page over `source`. Nothing is read until it is shown.
    pub(super) fn new(source: Arc<dyn Machine>) -> Self {
        Self { source, found: Task::default(), scroll: Rows::default(), room: 0 }
    }

    /// Reads it all again, off the screen's thread.
    fn look(&mut self) {
        let source = Arc::clone(&self.source);
        self.found.start(move || source.facts());
    }

    /// Keeps the first line where there is still something under it to show.
    fn settle(&mut self, lines: usize) {
        self.scroll.fit(lines);
        self.scroll.at = self.scroll.at.min(lines.saturating_sub(self.room.max(1)));
    }
}

/// How a fact reads at a glance.
const fn tone(mark: Mark) -> Tone {
    match mark {
        Mark::Plain => Tone::Plain,
        Mark::Good => Tone::Good,
        Mark::Warn => Tone::Warn,
        Mark::Bad => Tone::Bad,
    }
}

/// One fact: a mark when it has something to say, its name, its value, and
/// a bar at the right edge where a share says it well.
fn told(fact: &Fact, names: usize, width: usize) -> Line<'static> {
    let tone = tone(fact.mark);
    let mark = if tone == Tone::Plain { Span::raw(" ") } else { toned(draw::mark(tone), tone) };
    let percent = fact.percent.filter(|_| width >= BAR_FROM);
    // The bar, a space, "100%" and a margin.
    let right = if percent.is_some() { BAR + 7 } else { 1 };
    let room = width.saturating_sub(names.saturating_add(6).saturating_add(right));
    let value = clip(&plain(&fact.value), room);
    let gap = room.saturating_sub(cells(&value));
    let value = if tone == Tone::Plain { draw::plain(value) } else { toned(value, tone) };
    let mut line = vec![
        faint("  "),
        mark,
        Span::raw(" "),
        muted(pad(&clip(&plain(&fact.name), names), names)),
        Span::raw("  "),
        value,
    ];
    if let Some(percent) = percent {
        line.push(Span::raw(" ".repeat(gap.saturating_add(1))));
        line.extend(bar(BAR, f64::from(percent) / 100.0, draw::tone(tone)));
        line.push(faint(format!(" {percent:>3}%")));
    }
    Line::from(line)
}

/// Every line of the page: a heading over the facts of each part.
fn lines(facts: &[Fact], width: usize) -> Vec<Line<'static>> {
    let names = facts.iter().map(|fact| cells(&plain(&fact.name))).max().unwrap_or(0).min(NAMES);
    let mut out = Vec::new();
    let mut part = None;
    for fact in facts {
        if part != Some(&fact.part) {
            part = Some(&fact.part);
            out.push(Line::default());
            out.push(heading(&format!("  {}", plain(&fact.part))));
        }
        out.push(told(fact, names, width));
    }
    out
}

impl View for Facts {
    fn title(&self) -> String {
        "This machine".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = Vec::new();
        if self.scroll.len() > self.room {
            hints.push(hint("↑↓", "scroll"));
        }
        hints.push(hint("r", "read again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let Some(facts) = self.found.get() else {
            return waiting(f, area, "Reading what this machine is", cx.clock);
        };
        if facts.is_empty() {
            let why = "This machine says nothing about itself: there is no /sys or /proc to \
                       read here, and no disk that df lists. Nothing is made up in their place. \
                       r reads again.";
            return empty(f, area, "Nothing could be read", why);
        }
        let lines = lines(facts, usize::from(area.width));
        self.room = usize::from(area.height);
        self.settle(lines.len());
        let shown: Vec<Line<'static>> =
            lines.into_iter().skip(self.scroll.at).take(self.room).collect();
        f.render_widget(Paragraph::new(shown), area);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if key.code == KeyCode::Char('r') {
            self.look();
            return Act::Redraw;
        }
        // Nothing to scroll is nothing to take a key for.
        if self.scroll.len() <= self.room || !self.scroll.key(key) {
            return Act::Pass;
        }
        self.settle(self.scroll.len());
        Act::Redraw
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.found.poll() { Act::Redraw } else { Act::None }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        let source = Arc::clone(&self.source);
        self.found.refresh(FRESH, move || source.facts());
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.scroll.wheel(down);
        self.settle(self.scroll.len());
    }

    fn busy(&self) -> bool {
        self.found.running()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;

    use super::{
        super::{
            super::backups::lines::{drawn, settle},
            source::fake::{self, Fake},
        },
        *,
    };
    use crate::{snapshot::Snapshot, ui::tabs};

    fn ready(facts: Vec<Fact>, cx: &Cx<'_>) -> Facts {
        let mut page = Facts::new(Arc::new(Fake { facts, ..Fake::default() }));
        page.shown(cx);
        settle(&mut page, cx);
        page
    }

    fn press(page: &mut Facts, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn the_facts_are_drawn_part_by_part_with_bars_where_a_share_says_it() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = ready(fake::facts(), &cx);
        let text = drawn(&mut page, &cx, 100, 24);
        let rows: Vec<&str> = text.lines().collect();
        let at = |start: &str| rows.iter().position(|row| row.trim_start().starts_with(start));
        let (machine, battery, disks) = (at("MACHINE"), at("BATTERY"), at("DISKS"));
        assert!(machine < battery && battery < disks && machine.is_some(), "{text}");
        assert!(text.contains("Model   Framework Laptop 13"), "{text}");
        assert!(text.contains("BIOS    03.05, from 2026-08-01"), "{text}");
        // A share has a bar and its number at the right edge.
        let memory = rows.iter().find(|row| row.contains("Memory")).unwrap();
        assert!(memory.contains("32.0 GB, 12.0 GB free"), "{memory}");
        assert!(memory.ends_with("██████████░░░░░░  62%"), "{memory}");
        let model = rows.iter().find(|row| row.contains("Model")).unwrap();
        assert!(!model.contains('░'), "{model}");
        // What is worth a look is marked.
        assert!(text.contains("✓ Health  91% of what it held when new"), "{text}");
        assert!(text.contains("! /home   480 GB of 500 GB used"), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Down), Act::Pass));
        assert!(!page.hints(&cx).iter().any(|hint| hint.keys == "↑↓"));
    }

    #[test]
    fn a_small_screen_scrolls_and_stops_at_the_last_line() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = ready(fake::facts(), &cx);
        let text = drawn(&mut page, &cx, 60, 6);
        assert!(text.contains("MACHINE") && !text.contains("DISKS"), "{text}");
        // Too narrow for a bar, and the number is in the words anyway.
        assert!(!text.contains('░'), "{text}");
        assert!(page.hints(&cx).iter().any(|hint| hint.keys == "↑↓"));
        for _ in 0..40 {
            press(&mut page, &cx, KeyCode::Down);
        }
        let text = drawn(&mut page, &cx, 60, 6);
        assert!(text.contains("/home") && !text.contains("MACHINE"), "{text}");
        // The last line is at the bottom, with a full page over it.
        assert!(text.contains("Charge") && !text.contains("BATTERY"), "{text}");
        // One key up moves it at once: the first line never ran past the end.
        assert!(matches!(press(&mut page, &cx, KeyCode::Up), Act::Redraw));
        let text = drawn(&mut page, &cx, 60, 6);
        assert!(text.contains("BATTERY") && !text.contains("/home"), "{text}");
    }

    #[test]
    fn a_machine_that_says_nothing_gets_an_honest_page() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let fake = Arc::new(Fake::default());
        let mut page = Facts::new(Arc::<Fake>::clone(&fake));
        let text = drawn(&mut page, &cx, 80, 20);
        assert!(text.contains("Reading what this machine is"), "{text}");
        page.shown(&cx);
        settle(&mut page, &cx);
        let text = drawn(&mut page, &cx, 80, 20);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains("Nothing could be read"), "{text}");
        assert!(text.contains("Nothing is made up"), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('r')), Act::Redraw));
    }

    #[test]
    fn text_from_the_machine_cannot_move_the_cursor() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let facts = vec![Fact {
            part: "Mach\x1b[2Jine".into(),
            name: "Mo\x07del".into(),
            value: "Evil\x1b[31m Laptop\x1b]0;title\x07".into(),
            ..Fact::default()
        }];
        let mut page = ready(facts, &cx);
        let text = drawn(&mut page, &cx, 100, 10);
        assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
        assert!(text.contains("Laptop"), "{text}");
    }

    #[test]
    fn it_draws_at_any_size() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        for facts in [fake::facts(), Vec::new()] {
            for (width, height) in [(1, 1), (34, 4), (50, 10), (72, 13), (100, 25), (220, 66)] {
                let mut page = ready(facts.clone(), &cx);
                let _ = drawn(&mut page, &cx, width, height);
                page.wheel(true);
                let _ = press(&mut page, &cx, KeyCode::End);
                let _ = drawn(&mut page, &cx, width, height);
                let _ = page.hints(&cx);
            }
        }
    }
}
