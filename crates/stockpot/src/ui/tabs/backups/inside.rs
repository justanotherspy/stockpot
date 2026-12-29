//! What is in one backup, and the plan of bringing some of it back: which
//! groups or paths, where to, and what is in the way there.
//!
//! The page only reads. `a` asks, and a yes runs `stockpot thaw --apply`
//! with every choice spelled out, in the terminal inside the screen.
//! Replacing files that are already there asks for a typed word.

use std::{path::Path, sync::Arc};

use freezer::{Kept, RestorePlan};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::Line,
    widgets::Paragraph,
};

use super::{
    lines::{asked, folded, told},
    source::{Shelf, Tub},
};
use crate::ui::{
    kit::{
        draw::{bottom, empty, faint, heading, muted, spinner, top, waiting},
        plan::{PlanList, Step},
        task::Task,
        text::{plain, quoted, words},
    },
    view::{Act, Ask, Cx, Hint, Prompt, Reply, Risk, Run, Tone, View, hint},
};

/// The question before a restore.
const APPLY: &str = "backups.inside.apply";
/// The restore itself.
const RAN: &str = "backups.inside.ran";
/// The prompt for where the files go.
const TO: &str = "backups.inside.to";
/// The prompt for paths in place of groups.
const PATHS: &str = "backups.inside.paths";
/// The word to type before files that are already there are replaced.
const WORD: &str = "replace";

/// The page for one backup.
pub(super) struct Inside {
    shelf: Arc<dyn Shelf>,
    backup: Kept,
    /// Whether the passphrase was typed to get here. A restore then asks again.
    typed: bool,
    tub: Task<Result<Arc<dyn Tub>, String>>,
    groups: PlanList,
    /// Paths to restore in place of whole groups.
    paths: Vec<String>,
    /// Where the files go, when it was named here.
    to: Option<String>,
    overwrite: bool,
    plan: Task<Result<RestorePlan, String>>,
    list: Rect,
}

impl Inside {
    /// The page for `backup` on `shelf`. Nothing is read until it is shown.
    pub(super) fn new(shelf: Arc<dyn Shelf>, backup: Kept, typed: bool) -> Self {
        Self {
            shelf,
            backup,
            typed,
            tub: Task::default(),
            groups: PlanList::default(),
            paths: Vec::new(),
            to: None,
            overwrite: false,
            plan: Task::default(),
            list: Rect::ZERO,
        }
    }

    /// What `stockpot thaw` would be told to restore: the paths, or the
    /// chosen groups, or nothing named for everything. `None` when nothing
    /// is chosen at all.
    fn items(&self) -> Option<Vec<String>> {
        if !self.paths.is_empty() {
            return Some(self.paths.clone());
        }
        if self.groups.all_on() {
            return Some(Vec::new());
        }
        Some(self.groups.chosen_ids()).filter(|chosen| !chosen.is_empty())
    }

    /// Makes the plan again for the choices as they are now.
    fn replan(&mut self) {
        let Some(Ok(tub)) = self.tub.get() else { return };
        let Some(items) = self.items() else {
            self.plan.clear();
            return;
        };
        let tub = Arc::clone(tub);
        let (to, overwrite) = (self.to.clone(), self.overwrite);
        self.plan.start(move || tub.plan(&items, to.as_deref().map(Path::new), overwrite));
    }

    /// The plan, when there is one and no newer one is on its way.
    /// Otherwise what to say in its place.
    fn settled(&self) -> Result<&RestorePlan, (String, Tone)> {
        if self.items().is_none() {
            let none = "Choose at least one group with space, or name paths with e";
            return Err((none.to_owned(), Tone::Warn));
        }
        match self.plan.get() {
            Some(Ok(plan)) if !self.plan.running() => Ok(plan),
            Some(Err(why)) if !self.plan.running() => Err((why.clone(), Tone::Bad)),
            _ => Err(("The plan is still being made".to_owned(), Tone::Plain)),
        }
    }

    /// `a`: the question that lists the restore once more, or why there is none.
    fn apply(&self) -> Act {
        let plan = match self.settled() {
            Ok(plan) => plan,
            Err((why, tone)) => return Act::Say(why, tone),
        };
        if let Some(stop) = plan.blocked.first() {
            return Act::Say(plain(stop), Tone::Warn);
        }
        if plan.files == 0 {
            return Act::Say("Nothing of that is in this backup".to_owned(), Tone::Warn);
        }
        let what = if plan.items.is_empty() {
            "Everything".to_owned()
        } else {
            plain(&plan.items.join(", "))
        };
        let mut lines = vec![
            format!(
                "From the backup of {} ({}) in {}.",
                plain(&plan.backup.when),
                plain(&plan.backup.short),
                plain(&plan.from)
            ),
            format!(
                "{what}: {} file(s), {}, into {}.",
                plan.files,
                freezer::size(plan.bytes),
                plain(&plan.to)
            ),
        ];
        match (plan.overwrite, plan.taken) {
            (false, 0) => {}
            (false, taken) => {
                lines.push(format!("{taken} file(s) that are already there are kept as they are."));
            }
            (true, 0) => lines.push(
                "A file that is already there would be replaced. Right now none is.".to_owned(),
            ),
            (true, taken) => {
                lines.push(format!(
                    "{taken} file(s) that are already there are REPLACED by the ones from the \
                     backup:"
                ));
                lines.extend(plan.taken_some.iter().map(|path| format!("  {}", plain(path))));
                if taken > plan.taken_some.len() {
                    let more = taken.saturating_sub(plan.taken_some.len());
                    lines.push(format!("  and {more} more"));
                }
            }
        }
        if self.typed {
            lines.push(
                "The passphrase is asked for once more, in the terminal the restore runs in."
                    .to_owned(),
            );
        }
        lines.push("What comes back is checked against the backup.".to_owned());
        let yes = match (plan.overwrite, plan.taken) {
            (true, taken) if taken > 0 => format!("Replace {taken} file(s)"),
            _ => "Restore".to_owned(),
        };
        Act::Ask(Ask {
            title: if plan.overwrite {
                "Restore, and replace files?"
            } else {
                "Restore these files?"
            }
            .to_owned(),
            lines: asked(&lines),
            risk: if plan.overwrite { Risk::Destroys } else { Risk::Changes },
            yes,
            word: plan.overwrite.then(|| WORD.to_owned()),
            tag: APPLY,
        })
    }

    /// The lines under the list: the paths, where it goes, what is in the way.
    fn foot(&self, width: usize) -> Vec<Line<'static>> {
        let mut lines = vec![Line::default()];
        if !self.paths.is_empty() {
            let only =
                format!("{} (in place of the groups; e changes it)", plain(&quoted(&self.paths)));
            lines.extend(told("Only", &only, Tone::Plain, width, 2));
        }
        let plan = match self.plan.get() {
            Some(Ok(plan)) => plan,
            Some(Err(why)) => {
                lines.extend(folded(&format!("No plan: {}.", plain(why)), Tone::Bad, width, 3));
                return lines;
            }
            None => return lines,
        };
        for stop in &plan.blocked {
            lines.extend(folded(&format!("{}.", plain(stop)), Tone::Bad, width, 3));
        }
        let to = format!("{} (d names another)", plain(&plan.to));
        lines.extend(told("Goes to", &to, Tone::Plain, width, 3));
        let (way, tone) = match (plan.overwrite, plan.taken) {
            (false, 0) => ("nothing: none of these files is there yet".to_owned(), Tone::Plain),
            (false, taken) => (
                format!(
                    "{taken} file(s) are already there and are kept as they are (o replaces them)"
                ),
                Tone::Warn,
            ),
            (true, 0) => (
                "nothing now, and whatever turns up would be replaced (o keeps it)".to_owned(),
                Tone::Warn,
            ),
            (true, taken) => (
                format!("{taken} file(s) that are already there would be REPLACED (o keeps them)"),
                Tone::Bad,
            ),
        };
        lines.extend(told("In the way", &way, tone, width, 2));
        if !plan.taken_some.is_empty() {
            let mut some =
                plan.taken_some.iter().map(|path| plain(path)).collect::<Vec<_>>().join(", ");
            if plan.taken > plan.taken_some.len() {
                some.push_str(" and more");
            }
            lines.extend(told("", &some, Tone::Plain, width, 2));
        }
        lines
    }
}

/// The groups in a backup as steps to choose from, their sizes at the right.
fn steps(inside: &[freezer::Inside]) -> Vec<Step> {
    inside
        .iter()
        .map(|group| {
            Step::open(group.name.clone(), plain(&group.name), format!("{} file(s)", group.files))
                .with_right(freezer::size(group.bytes))
        })
        .collect()
}

/// The command line that restores what `plan` shows, every choice pinned:
/// the plan is made now and run later.
fn args(plan: &RestorePlan) -> Vec<String> {
    let mut args = vec![
        "thaw".to_owned(),
        "--apply".to_owned(),
        format!("--from={}", plan.from),
        format!("--snapshot={}", plan.backup.id),
        format!("--to={}", plan.to),
    ];
    if plan.overwrite {
        args.push("--overwrite".to_owned());
    }
    if !plan.items.is_empty() {
        // After `--`, so that no path is taken for a flag.
        args.push("--".to_owned());
        args.extend(plan.items.iter().cloned());
    }
    args
}

impl View for Inside {
    fn title(&self) -> String {
        plain(&self.backup.when)
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        if !matches!(self.tub.get(), Some(Ok(_))) {
            return Vec::new();
        }
        vec![
            hint("space", "choose"),
            hint("a", "restore"),
            hint("e", "paths"),
            hint("d", "where to"),
            // Short, so that it still fits beside the others at 100 columns.
            hint("o", if self.overwrite { "keep files" } else { "replace files" }),
        ]
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.list = Rect::ZERO;
        match self.tub.get() {
            Some(Ok(_)) => {}
            Some(Err(why)) => {
                return empty(f, area, "This backup cannot be read", &format!("{}.", plain(why)));
            }
            None => return waiting(f, area, "Reading what is in the backup", cx.clock),
        }
        let width = usize::from(area.width);
        let foot = self.foot(width);
        let shown = self.groups.steps().len().clamp(1, 3);
        let least = u16::try_from(shown).unwrap_or(3).saturating_add(2);
        let fits =
            |lines: &[Line<'_>], room: u16| u16::try_from(lines.len()).unwrap_or(0).min(room);
        let (rest, foot_area) = bottom(area, fits(&foot, area.height.saturating_sub(least)));
        f.render_widget(Paragraph::new(foot), foot_area);

        let (title_area, list) = top(rest, if rest.height > 3 { 2 } else { 1 });
        let mut title = heading("  what comes back");
        title.spans.push(faint(format!("   {}", self.groups.summary())));
        match self.plan.get() {
            _ if self.plan.running() => {
                title.spans.push(faint(format!("   {} planning", spinner(cx.clock))));
            }
            Some(Ok(plan)) => title.spans.push(faint(format!(
                " · {} file(s), {}",
                plan.files,
                freezer::size(plan.bytes)
            ))),
            _ => {}
        }
        title.spans.push(muted(format!(
            "   {} in {}",
            plain(&self.backup.short),
            plain(&self.shelf.folder())
        )));
        let mut title = vec![title];
        if title_area.height > 1 {
            title.insert(0, Line::default());
        }
        f.render_widget(Paragraph::new(title), title_area);
        self.list = list;
        self.groups.draw(f, list, self.paths.is_empty());
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if !matches!(self.tub.get(), Some(Ok(_))) {
            return Act::Pass;
        }
        if !key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('a') => return self.apply(),
                KeyCode::Char('o') => {
                    self.overwrite = !self.overwrite;
                    self.replan();
                    return Act::Redraw;
                }
                KeyCode::Char('e') => {
                    return Act::Prompt(Prompt {
                        title: "Only these paths".to_owned(),
                        help: "Files or folders as they were in your home, a space between \
                               them, such as .ssh/config .config/nvim. Empty goes back to the \
                               groups."
                            .to_owned(),
                        value: quoted(&self.paths),
                        secret: false,
                        tag: PATHS,
                    });
                }
                KeyCode::Char('d') => {
                    let now = self.to.clone().or_else(|| match self.plan.get() {
                        Some(Ok(plan)) => Some(plain(&plan.to)),
                        _ => None,
                    });
                    return Act::Prompt(Prompt {
                        title: "Where the files go".to_owned(),
                        help: "A folder. ~ is your home, where they came from: what is already \
                               there is kept unless you press o. Empty is a new folder in your \
                               home."
                            .to_owned(),
                        value: now.unwrap_or_default(),
                        secret: false,
                        tag: TO,
                    });
                }
                _ => {}
            }
        }
        let before = self.groups.chosen_ids();
        if !self.groups.key(key) {
            return Act::Pass;
        }
        if before != self.groups.chosen_ids() {
            self.replan();
        }
        Act::Redraw
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        let mut news = false;
        if self.tub.poll() {
            news = true;
            if let Some(Ok(tub)) = self.tub.get() {
                self.groups.set(steps(&tub.groups()));
            }
            self.replan();
        }
        news |= self.plan.poll();
        if news { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(APPLY) => match self.settled() {
                Ok(plan) => Act::Run(Run {
                    title: "Restore".to_owned(),
                    args: args(plan),
                    tag: RAN,
                    party: true,
                    ..Run::default()
                }),
                Err((why, tone)) => Act::Say(why, tone),
            },
            Reply::Text(TO, text) => {
                let text = text.trim();
                self.to = (!text.is_empty()).then(|| text.to_owned());
                self.replan();
                Act::Redraw
            }
            Reply::Text(PATHS, text) => {
                self.paths = words(text);
                self.replan();
                Act::Redraw
            }
            // What was restored is in the way of the next plan.
            Reply::Ran(RAN, _) => {
                self.replan();
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        if self.tub.idle() {
            let opened = Arc::clone(&self.shelf);
            let id = self.backup.id.clone();
            self.tub.start(move || opened.contents(&id));
        }
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.groups.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if !self.list.contains((x, y).into()) {
            return Act::None;
        }
        let before = self.groups.chosen_ids();
        if !self.groups.click(y) {
            return Act::None;
        }
        if before != self.groups.chosen_ids() {
            self.replan();
        }
        Act::Redraw
    }

    fn busy(&self) -> bool {
        self.tub.running() || self.plan.running()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{
            lines::{drawn, settle, unfolded},
            source::fake::{self, FakeShelf},
        },
        *,
    };
    use crate::{snapshot::Snapshot, ui::tabs};

    fn page(typed: bool, cx: &Cx<'_>) -> Inside {
        let newest = fake::backups().remove(0);
        let mut page = Inside::new(Arc::new(FakeShelf), newest, typed);
        page.shown(cx);
        settle(&mut page, cx);
        page
    }

    fn press(page: &mut Inside, cx: &Cx<'_>, code: KeyCode) -> Act {
        let act = page.key(KeyEvent::new(code, KeyModifiers::NONE), cx);
        settle(page, cx);
        act
    }

    fn say(page: &mut Inside, cx: &Cx<'_>, reply: &Reply) -> Act {
        let act = page.reply(reply, cx);
        settle(page, cx);
        act
    }

    #[test]
    fn everything_is_restored_into_a_new_folder_after_a_yes() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(false, &cx);
        let text = drawn(&mut page, &cx, 110, 24);
        assert!(text.contains("WHAT COMES BACK   all 2 chosen · 1204 file(s), 3.0 GB"), "{text}");
        assert!(text.contains("ab12cd34 in ~/safe"), "{text}");
        assert!(text.contains("◉ documents  1200 file(s)"), "{text}");
        assert!(text.contains("Goes to      /home/cook/thawed"), "{text}");
        assert!(text.contains("2 file(s) are already there and are kept as they are"), "{text}");

        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("it asks") };
        assert_eq!(
            (ask.risk, ask.word.as_deref(), ask.yes.as_str()),
            (Risk::Changes, None, "Restore")
        );
        let all = unfolded(&ask.lines);
        assert!(
            all.contains("From the backup of 2026-12-27 10:30 (ab12cd34) in /mnt/safe."),
            "{all}"
        );
        assert!(all.contains("Everything: 1204 file(s), 3.0 GB, into /home/cook/thawed."), "{all}");
        assert!(all.contains("2 file(s) that are already there are kept as they are."), "{all}");
        assert!(!all.contains("passphrase"), "{all}");

        assert!(matches!(say(&mut page, &cx, &Reply::No(APPLY)), Act::None));
        let Act::Run(run) = say(&mut page, &cx, &Reply::Yes(APPLY)) else { panic!("yes runs it") };
        assert_eq!(
            run.args,
            [
                "thaw",
                "--apply",
                "--from=/mnt/safe",
                "--snapshot=ab12cd34ab12cd34",
                "--to=/home/cook/thawed"
            ]
        );
        assert_eq!((run.tag, run.program), (RAN, None));
    }

    #[test]
    fn replacing_what_is_there_takes_a_typed_word() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(true, &cx);
        // Keys only, into the home directory itself, replacing what is there.
        press(&mut page, &cx, KeyCode::Char(' '));
        say(&mut page, &cx, &Reply::Text(TO, " ~ ".into()));
        press(&mut page, &cx, KeyCode::Char('o'));
        let text = drawn(&mut page, &cx, 110, 24);
        assert!(text.contains("would be REPLACED"), "{text}");

        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("it asks") };
        assert_eq!(ask.risk, Risk::Destroys);
        assert_eq!(ask.word.as_deref(), Some("replace"));
        assert_eq!(ask.yes, "Replace 2 file(s)");
        let all = unfolded(&ask.lines);
        assert!(all.contains("keys: 4 file(s), 9.0 kB, into ~."), "{all}");
        assert!(all.contains("are REPLACED by the ones from the backup:"), "{all}");
        assert!(ask.lines.iter().any(|line| line == "  ~/documents/tax.ods"), "{all}");
        assert!(all.contains("The passphrase is asked for once more"), "{all}");

        let Act::Run(run) = say(&mut page, &cx, &Reply::Yes(APPLY)) else { panic!("yes runs it") };
        assert_eq!(
            run.args,
            [
                "thaw",
                "--apply",
                "--from=/mnt/safe",
                "--snapshot=ab12cd34ab12cd34",
                "--to=~",
                "--overwrite",
                "--",
                "keys"
            ]
        );
    }

    #[test]
    fn paths_take_the_place_of_groups_and_one_that_is_not_there_runs_nothing() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(false, &cx);
        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Char('e')) else { panic!() };
        assert_eq!((prompt.tag, prompt.secret), (PATHS, false));
        say(&mut page, &cx, &Reply::Text(PATHS, ".ssh/config 'my notes' -x".into()));
        let Act::Ask(_) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("it asks") };
        let Act::Run(run) = say(&mut page, &cx, &Reply::Yes(APPLY)) else { panic!("yes runs it") };
        assert_eq!(
            run.args.get(5..),
            Some(&["--".to_owned(), ".ssh/config".into(), "my notes".into(), "-x".into()][..])
        );

        say(&mut page, &cx, &Reply::Text(PATHS, "nope".into()));
        let text = drawn(&mut page, &cx, 100, 24);
        assert!(text.contains("No plan: there is no 'nope' in this backup."), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(_, Tone::Bad)));
        assert!(matches!(say(&mut page, &cx, &Reply::Yes(APPLY)), Act::Say(_, Tone::Bad)));

        // Back to the groups, and none of them chosen: nothing to do.
        say(&mut page, &cx, &Reply::Text(PATHS, String::new()));
        press(&mut page, &cx, KeyCode::Char('*'));
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(_, Tone::Warn)));
    }

    #[test]
    fn it_draws_at_any_size_before_and_after_reading() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        for (width, height) in [(1, 1), (34, 4), (60, 12), (120, 40)] {
            let newest = fake::backups().remove(0);
            let mut page = Inside::new(Arc::new(FakeShelf), newest, false);
            let _ = drawn(&mut page, &cx, width, height);
            assert_eq!(page.hints(&cx), Vec::<Hint>::new());
            page.shown(&cx);
            settle(&mut page, &cx);
            let _ = drawn(&mut page, &cx, width, height);
            assert_eq!(page.title(), "2026-12-27 10:30");
        }
    }
}
