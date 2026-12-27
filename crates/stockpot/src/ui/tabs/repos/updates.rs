//! The Updates section: Renovate's pull requests across the repositories,
//! as a plan. The ready ones are chosen, a ready major waits to be chosen,
//! and the rest are shown with why they are not ready.
//!
//! `a` lists the merges again and asks for the word `merge`, because a
//! merge cannot be taken back. Then `stockpot skim updates ... --apply`
//! runs inside the screen, one repository after the other, each with the
//! digest of the plan that was shown, so that a repository that changed in
//! between is refused and not merged blind.

use std::collections::VecDeque;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
};
use skim::{
    model::{Kind, PullSummary, Readiness, Repo},
    plan::{self, Ground, MergeOptions, Plan},
    show::command_line,
};

use super::{
    common::{asked, pull_about, ready_cell, run, state_dir, update_cell},
    listing::{foot, head, with_foot},
    pull::PullPage,
    repo::RepoPage,
    store::{Shared, Store},
};
use crate::ui::{
    kit::{
        draw::{self, waiting},
        plan::{PlanList, Step},
        text::plain,
    },
    view::{Act, Ask, Cx, Hint, Reply, Risk, Tone, View, hint},
};

const MERGE: &str = "repos.updates.merge";
const RAN: &str = "repos.updates.ran";

/// What a row of the plan is about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum What {
    /// A repository's own row, over its updates.
    Repo(String),
    /// One update: the repository and the pull request's number.
    Pull(String, u64),
}

/// Whether an update is a major one, which is never chosen for a person.
fn is_major(pull: &PullSummary) -> bool {
    pull.update.as_ref().is_some_and(|update| update.kind == Kind::Major || update.major)
}

/// Whether skim can tell what kind of update it is. One it cannot is
/// looked at and merged by number, never in a batch.
fn is_known(pull: &PullSummary) -> bool {
    pull.update.as_ref().is_some_and(|update| update.kind != Kind::Other)
}

fn id(slug: &str, number: u64) -> String {
    format!("{slug}#{number}")
}

/// The rows of the plan, and what each is about.
fn steps(store: &Store) -> (Vec<Step>, Vec<What>) {
    let (mut steps, mut what) = (Vec::new(), Vec::new());
    for repo in store.repos.iter().filter(|repo| !repo.updates.is_empty()) {
        let slug = repo.slug();
        let ready = repo.ready_updates();
        steps.push(Step::shown(
            slug.clone(),
            format!("{ready} of {} ready", repo.updates.len()),
            Tone::Plain,
        ));
        what.push(What::Repo(slug.clone()));
        for pull in &repo.updates {
            // Set in under its repository's row.
            let name = format!("  #{} {}", pull.number, plain(&pull.title));
            let kind = update_cell(pull);
            let why = plain(&pull.readiness.why);
            let (word, tone) = ready_cell(pull);
            let ready = pull.readiness.state == Readiness::Ready;
            let step = if ready && !is_known(pull) {
                Step::shown(
                    name,
                    "ready, but skim cannot tell what kind of update it is: open it and merge it by itself",
                    Tone::Warn,
                )
                .with_right("held")
            } else if ready {
                let detail = if kind.is_empty() { why } else { format!("{kind} · {why}") };
                let step = Step::open(id(&slug, pull.number), name, detail).risking(Risk::Destroys);
                if is_major(pull) {
                    step.off().with_right("major: space chooses it")
                } else {
                    step.with_right("ready")
                }
            } else {
                let detail = if kind.is_empty() { why } else { format!("{kind} · {why}") };
                Step::shown(name, detail, tone).with_right(word)
            };
            steps.push(step);
            what.push(What::Pull(slug.clone(), pull.number));
        }
    }
    (steps, what)
}

/// The number of the pull request a step of a plan merges.
const fn merged(step: &plan::Step) -> Option<u64> {
    match &step.ground {
        Ground::Pull { number, .. } => Some(*number),
        _ => None,
    }
}

/// The commands that merge the pull requests `chosen` of `repo`, with the
/// steps they take. One `skim updates` when what is chosen is what that
/// command would merge by itself; one `skim pr` each otherwise.
fn commands(repo: &Repo, chosen: &[u64]) -> (Vec<Vec<String>>, Vec<plan::Step>) {
    let typed = |major: bool| {
        let mut words: Vec<String> =
            ["skim", "updates", &repo.slug(), "--merge-ready"].map(str::to_owned).to_vec();
        if major {
            words.push("--include-major".to_owned());
        }
        words
    };
    let planned = |major: bool| -> Plan {
        plan::merge_ready(
            std::slice::from_ref(repo),
            MergeOptions { include_major: major, method: None },
            &typed(major),
        )
    };
    let same = |plan: &Plan| {
        let mut numbers: Vec<u64> = plan.steps.iter().filter_map(merged).collect();
        let mut wanted = chosen.to_vec();
        numbers.sort_unstable();
        wanted.sort_unstable();
        numbers == wanted
    };
    let (plain_plan, with_major) = (planned(false), planned(true));
    if same(&plain_plan) {
        return (vec![plain_plan.command], plain_plan.steps);
    }
    if same(&with_major) {
        return (vec![with_major.command], with_major.steps);
    }
    let steps: Vec<plan::Step> = with_major
        .steps
        .into_iter()
        .filter(|step| merged(step).is_some_and(|number| chosen.contains(&number)))
        .collect();
    (steps.iter().map(|step| step.command.clone()).collect(), steps)
}

/// The updates of every repository, as one plan.
pub struct Updates {
    store: Shared,
    list: PlanList,
    what: Vec<What>,
    /// The store's version the plan was made from.
    seen: Option<u64>,
    /// The commands the last question was about.
    asked: Vec<Vec<String>>,
    /// The commands that are still to run, and how many there were.
    queue: VecDeque<Vec<String>>,
    total: usize,
    list_area: Rect,
}

impl Updates {
    /// The section over `store`.
    pub fn new(store: Shared) -> Self {
        Self {
            store,
            list: PlanList::default(),
            what: Vec::new(),
            seen: None,
            asked: Vec::new(),
            queue: VecDeque::new(),
            total: 0,
            list_area: Rect::default(),
        }
    }

    /// Makes the plan again when the repositories were read again.
    fn fit(&mut self) {
        let store = self.store.borrow();
        if self.seen == Some(store.version) {
            return;
        }
        let (steps, what) = steps(&store);
        self.list.set(steps);
        self.what = what;
        self.seen = Some(store.version);
    }

    /// What the cursor's row is about.
    fn here(&self) -> Option<&What> {
        let current = self.list.current()?;
        // Two rows can read the same, so the row's own place decides.
        let at = self.list.steps().iter().position(|step| std::ptr::eq(step, current))?;
        self.what.get(at)
    }

    fn open(&self) -> Act {
        match self.here() {
            Some(What::Repo(slug)) => {
                Act::Push(Box::new(RepoPage::new(self.store.clone(), slug.clone())))
            }
            Some(What::Pull(slug, number)) => match slug.split_once('/') {
                Some((owner, repo)) => {
                    Act::Push(Box::new(PullPage::new(owner, repo, *number, state_dir())))
                }
                None => Act::None,
            },
            None => Act::None,
        }
    }

    /// The question before anything merges: every merge again, by name,
    /// and the commands that would do them.
    fn ask(&mut self, cx: &Cx<'_>) -> Act {
        if cx.offline {
            return Act::Say(
                "Offline: nothing is sent to GitHub. Start the screen without --offline to merge."
                    .to_owned(),
                Tone::Warn,
            );
        }
        if cx.running.is_some() || !self.queue.is_empty() {
            return Act::Say(
                "A command is still running: wait for it to end.".to_owned(),
                Tone::Plain,
            );
        }
        let store = self.store.borrow();
        let chosen = self.list.chosen_ids();
        if chosen.is_empty() {
            return Act::Say(
                "Nothing is chosen: space chooses an update that is ready.".to_owned(),
                Tone::Plain,
            );
        }
        let (mut lines, mut runs) = (Vec::new(), Vec::new());
        let mut merges = 0_usize;
        for repo in &store.repos {
            let slug = repo.slug();
            let numbers: Vec<u64> = repo
                .updates
                .iter()
                .map(|pull| pull.number)
                .filter(|number| chosen.contains(&id(&slug, *number)))
                .collect();
            if numbers.is_empty() {
                continue;
            }
            let (commands, steps) = commands(repo, &numbers);
            merges = merges.saturating_add(steps.len());
            for step in &steps {
                lines.push(plain(&step.title));
                lines.push(format!("{} {}", plain(&step.detail), plain(&step.risk)));
            }
            runs.extend(commands);
        }
        if runs.is_empty() {
            return Act::Say(
                "None of what is chosen can merge now: r reads again.".to_owned(),
                Tone::Warn,
            );
        }
        lines.push("A merge cannot be taken back. Revert it with a new pull request.".to_owned());
        lines.extend(runs.iter().map(|words| format!("Runs: {}", command_line(words))));
        self.asked = runs;
        Act::Ask(Ask {
            title: format!(
                "Merge {merges} update{} on GitHub?",
                if merges == 1 { "" } else { "s" }
            ),
            lines: asked(&lines),
            risk: Risk::Destroys,
            yes: "Merge".to_owned(),
            word: Some("merge".to_owned()),
            tag: MERGE,
        })
    }

    /// Runs the next command of the queue, when there is one.
    fn next(&mut self) -> Act {
        let Some(words) = self.queue.pop_front() else { return Act::None };
        let done = self.total.saturating_sub(self.queue.len());
        let title = if self.total > 1 {
            format!("Merge updates ({done} of {})", self.total)
        } else {
            "Merge updates".to_owned()
        };
        run(title, &words, RAN)
    }
}

impl View for Updates {
    fn title(&self) -> String {
        "Updates".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        if self.list.steps().is_empty() {
            return vec![hint("r", "read again")];
        }
        let mut hints = vec![hint("↑↓", "move"), hint("space", "choose"), hint("enter", "open")];
        if !self.list.chosen().is_empty() {
            hints.push(hint("a", "merge the chosen"));
        }
        hints.push(hint("r", "read again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.fit();
        let store = self.store.borrow();
        if self.list.steps().is_empty() {
            match &store.trouble {
                Some(trouble) if store.repos.is_empty() => trouble.draw(f, area),
                _ if store.repos.is_empty() => {
                    waiting(f, area, "Reading your repositories", cx.clock)
                }
                _ => draw::empty(
                    f,
                    area,
                    "No updates waiting",
                    &format!(
                        "Renovate has no pull request open in the {} repositories that were read. r reads them again.",
                        store.repos.len()
                    ),
                ),
            }
            return;
        }
        let mut note = vec![self.list.summary()];
        let status = store.status(cx.offline);
        if !status.is_empty() {
            note.push(status);
        }
        let rest = head(f, area, "updates from renovate", &note.join(" · "));
        let (list, under) = with_foot(rest, 4, 3);
        self.list_area = list;
        let said = match self.here() {
            Some(What::Repo(slug)) => vec![format!("{slug}. Enter opens the repository's page.")],
            Some(What::Pull(slug, number)) => store
                .repo(slug)
                .and_then(|repo| repo.updates.iter().find(|pull| pull.number == *number))
                .map(|pull| {
                    let mut said = pull_about(pull);
                    said.push(
                        if self.list.current().is_some_and(|step| step.open) {
                            "space chooses it or leaves it out; a merges what is chosen; enter opens it."
                        } else {
                            "It cannot be chosen as it stands. Enter opens it."
                        }
                        .to_owned(),
                    );
                    said
                })
                .unwrap_or_default(),
            None => Vec::new(),
        };
        drop(store);
        self.list.draw(f, list, true);
        foot(f, under, &said);
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        self.fit();
        if self.list.steps().is_empty() {
            return match key.code {
                KeyCode::Char('r') => {
                    self.store.borrow_mut().look(cx.dir, cx.offline, true);
                    Act::Refresh
                }
                _ => Act::Pass,
            };
        }
        match key.code {
            KeyCode::Enter => self.open(),
            KeyCode::Char('a') => self.ask(cx),
            KeyCode::Char('r') => {
                self.store.borrow_mut().look(cx.dir, cx.offline, true);
                Act::Refresh
            }
            _ if self.list.key(key) => Act::Redraw,
            _ => Act::Pass,
        }
    }

    fn reply(&mut self, reply: &Reply, cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(MERGE) => {
                self.queue = std::mem::take(&mut self.asked).into();
                self.total = self.queue.len();
                self.next()
            }
            Reply::No(MERGE) => {
                self.asked.clear();
                Act::None
            }
            Reply::Ran(RAN, code) => {
                if *code == Some(0) && !self.queue.is_empty() {
                    return self.next();
                }
                let left = self.queue.len();
                self.queue.clear();
                // Whatever merged, the repositories read differently now.
                self.store.borrow_mut().look(cx.dir, cx.offline, true);
                if left > 0 {
                    Act::Say(
                        format!("Stopped there: {left} more command(s) were not run."),
                        Tone::Warn,
                    )
                } else {
                    Act::Redraw
                }
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, cx: &Cx<'_>) -> Act {
        self.store.borrow_mut().look(cx.dir, cx.offline, false);
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.list.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if self.list_area.contains((x, y).into()) && self.list.click(y) {
            Act::Redraw
        } else {
            Act::None
        }
    }

    fn badge(&self, _cx: &Cx<'_>) -> Option<(String, Tone)> {
        let ready: usize = self.store.borrow().repos.iter().map(Repo::ready_updates).sum();
        (ready > 0).then(|| (ready.to_string(), Tone::Warn))
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;
    use skim::model::{CiState, Update};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::{
            kit::text::cells,
            tabs::{
                self,
                repos::{
                    fixtures::{screen, whole},
                    store::tests::{repo, update},
                },
            },
        },
    };

    fn major(number: u64) -> PullSummary {
        PullSummary {
            update: Some(Update { kind: Kind::Major, major: true, change: "1 to 2".into() }),
            ..update(number, "Update clap to v5", Readiness::Ready, "Every check passed.")
        }
    }

    fn store() -> Shared {
        Store::with(vec![
            repo(
                "busy",
                CiState::Passing,
                vec![
                    update(4, "Update serde", Readiness::Ready, "Every check passed."),
                    update(5, "Update tokio", Readiness::ChecksFailed, "A check failed: test."),
                    major(6),
                    PullSummary {
                        update: Some(Update {
                            kind: Kind::Other,
                            major: false,
                            change: String::new(),
                        }),
                        ..update(7, "Update something", Readiness::Ready, "Every check passed.")
                    },
                ],
            ),
            repo("calm", CiState::Passing, vec![update(2, "Update jiff", Readiness::Ready, "ok")]),
            repo("quiet", CiState::Passing, vec![]),
        ])
        .shared()
    }

    fn online<'a>(snapshot: &'a Snapshot) -> Cx<'a> {
        Cx { offline: false, ..tabs::test_cx(snapshot) }
    }

    fn press(page: &mut Updates, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn the_ready_ones_are_chosen_a_major_waits_and_the_rest_say_why() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = Updates::new(store());
        let text = screen(&mut page, &cx, 140, 24).join("\n");
        for part in [
            "UPDATES FROM RENOVATE",
            "2 of 3 chosen",
            "o/busy",
            "3 of 4 ready",
            "◉   #4 Update serde",
            "✗   #5 Update tokio",
            "checks failed",
            "○   #6 Update clap to v5",
            "major: space chooses it",
            "!   #7 Update something",
            "held",
            "o/calm",
            "◉   #2 Update jiff",
        ] {
            assert!(text.contains(part), "{part}:\n{text}");
        }
        assert!(!text.contains("o/quiet"), "a repository with no update has no row: {text}");
        assert_eq!(page.list.chosen_ids(), ["o/busy#4", "o/calm#2"]);
        assert_eq!(page.badge(&cx), Some(("4".to_owned(), Tone::Warn)));
        for (width, height) in [(34, 6), (70, 18), (100, 30), (220, 70)] {
            screen(&mut page, &cx, width, height);
        }
        // What is not ready cannot be chosen, whatever is pressed.
        press(&mut page, &cx, KeyCode::Down);
        press(&mut page, &cx, KeyCode::Down);
        press(&mut page, &cx, KeyCode::Char(' '));
        assert_eq!(page.list.chosen_ids(), ["o/busy#4", "o/calm#2"]);
    }

    #[test]
    fn a_lists_the_merges_asks_for_the_word_and_runs_one_command_a_repository() {
        let snapshot = Snapshot::default();
        let mut page = Updates::new(store());
        // Offline, nothing is asked and nothing would be sent.
        let offline = tabs::test_cx(&snapshot);
        screen(&mut page, &offline, 140, 24);
        assert!(matches!(press(&mut page, &offline, KeyCode::Char('a')), Act::Say(_, Tone::Warn)));

        let cx = online(&snapshot);
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let lines = whole(&ask.lines);
        assert!(ask.lines.iter().all(|row| cells(row) <= 56), "{:?}", ask.lines);
        assert_eq!(ask.title, "Merge 2 updates on GitHub?");
        assert_eq!(
            (ask.tag, ask.risk, ask.word.as_deref()),
            (MERGE, Risk::Destroys, Some("merge"))
        );
        assert_eq!(lines[0], "merge o/busy#4 (squash): Update serde");
        assert!(
            lines.iter().any(|line| line == "merge o/calm#2 (squash): Update jiff"),
            "{:?}",
            lines
        );
        let runs: Vec<&String> = lines.iter().filter(|line| line.starts_with("Runs: ")).collect();
        assert_eq!(runs.len(), 2, "{:?}", lines);
        assert!(
            runs[0]
                .starts_with("Runs: stockpot skim updates o/busy --merge-ready --apply --expect "),
            "{}",
            runs[0]
        );
        // No means nothing runs, and a yes that was not asked for runs nothing.
        assert!(matches!(page.reply(&Reply::No(MERGE), &cx), Act::None));
        assert!(matches!(page.reply(&Reply::Yes(MERGE), &cx), Act::None));

        let Act::Ask(_) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let Act::Run(first) = page.reply(&Reply::Yes(MERGE), &cx) else { panic!("runs") };
        assert_eq!(first.title, "Merge updates (1 of 2)");
        assert_eq!(first.program, None, "stockpot itself");
        assert_eq!(&first.args[..4], ["skim", "updates", "o/busy", "--merge-ready"]);
        assert_eq!(first.args[4], "--apply");
        // While they run, a second plan is not started.
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(..)));
        // The second starts when the first ended well.
        let Act::Run(second) = page.reply(&Reply::Ran(RAN, Some(0)), &cx) else {
            panic!("goes on")
        };
        assert_eq!(&second.args[..3], ["skim", "updates", "o/calm"]);
        assert!(matches!(page.reply(&Reply::Ran("someone.else", Some(0)), &cx), Act::None));
    }

    #[test]
    fn a_command_that_fails_stops_the_rest() {
        let snapshot = Snapshot::default();
        let cx = online(&snapshot);
        let mut page = Updates::new(store());
        screen(&mut page, &cx, 140, 24);
        press(&mut page, &cx, KeyCode::Char('a'));
        let Act::Run(_) = page.reply(&Reply::Yes(MERGE), &cx) else { panic!("runs") };
        // The store is offline in a test (it has no directory to read for), so nothing is read here.
        let offline = tabs::test_cx(&snapshot);
        let Act::Say(said, Tone::Warn) = page.reply(&Reply::Ran(RAN, Some(1)), &offline) else {
            panic!()
        };
        assert_eq!(said, "Stopped there: 1 more command(s) were not run.");
        assert!(page.queue.is_empty());
    }

    #[test]
    fn a_major_that_was_chosen_is_asked_for_by_name() {
        let snapshot = Snapshot::default();
        let cx = online(&snapshot);
        let mut page = Updates::new(store());
        screen(&mut page, &cx, 140, 24);
        // Down to the major, and choose it: with every ready one of the
        // repository chosen, one command with --include-major does it.
        for _ in 0..3 {
            press(&mut page, &cx, KeyCode::Down);
        }
        press(&mut page, &cx, KeyCode::Char(' '));
        assert_eq!(page.list.chosen_ids(), ["o/busy#4", "o/busy#6", "o/calm#2"]);
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let lines = whole(&ask.lines);
        assert!(ask.lines.iter().all(|row| cells(row) <= 56), "{:?}", ask.lines);
        assert_eq!(ask.title, "Merge 3 updates on GitHub?");
        assert!(
            lines.iter().any(|l| l.starts_with(
                "Runs: stockpot skim updates o/busy --merge-ready --include-major --apply"
            )),
            "{:?}",
            lines
        );

        // Leave the patch update out: what is left is not what either
        // command would merge by itself, so the major is merged by number.
        press(&mut page, &cx, KeyCode::Home);
        press(&mut page, &cx, KeyCode::Down);
        press(&mut page, &cx, KeyCode::Char(' '));
        assert_eq!(page.list.chosen_ids(), ["o/busy#6", "o/calm#2"]);
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let lines = whole(&ask.lines);
        assert!(ask.lines.iter().all(|row| cells(row) <= 56), "{:?}", ask.lines);
        let by_number =
            lines.iter().find(|l| l.starts_with("Runs: stockpot skim pr o/busy#6 ")).unwrap();
        assert!(
            by_number.contains("--merge=squash --head ") && by_number.ends_with("--apply"),
            "{by_number}"
        );
        // Nothing chosen, nothing asked.
        press(&mut page, &cx, KeyCode::Char('*'));
        press(&mut page, &cx, KeyCode::Char('*'));
        if !page.list.chosen_ids().is_empty() {
            press(&mut page, &cx, KeyCode::Char('*'));
        }
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(..)));
    }

    #[test]
    fn enter_opens_the_pull_request_or_the_repository() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = Updates::new(store());
        screen(&mut page, &cx, 140, 24);
        let Act::Push(repo) = press(&mut page, &cx, KeyCode::Enter) else { panic!("opens") };
        assert_eq!(repo.title(), "o/busy");
        press(&mut page, &cx, KeyCode::Down);
        let Act::Push(pull) = press(&mut page, &cx, KeyCode::Enter) else { panic!("opens") };
        assert_eq!(pull.title(), "o/busy#4");
        // Left and right are the sections': the page passes them on.
        assert!(matches!(press(&mut page, &cx, KeyCode::Right), Act::Pass));
    }

    #[test]
    fn nothing_to_show_says_why() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page =
            Updates::new(Store::with(vec![repo("quiet", CiState::Passing, vec![])]).shared());
        let text = screen(&mut page, &cx, 100, 16).join("\n");
        assert!(text.contains("No updates waiting"), "{text}");
        assert_eq!(page.badge(&cx), None);
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Pass));
        let mut empty = Updates::new(Store::with(Vec::new()).shared());
        let text = screen(&mut empty, &cx, 100, 16).join("\n");
        assert!(text.contains("Reading your repositories"), "{text}");
    }
}
