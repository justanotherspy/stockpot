//! One page for a plan of either kind, updates or disk space. The plan is
//! looked up off the screen's thread and shown as steps to choose from. The
//! page asks before anything runs, and then only hands the screen the
//! command that does it: nothing in here changes the machine.

use std::time::Duration;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::ui::{
    kit::{
        draw::{accent, empty, faint, heading, muted, spinner, top, waiting},
        plan::{PlanList, Step},
        task::Task,
        text::{ago, fold},
    },
    view::{Act, Ask, Cx, Hint, Reply, Run, Tone, View, hint},
};

/// Why there is nothing here on a machine restock is not for.
const ELSEWHERE_WHY: &str = "Its modules work with Homebrew or apt, and with builds made for \
                             those systems. On this machine there is nothing to plan, and nothing on \
                             this page will run. Different kitchen, different pantry.";

/// From this many lines for the list and what is under it, the lines under
/// it get two more.
const TALL: u16 = 20;

/// What is said when there is no plan to run because the look failed.
const NO_PLAN: &str = "There is no plan to run. Press p to make one.";

/// What a look at the machine brought back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Look<T> {
    /// restock is not for this system: nothing to plan and nothing to run.
    Elsewhere,
    /// The look failed, and why.
    Failed(String),
    /// What there is.
    Found(T),
}

/// What a command of the palette does on a plan page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Do {
    /// Look again.
    Again,
    /// Choose every step that can be chosen, then ask.
    All,
}

/// One kind of plan: what it shows, what it asks and what it runs. Every
/// function only reads what a look found.
pub(super) trait Kind: 'static {
    /// What a look finds.
    type Found: Send + 'static;
    /// The page's name.
    const TITLE: &'static str;
    /// What is said while the first look is under way.
    const LOOKING: &'static str;
    /// What `a` does, in a word, for the hints.
    const VERB: &'static str;
    /// What `p` does, in a word or two.
    const AGAIN: &'static str;
    /// What is said when no step can be chosen.
    const IDLE: &'static str;
    /// A title and a line for a look that found nothing at all.
    const EMPTY: (&'static str, &'static str);
    /// The tag of the question.
    const ASK: &'static str;
    /// The tag of the command.
    const RUN: &'static str;
    /// How long a look stays good enough when the page comes into sight.
    const FRESH: Duration;
    /// Whether a run that ends well is worth confetti.
    const PARTY: bool;
    /// The words after `stockpot` that carry out the chosen steps, whose ids
    /// are put after them.
    const WORDS: &'static [&'static str];
    /// What the page offers in the command palette.
    const COMMANDS: &'static [(&'static str, &'static str, Do)];

    /// The steps of the plan.
    fn steps(found: &Self::Found) -> Vec<Step>;
    /// The plan in a line, over the list.
    fn head(found: &Self::Found, list: &PlanList) -> Vec<Span<'static>>;
    /// More about the step with this id, a line each, for under the list.
    fn about(found: &Self::Found, id: &str) -> Vec<String>;
    /// The question before the chosen steps are run.
    fn ask(found: &Self::Found, list: &PlanList) -> Ask;
    /// What the command is called while it runs.
    fn running(ids: &[String]) -> String;
    /// The mark for the tab: from the plan when there is one, else from the
    /// screen's own last look.
    fn badge(found: Option<&Self::Found>, cx: &Cx<'_>) -> Option<(String, Tone)>;
}

/// The page.
pub(super) struct PlanPage<K: Kind> {
    look: fn() -> Look<K::Found>,
    task: Task<Look<K::Found>>,
    list: PlanList,
    /// The steps that were in the question, so that a yes runs those and no
    /// others, whatever a newer plan says by then.
    asked: Vec<String>,
    /// Where the list was drawn, for the mouse.
    area: Rect,
}

impl<K: Kind> PlanPage<K> {
    /// A page that looks with `look`.
    pub(super) fn new(look: fn() -> Look<K::Found>) -> Self {
        Self {
            look,
            task: Task::default(),
            list: PlanList::default(),
            asked: Vec::new(),
            area: Rect::ZERO,
        }
    }

    /// Looks again, unless a look is already under way: a look can walk whole
    /// caches, and a key held down would start one a press. What is shown
    /// stays until the new plan is in.
    fn again(&mut self) {
        if !self.task.running() {
            self.task.start(self.look);
        }
    }

    /// Looks again even while a look is under way, for after a command: the
    /// look under way may have seen the machine as it was before.
    fn afresh(&mut self) {
        self.task.start(self.look);
    }

    const fn elsewhere(&self) -> bool {
        matches!(self.task.get(), Some(Look::Elsewhere))
    }

    fn any_open(&self) -> bool {
        self.list.steps().iter().any(|step| step.open)
    }

    /// The question about what is chosen, or a word on why there is none.
    fn ask(&mut self, cx: &Cx<'_>) -> Act {
        let found = match self.task.get() {
            Some(Look::Found(found)) => found,
            Some(Look::Elsewhere) => return Act::Say(devup::ELSEWHERE.to_owned(), Tone::Plain),
            None if self.task.running() || self.task.idle() => {
                return Act::Say(format!("{}, one moment", K::LOOKING), Tone::Plain);
            }
            _ => return Act::Say(NO_PLAN.to_owned(), Tone::Warn),
        };
        if !self.list.steps().iter().any(|step| step.open) {
            return Act::Say(K::IDLE.to_owned(), Tone::Good);
        }
        if self.list.chosen().is_empty() {
            let how = "Nothing is chosen: space chooses a step, * chooses them all";
            return Act::Say(how.to_owned(), Tone::Plain);
        }
        if let Some(running) = cx.running {
            return Act::Say(format!("Wait for \"{running}\" to end first"), Tone::Warn);
        }
        let ask = K::ask(found, &self.list);
        self.asked = self.list.chosen_ids();
        Act::Ask(ask)
    }

    /// Takes a new plan in.
    fn take_in(&mut self) {
        let steps = match self.task.get() {
            Some(Look::Found(found)) => K::steps(found),
            _ => Vec::new(),
        };
        self.list.set(steps);
    }
}

impl<K: Kind> View for PlanPage<K> {
    fn title(&self) -> String {
        K::TITLE.to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        match self.task.get() {
            Some(Look::Elsewhere) => Vec::new(),
            Some(Look::Found(_)) if !self.list.steps().is_empty() => {
                // Most useful first: a narrow screen cuts the row from the right.
                let mut hints = Vec::new();
                if self.any_open() {
                    hints.extend([hint("a", K::VERB), hint("space", "choose"), hint("*", "all")]);
                }
                hints.extend([hint("p", K::AGAIN), hint("↑↓", "move")]);
                hints
            }
            _ => vec![hint("p", K::AGAIN)],
        }
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.area = Rect::ZERO;
        let found = match self.task.get() {
            Some(Look::Found(found)) => found,
            Some(Look::Elsewhere) => return empty(f, area, devup::ELSEWHERE, ELSEWHERE_WHY),
            Some(Look::Failed(why)) => {
                let why = format!("{why}. Press p to try again.");
                return empty(f, area, "That did not work", &why);
            }
            // The thread ended without an answer.
            None if !self.task.running() && !self.task.idle() => {
                return empty(f, area, "The look did not come back", "Press p to try again.");
            }
            None => return waiting(f, area, K::LOOKING, cx.clock),
        };
        if self.list.steps().is_empty() {
            return empty(f, area, K::EMPTY.0, K::EMPTY.1);
        }
        let (name, rest) = top(area, 2);
        let mut title = heading(&format!("  {}", K::TITLE));
        title.spans.push(Span::raw("  "));
        title.spans.extend(K::head(found, &self.list));
        if self.task.running() {
            title.spans.push(Span::raw("  "));
            title.spans.push(accent(spinner(cx.clock)));
            title.spans.push(faint(" looking again"));
        } else if let Some(age) = self.task.age().map(|age| age.as_secs()).filter(|age| *age >= 60)
        {
            title.spans.push(faint(format!("  as of {} ago", ago(age))));
        }
        f.render_widget(Paragraph::new(vec![Line::default(), title]), name);

        let steps = u16::try_from(self.list.steps().len()).unwrap_or(u16::MAX);
        // The same height whichever step the cursor is on, so the list holds still.
        let most = if rest.height >= TALL { 6 } else { 4 };
        let under = most.min(rest.height.saturating_sub(steps.min(3)));
        // A short list has what there is to say right under it, not a screen away.
        let (list, rest) = top(rest, steps.min(rest.height.saturating_sub(under)));
        let (foot, _) = top(rest, under);
        self.area = list;
        // The whole of what the step under the cursor is, for when the row cut it.
        let about = self.list.current().map_or_default(|step| K::about(found, &step.id));
        self.list.draw(f, list, true);
        let width = usize::from(foot.width).saturating_sub(4);
        let mut lines = vec![Line::default()];
        lines.extend(
            about
                .iter()
                .flat_map(|line| fold(line, width))
                .take(usize::from(foot.height.saturating_sub(1)))
                .map(|line| Line::from(vec![faint("  "), muted(line)])),
        );
        f.render_widget(Paragraph::new(lines), foot);
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.elsewhere() {
            return match key.code {
                KeyCode::Char('a' | 'p') | KeyCode::Enter if !ctrl => {
                    Act::Say(devup::ELSEWHERE.to_owned(), Tone::Plain)
                }
                // `r` is the screen's: the other tabs still look again.
                _ => Act::Pass,
            };
        }
        if !self.list.steps().is_empty() && self.list.key(key) {
            return Act::Redraw;
        }
        if ctrl {
            return Act::Pass;
        }
        match key.code {
            KeyCode::Char('a') => self.ask(cx),
            // The question's sheet takes Enter for a yes, so an Enter that also
            // asked would ask and answer when it is held down. It only says how.
            KeyCode::Enter if self.any_open() => {
                Act::Say(format!("Press a to {} what is chosen", K::VERB), Tone::Plain)
            }
            KeyCode::Char('p') => {
                self.again();
                Act::Redraw
            }
            KeyCode::Char('r') => {
                self.again();
                // The rest of the screen looks again with it.
                Act::Refresh
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if !self.task.poll() {
            return Act::None;
        }
        self.take_in();
        Act::Redraw
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(tag) if *tag == K::ASK => {
                let ids = std::mem::take(&mut self.asked);
                if ids.is_empty() {
                    return Act::None;
                }
                let mut args: Vec<String> =
                    K::WORDS.iter().map(|word| (*word).to_owned()).collect();
                args.extend(ids.iter().cloned());
                Act::Run(Run {
                    title: K::running(&ids),
                    args,
                    tag: K::RUN,
                    party: K::PARTY,
                    ..Run::default()
                })
            }
            Reply::No(tag) if *tag == K::ASK => {
                self.asked.clear();
                Act::None
            }
            // However it ended, the machine may have changed: plan again, and
            // have the rest of the screen look again too.
            Reply::Ran(tag, _) if *tag == K::RUN => {
                self.afresh();
                Act::Refresh
            }
            // Another command of this tab ended. It may have been a restock
            // from the list of commands, so a plan that was made is made again.
            Reply::Ran(..) if !self.task.idle() && !self.elsewhere() => {
                self.afresh();
                Act::None
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        self.task.refresh(K::FRESH, self.look);
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.list.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if self.area.contains((x, y).into()) && self.list.click(y) {
            Act::Redraw
        } else {
            Act::None
        }
    }

    fn busy(&self) -> bool {
        self.task.running()
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        match self.task.get() {
            Some(Look::Elsewhere) => None,
            Some(Look::Found(found)) => K::badge(Some(found), cx),
            _ => K::badge(None, cx),
        }
    }

    fn commands(&self) -> Vec<(String, String)> {
        K::COMMANDS
            .iter()
            .map(|(name, about, _)| ((*name).to_owned(), (*about).to_owned()))
            .collect()
    }

    fn command(&mut self, index: usize, cx: &Cx<'_>) -> Act {
        if self.elsewhere() {
            return Act::Say(devup::ELSEWHERE.to_owned(), Tone::Plain);
        }
        match K::COMMANDS.get(index).map(|(_, _, what)| *what) {
            Some(Do::Again) => {
                self.again();
                Act::Redraw
            }
            Some(Do::All) => {
                if self.task.get().is_none() {
                    // No plan yet to choose from: make one, and say what then.
                    self.again();
                    let then = format!("{}. Press a when it is in.", K::LOOKING);
                    return Act::Say(then, Tone::Plain);
                }
                if !self.list.all_on() {
                    self.list.key(KeyEvent::new(KeyCode::Char('*'), KeyModifiers::NONE));
                }
                self.ask(cx)
            }
            None => Act::None,
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::{tabs, view::Risk},
    };

    /// Waits for the look a page started and takes it in.
    pub(crate) fn settle<K: Kind>(page: &mut PlanPage<K>, cx: &Cx<'_>) {
        while page.busy() {
            if matches!(page.tick(cx), Act::Redraw) {
                return;
            }
            std::thread::yield_now();
        }
    }

    /// A page that has looked with `look`.
    pub(crate) fn looked<K: Kind>(look: fn() -> Look<K::Found>, cx: &Cx<'_>) -> PlanPage<K> {
        let mut page = PlanPage::<K>::new(look);
        page.shown(cx);
        settle(&mut page, cx);
        page
    }

    /// What a page draws at a size, as one string with a line for each row.
    pub(crate) fn drawn<K: Kind>(
        page: &mut PlanPage<K>,
        width: u16,
        height: u16,
        cx: &Cx<'_>,
    ) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                let row: String = (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect();
                row.trim_end().to_owned() + "\n"
            })
            .collect()
    }

    /// What was drawn as words with one space between them, whatever the
    /// width folded them to.
    pub(crate) fn words(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// A key with no modifier.
    pub(crate) fn press<K: Kind>(page: &mut PlanPage<K>, code: KeyCode, cx: &Cx<'_>) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    /// A plan of two soups, one of which cannot be chosen.
    struct Soup;

    impl Kind for Soup {
        type Found = Vec<&'static str>;
        const TITLE: &'static str = "Soups";
        const LOOKING: &'static str = "Tasting";
        const VERB: &'static str = "cook";
        const AGAIN: &'static str = "taste again";
        const IDLE: &'static str = "Nothing to cook";
        const EMPTY: (&'static str, &'static str) = ("An empty pot", "Nothing was found.");
        const ASK: &'static str = "soup.ask";
        const RUN: &'static str = "soup.run";
        const FRESH: Duration = Duration::from_secs(60);
        const PARTY: bool = true;
        const WORDS: &'static [&'static str] = &["cook", "--apply"];
        const COMMANDS: &'static [(&'static str, &'static str, Do)] =
            &[("Taste again", "look", Do::Again), ("Cook it all", "all of it", Do::All)];

        fn steps(found: &Self::Found) -> Vec<Step> {
            found
                .iter()
                .map(|name| match *name {
                    "stock" => {
                        Step { id: "stock".into(), ..Step::shown("stock", "done", Tone::Good) }
                    }
                    name => Step::open(name, name, "a soup"),
                })
                .collect()
        }

        fn head(found: &Self::Found, list: &PlanList) -> Vec<Span<'static>> {
            vec![faint(format!("{} soups, {}", found.len(), list.summary()))]
        }

        fn about(_found: &Self::Found, id: &str) -> Vec<String> {
            vec![format!("All about {id}.")]
        }

        fn ask(_found: &Self::Found, list: &PlanList) -> Ask {
            list.ask("Cook?", "Cook", Self::ASK)
        }

        fn running(ids: &[String]) -> String {
            format!("Cook {}", ids.len())
        }

        // The shape is the trait's: a kind may also answer from the screen's last look.
        #[allow(clippy::single_option_map)]
        fn badge(found: Option<&Self::Found>, _cx: &Cx<'_>) -> Option<(String, Tone)> {
            found.map(|found| (found.len().to_string(), Tone::Warn))
        }
    }

    fn soups() -> Look<Vec<&'static str>> {
        Look::Found(vec!["leek", "stock", "onion"])
    }

    #[test]
    fn it_waits_then_shows_the_plan_with_everything_chosen() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = PlanPage::<Soup>::new(soups);
        assert!(drawn(&mut page, 60, 12, &cx).contains("Tasting"));
        assert_eq!(page.badge(&cx), None);
        page.shown(&cx);
        assert!(page.busy());
        settle(&mut page, &cx);
        let text = drawn(&mut page, 60, 12, &cx);
        assert!(text.contains("  SOUPS  3 soups, all 2 chosen"), "{text}");
        assert!(text.contains("▌◉ leek   a soup"), "{text}");
        assert!(text.contains(" ✓ stock  done"), "{text}");
        assert!(text.contains("  All about leek."), "{text}");
        assert_eq!(page.badge(&cx), Some(("3".to_owned(), Tone::Warn)));
        // A narrow screen cuts the hints from the right: the key that acts comes first.
        let keys: Vec<&str> = page.hints(&cx).iter().map(|hint| hint.keys).collect();
        assert_eq!(keys, ["a", "space", "*", "p", "↑↓"]);
        // Coming back into sight does not look again while the plan is fresh.
        page.shown(&cx);
        assert!(!page.busy());
    }

    #[test]
    fn a_yes_runs_exactly_what_was_asked_about() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Soup>(soups, &cx);
        // Nothing runs on the way to the question.
        assert!(matches!(press(&mut page, KeyCode::Char(' '), &cx), Act::Redraw));
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!("it asks") };
        assert_eq!((ask.title.as_str(), ask.tag, ask.risk), ("Cook?", "soup.ask", Risk::Changes));
        assert_eq!(ask.lines, ["onion: a soup"]);
        // The choice changes after the question was put: the yes is for the question.
        press(&mut page, KeyCode::Char('*'), &cx);
        let Act::Run(run) = page.reply(&Reply::Yes("soup.ask"), &cx) else { panic!("it runs") };
        assert_eq!(run.args, ["cook", "--apply", "onion"]);
        assert_eq!((run.title.as_str(), run.tag, run.party), ("Cook 1", "soup.run", true));
        assert_eq!(run.program, None, "stockpot itself");
        // One yes, one run.
        assert!(matches!(page.reply(&Reply::Yes("soup.ask"), &cx), Act::None));
        // A no forgets the question, and somebody else's answers are not ours.
        press(&mut page, KeyCode::Char('a'), &cx);
        assert!(matches!(page.reply(&Reply::No("soup.ask"), &cx), Act::None));
        assert!(matches!(page.reply(&Reply::Yes("soup.ask"), &cx), Act::None));
        assert!(matches!(page.reply(&Reply::Yes("other.ask"), &cx), Act::None));
        assert!(!page.busy());
    }

    #[test]
    fn another_command_of_the_tab_ending_makes_the_plan_again() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        // A page that never looked has no plan to make again.
        let mut page = PlanPage::<Soup>::new(soups);
        assert!(matches!(page.reply(&Reply::Ran("command.ran", Some(0)), &cx), Act::None));
        assert!(!page.busy());
        page.shown(&cx);
        settle(&mut page, &cx);
        assert!(matches!(page.reply(&Reply::Ran("command.ran", Some(0)), &cx), Act::None));
        assert!(page.busy());
    }

    #[test]
    fn after_the_run_it_plans_again_and_the_screen_looks_again() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Soup>(soups, &cx);
        for code in [Some(0), Some(1), None] {
            assert!(matches!(page.reply(&Reply::Ran("soup.run", code), &cx), Act::Refresh));
            assert!(page.busy(), "{code:?}");
            settle(&mut page, &cx);
        }
        assert!(matches!(press(&mut page, KeyCode::Char('p'), &cx), Act::Redraw));
        assert!(page.busy());
        settle(&mut page, &cx);
        assert!(matches!(press(&mut page, KeyCode::Char('r'), &cx), Act::Refresh));
        assert!(page.busy());
    }

    #[test]
    fn it_says_why_there_is_no_question() {
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        let said = |act: Act| match act {
            Act::Say(text, tone) => (text, tone),
            _ => panic!("it says so"),
        };
        // No plan yet.
        let mut page = PlanPage::<Soup>::new(soups);
        assert_eq!(said(press(&mut page, KeyCode::Char('a'), &cx)).0, "Tasting, one moment");
        // Nothing chosen.
        let mut page = looked::<Soup>(soups, &cx);
        press(&mut page, KeyCode::Char('*'), &cx);
        let (text, _) = said(press(&mut page, KeyCode::Char('a'), &cx));
        assert!(text.starts_with("Nothing is chosen"), "{text}");
        // Nothing that could be chosen.
        let mut page = looked::<Soup>(|| Look::Found(vec!["stock"]), &cx);
        assert_eq!(
            said(press(&mut page, KeyCode::Char('a'), &cx)),
            ("Nothing to cook".to_owned(), Tone::Good)
        );
        let keys: Vec<&str> = page.hints(&cx).iter().map(|hint| hint.keys).collect();
        assert_eq!(keys, ["p", "↑↓"]);
        // Another command is in the terminal.
        let mut page = looked::<Soup>(soups, &cx);
        cx.running = Some("Back up");
        let (text, tone) = said(press(&mut page, KeyCode::Char('a'), &cx));
        assert_eq!((text.as_str(), tone), ("Wait for \"Back up\" to end first", Tone::Warn));
    }

    #[test]
    fn enter_only_says_which_key_asks() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        // The sheet takes Enter for a yes, so an Enter held down would ask and
        // answer in one go. The question is put by `a` alone.
        let mut page = looked::<Soup>(soups, &cx);
        let Act::Say(text, tone) = press(&mut page, KeyCode::Enter, &cx) else {
            panic!("it only says how")
        };
        assert_eq!((text.as_str(), tone), ("Press a to cook what is chosen", Tone::Plain));
        assert!(matches!(page.reply(&Reply::Yes("soup.ask"), &cx), Act::None), "nothing was asked");
        // With nothing to choose there is nothing to say.
        let mut page = looked::<Soup>(|| Look::Found(vec!["stock"]), &cx);
        assert!(matches!(press(&mut page, KeyCode::Enter, &cx), Act::Pass));
    }

    #[test]
    fn a_look_under_way_is_not_started_again_by_a_key() {
        use std::{
            sync::atomic::{AtomicBool, AtomicUsize, Ordering},
            time::Instant,
        };
        static LOOKS: AtomicUsize = AtomicUsize::new(0);
        static OPEN: AtomicBool = AtomicBool::new(false);
        fn slow() -> Look<Vec<&'static str>> {
            LOOKS.fetch_add(1, Ordering::SeqCst);
            while !OPEN.load(Ordering::SeqCst) {
                std::thread::yield_now();
            }
            Look::Found(vec!["leek"])
        }
        /// Waits until that many looks have started, and says how many have.
        fn started(want: usize) -> usize {
            let until = Instant::now() + Duration::from_secs(60);
            while LOOKS.load(Ordering::SeqCst) < want {
                assert!(Instant::now() < until, "look {want} never started");
                std::thread::yield_now();
            }
            LOOKS.load(Ordering::SeqCst)
        }
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = PlanPage::<Soup>::new(slow);
        page.shown(&cx);
        assert_eq!(started(1), 1);
        // A look can walk whole caches: a key held down does not start one a press.
        press(&mut page, KeyCode::Char('p'), &cx);
        press(&mut page, KeyCode::Char('r'), &cx);
        page.command(0, &cx);
        page.command(1, &cx);
        assert!(page.busy());
        // A command that just ended changed the machine under the look, so
        // that one does start another.
        page.reply(&Reply::Ran("soup.run", Some(0)), &cx);
        assert_eq!(started(2), 2);
        OPEN.store(true, Ordering::SeqCst);
        settle(&mut page, &cx);
        assert_eq!(LOOKS.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn elsewhere_it_says_so_and_runs_nothing() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Soup>(|| Look::Elsewhere, &cx);
        let text = drawn(&mut page, 80, 16, &cx);
        assert!(text.contains(devup::ELSEWHERE), "{text}");
        assert!(words(&text).contains("nothing on this page will run"), "{text}");
        assert_eq!(page.hints(&cx), Vec::<Hint>::new());
        assert_eq!(page.badge(&cx), None);
        for code in [KeyCode::Char('a'), KeyCode::Enter, KeyCode::Char('p')] {
            assert!(matches!(press(&mut page, code, &cx), Act::Say(..)), "{code:?}");
        }
        assert!(matches!(press(&mut page, KeyCode::Char(' '), &cx), Act::Pass));
        // `r` is left to the screen, which has the other tabs look again.
        assert!(matches!(press(&mut page, KeyCode::Char('r'), &cx), Act::Pass));
        assert!(matches!(page.command(0, &cx), Act::Say(..)));
        assert!(matches!(page.command(1, &cx), Act::Say(..)));
        assert!(matches!(page.reply(&Reply::Yes("soup.ask"), &cx), Act::None));
        assert!(matches!(page.reply(&Reply::Ran("command.ran", Some(0)), &cx), Act::None));
        assert!(!page.busy(), "it does not even look again");
    }

    #[test]
    fn a_look_that_failed_or_found_nothing_says_so() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Soup>(|| Look::Failed("the manifest is not JSON".into()), &cx);
        let text = drawn(&mut page, 80, 12, &cx);
        assert!(text.contains("That did not work"), "{text}");
        assert!(text.contains("the manifest is not JSON. Press p to try again."), "{text}");
        let Act::Say(text, tone) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!() };
        assert_eq!((text.as_str(), tone), (NO_PLAN, Tone::Warn));
        let mut page = looked::<Soup>(|| Look::Found(Vec::new()), &cx);
        assert!(drawn(&mut page, 80, 12, &cx).contains("An empty pot"));
        let mut page = looked::<Soup>(|| panic!("on purpose"), &cx);
        assert!(drawn(&mut page, 80, 12, &cx).contains("The look did not come back"));
    }

    #[test]
    fn the_palette_plans_again_or_chooses_everything_and_asks() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = PlanPage::<Soup>::new(soups);
        let names: Vec<String> = page.commands().into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["Taste again", "Cook it all"]);
        // Before there is a plan it makes one, and says what to press then.
        assert!(matches!(page.command(1, &cx), Act::Say(..)));
        assert!(page.busy());
        settle(&mut page, &cx);
        press(&mut page, KeyCode::Char(' '), &cx);
        let Act::Ask(ask) = page.command(1, &cx) else { panic!("it asks") };
        assert_eq!(ask.lines, ["leek: a soup", "onion: a soup"]);
        assert!(matches!(page.command(0, &cx), Act::Redraw));
        assert!(page.busy());
        assert!(matches!(page.command(7, &cx), Act::None));
    }

    #[test]
    fn it_draws_at_any_size_and_leaves_the_shell_its_keys() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let looks: [fn() -> Look<Vec<&'static str>>; 4] =
            [soups, || Look::Elsewhere, || Look::Failed("no".into()), || Look::Found(Vec::new())];
        for look in looks {
            let mut page = looked::<Soup>(look, &cx);
            for (width, height) in [(1, 1), (34, 6), (50, 12), (80, 24), (132, 43), (220, 70)] {
                drawn(&mut page, width, height, &cx);
            }
            for code in [
                KeyCode::Char('1'),
                KeyCode::Char('9'),
                KeyCode::Tab,
                KeyCode::BackTab,
                KeyCode::Char('?'),
                KeyCode::Char(':'),
                KeyCode::Char('q'),
                KeyCode::Char('t'),
                KeyCode::Char('['),
                KeyCode::Char(']'),
                KeyCode::Esc,
                KeyCode::Left,
                KeyCode::Char('l'),
            ] {
                assert!(matches!(press(&mut page, code, &cx), Act::Pass), "{code:?}");
            }
            let ctrl = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
            assert!(matches!(page.key(ctrl, &cx), Act::Pass));
        }
    }

    #[test]
    fn the_mouse_moves_the_cursor_and_turns_a_step() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Soup>(soups, &cx);
        drawn(&mut page, 60, 12, &cx);
        // Rows 0 and 1 are the heading, the steps start on row 2.
        assert!(matches!(page.click(5, 4, &cx), Act::Redraw));
        assert_eq!(page.list.current().map(|step| step.id.as_str()), Some("onion"));
        assert!(matches!(page.click(5, 4, &cx), Act::Redraw));
        assert_eq!(page.list.chosen_ids(), ["leek"]);
        assert!(matches!(page.click(5, 0, &cx), Act::None), "the heading is not a step");
        page.wheel(false);
        assert_eq!(page.list.current().map(|step| step.id.as_str()), Some("leek"));
    }
}
