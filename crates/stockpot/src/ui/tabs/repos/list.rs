//! The Repos section: every repository, the ones that need their owner
//! first. One row each: the checks of the default branch, the updates that
//! wait, the alerts, the posture.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};
use skim::model::{Repo, Unread};

use super::{
    common::{alerts_cell, ci_cell, posture_cell, updates_cell},
    listing::{Lined, Listing, foot, head, with_foot},
    repo::RepoPage,
    store::{Shared, Store},
};
use crate::{
    theme,
    ui::{
        kit::{
            draw::{self, Row, accent, faint, toned, waiting},
            text::{ago, cells, pad, plain},
        },
        view::{Act, Cx, Hint, Prompt, Reply, Tone, View, hint},
    },
};

/// The answer to "whose repositories?".
const WHOSE: &str = "repos.whose";

/// One row of the list.
enum Item<'a> {
    /// A repository that was read, now or the last time.
    Repo(&'a Repo),
    /// One that is being read for the first time.
    Waiting(&'a str),
    /// One that could not be read, and why.
    Failed(&'a str, &'a str),
}

fn items(store: &Store) -> Vec<Item<'_>> {
    let repos = store.repos.iter().map(Item::Repo);
    let waiting = store.unknown().into_iter().map(Item::Waiting);
    let failed = store.failed.iter().map(|(slug, why)| Item::Failed(slug, why));
    repos.chain(waiting).chain(failed).collect()
}

/// How a repository reads at a glance.
pub(super) fn need_tone(repo: &Repo) -> Tone {
    let (failing, urgent, ready, to_fix) = repo.need();
    if failing || urgent > 0 {
        Tone::Bad
    } else if ready > 0 || to_fix > 0 {
        Tone::Warn
    } else {
        Tone::Good
    }
}

/// A repository's row. Wide enough, every cell has a column of its own;
/// narrower, they follow the name one after the other.
fn repo_line(
    repo: &Repo,
    name: &str,
    name_width: usize,
    width: usize,
    picked: bool,
) -> Line<'static> {
    let tone = need_tone(repo);
    let cellsof = [ci_cell(repo), updates_cell(repo), alerts_cell(repo), posture_cell(repo)];
    // Columns only when the last of them still has room to say something.
    if width < name_width.saturating_add(3 + 24 + 16 + 26 + 8 + 22) {
        let said: Vec<&str> =
            cellsof.iter().map(|(text, _)| text.as_str()).filter(|text| !text.is_empty()).collect();
        return Row {
            mark: toned(draw::mark(tone), tone),
            name,
            detail: &said.join(" · "),
            right: Span::raw(""),
            picked,
            name_width,
        }
        .line(width);
    }
    let ground = if picked { theme::picked() } else { theme::back() };
    let pointer = if picked { accent("▌") } else { Span::raw(" ") };
    let name_style = if picked {
        Style::new().fg(theme::text()).add_modifier(Modifier::BOLD)
    } else {
        Style::new().fg(theme::text())
    };
    let mut spans = vec![
        pointer,
        toned(draw::mark(tone), tone),
        Span::raw(" "),
        Span::styled(pad(name, name_width), name_style),
    ];
    let mut room = width.saturating_sub(name_width.saturating_add(3));
    // On a wide screen the checks and the alerts, which say the most, get
    // more of the room that is left over.
    let spare = room.saturating_sub(24 + 16 + 26 + 26 + 8) / 2;
    let (ci, alerts) = (spare.min(20).saturating_add(24), spare.min(20).saturating_add(26));
    for ((text, tone), column) in cellsof.into_iter().zip([ci, 16, alerts, usize::MAX]) {
        let column = column.min(room.saturating_sub(2));
        spans.push(Span::raw("  "));
        // "passing" and "no alerts" are not news: they are drawn quietly.
        let quiet = matches!(tone, Tone::Good | Tone::Plain);
        let padded = pad(&text, column);
        spans.push(if quiet { draw::muted(padded) } else { toned(padded, tone) });
        room = room.saturating_sub(column.saturating_add(2));
    }
    Line::from(spans).style(Style::new().bg(ground))
}

/// The whole of what there is to say about `repo`, for under the list.
fn about(repo: &Repo) -> Vec<String> {
    let mut first = vec![repo.slug()];
    if repo.private {
        first.push("private".to_owned());
    }
    if repo.fork {
        first.push("a fork".to_owned());
    }
    if !repo.default_branch.is_empty() {
        first.push(format!("default branch {}", plain(&repo.default_branch)));
    }
    if let Some(pushed) = repo.pushed_at {
        let seconds = jiff::Timestamp::now().as_second().saturating_sub(pushed.as_second());
        first.push(format!("pushed {} ago", ago(u64::try_from(seconds).unwrap_or(0))));
    }
    let said: Vec<String> =
        [ci_cell(repo), updates_cell(repo), alerts_cell(repo), posture_cell(repo)]
            .into_iter()
            .map(|(text, _)| text)
            .filter(|text| !text.is_empty())
            .collect();
    let mut lines = vec![first.join(" · "), said.join(" · ")];
    if !repo.unread.is_empty() {
        let unread: Vec<String> = repo.unread.iter().map(Unread::line).collect();
        lines.push(plain(&unread.join("; ")));
    }
    lines
}

/// The list of repositories.
pub(super) struct List {
    store: Shared,
    listing: Listing,
    /// Whether the first reading was asked for.
    asked: bool,
}

impl List {
    /// The list over `store`.
    pub(super) fn new(store: Shared) -> Self {
        Self { store, listing: Listing::default(), asked: false }
    }

    fn open(&self) -> Act {
        let store = self.store.borrow();
        match items(&store).get(self.listing.at()) {
            Some(Item::Repo(repo)) => {
                Act::Push(Box::new(RepoPage::new(self.store.clone(), repo.slug())))
            }
            Some(Item::Waiting(slug)) => {
                Act::Say(format!("{slug} is still being read"), Tone::Plain)
            }
            Some(Item::Failed(slug, why)) => Act::Say(format!("{slug}: {why}"), Tone::Warn),
            None => Act::None,
        }
    }

    fn whose(&self) -> Act {
        Act::Prompt(Prompt {
            title: "Whose repositories?".to_owned(),
            help: "An owner, or repositories as OWNER/NAME with spaces between. Empty: the owner \
                   of the checkout the screen was started in."
                .to_owned(),
            value: self.store.borrow().whose.clone(),
            secret: false,
            tag: WHOSE,
        })
    }
}

impl View for List {
    fn title(&self) -> String {
        "Repos".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let store = self.store.borrow();
        let mut hints = Vec::new();
        if !items(&store).is_empty() {
            hints.push(hint("↑↓", "move"));
            hints.push(hint("enter", "open"));
        }
        hints.push(hint("o", "whose"));
        hints.push(hint("r", "read again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let store = self.store.borrow();
        let items = items(&store);
        if items.is_empty() {
            match &store.trouble {
                Some(trouble) => trouble.draw(f, area),
                None if store.loading() || !self.asked => {
                    waiting(f, area, "Reading your repositories", cx.clock);
                }
                None => draw::empty(
                    f,
                    area,
                    "No repositories",
                    "Nothing was listed that is not archived. Press o to name another owner, or r to read again.",
                ),
            }
            return;
        }
        let ready: usize = store.repos.iter().map(Repo::ready_updates).sum();
        let mut note = vec![match store.repos.len() {
            1 => "1 repository".to_owned(),
            many => format!("{many} repositories"),
        }];
        if ready > 0 {
            note.push(format!("{ready} update{} ready", if ready == 1 { "" } else { "s" }));
        }
        let status = store.status(cx.offline);
        if !status.is_empty() {
            note.push(status);
        }
        if let Some(trouble) = &store.trouble {
            note.push(trouble.line());
        }
        let rest = head(f, area, "your repositories", &note.join(" · "));
        let (list, under) = with_foot(rest, 4, 3);
        let width = usize::from(list.width);
        // One owner needs no saying on every row.
        let one_owner = store
            .repos
            .iter()
            .all(|repo| store.repos.first().is_some_and(|first| first.owner == repo.owner));
        let name_of = |repo: &Repo| if one_owner { plain(&repo.name) } else { repo.slug() };
        let name_width = items
            .iter()
            .map(|item| match item {
                Item::Repo(repo) => cells(&name_of(repo)),
                Item::Waiting(slug) | Item::Failed(slug, _) => cells(slug),
            })
            .max()
            .unwrap_or(0)
            .min(width / 3)
            .min(32);
        let at = self.listing.at();
        let lines: Vec<Lined> = items
            .iter()
            .enumerate()
            .map(|(row, item)| {
                let picked = row == at;
                let line = match item {
                    Item::Repo(repo) => {
                        let mut line = repo_line(repo, &name_of(repo), name_width, width, picked);
                        // What comes from the last reading is drawn quietly until it is read again.
                        if !store.is_fresh(repo) && store.loading() {
                            let quiet = line.style.add_modifier(Modifier::DIM);
                            line = line.style(quiet);
                        }
                        line
                    }
                    Item::Waiting(slug) => Row {
                        mark: faint(draw::spinner(cx.clock)),
                        name: slug,
                        detail: "reading",
                        right: Span::raw(""),
                        picked,
                        name_width,
                    }
                    .line(width),
                    Item::Failed(slug, why) => Row {
                        mark: toned(draw::mark(Tone::Bad), Tone::Bad),
                        name: slug,
                        detail: why,
                        right: Span::raw(""),
                        picked,
                        name_width,
                    }
                    .line(width),
                };
                (Some(row), line)
            })
            .collect();
        let under_text = match items.get(at) {
            Some(Item::Repo(repo)) => about(repo),
            Some(Item::Waiting(slug)) => vec![format!("{slug} is being read for the first time.")],
            Some(Item::Failed(slug, why)) => vec![format!("{slug} could not be read: {why}")],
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
            KeyCode::Char('o') => self.whose(),
            KeyCode::Char('r') => {
                self.store.borrow_mut().look(cx.dir, cx.offline, true);
                // The rest of the screen looks again with it.
                Act::Refresh
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, cx: &Cx<'_>) -> Act {
        let mut store = self.store.borrow_mut();
        if !self.asked {
            // Once, when the screen starts: the tab's mark should not wait
            // for the tab to be opened. What is kept and young enough
            // stands until then.
            self.asked = true;
            store.look_at_start(cx.dir, cx.offline);
        }
        if store.poll() { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, cx: &Cx<'_>) -> Act {
        let Reply::Text(WHOSE, text) = reply else { return Act::None };
        let mut store = self.store.borrow_mut();
        store.set_whose(text);
        store.look(cx.dir, cx.offline, true);
        Act::Redraw
    }

    fn shown(&mut self, cx: &Cx<'_>) -> Act {
        self.asked = true;
        self.store.borrow_mut().look(cx.dir, cx.offline, false);
        Act::None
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

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        // Until the repositories say something, the branch's own pull
        // request does: failing checks, then unpinned actions.
        self.store.borrow().badge().or_else(|| {
            let s = cx.snapshot;
            if s.ci.verdict == "failing" {
                return Some((s.ci.failed.len().max(1).to_string(), Tone::Bad));
            }
            (s.pins.unpinned > 0).then(|| (s.pins.unpinned.to_string(), Tone::Warn))
        })
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            (
                "Read the repositories again".to_owned(),
                "ask GitHub for every repository once more".to_owned(),
            ),
            (
                "Whose repositories".to_owned(),
                "name the owner, or the repositories, to list".to_owned(),
            ),
        ]
    }

    fn command(&mut self, index: usize, cx: &Cx<'_>) -> Act {
        if index == 0 {
            self.store.borrow_mut().look(cx.dir, cx.offline, true);
            Act::Refresh
        } else {
            self.whose()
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
                fixtures::screen,
                store::tests::{repo, update},
            },
        },
    };

    fn some() -> Shared {
        Store::with(vec![
            repo("quiet", CiState::Passing, vec![]),
            repo(
                "busy",
                CiState::Failing,
                vec![
                    update(4, "Update serde", Readiness::Ready, "Every check passed."),
                    update(5, "Update tokio", Readiness::Held, "A hold rule: tokio waits."),
                ],
            ),
        ])
        .shared()
    }

    fn press(list: &mut List, cx: &Cx<'_>, code: KeyCode) -> Act {
        list.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn a_row_each_with_the_one_that_needs_its_owner_first() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut list = List::new(some());
        let text = screen(&mut list, &cx, 120, 16);
        let busy = text.iter().position(|row| row.contains("busy")).unwrap();
        let quiet = text.iter().position(|row| row.contains("quiet")).unwrap();
        assert!(busy < quiet, "{text:#?}");
        assert!(text[busy].contains("failing") && text[busy].contains("1 of 2 ready"), "{text:#?}");
        assert!(text[quiet].contains("passing"), "{text:#?}");
        assert!(text.iter().any(|row| row.contains("2 repositories · 1 update ready")));
        // The row under the cursor is said in full under the list.
        assert!(text.iter().any(|row| row.contains("o/busy · default branch main")), "{text:#?}");
        assert_eq!(list.badge(&cx), Some(("2".to_owned(), Tone::Bad)));
        // Narrow, the cells follow the name.
        let narrow = screen(&mut list, &cx, 60, 12);
        assert!(narrow.iter().any(|row| row.contains("busy") && row.contains("failing")));
    }

    #[test]
    fn enter_opens_the_repository_and_o_asks_whose() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut list = List::new(some());
        screen(&mut list, &cx, 100, 16);
        let Act::Push(page) = press(&mut list, &cx, KeyCode::Enter) else { panic!("opens") };
        assert_eq!(page.title(), "o/busy");
        let Act::Prompt(prompt) = press(&mut list, &cx, KeyCode::Char('o')) else { panic!("asks") };
        assert_eq!(prompt.tag, WHOSE);
        // Offline, an answer is kept and nothing is read.
        list.reply(&Reply::Text(WHOSE, " someone ".into()), &cx);
        assert_eq!(list.store.borrow().whose, "someone");
        assert!(!list.store.borrow().loading());
        assert!(matches!(list.reply(&Reply::Text("other", String::new()), &cx), Act::None));
    }

    #[test]
    fn with_nothing_to_show_the_page_says_what_is_missing() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut list = List::new(Store::new(None).shared());
        let before = screen(&mut list, &cx, 80, 12).join("\n");
        assert!(before.contains("Reading your repositories"), "{before}");
        list.tick(&cx);
        let text = screen(&mut list, &cx, 80, 12).join("\n");
        assert!(text.contains("Offline") && text.contains("--offline"), "{text}");
        assert!(!list.busy());
        list.store.borrow_mut().trouble = Some(crate::ui::tabs::repos::common::Trouble::NoToken);
        let text = screen(&mut list, &cx, 80, 12).join("\n");
        assert!(text.contains("GITHUB_TOKEN") && text.contains("gh auth login"), "{text}");
        // The branch's own pull request speaks for the tab until the repositories do.
        let mut failing = Snapshot::default();
        failing.ci.verdict = "failing".to_owned();
        assert_eq!(list.badge(&tabs::test_cx(&failing)), Some(("1".to_owned(), Tone::Bad)));
    }
}
