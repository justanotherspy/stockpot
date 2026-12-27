//! The Firmware page: what fwupd has waiting, how the laptop stands before
//! any of it is written, and the key that installs it.
//!
//! The page only reads. `a` asks, with a word to type, and a yes runs
//! `stockpot stove --apply` for the devices that were chosen, in the
//! terminal inside the screen. With no fwupd the page says so and offers
//! nothing that would run.

use std::{sync::Arc, time::Duration};

use freezer::{Check, Mark};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    super::backups::lines::{NAME, asked, folded},
    source::Machine,
};
use crate::ui::{
    kit::{
        draw::{self, bottom, empty, faint, heading, muted, spinner, toned, top, waiting},
        plan::{PlanList, Step},
        task::Task,
        text::{cells, pad, plain},
    },
    view::{Act, Ask, Cx, Hint, Reply, Risk, Run, Tone, View, hint},
};

/// The question before firmware is installed.
const APPLY: &str = "hardware.firmware.apply";
/// The installing itself.
const RAN: &str = "hardware.firmware.ran";

/// How long an answer from fwupd stays good enough.
const FRESH: Duration = Duration::from_secs(120);

/// The page.
pub struct Stove {
    source: Arc<dyn Machine>,
    found: Task<freezer::Firmware>,
    updates: PlanList,
    list: Rect,
}

impl Stove {
    /// The page over `source`. fwupd is not asked until the page is shown.
    pub fn new(source: Arc<dyn Machine>) -> Self {
        Self { source, found: Task::default(), updates: PlanList::default(), list: Rect::ZERO }
    }

    /// Asks fwupd again, off the screen's thread.
    fn look(&mut self) {
        let source = Arc::clone(&self.source);
        self.found.start(move || source.firmware());
    }

    /// What fwupd said, when it answered and updates can be had from it.
    fn usable(&self) -> Option<&freezer::Firmware> {
        self.found.get().filter(|found| found.available && found.note.is_none())
    }

    /// `a`: the question that lists the updates once more and asks for the
    /// word, or why there is nothing to install.
    fn apply(&self) -> Act {
        let say = |text: &str, tone| Act::Say(text.to_owned(), tone);
        let Some(found) = self.found.get().filter(|_| !self.found.running()) else {
            return say("Still asking fwupd what is waiting", Tone::Plain);
        };
        if !found.available || found.note.is_some() {
            let why = found.note.as_deref().unwrap_or("fwupd cannot be asked here");
            return Act::Say(plain(why), Tone::Plain);
        }
        if found.updates.is_empty() {
            return say("No firmware update is waiting", Tone::Plain);
        }
        if let Some(stop) = found.blocked.first() {
            let stop = format!("Nothing can be installed now: {}", plain(stop));
            return Act::Say(stop, Tone::Warn);
        }
        let chosen = self.updates.chosen();
        if chosen.is_empty() {
            return say("Choose at least one update with space", Tone::Warn);
        }
        let mut lines: Vec<String> =
            chosen.iter().map(|step| format!("{}: {}.", step.name, step.detail)).collect();
        let worth = found.checks.iter().filter(|check| check.mark != Mark::Good);
        lines.extend(
            worth.map(|check| format!("{}: {}.", plain(&check.name), plain(&check.detail))),
        );
        lines.push(
            "The last backup is looked at first, and asked about when it is old or missing."
                .to_owned(),
        );
        lines.push(
            "Keep the charger in and the lid open until it is done. A failed firmware update can \
             leave a device that does not start."
                .to_owned(),
        );
        Act::Ask(Ask {
            title: "Install this firmware?".to_owned(),
            lines: asked(&lines),
            risk: Risk::Destroys,
            yes: "Install".to_owned(),
            word: Some(found.word.clone()),
            tag: APPLY,
        })
    }

    /// The command line that installs what is chosen: every device by its
    /// id, since the plan is made now and run later.
    fn args(&self) -> Option<Vec<String>> {
        let found = self.usable()?;
        let ids = self.updates.chosen_ids();
        if ids.is_empty() || !found.blocked.is_empty() {
            return None;
        }
        let mut args = vec!["stove".to_owned(), "--apply".to_owned()];
        // The word was typed into the question, so the command need not ask again.
        args.push(format!("--word={}", found.word));
        // After `--`, so that no id is taken for a flag.
        args.push("--".to_owned());
        args.extend(ids);
        Some(args)
    }

    /// The lines under the list: how the laptop stands before a write.
    fn foot(found: &freezer::Firmware, width: usize) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        if !found.checks.is_empty() {
            lines.push(Line::default());
            lines.push(heading("  before anything is written"));
            lines.extend(found.checks.iter().map(|check| checked(check, width)));
        }
        if !found.blocked.is_empty() {
            lines.push(Line::default());
        }
        for stop in &found.blocked {
            let stop = format!("Nothing can be installed now: {}.", plain(stop));
            lines.extend(folded(&stop, Tone::Bad, width, 2));
        }
        lines
    }
}

/// How a check reads at a glance.
const fn tone(mark: Mark) -> Tone {
    match mark {
        Mark::Plain => Tone::Plain,
        Mark::Good => Tone::Good,
        Mark::Warn => Tone::Warn,
        Mark::Bad => Tone::Bad,
    }
}

/// `  ✓ Power        on the charger`: one check with its mark.
fn checked(check: &Check, width: usize) -> Line<'static> {
    let tone = tone(check.mark);
    let room = width.saturating_sub(NAME + 7);
    let mut detail = plain(&check.detail);
    while cells(&detail) > room && detail.pop().is_some() {}
    let detail = if tone == Tone::Plain { draw::plain(detail) } else { toned(detail, tone) };
    Line::from(vec![
        faint("  "),
        toned(draw::mark(tone), tone),
        Span::raw(" "),
        muted(pad(&plain(&check.name), NAME)),
        Span::raw("  "),
        detail,
    ])
}

/// The updates as steps to choose from. One that fwupd would refuse is
/// shown with the reason and cannot be chosen.
fn steps(found: &freezer::Firmware) -> Vec<Step> {
    found
        .updates
        .iter()
        .map(|update| {
            let mut parts = vec![format!("{} to {}", plain(&update.current), plain(&update.new))];
            if let Some(urgency) = &update.urgency {
                parts.push(format!("{} urgency", plain(urgency).to_lowercase()));
            }
            if update.reboot {
                parts.push("restarts the laptop".to_owned());
            }
            if update.ac {
                parts.push("needs the charger".to_owned());
            }
            let detail = parts.join(" · ");
            match &update.problem {
                Some(problem) => Step::shown(
                    plain(&update.name),
                    format!("{detail} · fwupd refuses it now: {}", plain(problem)),
                    Tone::Bad,
                ),
                None => Step::open(update.id.clone(), plain(&update.name), detail)
                    .risking(Risk::Destroys),
            }
        })
        .collect()
}

impl View for Stove {
    fn title(&self) -> String {
        "Firmware".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = Vec::new();
        if let Some(found) = self.usable().filter(|found| !found.updates.is_empty()) {
            hints.push(hint("space", "choose"));
            if found.blocked.is_empty() {
                hints.push(hint("a", "install"));
            }
        }
        hints.push(hint("r", "ask again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.list = Rect::ZERO;
        let Some(found) = self.found.get() else {
            return waiting(f, area, "Asking fwupd what is waiting", cx.clock);
        };
        if !found.available {
            let note = found.note.as_deref().unwrap_or("fwupd cannot be asked here.");
            let why = format!(
                "{} So there is nothing to install from this page, and nothing here would run. \
                 This laptop, one part to the right, still says what the machine is.",
                plain(note)
            );
            return empty(f, area, "No firmware updates from here", &why);
        }
        if let Some(note) = &found.note {
            let why = format!("{}. r asks again. Nothing was changed.", plain(note));
            return empty(f, area, "fwupd did not answer", &why);
        }

        let width = usize::from(area.width);
        let foot = Self::foot(found, width);
        let shown = self.updates.steps().len().clamp(1, 3);
        let least = u16::try_from(shown).unwrap_or(3).saturating_add(2);
        let room = area.height.saturating_sub(least);
        let (rest, foot_area) = bottom(area, u16::try_from(foot.len()).unwrap_or(0).min(room));
        f.render_widget(Paragraph::new(foot), foot_area);

        let (title_area, list) = top(rest, if rest.height > 3 { 2 } else { 1 });
        let mut title = heading("  firmware");
        if found.updates.is_empty() {
            title.spans.push(faint("   "));
            title
                .spans
                .push(toned(format!("{} nothing is waiting", draw::mark(Tone::Good)), Tone::Good));
        } else {
            let summary = self.updates.summary();
            title.spans.push(faint(format!("   {} waiting · {summary}", found.updates.len())));
        }
        if self.found.running() {
            title.spans.push(faint(format!("   {} asking again", spinner(cx.clock))));
        }
        let mut title = vec![title];
        if title_area.height > 1 {
            title.insert(0, Line::default());
        }
        f.render_widget(Paragraph::new(title), title_area);
        self.list = list;
        self.updates.draw(f, list, true);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if !key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('a') => return self.apply(),
                KeyCode::Char('r') => {
                    self.look();
                    return Act::Redraw;
                }
                _ => {}
            }
        }
        if self.usable().is_some() && self.updates.key(key) { Act::Redraw } else { Act::Pass }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if !self.found.poll() {
            return Act::None;
        }
        if let Some(found) = self.found.get() {
            self.updates.set(steps(found));
        }
        Act::Redraw
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(APPLY) => self.args().map_or(Act::None, |args| {
                Act::Run(Run {
                    title: "Update firmware".to_owned(),
                    args,
                    tag: RAN,
                    ..Run::default()
                })
            }),
            // What went in is no longer waiting.
            Reply::Ran(RAN, _) => {
                self.look();
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        let source = Arc::clone(&self.source);
        self.found.refresh(FRESH, move || source.firmware());
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.updates.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if self.list.contains((x, y).into()) && self.updates.click(y) {
            Act::Redraw
        } else {
            Act::None
        }
    }

    fn busy(&self) -> bool {
        self.found.running()
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        // The page's own answer is newer than the snapshot's once it has one.
        let waiting = match self.found.get() {
            Some(found) => found.updates.len(),
            None => cx.snapshot.laptop.firmware.len(),
        };
        (waiting > 0).then(|| (waiting.to_string(), Tone::Warn))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            ("Install firmware updates".to_owned(), "the ones the Firmware page shows".to_owned()),
            ("Ask fwupd again".to_owned(), "look again at what is waiting".to_owned()),
        ]
    }

    fn command(&mut self, index: usize, _cx: &Cx<'_>) -> Act {
        if index == 0 {
            return self.apply();
        }
        self.look();
        Act::Redraw
    }
}

#[cfg(test)]
mod tests {
    use freezer::Update;

    use super::{
        super::{
            super::backups::lines::{drawn, settle, unfolded},
            source::fake::{self, Fake},
        },
        *,
    };
    use crate::{snapshot::Snapshot, ui::tabs};

    fn ready(firmware: freezer::Firmware, cx: &Cx<'_>) -> (Stove, Arc<Fake>) {
        let fake = Arc::new(Fake { firmware, ..Fake::default() });
        let mut page = Stove::new(Arc::clone(&fake) as Arc<dyn Machine>);
        page.shown(cx);
        settle(&mut page, cx);
        (page, fake)
    }

    fn press(page: &mut Stove, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn it_asks_for_the_word_and_a_yes_runs_the_command_for_what_was_chosen() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (mut page, fake) = ready(fake::waiting(), &cx);
        let text = drawn(&mut page, &cx, 110, 24);
        assert!(text.contains("FIRMWARE   2 waiting · all 2 chosen"), "{text}");
        let engine =
            "◉ Engine  1.0 to 1.2 · high urgency · restarts the laptop · needs the charger";
        assert!(text.contains(engine), "{text}");
        assert!(text.contains("◉ Reader  5 to 6"), "{text}");
        assert!(text.contains("BEFORE ANYTHING IS WRITTEN"), "{text}");
        assert!(text.contains("✓ Power        on the charger"), "{text}");
        assert!(text.contains("! Backup       checked 9 days ago, in ~/safe"), "{text}");
        assert_eq!(page.badge(&cx), Some(("2".to_owned(), Tone::Warn)));

        // The reader stays as it is.
        press(&mut page, &cx, KeyCode::Down);
        press(&mut page, &cx, KeyCode::Char(' '));
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("it asks") };
        assert_eq!(
            (ask.risk, ask.tag, ask.word.as_deref()),
            (Risk::Destroys, APPLY, Some("flash"))
        );
        let all = unfolded(&ask.lines);
        assert!(all.contains("Engine: 1.0 to 1.2 · high urgency · restarts the laptop"), "{all}");
        assert!(!all.contains("Reader"), "{all}");
        assert!(all.contains("Backup: checked 9 days ago, in ~/safe."), "{all}");
        assert!(all.contains("Keep the charger in and the lid open"), "{all}");

        // A no runs nothing, and a yes names the device by its id.
        assert!(matches!(page.reply(&Reply::No(APPLY), &cx), Act::None));
        let Act::Run(run) = page.reply(&Reply::Yes(APPLY), &cx) else { panic!("yes runs it") };
        assert_eq!(run.args, ["stove", "--apply", "--word=flash", "--", "aa11"]);
        assert_eq!((run.tag, run.program, run.quiet), (RAN, None, false));

        // Afterwards fwupd is asked again.
        let before = fake.asked();
        page.reply(&Reply::Ran(RAN, Some(0)), &cx);
        settle(&mut page, &cx);
        assert_eq!(fake.asked(), before + 1);
    }

    #[test]
    fn without_fwupd_it_says_so_and_nothing_would_run() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let none = freezer::Firmware {
            note: Some("fwupd is not installed here, and it is what updates firmware.".into()),
            word: "flash".into(),
            ..freezer::Firmware::default()
        };
        let (mut page, _) = ready(none, &cx);
        // The sentence is folded in the middle of the page: read it in one line.
        let text = drawn(&mut page, &cx, 100, 24);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains("No firmware updates from here"), "{text}");
        assert!(text.contains("fwupd is not installed here"), "{text}");
        assert!(text.contains("nothing here would run"), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(_, Tone::Plain)));
        assert!(matches!(page.reply(&Reply::Yes(APPLY), &cx), Act::None));
        assert!(matches!(page.command(0, &cx), Act::Say(..)));
        assert!(!page.hints(&cx).iter().any(|hint| hint.keys == "a" || hint.keys == "space"));
        assert_eq!(page.badge(&cx), None);
        // A key the page has no use for goes on to the screen.
        assert!(matches!(press(&mut page, &cx, KeyCode::Char(' ')), Act::Pass));
    }

    #[test]
    fn what_stands_in_the_way_is_shown_and_stops_the_question() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (mut page, _) = ready(fake::on_battery(), &cx);
        let text = drawn(&mut page, &cx, 110, 24);
        assert!(text.contains("✗ Power        on battery, and Engine needs the charger"), "{text}");
        assert!(text.contains("✗ Battery      20%, and firmware wants 30% or more"), "{text}");
        assert!(text.contains("! Lid          closed"), "{text}");
        let stop = "Nothing can be installed now: the charger is not plugged in";
        assert!(text.contains(stop), "{text}");
        let Act::Say(why, Tone::Warn) = press(&mut page, &cx, KeyCode::Char('a')) else {
            panic!("it says why and asks nothing")
        };
        assert!(why.contains("the charger is not plugged in"), "{why}");
        // Not even a yes from somewhere else gets past it.
        assert!(matches!(page.reply(&Reply::Yes(APPLY), &cx), Act::None));
        assert!(!page.hints(&cx).iter().any(|hint| hint.keys == "a"));
    }

    #[test]
    fn an_update_fwupd_refuses_cannot_be_chosen_and_none_waiting_says_so() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut found = fake::waiting();
        found.updates.push(Update {
            id: "cc33".into(),
            name: "Dock\x1b[2J".into(),
            current: "1".into(),
            new: "2".into(),
            problem: Some("the dock is not plugged in\x07".into()),
            ..Update::default()
        });
        let (mut page, _) = ready(found, &cx);
        let text = drawn(&mut page, &cx, 120, 24);
        assert!(text.contains("3 waiting · all 2 chosen"), "{text}");
        assert!(text.contains("✗ Dock"), "{text}");
        assert!(text.contains("fwupd refuses it now: the dock is not plugged in"), "{text}");
        assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
        let Act::Run(run) = page.reply(&Reply::Yes(APPLY), &cx) else { panic!("yes runs it") };
        assert_eq!(run.args.get(4..), Some(&["aa11".to_owned(), "bb22".to_owned()][..]));

        let none = freezer::Firmware { updates: Vec::new(), ..fake::waiting() };
        let (mut page, _) = ready(none, &cx);
        let text = drawn(&mut page, &cx, 100, 24);
        assert!(text.contains("FIRMWARE   ✓ nothing is waiting"), "{text}");
        assert!(text.contains("✓ Lid          open"), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(_, Tone::Plain)));
        assert_eq!(page.badge(&cx), None);
    }

    #[test]
    fn fwupd_that_does_not_answer_is_said_and_asked_again_with_r() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let silent = freezer::Firmware {
            available: true,
            note: Some("fwupd did not answer".into()),
            ..freezer::Firmware::default()
        };
        let (mut page, fake) = ready(silent, &cx);
        let text = drawn(&mut page, &cx, 100, 24);
        assert!(text.contains("fwupd did not answer"), "{text}");
        assert!(text.contains("r asks again"), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(..)));
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('r')), Act::Redraw));
        settle(&mut page, &cx);
        assert_eq!(fake.asked(), 2);
        // Coming back to the page soon after does not ask a third time.
        page.shown(&cx);
        settle(&mut page, &cx);
        assert_eq!(fake.asked(), 2);
    }

    #[test]
    fn it_draws_at_any_size_before_and_after_the_answer() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        for found in [fake::waiting(), fake::on_battery(), freezer::Firmware::default()] {
            for (width, height) in [(1, 1), (34, 4), (50, 10), (70, 13), (100, 25), (220, 66)] {
                let fake = Arc::new(Fake { firmware: found.clone(), ..Fake::default() });
                let mut page = Stove::new(fake);
                let _ = drawn(&mut page, &cx, width, height);
                page.shown(&cx);
                settle(&mut page, &cx);
                let after = drawn(&mut page, &cx, width, height);
                if found.available && height >= 10 && width >= 50 {
                    assert!(after.contains("Engine"), "{width}x{height}\n{after}");
                }
            }
        }
    }
}
