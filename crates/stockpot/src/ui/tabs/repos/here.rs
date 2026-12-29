//! The This repo section: the repository of the directory the screen was
//! started in. The pull request of the branch that is checked out, with
//! what shuck says of its checks and the reviews so far, the other open
//! pull requests, and the workflow action pins that are loose or behind.
//!
//! It only reads: the checkout's own files for the branch and the pins,
//! GitHub for the rest. Enter on a pull request opens its page.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::{Line, Span},
};
use shuck_core::pins::{self, Finding, Status};
use shuck_gh::repos::valid_name;
use skim::{
    load::{PullDetail, Wants},
    model::{PullSummary, Repo},
};

use super::{
    common::{Trouble, ci_cell, open, pull_about, pull_row, state_dir},
    listing::{Lined, Listing, foot, head, with_foot},
    pull::PullPage,
    store::Shared,
};
use crate::ui::{
    kit::{
        draw::{self, Row, faint, heading, muted, strong, toned},
        task::Task,
        text::{cells, fold, plain},
    },
    view::{Act, Cx, Hint, Tone, View, hint},
};

/// How long a reading of GitHub is good for when the section is shown again.
const FRESH: Duration = Duration::from_secs(60);

/// What the directory says by itself, from the checkout's own files.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Local {
    owner: String,
    repo: String,
    branch: String,
    /// Where the checkout's `.git` is.
    root: PathBuf,
}

impl Local {
    fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

/// The checkout that holds `dir`, when it is one of a GitHub repository.
/// The names come from a config file, so they are checked before they are
/// put in an address.
fn local(dir: &Path) -> Option<Local> {
    let (owner, repo, branch) = shuck_gh::target::local_repo(dir).ok()?;
    if !valid_name(&owner) || !valid_name(&repo) {
        return None;
    }
    let root = dir.ancestors().find(|at| at.join(".git").exists())?.to_path_buf();
    Some(Local { owner, repo, branch, root })
}

/// What one read of GitHub brought.
struct Read {
    repo: Repo,
    /// The pull request of the branch that is checked out, with its reviews.
    branch: Option<PullDetail>,
}

/// The branch's pull request among the open ones.
fn of_branch<'a>(repo: &'a Repo, branch: &str) -> Option<&'a PullSummary> {
    repo.pulls.iter().chain(&repo.updates).find(|pull| pull.head_ref == branch)
}

fn read(local: &Local) -> Result<Read, Trouble> {
    let session = open()?;
    let wants = Wants { ci: true, pulls: true, alerts: false, posture: false, renovate: false };
    let repo = session.repo(&local.owner, &local.repo, wants).map_err(|e| Trouble::of(&e))?;
    // The reviews take a second read. Without them the row still stands.
    let branch = of_branch(&repo, &local.branch)
        .and_then(|pull| session.pull(&local.owner, &local.repo, pull.number).ok());
    Ok(Read { repo, branch })
}

/// The pin audit of the checkout at `root`. With `lookups` each action's
/// latest release is asked for, which is what finds a pin that is behind.
fn audit(root: &Path, lookups: bool) -> Result<pins::Report, String> {
    if lookups {
        shuck::pins_report(root).map_err(|e| plain(&format!("{e:#}")))
    } else {
        pins::repository(root, None).map_err(|e| plain(&e.to_string()))
    }
}

/// The findings worth a row: loose or behind.
fn loose(report: &pins::Report) -> impl Iterator<Item = &Finding> {
    report.findings.iter().filter(|f| matches!(f.status, Status::Unpinned | Status::Stale))
}

/// One row of the page.
#[derive(Clone, Copy)]
enum Item<'a> {
    Pull(&'a PullSummary),
    Pin(&'a Finding),
}

/// The repository of the directory the screen was started in.
pub(super) struct Here {
    store: Shared,
    /// What the directory says. `None` until it was asked.
    // Not asked, asked and no checkout, and a checkout are three answers.
    #[allow(clippy::option_option)]
    local: Option<Option<Local>>,
    task: Task<Result<Read, Trouble>>,
    /// The audit, and whether it looked releases up.
    pins: Task<(Result<pins::Report, String>, bool)>,
    listing: Listing,
}

impl Here {
    /// The section, over what `store` already knows of the repository.
    pub(super) fn new(store: Shared) -> Self {
        Self {
            store,
            local: None,
            task: Task::default(),
            pins: Task::default(),
            listing: Listing::default(),
        }
    }

    /// Reads the checkout's own files, once.
    fn find(&mut self, cx: &Cx<'_>) {
        if self.local.is_none() {
            self.local = Some(local(cx.dir));
        }
    }

    /// Starts the reads that are due. `force` reads whatever is known.
    fn look(&mut self, cx: &Cx<'_>, force: bool) {
        self.find(cx);
        let Some(Some(local)) = self.local.clone() else { return };
        // A test never reaches GitHub, whatever its context says.
        let online = !cx.offline && !cfg!(test);
        if online {
            let at = local.clone();
            if force {
                self.task.start(move || read(&at));
            } else {
                self.task.refresh(FRESH, move || read(&at));
            }
        }
        let known = self.pins.get().map(|(_, lookups)| *lookups);
        if force || self.pins.idle() || (online && known == Some(false)) {
            let root = local.root;
            if !self.pins.running() {
                self.pins.start(move || (audit(&root, online), online));
            }
        }
    }

    fn open(&self) -> Act {
        let Some(Some(local)) = &self.local else { return Act::None };
        let store = self.store.borrow();
        let read = self.task.get().and_then(|read| read.as_ref().ok());
        let slug = local.slug();
        let repo = read.map(|read| &read.repo).or_else(|| store.repo(&slug));
        let report = self.pins.get().and_then(|(report, _)| report.as_ref().ok());
        match items(repo, &local.branch, report).get(self.listing.at()) {
            Some(Item::Pull(pull)) => Act::Push(Box::new(PullPage::new(
                &local.owner,
                &local.repo,
                pull.number,
                state_dir(),
            ))),
            Some(Item::Pin(finding)) if !finding.pin_line.is_empty() => Act::Many(vec![
                Act::Copy(plain(&finding.pin_line)),
                Act::Say(
                    format!(
                        "Copied the pinned line for {}:{}.",
                        plain(&finding.file),
                        finding.line
                    ),
                    Tone::Good,
                ),
            ]),
            Some(Item::Pin(_)) => Act::Say(
                "The release to pin it to is not known here. This finds it: stockpot shuck pins"
                    .to_owned(),
                Tone::Plain,
            ),
            None => Act::None,
        }
    }
}

/// The rows: the branch's pull request first, then the others, then the pins.
fn items<'a>(
    repo: Option<&'a Repo>,
    branch: &str,
    report: Option<&'a pins::Report>,
) -> Vec<Item<'a>> {
    let mine = repo.and_then(|repo| of_branch(repo, branch));
    let others = repo
        .into_iter()
        .flat_map(|repo| repo.pulls.iter().chain(&repo.updates))
        .filter(|pull| mine.is_none_or(|mine| mine.number != pull.number));
    mine.into_iter()
        .chain(others)
        .map(Item::Pull)
        .chain(report.into_iter().flat_map(loose).map(Item::Pin))
        .collect()
}

/// A pin finding as one row.
fn pin_row(finding: &Finding, width: usize, picked: bool) -> Line<'static> {
    let name = format!("{}:{}", plain(&finding.file), finding.line);
    let (word, tone) = match finding.status {
        Status::Stale if finding.latest.is_empty() => ("behind".to_owned(), Tone::Warn),
        Status::Stale => (format!("behind {}", plain(&finding.latest)), Tone::Warn),
        _ => ("not pinned".to_owned(), Tone::Warn),
    };
    Row {
        mark: toned(draw::mark(tone), tone),
        name: &name,
        detail: &plain(&finding.raw),
        right: toned(word, tone),
        picked,
        name_width: cells(&name).min(width / 2),
    }
    .line(width)
}

/// What there is to say about a pin finding, for under the list.
fn pin_about(finding: &Finding) -> Vec<String> {
    let mut said =
        vec![format!("{}:{} uses {}", plain(&finding.file), finding.line, plain(&finding.raw))];
    // What to do comes before the audit's own note: the foot is short.
    said.push(if finding.pin_line.is_empty() {
        "A tag or a branch can be moved by whoever owns the action. Pin it to a commit: stockpot shuck pins says which."
            .to_owned()
    } else {
        format!("Pin it as: {}. Enter copies that line.", plain(&finding.pin_line))
    });
    if !finding.note.is_empty() {
        said.push(plain(&finding.note));
    }
    said
}

/// Words between the rows, folded to `width`.
fn told(text: &str, width: usize) -> Vec<Lined> {
    fold(text, width.saturating_sub(6))
        .into_iter()
        .map(|row| (None, Line::from(vec![Span::raw("   "), muted(row)])))
        .collect()
}

/// What shuck says of the branch's checks, as lines under its row.
fn shuck_lines(cx: &Cx<'_>, width: usize) -> Vec<Line<'static>> {
    let ci = &cx.snapshot.ci;
    if !cx.looked || ci.verdict.is_empty() {
        return Vec::new();
    }
    let tone = match ci.verdict.as_str() {
        "passing" => Tone::Good,
        "failing" => Tone::Bad,
        "running" => Tone::Warn,
        _ => Tone::Plain,
    };
    let mut first = vec![Span::raw("     "), muted("shuck: "), toned(plain(&ci.verdict), tone)];
    if ci.running > 0 {
        first.push(muted(format!(" · {} running", ci.running)));
    }
    // A note that does not fit beside the verdict goes under it, folded.
    let note = ci.note.as_deref().map_or_default(plain);
    let used: usize = first.iter().map(|span| cells(&span.content)).sum();
    let mut under = Vec::new();
    if note.is_empty() {
    } else if used.saturating_add(3).saturating_add(cells(&note)) <= width {
        first.push(muted(format!(" · {note}")));
    } else {
        under = fold(&note, width.saturating_sub(9));
    }
    if ci.source == Some("monitor") {
        first.push(faint(" · as the monitor last saw it"));
    }
    let mut lines = vec![Line::from(first)];
    lines.extend(under.into_iter().map(|row| Line::from(vec![Span::raw("       "), muted(row)])));
    lines.extend(ci.failed.iter().map(|job| {
        let said = if job.steps.is_empty() {
            plain(&job.name)
        } else {
            format!("{}: {}", plain(&job.name), plain(&job.steps.join(", ")))
        };
        let mut spans = vec![Span::raw("       "), toned("✗ ", Tone::Bad), Span::raw(said)];
        if let Some(error) = &job.error {
            spans.push(muted(format!("  {}", plain(error))));
        }
        Line::from(spans)
    }));
    lines
}

/// The reviews so far, in one line.
fn reviews_line(detail: &PullDetail) -> Line<'static> {
    let said: Vec<String> = detail
        .reviews
        .iter()
        .map(|review| {
            let open = review.threads.iter().filter(|t| !t.resolved && !t.outdated).count();
            let state = review.state.replace('_', " ");
            if open > 0 {
                format!("{} {state} ({open} open)", plain(&review.author))
            } else {
                format!("{} {state}", plain(&review.author))
            }
        })
        .collect();
    let text = if !said.is_empty() {
        said.join(" · ")
    } else if !detail.reviews_note.is_empty() {
        plain(&detail.reviews_note)
    } else {
        "none yet".to_owned()
    };
    Line::from(vec![Span::raw("     "), muted("reviews: "), muted(text)])
}

impl View for Here {
    fn title(&self) -> String {
        "This repo".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        match &self.local {
            Some(None) => Vec::new(),
            _ => vec![hint("↑↓", "move"), hint("enter", "open"), hint("r", "read again")],
        }
    }

    // One page drawn top to bottom: its parts share what is read at the top.
    #[allow(clippy::too_many_lines)]
    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.find(cx);
        let Some(Some(local)) = &self.local else {
            Trouble::NoRepo.draw(f, area);
            return;
        };
        let slug = local.slug();
        let store = self.store.borrow();
        let read = self.task.get();
        let own = read.and_then(|read| read.as_ref().ok());
        let repo = own.map(|read| &read.repo).or_else(|| store.repo(&slug));
        let trouble = match read {
            Some(Err(trouble)) => Some(trouble.clone()),
            _ if cx.offline => Some(Trouble::Offline),
            _ => None,
        };
        let report = self.pins.get().and_then(|(report, _)| report.as_ref().ok());

        let mut note = vec![format!("on {}", plain(&local.branch))];
        if let Some(repo) = repo.filter(|repo| !repo.default_branch.is_empty()) {
            note.push(format!("checks of {} {}", plain(&repo.default_branch), ci_cell(repo).0));
        }
        if self.task.running() {
            note.push("reading GitHub".to_owned());
        } else if let Some(trouble) = &trouble {
            note.push(match (trouble, repo.is_some()) {
                (Trouble::Offline, true) => "offline: as it was last read".to_owned(),
                _ => trouble.line(),
            });
        }
        let rest = head(f, area, &slug, &note.join(" · "));
        let items = items(repo, &local.branch, report);
        // With no row to say more about, the list has the whole page.
        let (list, under) = with_foot(rest, if items.is_empty() { 0 } else { 4 }, 3);
        let width = usize::from(list.width);
        let at = self.listing.at();
        let mine = repo.and_then(|repo| of_branch(repo, &local.branch));
        let pulls = items.iter().filter(|item| matches!(item, Item::Pull(_))).count();
        let others = pulls.saturating_sub(usize::from(mine.is_some()));

        let mut lines: Vec<Lined> = Vec::new();
        lines.push((None, heading(" this branch")));
        let mut rows = items.iter().enumerate();
        if mine.is_some()
            && let Some((row, Item::Pull(pull))) = rows.next()
        {
            lines.push((Some(row), pull_row(pull, width, row == at)));
        }
        match (mine, repo, &trouble) {
            (Some(_), ..) => {}
            (None, Some(_), _) => {
                let nothing = format!("No pull request is open for {}.", plain(&local.branch));
                lines.extend(told(&nothing, width));
            }
            (None, None, Some(trouble)) => {
                let (title, why) = trouble.words();
                lines.push((None, Line::from(vec![Span::raw("   "), strong(title)])));
                lines.extend(told(&why, width));
            }
            (None, None, None) if self.task.running() => {
                lines.extend(told("Reading its pull requests.", width));
            }
            (None, None, None) => lines.extend(told("Not read yet: r reads it.", width)),
        }
        lines.extend(shuck_lines(cx, width).into_iter().map(|line| (None, line)));
        if mine.is_some()
            && let Some(detail) = own.and_then(|read| read.branch.as_ref())
        {
            lines.push((None, reviews_line(detail)));
        }

        if others > 0 {
            lines.push((None, Line::default()));
            lines.push((None, heading(&format!(" other open pull requests ({others})"))));
        }
        let mut pins_headed = false;
        for (row, item) in rows {
            match item {
                Item::Pull(pull) => lines.push((Some(row), pull_row(pull, width, row == at))),
                Item::Pin(finding) => {
                    if !pins_headed {
                        pins_headed = true;
                        lines.push((None, Line::default()));
                        lines.push((None, heading(" action pins")));
                    }
                    lines.push((Some(row), pin_row(finding, width, row == at)));
                }
            }
        }
        if !pins_headed {
            lines.push((None, Line::default()));
            lines.push((None, heading(" action pins")));
        }
        let audit = match self.pins.get() {
            None => "Reading the workflow files.".to_owned(),
            Some((Err(why), _)) => format!("The workflow files could not be read: {why}"),
            Some((Ok(report), lookups)) => {
                let all = report.findings.len();
                let mut text = if all == 0 {
                    "No workflow uses an action.".to_owned()
                } else if report.unpinned == 0 && report.stale == 0 {
                    format!("{all} references, none loose.")
                } else {
                    format!(
                        "{all} references: {} not pinned, {} behind.",
                        report.unpinned, report.stale
                    )
                };
                if !lookups && all > 0 {
                    text.push_str(
                        " Releases were not looked up, so a pin that is behind is not found here.",
                    );
                }
                text
            }
        };
        lines.extend(told(&audit, width));

        let under_text = match items.get(at) {
            Some(Item::Pull(pull)) => pull_about(pull),
            Some(Item::Pin(finding)) => pin_about(finding),
            None => Vec::new(),
        };
        self.listing.draw(f, list, lines);
        foot(f, under, &under_text);
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        self.find(cx);
        if matches!(self.local, Some(None)) {
            return Act::Pass;
        }
        if self.listing.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.open(),
            KeyCode::Char('r') => {
                self.look(cx, true);
                Act::Refresh
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        let read = self.task.poll();
        let audited = self.pins.poll();
        if read || audited { Act::Redraw } else { Act::None }
    }

    fn shown(&mut self, cx: &Cx<'_>) -> Act {
        self.look(cx, false);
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
        self.task.running() || self.pins.running()
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, time::Instant};

    use ratatui::crossterm::event::KeyModifiers;
    use skim::model::{CiState, Readiness};

    use super::*;
    use crate::{
        snapshot::{Ci, FailedJob, Snapshot},
        ui::tabs::{
            self,
            repos::{
                fixtures::screen,
                store::{
                    Store,
                    tests::{repo, update},
                },
            },
        },
    };

    /// A checkout of `o/busy` on the branch `topic`, with two workflow
    /// references: one loose, one pinned.
    fn checkout() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        fs::create_dir_all(git.join("refs/heads")).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
        fs::write(git.join("refs/heads/topic"), format!("{}\n", "a".repeat(40))).unwrap();
        fs::write(
            git.join("config"),
            "[remote \"origin\"]\n\turl = https://github.com/o/busy.git\n",
        )
        .unwrap();
        let workflows = dir.path().join(".github/workflows");
        fs::create_dir_all(&workflows).unwrap();
        fs::write(
            workflows.join("ci.yml"),
            format!(
                "jobs:\n  test:\n    steps:\n      - uses: actions/checkout@v4\n      - uses: actions/cache@{} # v4.0.0\n",
                "b".repeat(40)
            ),
        )
        .unwrap();
        dir
    }

    fn store() -> Shared {
        let mut busy = repo(
            "busy",
            CiState::Passing,
            vec![update(4, "Update serde", Readiness::Ready, "Every check passed.")],
        );
        busy.pulls = vec![
            PullSummary {
                update: None,
                author: "someone".into(),
                ..update(8, "Another thing", Readiness::Ready, "Every check passed.")
            },
            PullSummary {
                update: None,
                author: "me".into(),
                head_ref: "topic".into(),
                ..update(9, "Fix the parser", Readiness::ChecksFailed, "A check failed: test.")
            },
        ];
        Store::with(vec![busy]).shared()
    }

    fn audited(page: &mut Here, cx: &Cx<'_>) {
        page.shown(cx);
        let began = Instant::now();
        while page.pins.get().is_none() {
            assert!(began.elapsed() < Duration::from_secs(20), "the audit never came");
            std::thread::sleep(Duration::from_millis(2));
            page.tick(cx);
        }
    }

    fn press(page: &mut Here, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn the_branchs_pull_request_comes_first_with_what_shuck_says_then_the_pins() {
        let dir = checkout();
        let snapshot = Snapshot {
            ci: Ci {
                verdict: "failing".into(),
                failed: vec![FailedJob {
                    name: "CI / test".into(),
                    steps: vec!["Run cargo test".into()],
                    error: Some("assertion failed".into()),
                }],
                source: Some("monitor"),
                ..Ci::default()
            },
            ..Snapshot::default()
        };
        let cx = Cx { dir: dir.path(), ..tabs::test_cx(&snapshot) };
        let mut page = Here::new(store());
        audited(&mut page, &cx);
        assert!(page.task.idle(), "offline, GitHub is never asked");
        let rows = screen(&mut page, &cx, 130, 30);
        let text = rows.join("\n");
        for part in [
            "O/BUSY",
            "on topic",
            "offline: as it was last read",
            "THIS BRANCH",
            "#9 Fix the parser",
            "shuck: failing",
            "as the monitor last saw it",
            "✗ CI / test: Run cargo test  assertion failed",
            "OTHER OPEN PULL REQUESTS (2)",
            "#8 Another thing",
            "#4 Update serde",
            "ACTION PINS",
            ".github/workflows/ci.yml:4",
            "actions/checkout@v4",
            "not pinned",
            "2 references: 1 not pinned, 0 behind.",
            "Releases were not looked up",
        ] {
            assert!(text.contains(part), "{part}:\n{text}");
        }
        assert!(text.find("#9 Fix").unwrap() < text.find("#8 Another").unwrap(), "{text}");
        for (width, height) in [(34, 6), (70, 18), (100, 30), (220, 70)] {
            screen(&mut page, &cx, width, height);
        }

        // A note of shuck's that does not fit beside the verdict is folded
        // under it, and none of it is lost at the edge.
        let noted = Snapshot {
            ci: Ci {
                verdict: "unknown".into(),
                note: Some(
                    "no open pull request for this branch: \"topic\" in o/busy, which is quite a lot to say".into(),
                ),
                ..Ci::default()
            },
            ..Snapshot::default()
        };
        let narrow = Cx { dir: dir.path(), ..tabs::test_cx(&noted) };
        let text = screen(&mut page, &narrow, 60, 30).join("\n");
        assert!(text.contains("shuck: unknown\n"), "{text}");
        assert!(text.contains("quite a lot to say"), "{text}");
        let text = screen(&mut page, &narrow, 130, 30).join("\n");
        assert!(text.contains("shuck: unknown · no open pull request"), "{text}");

        let Act::Push(pull) = press(&mut page, &cx, KeyCode::Enter) else { panic!("opens") };
        assert_eq!(pull.title(), "o/busy#9");
        press(&mut page, &cx, KeyCode::End);
        let text = screen(&mut page, &cx, 130, 30).join("\n");
        assert!(text.contains("A tag or a branch can be moved"), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Enter), Act::Say(..)));
        // The sections' own keys are passed on.
        assert!(matches!(press(&mut page, &cx, KeyCode::Right), Act::Pass));
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('r')), Act::Refresh));
    }

    #[test]
    fn a_pin_with_a_known_release_is_copied_ready_to_paste() {
        let dir = checkout();
        let snapshot = Snapshot::default();
        let cx = Cx { dir: dir.path(), ..tabs::test_cx(&snapshot) };
        let mut page = Here::new(Store::with(Vec::new()).shared());
        audited(&mut page, &cx);
        if let Some((Ok(report), _)) = page.pins.get_mut()
            && let Some(finding) = report.findings.first_mut()
        {
            finding.pin_line = format!("actions/checkout@{} # v4.2.2", "c".repeat(40));
        }
        let text = screen(&mut page, &cx, 130, 30).join("\n");
        assert!(text.contains("Offline"), "with nothing kept, the page says why: {text}");
        assert!(text.contains("Pin it as: actions/checkout@cccc"), "{text}");
        let Act::Many(acts) = press(&mut page, &cx, KeyCode::Enter) else { panic!("copies") };
        assert!(matches!(acts.first(), Some(Act::Copy(line)) if line.ends_with("# v4.2.2")));
    }

    #[test]
    fn a_directory_that_is_no_checkout_says_so_and_takes_no_key() {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = Snapshot::default();
        let cx = Cx { dir: dir.path(), ..tabs::test_cx(&snapshot) };
        let mut page = Here::new(store());
        page.shown(&cx);
        let text = screen(&mut page, &cx, 100, 16).join("\n");
        assert!(text.contains("Not a GitHub checkout"), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Enter), Act::Pass));
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('r')), Act::Pass));
        assert!(page.pins.idle() && page.task.idle());
        assert_eq!(page.hints(&cx), Vec::<Hint>::new());
    }

    #[test]
    fn a_name_that_could_not_be_a_repository_is_no_checkout() {
        let dir = checkout();
        fs::write(
            dir.path().join(".git/config"),
            "[remote \"origin\"]\n\turl = https://example.com/nothing\n",
        )
        .unwrap();
        assert_eq!(local(dir.path()), None);
        fs::write(
            dir.path().join(".git/config"),
            "[remote \"origin\"]\n\turl = https://github.com/o/bad name\n",
        )
        .unwrap();
        assert_eq!(local(dir.path()), None, "a name with a space goes into no address");
        let nested = dir.path().join(".github/workflows");
        fs::write(
            dir.path().join(".git/config"),
            "[remote \"origin\"]\n\turl = git@github.com:o/busy.git\n",
        )
        .unwrap();
        let found = local(&nested).unwrap();
        assert_eq!((found.slug().as_str(), found.branch.as_str()), ("o/busy", "topic"));
        assert_eq!(found.root, dir.path());
    }
}
