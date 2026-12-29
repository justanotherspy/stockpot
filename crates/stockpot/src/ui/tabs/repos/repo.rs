//! One repository's page: its pull requests, its updates, its posture
//! checks. It shows what the tab's store knows and opens a pull request's
//! page; it sends nothing.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::{Line, Span},
};
use skim::model::{Check, Repo, Unread, Verdict};

use super::{
    common::{ci_cell, pull_about, pull_row, state_dir},
    listing::{Lined, Listing, foot, head, with_foot},
    pull::PullPage,
    store::Shared,
};
use crate::ui::{
    kit::{
        draw::{self, Row, faint, heading, muted, toned},
        text::{cells, plain},
    },
    view::{Act, Cx, Hint, Tone, View, hint},
};

/// One row of the page.
#[derive(Clone, Copy)]
enum Item<'a> {
    /// A pull request, Renovate's or not.
    Pull(&'a skim::model::PullSummary),
    /// A posture check.
    Check(&'a Check),
}

/// How a posture check reads at a glance.
pub(super) const fn check_tone(verdict: Verdict) -> Tone {
    match verdict {
        Verdict::Pass => Tone::Good,
        Verdict::Warn => Tone::Warn,
        Verdict::Fail => Tone::Bad,
        Verdict::Unknown | Verdict::NotApplicable => Tone::Plain,
    }
}

/// The posture checks, the ones that fail first.
pub(super) fn by_need(checks: &[Check]) -> Vec<&Check> {
    let rank = |check: &Check| match check.verdict {
        Verdict::Fail => 0,
        Verdict::Warn => 1,
        Verdict::Unknown => 2,
        Verdict::Pass => 3,
        Verdict::NotApplicable => 4,
    };
    let mut sorted: Vec<&Check> = checks.iter().collect();
    sorted.sort_by_key(|check| rank(check));
    sorted
}

/// A posture check as one row.
pub(super) fn check_row(
    check: &Check,
    name_width: usize,
    width: usize,
    picked: bool,
) -> Line<'static> {
    let tone = check_tone(check.verdict);
    let right = match (&check.fix, check.verdict) {
        (Some(_), _) => "can be fixed here",
        (None, Verdict::Fail | Verdict::Warn) => "by hand",
        _ => "",
    };
    Row {
        mark: toned(draw::mark(tone), tone),
        name: &plain(&check.title),
        detail: &plain(&check.read),
        right: faint(if width >= 80 { right } else { "" }),
        picked,
        name_width,
    }
    .line(width)
}

/// Why a check matters and what puts it right, for under a list.
pub(super) fn check_about(check: &Check) -> Vec<String> {
    let mut lines = vec![format!("{}: {}", plain(&check.id), plain(&check.why))];
    lines.push(match (&check.fix, check.verdict) {
        (Some(fix), _) => format!(
            "The fix: {}. {} {}",
            plain(&fix.title),
            plain(&fix.risk),
            if fix.reversible { plain(&fix.undo) } else { "It cannot be undone.".to_owned() }
        ),
        (None, Verdict::Fail | Verdict::Warn) => {
            "No single request puts it right: it is changed by hand, in a ruleset or a file."
                .to_owned()
        }
        (None, Verdict::Unknown) => "Its value could not be read.".to_owned(),
        (None, _) => String::new(),
    });
    lines
}

/// The page of the repository named `slug`.
pub(super) struct RepoPage {
    store: Shared,
    slug: String,
    listing: Listing,
}

impl RepoPage {
    /// The page of `slug`, over what `store` knows.
    pub(super) fn new(store: Shared, slug: String) -> Self {
        Self { store, slug, listing: Listing::default() }
    }
}

fn items(repo: &Repo) -> Vec<Item<'_>> {
    let pulls = repo.pulls.iter().chain(&repo.updates).map(Item::Pull);
    pulls.chain(by_need(&repo.posture).into_iter().map(Item::Check)).collect()
}

impl View for RepoPage {
    fn title(&self) -> String {
        self.slug.clone()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        vec![hint("↑↓", "move"), hint("enter", "open"), hint("r", "read again")]
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let store = self.store.borrow();
        let Some(repo) = store.repo(&self.slug) else {
            draw::empty(
                f,
                area,
                "Gone from the list",
                "This repository is no longer among the ones that were read. Press esc to go back.",
            );
            return;
        };
        let mut note =
            vec![format!("checks of {} {}", plain(&repo.default_branch), ci_cell(repo).0)];
        note.push(if repo.renovate.configured() {
            format!("Renovate: {}", plain(&repo.renovate.config))
        } else {
            "no Renovate config".to_owned()
        });
        let status = store.status(cx.offline);
        if !status.is_empty() {
            note.push(status);
        }
        let rest = head(f, area, &self.slug, &note.join(" · "));
        let (list, under) = with_foot(rest, 4, 3);
        let width = usize::from(list.width);
        let items = items(repo);
        let at = self.listing.at();
        let name_width = repo
            .posture
            .iter()
            .map(|check| cells(&plain(&check.title)))
            .max()
            .unwrap_or(0)
            .min(width / 2);
        let mut lines: Vec<Lined> = Vec::new();
        let group = |lines: &mut Vec<Lined>, title: String| {
            if !lines.is_empty() {
                lines.push((None, Line::default()));
            }
            lines.push((None, heading(&format!(" {title}"))));
        };
        let pulls = repo.pulls.len();
        let updates = repo.updates.len();
        for (row, item) in items.iter().enumerate() {
            if row == 0 && pulls > 0 {
                group(&mut lines, format!("pull requests ({pulls})"));
            }
            if row == pulls && updates > 0 {
                let ready = repo.ready_updates();
                group(&mut lines, format!("updates ({ready} of {updates} ready)"));
            }
            if row == pulls.saturating_add(updates) {
                let fail = repo.count(Verdict::Fail);
                group(&mut lines, format!("posture ({fail} to fix)"));
            }
            let picked = row == at;
            lines.push((
                Some(row),
                match item {
                    Item::Pull(pull) => pull_row(pull, width, picked),
                    Item::Check(check) => check_row(check, name_width, width, picked),
                },
            ));
        }
        if items.is_empty() {
            lines.push((
                None,
                Line::from(muted("  No open pull requests, and no posture checks read.")),
            ));
        }
        if !repo.unread.is_empty() {
            lines.push((None, Line::default()));
            lines.push((None, heading(" not read")));
            lines.extend(repo.unread.iter().map(|unread: &Unread| {
                (None, Line::from(vec![Span::raw("   "), muted(plain(&unread.line()))]))
            }));
        }
        let under_text = match items.get(at) {
            Some(Item::Pull(pull)) => pull_about(pull),
            Some(Item::Check(check)) => check_about(check),
            None => Vec::new(),
        };
        self.listing.draw(f, list, lines);
        foot(f, under, &under_text);
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        if self.listing.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.open(),
            KeyCode::Char('r') => {
                self.store.borrow_mut().look(cx.dir, cx.offline, true);
                Act::Refresh
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.store.borrow_mut().poll() { Act::Redraw } else { Act::None }
    }

    fn wheel(&mut self, down: bool) {
        self.listing.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        match self.listing.click(x, y) {
            Some(true) => self.open(),
            Some(false) => Act::Redraw,
            None => Act::None,
        }
    }

    fn busy(&self) -> bool {
        self.store.borrow().loading()
    }
}

impl RepoPage {
    fn open(&self) -> Act {
        let store = self.store.borrow();
        let Some(repo) = store.repo(&self.slug) else { return Act::None };
        match items(repo).get(self.listing.at()) {
            Some(Item::Pull(pull)) => Act::Push(Box::new(
                PullPage::new(&repo.owner, &repo.name, pull.number, state_dir()).under_repo(),
            )),
            Some(Item::Check(check)) if check.fix.is_some() => Act::Say(
                "The Security section plans this fix: esc, then Security.".to_owned(),
                Tone::Plain,
            ),
            Some(Item::Check(_)) => {
                Act::Say("Nothing here can change that for you.".to_owned(), Tone::Plain)
            }
            None => Act::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;
    use skim::model::{CiState, Readiness};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::tabs::{
            self,
            repos::{
                fixtures::{check, screen},
                store::{
                    Store,
                    tests::{repo, update},
                },
            },
        },
    };

    fn page() -> RepoPage {
        let mut one = repo(
            "busy",
            CiState::Passing,
            vec![update(4, "Update serde", Readiness::Ready, "Every check passed.")],
        );
        one.pulls = vec![skim::model::PullSummary {
            update: None,
            author: "someone".into(),
            ..update(9, "Fix the parser", Readiness::ChecksFailed, "A check failed.")
        }];
        one.posture = vec![
            check("branch-rules", "The default branch has rules", Verdict::Pass, false),
            check("secret-scanning", "Secret scanning is on", Verdict::Fail, true),
        ];
        one.unread.push(Unread { what: "the alerts".into(), status: 403, why: "no".into() });
        RepoPage::new(Store::with(vec![one]).shared(), "o/busy".to_owned())
    }

    #[test]
    fn the_page_lists_pull_requests_updates_and_posture() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page();
        let text = screen(&mut page, &cx, 110, 24).join("\n");
        for part in [
            "O/BUSY",
            "PULL REQUESTS (1)",
            "#9 Fix the parser",
            "UPDATES (1 OF 1 READY)",
            "#4 Update serde",
            "POSTURE (1 TO FIX)",
            "Secret scanning is on",
            "could not read the alerts (403: no)",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        // The failing check comes before the passing one.
        assert!(text.find("Secret scanning").unwrap() < text.find("The default branch").unwrap());
        for (width, height) in [(34, 6), (70, 18), (200, 60)] {
            screen(&mut page, &cx, width, height);
        }
    }

    #[test]
    fn enter_opens_a_pull_request_and_a_check_says_where_its_fix_is() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page();
        screen(&mut page, &cx, 110, 24);
        let press =
            |page: &mut RepoPage, code| page.key(KeyEvent::new(code, KeyModifiers::NONE), &cx);
        let Act::Push(pull) = press(&mut page, KeyCode::Enter) else { panic!("opens") };
        assert_eq!(pull.title(), "#9");
        press(&mut page, KeyCode::End);
        assert!(matches!(press(&mut page, KeyCode::Enter), Act::Say(..)));
        press(&mut page, KeyCode::Up);
        let Act::Say(said, _) = press(&mut page, KeyCode::Enter) else { panic!("says") };
        assert!(said.contains("Security"), "{said}");
        // A repository that is no longer listed says so and does not panic.
        page.slug = "o/gone".to_owned();
        let text = screen(&mut page, &cx, 80, 12).join("\n");
        assert!(text.contains("Gone from the list"), "{text}");
        assert!(matches!(press(&mut page, KeyCode::Enter), Act::None));
    }
}
