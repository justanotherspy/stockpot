//! The Security section: the posture checks of every repository that do not
//! pass, with why each matters and what puts it right.
//!
//! A check that one request can fix is a step of a plan, off until it is
//! chosen: a setting of a repository is its owner's to change, never the
//! screen's guess. `a` lists the fixes again and asks, then
//! `stockpot skim secure OWNER/NAME --fix ... --apply` runs inside the
//! screen, one repository after the other, each with the digest of the plan
//! that was shown.

use std::collections::VecDeque;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
};
use skim::{
    model::{Check, Repo, Verdict},
    plan,
    show::command_line,
};

use super::{
    common::{asked, run},
    listing::{foot, head, with_foot},
    repo::{RepoPage, by_need, check_about, check_tone},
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

const FIX: &str = "repos.secure.fix";
const RAN: &str = "repos.secure.ran";

/// What a row of the plan is about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum What {
    /// A repository's own row, over its checks.
    Repo(String),
    /// One check: the repository and the check's id.
    Check(String, String),
}

fn id(slug: &str, check: &str) -> String {
    format!("{slug}:{check}")
}

/// Whether a check is worth a row: one that passes or does not apply is
/// counted on its repository's row and not listed.
const fn listed(check: &Check) -> bool {
    matches!(check.verdict, Verdict::Fail | Verdict::Warn | Verdict::Unknown)
}

/// A repository's checks in a few words, and how to colour them.
fn counts(repo: &Repo) -> (String, Tone) {
    let (fail, warn, unknown, pass) = (
        repo.count(Verdict::Fail),
        repo.count(Verdict::Warn),
        repo.count(Verdict::Unknown),
        repo.count(Verdict::Pass),
    );
    let mut said = Vec::new();
    if fail > 0 {
        said.push(format!("{fail} to fix"));
    }
    if warn > 0 {
        said.push(format!("{warn} to look at"));
    }
    if unknown > 0 {
        said.push(format!("{unknown} unread"));
    }
    said.push(format!("{pass} pass"));
    let tone = if fail > 0 {
        Tone::Bad
    } else if warn > 0 {
        Tone::Warn
    } else if unknown > 0 {
        Tone::Plain
    } else {
        Tone::Good
    };
    (said.join(", "), tone)
}

/// The rows of the plan, and what each is about.
fn steps(store: &Store) -> (Vec<Step>, Vec<What>) {
    let (mut steps, mut what) = (Vec::new(), Vec::new());
    for repo in store.repos.iter().filter(|repo| !repo.posture.is_empty()) {
        let slug = repo.slug();
        let (said, tone) = counts(repo);
        steps.push(Step::shown(slug.clone(), said, tone));
        what.push(What::Repo(slug.clone()));
        for check in by_need(&repo.posture).into_iter().filter(|check| listed(check)) {
            // Set in under its repository's row.
            let name = format!("  {}", plain(&check.title));
            let detail = format!("{}: {}", check.verdict.as_str(), plain(&check.read));
            let step = match (&check.fix, check.verdict) {
                (Some(_), _) => Step::open(id(&slug, &check.id), name, detail)
                    .off()
                    .with_right("space chooses the fix"),
                (None, Verdict::Unknown) => {
                    Step::shown(name, detail, Tone::Plain).with_right("unread")
                }
                (None, _) if !repo.admin => {
                    Step::shown(name, detail, check_tone(check.verdict)).with_right("needs admin")
                }
                (None, _) => {
                    Step::shown(name, detail, check_tone(check.verdict)).with_right("by hand")
                }
            };
            steps.push(step);
            what.push(What::Check(slug.clone(), check.id.clone()));
        }
    }
    (steps, what)
}

/// The posture of every repository, with the fixes as one plan.
pub(super) struct Secure {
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

impl Secure {
    /// The section over `store`.
    pub(super) fn new(store: Shared) -> Self {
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
            Some(What::Repo(slug) | What::Check(slug, _)) => {
                Act::Push(Box::new(RepoPage::new(self.store.clone(), slug.clone())))
            }
            None => Act::None,
        }
    }

    /// The question before a setting changes: every fix again, by name,
    /// with what could go wrong and how to take it back, and the commands
    /// that would make them.
    fn ask(&mut self, cx: &Cx<'_>) -> Act {
        if cx.offline {
            return Act::Say(
                "Offline: nothing is sent to GitHub. Start the screen without --offline to fix a check."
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
                "No fix is chosen: space chooses one on a check that has it.".to_owned(),
                Tone::Plain,
            );
        }
        let (mut lines, mut runs, mut fixes) = (Vec::new(), Vec::new(), 0_usize);
        for repo in &store.repos {
            let slug = repo.slug();
            let ids: Vec<String> = repo
                .posture
                .iter()
                .filter(|check| chosen.contains(&id(&slug, &check.id)))
                .map(|check| check.id.clone())
                .collect();
            if ids.is_empty() {
                continue;
            }
            let mut typed: Vec<String> =
                ["skim", "secure", &slug, "--fix"].map(str::to_owned).to_vec();
            typed.extend(ids.iter().cloned());
            match plan::fixes(repo, &ids, &typed) {
                Ok(made) => {
                    for step in &made.steps {
                        lines.push(plain(&step.title));
                        lines.push(plain(&step.detail));
                        let undo = if step.reversible {
                            plain(&step.undo)
                        } else {
                            "It cannot be undone.".to_owned()
                        };
                        lines.push(format!("{} {undo}", plain(&step.risk)));
                    }
                    lines.extend(made.held.iter().map(|held| {
                        format!("Not planned: {}: {}", plain(&held.subject), plain(&held.why))
                    }));
                    if !made.steps.is_empty() {
                        fixes = fixes.saturating_add(made.steps.len());
                        runs.push(made.command);
                    }
                }
                Err(why) => lines.push(format!("Not planned on {slug}: {}", plain(&why))),
            }
        }
        if runs.is_empty() {
            return Act::Say(
                "None of what is chosen can be fixed now: r reads again.".to_owned(),
                Tone::Warn,
            );
        }
        lines.extend(runs.iter().map(|words| format!("Runs: {}", command_line(words))));
        self.asked = runs;
        Act::Ask(Ask {
            title: format!("Apply {fixes} fix{} on GitHub?", if fixes == 1 { "" } else { "es" }),
            lines: asked(&lines),
            risk: Risk::Changes,
            yes: "Apply".to_owned(),
            word: None,
            tag: FIX,
        })
    }

    /// Runs the next command of the queue, when there is one.
    fn next(&mut self) -> Act {
        let Some(words) = self.queue.pop_front() else { return Act::None };
        let done = self.total.saturating_sub(self.queue.len());
        let title = if self.total > 1 {
            format!("Fix the posture ({done} of {})", self.total)
        } else {
            "Fix the posture".to_owned()
        };
        run(title, &words, RAN)
    }
}

impl View for Secure {
    fn title(&self) -> String {
        "Security".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        if self.list.steps().is_empty() {
            return vec![hint("r", "read again")];
        }
        let mut hints =
            vec![hint("↑↓", "move"), hint("space", "choose a fix"), hint("enter", "open")];
        if !self.list.chosen().is_empty() {
            hints.push(hint("a", "apply the chosen"));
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
                    waiting(f, area, "Reading your repositories", cx.clock);
                }
                _ => draw::empty(
                    f,
                    area,
                    "No posture to show",
                    "The posture checks of the repositories that were read are not there. r reads them again.",
                ),
            }
            return;
        }
        let open = self.list.steps().iter().filter(|step| step.open).count();
        let mut note = vec![if open == 0 {
            "nothing here can be fixed by one request".to_owned()
        } else {
            format!("{} of {open} fixes chosen", self.list.chosen().len())
        }];
        let status = store.status(cx.offline);
        if !status.is_empty() {
            note.push(status);
        }
        let rest = head(f, area, "posture", &note.join(" · "));
        let (list, under) = with_foot(rest, 4, 3);
        self.list_area = list;
        let said = match self.here() {
            Some(What::Repo(slug)) => vec![format!(
                "{slug}. Checks that pass are counted here and not listed. Enter opens the repository's page, with every check."
            )],
            Some(What::Check(slug, check)) => store
                .repo(slug)
                .and_then(|repo| repo.posture.iter().find(|c| &c.id == check))
                .map_or_default(|check| {
                    let mut said = check_about(check);
                    if check.fix.is_some() {
                        said.push(
                            "space chooses the fix or leaves it out; a applies what is chosen."
                                .to_owned(),
                        );
                    }
                    said
                }),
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
            Reply::Yes(FIX) => {
                self.queue = std::mem::take(&mut self.asked).into();
                self.total = self.queue.len();
                self.next()
            }
            Reply::No(FIX) => {
                self.asked.clear();
                Act::None
            }
            Reply::Ran(RAN, code) => {
                if *code == Some(0) && !self.queue.is_empty() {
                    return self.next();
                }
                let left = self.queue.len();
                self.queue.clear();
                // Whatever was fixed, the checks read differently now.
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
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;
    use skim::model::CiState;

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::{
            kit::text::cells,
            tabs::{
                self,
                repos::{
                    fixtures::{check, screen, whole},
                    store::tests::repo,
                },
            },
        },
    };

    fn store() -> Shared {
        let mut busy = repo("busy", CiState::Passing, vec![]);
        busy.posture = vec![
            check("secret_scanning", "Secret scanning", Verdict::Pass, false),
            check("vulnerability_alerts", "Dependabot alerts", Verdict::Fail, true),
            check("branch_protection", "The default branch is protected", Verdict::Fail, false),
            check("delete_branch_on_merge", "Branches go when merged", Verdict::Warn, true),
        ];
        let mut calm = repo("calm", CiState::Passing, vec![]);
        calm.posture = vec![check("secret_scanning", "Secret scanning", Verdict::Pass, false)];
        let bare = repo("bare", CiState::Passing, vec![]);
        Store::with(vec![busy, calm, bare]).shared()
    }

    fn online(snapshot: &Snapshot) -> Cx<'_> {
        Cx { offline: false, ..tabs::test_cx(snapshot) }
    }

    fn press(page: &mut Secure, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn what_does_not_pass_is_listed_and_no_fix_is_chosen_for_the_person() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = Secure::new(store());
        let text = screen(&mut page, &cx, 140, 24).join("\n");
        for part in [
            "POSTURE",
            "0 of 2 fixes chosen",
            "o/busy",
            "2 to fix, 1 to look at, 1 pass",
            "○   Dependabot alerts",
            "space chooses the fix",
            "✗   The default branch is protected",
            "by hand",
            "○   Branches go when merged",
            "o/calm",
            "1 pass",
        ] {
            assert!(text.contains(part), "{part}:\n{text}");
        }
        assert!(!text.contains("o/bare"), "a repository with no checks read has no row: {text}");
        assert!(!text.contains("Secret scanning"), "a check that passes is counted, not listed");
        assert_eq!(page.list.chosen_ids(), Vec::<String>::new());
        assert_eq!(page.badge(&cx), None);
        for (width, height) in [(34, 6), (70, 18), (100, 30), (220, 70)] {
            screen(&mut page, &cx, width, height);
        }
        // With nothing chosen, a asks nothing.
        assert!(matches!(press(&mut page, &online(&snapshot), KeyCode::Char('a')), Act::Say(..)));
        // A check with no fix cannot be chosen, whatever is pressed.
        press(&mut page, &cx, KeyCode::Down);
        press(&mut page, &cx, KeyCode::Down);
        press(&mut page, &cx, KeyCode::Char(' '));
        assert_eq!(page.list.chosen_ids(), Vec::<String>::new());
    }

    #[test]
    fn a_lists_the_fixes_asks_and_runs_skim_secure_with_the_plan_it_showed() {
        let snapshot = Snapshot::default();
        let mut page = Secure::new(store());
        let offline = tabs::test_cx(&snapshot);
        screen(&mut page, &offline, 140, 24);
        press(&mut page, &offline, KeyCode::Down);
        press(&mut page, &offline, KeyCode::Char(' '));
        assert_eq!(page.list.chosen_ids(), ["o/busy:vulnerability_alerts"]);
        // Offline, nothing is asked and nothing would be sent.
        assert!(matches!(press(&mut page, &offline, KeyCode::Char('a')), Act::Say(_, Tone::Warn)));

        let cx = online(&snapshot);
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let lines = whole(&ask.lines);
        assert!(ask.lines.iter().all(|row| cells(row) <= 56), "{:?}", ask.lines);
        assert_eq!(ask.title, "Apply 1 fix on GitHub?");
        assert_eq!(
            (ask.tag, ask.risk, ask.word.as_deref(), ask.yes.as_str()),
            (FIX, Risk::Changes, None, "Apply")
        );
        assert!(lines[0].ends_with(" on o/busy"), "{lines:?}");
        assert!(lines[1].contains("vulnerability_alerts (fail) now reads"), "{lines:?}");
        let runs = lines.last().unwrap();
        assert!(
            runs.starts_with(
                "Runs: stockpot skim secure o/busy --fix vulnerability_alerts --apply --expect "
            ),
            "{runs}"
        );
        // No means nothing runs, and a yes that was not asked for runs nothing.
        assert!(matches!(page.reply(&Reply::No(FIX), &cx), Act::None));
        assert!(matches!(page.reply(&Reply::Yes(FIX), &cx), Act::None));

        let Act::Ask(_) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let Act::Run(run) = page.reply(&Reply::Yes(FIX), &cx) else { panic!("runs") };
        assert_eq!(run.title, "Fix the posture");
        assert_eq!(run.program, None, "stockpot itself");
        assert_eq!(
            &run.args[..6],
            ["skim", "secure", "o/busy", "--fix", "vulnerability_alerts", "--apply"]
        );
        assert!(matches!(page.reply(&Reply::Ran("someone.else", Some(0)), &cx), Act::None));
        assert!(matches!(page.reply(&Reply::Ran(RAN, Some(0)), &offline), Act::Redraw));
    }

    #[test]
    fn two_fixes_of_one_repository_are_one_command() {
        let snapshot = Snapshot::default();
        let cx = online(&snapshot);
        let mut page = Secure::new(store());
        screen(&mut page, &cx, 140, 24);
        press(&mut page, &cx, KeyCode::Char('*'));
        assert_eq!(
            page.list.chosen_ids(),
            ["o/busy:vulnerability_alerts", "o/busy:delete_branch_on_merge"]
        );
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let lines = whole(&ask.lines);
        assert!(ask.lines.iter().all(|row| cells(row) <= 56), "{:?}", ask.lines);
        assert_eq!(ask.title, "Apply 2 fixes on GitHub?");
        let runs: Vec<&String> = lines.iter().filter(|l| l.starts_with("Runs: ")).collect();
        assert_eq!(runs.len(), 1, "{lines:?}");
        assert!(
            runs[0].starts_with(
                "Runs: stockpot skim secure o/busy --fix vulnerability_alerts delete_branch_on_merge --apply --expect "
            ),
            "{}",
            runs[0]
        );
    }

    #[test]
    fn enter_opens_the_repository_and_nothing_to_show_says_why() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = Secure::new(store());
        screen(&mut page, &cx, 140, 24);
        press(&mut page, &cx, KeyCode::Down);
        let Act::Push(repo) = press(&mut page, &cx, KeyCode::Enter) else { panic!("opens") };
        assert_eq!(repo.title(), "o/busy");
        assert!(matches!(press(&mut page, &cx, KeyCode::Right), Act::Pass));

        let mut bare = Secure::new(Store::with(vec![repo_bare()]).shared());
        let text = screen(&mut bare, &cx, 100, 16).join("\n");
        assert!(text.contains("No posture to show"), "{text}");
        assert!(matches!(press(&mut bare, &cx, KeyCode::Char('a')), Act::Pass));
        let mut empty = Secure::new(Store::with(Vec::new()).shared());
        let text = screen(&mut empty, &cx, 100, 16).join("\n");
        assert!(text.contains("Reading your repositories"), "{text}");
    }

    fn repo_bare() -> Repo {
        repo("bare", CiState::Passing, vec![])
    }
}
