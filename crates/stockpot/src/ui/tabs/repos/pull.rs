//! A pull request's page: what it is, its checks with why the failed ones
//! failed, the reviews so far, its files, and the review being written.
//!
//! Nothing here sends anything. A verdict, a summary and the comments on
//! lines are kept on this machine; `a` shows the plan, asks, and then runs
//! `stockpot skim pr ... --apply`, which sends the review in one request.

use std::{path::PathBuf, time::Duration};

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};
use shuck_gh::{repos::valid_name, write::MergeMethod};
use skim::{
    load::{Failure, PullDetail},
    pending::Verdict,
    plan::{self, Acts, Plan, Reviewing},
};

use super::{
    common::{Trouble, asked, open, ready_cell, run, short},
    diffview::DiffPage,
    listing::{Lined, Listing, foot, with_foot},
    reader::{Kind, Reader, text_lines, uncoloured},
    review::{Review, SharedReview},
};
use crate::ui::{
    kit::{
        draw::{self, Row, chip, faint, heading, muted, strong, toned, top, waiting},
        task::Task,
        text::{cells, clip, plain},
    },
    view::{Act, Ask, Cx, Hint, Pick, Prompt, Reply, Risk, Tone, View, hint},
};

const VERDICT: &str = "repos.pull.verdict";
const SUMMARY: &str = "repos.pull.summary";
const MERGE: &str = "repos.pull.merge";
const SEND: &str = "repos.pull.send";
const RAN: &str = "repos.pull.ran";
const NOTE: &str = "repos.pull.note";
const MOVED: &str = "repos.pull.moved";

/// How many failed jobs have their logs read for the page.
const LOGS: usize = 3;
/// How many passed checks are listed one by one before they are counted.
const PASSED_SHOWN: usize = 4;

/// What a background read brings back.
struct Loaded {
    detail: PullDetail,
    failures: Vec<Failure>,
    note: String,
}

fn load(owner: &str, repo: &str, number: u64) -> Result<Loaded, Trouble> {
    let session = open()?;
    let detail = session.pull(owner, repo, number).map_err(|e| Trouble::of(&e))?;
    let failed = detail.checks.iter().any(|check| check.state == "failed");
    let (failures, note) =
        match failed.then(|| session.failures(owner, repo, &detail.summary.head_sha, LOGS)) {
            Some(Ok(failures)) => (failures, String::new()),
            Some(Err(e)) => (
                Vec::new(),
                format!("Why the checks failed could not be read: {}", Trouble::of(&e).line()),
            ),
            None => (Vec::new(), String::new()),
        };
    Ok(Loaded { detail, failures, note })
}

/// One row of the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    /// The review being written, and what sending it would do.
    Plan,
    /// A check that failed, runs, or is one of a few that passed.
    Check(usize),
    /// The checks that passed, when there are many.
    Passed,
    /// A review someone submitted.
    Review(usize),
    /// A changed file.
    File(usize),
    /// A comment of the person's own, not sent.
    Note(usize),
    /// The description.
    Description,
}

impl Item {
    const fn group(self) -> &'static str {
        match self {
            Self::Plan | Self::Description => "",
            Self::Check(_) | Self::Passed => "checks",
            Self::Review(_) => "reviews",
            Self::File(_) => "files",
            Self::Note(_) => "your comments, not sent",
        }
    }
}

fn items(review: &Review) -> Vec<Item> {
    let Some(detail) = &review.detail else { return Vec::new() };
    let passed = detail.checks.iter().filter(|check| check.state == "passed").count();
    let folded = passed > PASSED_SHOWN;
    let mut items = vec![Item::Plan];
    items.extend(
        detail
            .checks
            .iter()
            .enumerate()
            .filter(|(_, check)| !(folded && check.state == "passed"))
            .map(|(at, _)| Item::Check(at)),
    );
    if folded {
        items.push(Item::Passed);
    }
    items.extend((0..detail.reviews.len()).map(Item::Review));
    items.extend((0..detail.files.len()).map(Item::File));
    items.extend((0..review.pending.notes.len()).map(Item::Note));
    items.push(Item::Description);
    items
}

fn check_tone(state: &str) -> Tone {
    match state {
        "passed" => Tone::Good,
        "failed" => Tone::Bad,
        _ => Tone::Warn,
    }
}

fn review_tone(state: &str) -> Tone {
    match state {
        "approved" => Tone::Good,
        "changes_requested" => Tone::Bad,
        _ => Tone::Plain,
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The first line of `text` that says something.
fn first_line(text: &str) -> String {
    text.lines().map(plain).find(|line| !line.trim().is_empty()).unwrap_or_default()
}

/// The words that plan what the page was asked for, as `skim pr` takes
/// them. The summary is not among them: the command reads it, with the
/// comments, from where the review is kept.
fn typed(detail: &PullDetail, acts: &Acts) -> Vec<String> {
    let mut words = vec!["skim".to_owned(), "pr".to_owned(), detail.name()];
    if let Some(review) = &acts.review {
        words.extend(["--review".to_owned(), review.verdict.word().to_owned()]);
    }
    match acts.merge {
        Some(Some(method)) => words.push(format!("--merge={}", method.as_str())),
        Some(None) => words.push("--merge".to_owned()),
        None => {}
    }
    words.extend(["--head".to_owned(), detail.summary.head_sha.clone()]);
    words
}

/// A pull request, and the review of it being written.
pub(super) struct PullPage {
    review: SharedReview,
    task: Task<Option<Result<Loaded, Trouble>>>,
    trouble: Option<Trouble>,
    listing: Listing,
    /// The merge that is planned with the review, when one is.
    merge: Option<MergeMethod>,
    /// The methods the last question about merging offered, in its order.
    methods: Vec<MergeMethod>,
    /// The command the last question was about.
    sending: Option<Vec<String>>,
    /// The comment the last prompt was about: its file, line and side.
    editing: Option<(String, u64, String)>,
    /// When the page was last drawn, so that it only asks while in sight.
    drawn: Option<Duration>,
    /// Whether the question about a moved head was asked.
    asked_moved: bool,
    /// Whether the page under this one is the repository's own, so that the
    /// path already names the repository.
    under_repo: bool,
}

impl PullPage {
    /// The page of `owner/repo#number`, keeping its review under `dir`.
    pub(super) fn new(owner: &str, repo: &str, number: u64, dir: Option<PathBuf>) -> Self {
        Self::over(Review::open(dir, owner, repo, number).shared())
    }

    /// The page over a review that is already there.
    pub(super) fn over(review: SharedReview) -> Self {
        Self {
            review,
            task: Task::default(),
            trouble: None,
            listing: Listing::default(),
            merge: None,
            methods: Vec::new(),
            sending: None,
            editing: None,
            drawn: None,
            asked_moved: false,
            under_repo: false,
        }
    }

    /// The page as the repository's own page opens it: the path above it
    /// names the repository, so its title is the number alone.
    pub(super) const fn under_repo(mut self) -> Self {
        self.under_repo = true;
        self
    }

    fn read(&mut self, cx: &Cx<'_>) {
        if cx.offline {
            if self.review.borrow().detail.is_none() {
                self.trouble = Some(Trouble::Offline);
            }
            return;
        }
        let review = self.review.borrow();
        let (owner, repo, number) = (review.owner.clone(), review.repo.clone(), review.number);
        self.task.start(move || Some(load(&owner, &repo, number)));
    }

    /// What the page was asked to send.
    fn acts(&self, review: &Review) -> Acts {
        Acts {
            review: review.pending.verdict.map(|verdict| Reviewing {
                verdict,
                summary: review.pending.summary.clone(),
                pending: review.pending.clone(),
            }),
            merge: self.merge.map(Some),
            ..Acts::default()
        }
    }

    /// The plan for what was asked, when anything was.
    fn plan(&self, review: &Review) -> Option<Plan> {
        let detail = review.detail.as_ref()?;
        let acts = self.acts(review);
        acts.any().then(|| plan::pull_actions(detail, &acts, &typed(detail, &acts)))
    }

    fn ask_moved(&mut self) -> Act {
        self.asked_moved = true;
        match self.review.borrow().moved_question() {
            Some((title, choices)) => Act::Pick(Pick { title, choices, at: 0, tag: MOVED }),
            None => Act::None,
        }
    }

    fn ask_verdict(&self) -> Act {
        let review = self.review.borrow();
        let at = review
            .pending
            .verdict
            .and_then(|verdict| Verdict::ALL.iter().position(|v| *v == verdict))
            .unwrap_or(0);
        let mut choices: Vec<String> = [
            "Comment: say something, decide nothing",
            "Approve",
            "Request changes: it blocks the merge until you approve",
        ]
        .iter()
        .map(|choice| (*choice).to_owned())
        .collect();
        choices.push("No verdict: keep the comments, plan no review".to_owned());
        Act::Pick(Pick {
            title: format!("Your verdict on #{}", review.number),
            choices,
            at,
            tag: VERDICT,
        })
    }

    fn ask_summary(&self) -> Act {
        let review = self.review.borrow();
        let help = match review.pending.verdict {
            Some(Verdict::RequestChanges) => "Needed: say what has to change.",
            Some(Verdict::Approve) => "Optional. Leave it empty to approve without a word.",
            _ => "Needed, unless you commented on a line.",
        };
        Act::Prompt(Prompt {
            title: "The summary of your review".to_owned(),
            help: format!("{help} It is kept here and sent only when you send the review."),
            value: review.pending.summary.clone(),
            secret: false,
            tag: SUMMARY,
        })
    }

    fn ask_merge(&mut self) -> Act {
        if self.merge.take().is_some() {
            return Act::Say("The merge is no longer planned.".to_owned(), Tone::Plain);
        }
        let review = self.review.borrow();
        let Some(detail) = &review.detail else { return Act::None };
        let pull = &detail.summary;
        if !pull.readiness.is_ready() {
            return Act::Say(
                format!(
                    "Not ready to merge ({}): {}",
                    ready_cell(pull).0,
                    plain(&pull.readiness.why)
                ),
                Tone::Warn,
            );
        }
        let all = [MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase];
        self.methods = all
            .into_iter()
            .filter(|method| {
                detail.merge_methods.is_empty()
                    || detail.merge_methods.iter().any(|allowed| allowed == method.as_str())
            })
            .collect();
        let mut choices: Vec<String> = self
            .methods
            .iter()
            .map(|method| match method {
                MergeMethod::Squash => "Squash: one commit with every change".to_owned(),
                MergeMethod::Merge => "Merge: a merge commit".to_owned(),
                MergeMethod::Rebase => "Rebase: the commits replayed on the base".to_owned(),
            })
            .collect();
        choices.push("Do not merge".to_owned());
        Act::Pick(Pick {
            title: format!("Plan to merge #{} how?", pull.number),
            choices,
            at: 0,
            tag: MERGE,
        })
    }

    /// The question before anything is sent: every step again, by name.
    fn ask_send(&mut self) -> Act {
        let review = self.review.borrow();
        if review.detail.is_none() {
            return Act::Say("It is still being read.".to_owned(), Tone::Plain);
        }
        if let Some(why) = &review.broken {
            return Act::Say(format!("The kept review cannot be used: {why}"), Tone::Bad);
        }
        if review.moved.is_some() {
            drop(review);
            return self.ask_moved();
        }
        let Some(plan) = self.plan(&review) else {
            return Act::Say(
                "Nothing to send yet: v picks a verdict, m plans a merge.".to_owned(),
                Tone::Plain,
            );
        };
        if let Some(held) = plan.held.first() {
            return Act::Say(
                format!("Not sent. {}: {}", plain(&held.subject), plain(&held.why)),
                Tone::Warn,
            );
        }
        if plan.steps.is_empty() {
            return Act::Say("Nothing to send.".to_owned(), Tone::Plain);
        }
        let reviews = plan.steps.iter().any(|step| step.act == plan::Act::Review);
        if reviews && !review.kept() {
            return Act::Say(
                "There is no state directory to keep the review in (set HOME or XDG_STATE_HOME), so it cannot be sent from here."
                    .to_owned(),
                Tone::Bad,
            );
        }
        let merges = plan.steps.iter().any(|step| step.act == plan::Act::Merge);
        let mut lines = Vec::new();
        for step in &plan.steps {
            lines.push(plain(&step.title));
            lines.push(plain(&step.detail));
            lines.push(format!("Risk: {}", plain(&step.risk)));
            lines.push(format!("Undo: {}", plain(&step.undo)));
        }
        lines.push(format!("Runs: {}", skim::show::command_line(&plan.command)));
        self.sending = Some(plan.command);
        Act::Ask(Ask {
            title: format!("Send this to GitHub for {}?", review.name()),
            lines: asked(&lines),
            risk: if merges { Risk::Destroys } else { Risk::Changes },
            yes: if merges { "Merge" } else { "Send" }.to_owned(),
            // A merge cannot be taken back, so it takes a typed word.
            word: merges.then(|| "merge".to_owned()),
            tag: SEND,
        })
    }

    /// Opens what the cursor is on.
    fn open(&mut self) -> Act {
        let review = self.review.borrow();
        let Some(detail) = &review.detail else { return Act::None };
        let Some(item) = items(&review).get(self.listing.at()).copied() else { return Act::None };
        match item {
            Item::Plan if review.moved.is_some() => {
                drop(review);
                self.ask_moved()
            }
            Item::Plan => {
                drop(review);
                self.ask_verdict()
            }
            Item::Check(at) => {
                let Some(check) = detail.checks.get(at) else { return Act::None };
                let failures: Vec<&Failure> =
                    review.failures.iter().filter(|f| f.check == check.name).collect();
                if failures.is_empty() {
                    return Act::Say(
                        format!("{}: {}", plain(&check.name), plain(&check.detail)),
                        check_tone(&check.state),
                    );
                }
                let mut lines = Vec::new();
                for failure in failures {
                    lines.extend(failure_lines(failure));
                }
                Act::Push(Box::new(Reader::new(plain(&check.name), lines)))
            }
            Item::Passed => {
                let lines = detail
                    .checks
                    .iter()
                    .filter(|check| check.state == "passed")
                    .map(|check| {
                        (Kind::Text, format!("{}  {}", plain(&check.name), plain(&check.detail)))
                    })
                    .collect();
                Act::Push(Box::new(Reader::new("Checks that passed", lines)))
            }
            Item::Review(at) => {
                let Some(said) = detail.reviews.get(at) else { return Act::None };
                let mut lines = vec![(
                    Kind::Head,
                    format!("{} {}", plain(&said.author), said.state.replace('_', " ")),
                )];
                lines.extend(text_lines(&said.body));
                for thread in &said.threads {
                    lines.push((Kind::Text, String::new()));
                    let state = if thread.collapsed {
                        format!(" ({})", plain(&thread.collapse_reason))
                    } else {
                        String::new()
                    };
                    lines.push((
                        Kind::Head,
                        format!("{}:{}{state}", plain(&thread.path), thread.line),
                    ));
                    for comment in &thread.comments {
                        lines.push((Kind::Note, format!("{}:", plain(&comment.author))));
                        lines.extend(text_lines(&comment.body));
                    }
                    if thread.hidden_comments > 0 {
                        lines.push((Kind::Note, format!("and {} more", thread.hidden_comments)));
                    }
                }
                Act::Push(Box::new(Reader::new(
                    format!("Review by {}", plain(&said.author)),
                    lines,
                )))
            }
            Item::File(at) => Act::Push(Box::new(DiffPage::new(self.review.clone(), at, None))),
            Item::Note(at) => {
                let Some(note) = review.pending.notes.get(at) else { return Act::None };
                match detail.files.iter().position(|file| file.path == note.path) {
                    Some(file) => Act::Push(Box::new(DiffPage::new(
                        self.review.clone(),
                        file,
                        Some((note.side.clone(), note.line)),
                    ))),
                    None => Act::Say(
                        format!("{} is not among the changed files now.", plain(&note.path)),
                        Tone::Warn,
                    ),
                }
            }
            Item::Description => {
                let mut lines = text_lines(&detail.body);
                if lines.iter().all(|(_, line)| line.trim().is_empty()) {
                    lines = vec![(Kind::Note, "It has no description.".to_owned())];
                }
                Act::Push(Box::new(Reader::new("Description", lines)))
            }
        }
    }

    /// The comment under the cursor: its file, line and side.
    fn note_here(&self) -> Option<(String, u64, String, String)> {
        let review = self.review.borrow();
        let Some(Item::Note(at)) = items(&review).get(self.listing.at()).copied() else {
            return None;
        };
        let note = review.pending.notes.get(at)?;
        Some((note.path.clone(), note.line, note.side.clone(), note.body.clone()))
    }

    fn kept(result: Result<(), String>, said: &str) -> Act {
        match result {
            Ok(()) if said.is_empty() => Act::Redraw,
            Ok(()) => Act::Many(vec![Act::Redraw, Act::Say(said.to_owned(), Tone::Plain)]),
            Err(why) => Act::Say(format!("It could not be kept: {why}"), Tone::Bad),
        }
    }
}

/// Why a job failed, as lines to read: each failing step, its command and
/// the lines around its error, as shuck's distiller cut them.
fn failure_lines(failure: &Failure) -> Vec<(Kind, String)> {
    let mut lines = vec![(Kind::Head, plain(&failure.job))];
    if !failure.note.is_empty() {
        lines.push((Kind::Note, plain(&failure.note)));
    }
    if failure.steps.is_empty() && failure.note.is_empty() {
        lines.push((
            Kind::Note,
            "Its log was not read: only the first few failed jobs are.".to_owned(),
        ));
    }
    for step in &failure.steps {
        lines.push((Kind::Text, String::new()));
        lines.push((Kind::Head, format!("step {}: {}", step.number, plain(&step.name))));
        if !step.command.is_empty() {
            lines.push((Kind::Note, format!("ran: {}", first_line(&uncoloured(&step.command)))));
        }
        lines.extend(text_lines(&uncoloured(&step.excerpt)));
    }
    lines.push((Kind::Text, String::new()));
    lines
}

/// What the review row says: how the review stands, and how to read that.
fn plan_words(review: &Review, merge: Option<MergeMethod>) -> (String, Tone) {
    if let Some(why) = &review.broken {
        return (format!("the kept review cannot be used: {why}"), Tone::Bad);
    }
    let pending = &review.pending;
    let notes = count(pending.notes.len(), "comment", "comments");
    if let Some(was) = &review.moved {
        return (
            format!("{notes} written at {}, and the head moved: enter decides", short(was)),
            Tone::Warn,
        );
    }
    let merging =
        merge.map_or_else(String::new, |method| format!(", then merge ({})", method.as_str()));
    match pending.verdict {
        None if pending.notes.is_empty() && merge.is_none() => (
            "not started: v picks a verdict, c on a line of a diff writes a comment".to_owned(),
            Tone::Plain,
        ),
        None if pending.notes.is_empty() => (format!("no review{merging}: not sent"), Tone::Warn),
        None => (format!("{notes} kept, no verdict yet: v picks one{merging}"), Tone::Warn),
        Some(verdict) => {
            let summary = match pending.summary.trim().chars().count() {
                0 => "no summary".to_owned(),
                n => format!("a summary of {n} characters"),
            };
            (format!("{}, {notes}, {summary}{merging}: not sent", verdict.says()), Tone::Warn)
        }
    }
}

impl View for PullPage {
    fn title(&self) -> String {
        let review = self.review.borrow();
        if self.under_repo { format!("#{}", review.number) } else { review.name() }
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let review = self.review.borrow();
        if review.detail.is_none() {
            return vec![hint("r", "read again")];
        }
        let mut hints = vec![hint("↑↓", "move"), hint("enter", "open")];
        if matches!(items(&review).get(self.listing.at()), Some(Item::Note(_))) {
            hints.push(hint("e", "edit"));
            hints.push(hint("x", "drop"));
        }
        hints.push(hint("v", "verdict"));
        hints.push(hint("s", "summary"));
        hints.push(hint("m", if self.merge.is_some() { "no merge" } else { "merge" }));
        if self.acts(&review).any() {
            hints.push(hint("a", "send"));
        }
        hints.push(hint("o", "browser"));
        hints.push(hint("r", "read again"));
        hints
    }

    // One page drawn top to bottom, with one arm for each kind of row.
    #[allow(clippy::too_many_lines)]
    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.drawn = Some(cx.clock);
        let review = self.review.borrow();
        let Some(detail) = &review.detail else {
            match &self.trouble {
                Some(trouble) => trouble.draw(f, area),
                None => waiting(f, area, &format!("Reading {}", review.name()), cx.clock),
            }
            return;
        };
        let pull = &detail.summary;
        let width = usize::from(area.width);

        // The top: what it is, and whether it can merge.
        let tall = area.height >= 12;
        let (head, rest) = top(area, if tall { 4 } else { 1 });
        let state = if detail.merged { "merged" } else { detail.state.as_str() };
        let (word, tone) = ready_cell(pull);
        let mut title = vec![
            Span::raw("  "),
            strong(clip(
                &format!("#{} {}", pull.number, plain(&pull.title)),
                width.saturating_sub(14),
            )),
            Span::raw("  "),
            chip(state, if state == "open" { Tone::Plain } else { Tone::Warn }),
        ];
        if self.task.running() {
            title.push(faint("  reading again"));
        }
        let facts = format!(
            "  by {} · {} into {} · +{} -{} in {} · head {}",
            plain(&pull.author),
            plain(&pull.head_ref),
            plain(&pull.base_ref),
            pull.additions,
            pull.deletions,
            count(detail.files.len(), "file", "files"),
            short(&pull.head_sha)
        );
        let ready = Line::from(vec![
            Span::raw("  "),
            toned(format!("{word}: "), tone),
            muted(clip(
                &plain(&pull.readiness.why),
                width.saturating_sub(cells(&word).saturating_add(6)),
            )),
        ]);
        let head_lines = if tall {
            vec![Line::default(), Line::from(title), Line::from(muted(clip(&facts, width))), ready]
        } else {
            vec![Line::from(title)]
        };
        f.render_widget(Paragraph::new(head_lines), head);

        let (list, under) = with_foot(rest, 4, 4);
        let width = usize::from(list.width);
        let at = self.listing.at();
        let items = items(&review);
        let plan = self.plan(&review);
        let mut lines: Vec<Lined> = Vec::new();
        let mut group = "";
        for (row, item) in items.iter().copied().enumerate() {
            let picked = row == at;
            if matches!(item, Item::File(0)) && detail.reviews.is_empty() {
                // No review to list: say so, or say why they were not read.
                let note = if detail.reviews_note.is_empty() {
                    "none yet".to_owned()
                } else {
                    plain(&detail.reviews_note)
                };
                lines.push((None, Line::default()));
                lines.push((None, heading(" reviews")));
                lines.push((
                    None,
                    Line::from(vec![Span::raw("   "), muted(clip(&note, width.saturating_sub(4)))]),
                ));
            }
            if item.group() != group || matches!(item, Item::Description) {
                group = item.group();
                lines.push((None, Line::default()));
                if !group.is_empty() {
                    lines.push((None, heading(&format!(" {group}"))));
                }
            }
            match item {
                Item::Plan => {
                    let (said, tone) = plan_words(&review, self.merge);
                    lines.push((
                        Some(row),
                        Row {
                            mark: toned(draw::mark(tone), tone),
                            name: "Your review",
                            detail: &said,
                            right: faint(if plan.is_some() { "a sends it" } else { "" }),
                            picked,
                            name_width: 0,
                        }
                        .line(width),
                    ));
                    for step in plan.iter().flat_map(|plan| &plan.steps) {
                        let text = format!("would send: {}", plain(&step.title));
                        lines.push((
                            None,
                            Line::from(vec![
                                Span::raw("     "),
                                muted(clip(&text, width.saturating_sub(6))),
                            ]),
                        ));
                    }
                    for held in plan.iter().flat_map(|plan| &plan.held) {
                        let text = format!("held: {}: {}", plain(&held.subject), plain(&held.why));
                        lines.push((
                            None,
                            Line::from(vec![
                                Span::raw("     "),
                                toned(clip(&text, width.saturating_sub(6)), Tone::Warn),
                            ]),
                        ));
                    }
                }
                Item::Check(check_at) => {
                    let Some(check) = detail.checks.get(check_at) else { continue };
                    let tone = check_tone(&check.state);
                    let name = if check.required {
                        format!("{} (required)", plain(&check.name))
                    } else {
                        plain(&check.name)
                    };
                    lines.push((
                        Some(row),
                        Row {
                            mark: toned(draw::mark(tone), tone),
                            name: &name,
                            detail: &plain(&check.detail),
                            right: toned(check.state.clone(), tone),
                            picked,
                            name_width: cells(&name).min(width / 2),
                        }
                        .line(width),
                    ));
                    // Why it failed, in the words of the log.
                    let failure = review.failures.iter().find(|f| f.check == check.name);
                    let said: Vec<String> = match failure {
                        Some(failure) if failure.steps.is_empty() => vec![plain(&failure.note)]
                            .into_iter()
                            .filter(|n| !n.is_empty())
                            .collect(),
                        Some(failure) => failure
                            .steps
                            .iter()
                            .take(1)
                            .flat_map(|step| {
                                // The lines are cut from a text that is made
                                // here, so they are gathered before it goes.
                                let excerpt = uncoloured(&step.excerpt);
                                let lines: Vec<String> = excerpt
                                    .lines()
                                    .map(plain)
                                    .filter(|line| !line.trim().is_empty())
                                    .take(3)
                                    .collect();
                                std::iter::once(format!(
                                    "step {}: {}",
                                    step.number,
                                    plain(&step.name)
                                ))
                                .chain(lines)
                            })
                            .collect(),
                        None => Vec::new(),
                    };
                    lines.extend(said.into_iter().map(|text| {
                        (
                            None,
                            Line::from(vec![
                                Span::raw("     "),
                                muted(clip(&text, width.saturating_sub(6))),
                            ]),
                        )
                    }));
                }
                Item::Passed => {
                    let passed = detail.checks.iter().filter(|c| c.state == "passed").count();
                    lines.push((
                        Some(row),
                        Row {
                            mark: toned(draw::mark(Tone::Good), Tone::Good),
                            name: &format!("{passed} checks passed"),
                            detail: "enter lists them",
                            right: Span::raw(""),
                            picked,
                            name_width: 0,
                        }
                        .line(width),
                    ));
                }
                Item::Review(review_at) => {
                    let Some(said) = detail.reviews.get(review_at) else { continue };
                    let tone = review_tone(&said.state);
                    let body = first_line(&said.body);
                    let about = match (body.is_empty(), said.threads.len()) {
                        (true, 0) => String::new(),
                        (true, n) => count(n, "thread", "threads"),
                        (false, 0) => body,
                        (false, n) => format!("{body} ({})", count(n, "thread", "threads")),
                    };
                    lines.push((
                        Some(row),
                        Row {
                            mark: toned(draw::mark(tone), tone),
                            name: &plain(&said.author),
                            detail: &about,
                            right: toned(said.state.replace('_', " "), tone),
                            picked,
                            name_width: 0,
                        }
                        .line(width),
                    ));
                }
                Item::File(file_at) => {
                    let Some(file) = detail.files.get(file_at) else { continue };
                    let (mark, tone) = match file.status.as_str() {
                        "added" => ("+", Tone::Good),
                        "removed" => ("-", Tone::Bad),
                        "renamed" => ("→", Tone::Plain),
                        _ => ("·", Tone::Plain),
                    };
                    let mine = review.pending.notes.iter().filter(|n| n.path == file.path).count();
                    let theirs = review.threads(&file.path).len();
                    let mut about = Vec::new();
                    if !file.previous_path.is_empty() {
                        about.push(format!("was {}", plain(&file.previous_path)));
                    }
                    if file.no_patch {
                        about.push("no patch: binary, or too large".to_owned());
                    }
                    if mine > 0 {
                        about.push(format!("{} of yours", count(mine, "comment", "comments")));
                    }
                    if theirs > 0 {
                        about.push(count(theirs, "thread", "threads"));
                    }
                    let name = plain(&file.path);
                    lines.push((
                        Some(row),
                        Row {
                            mark: toned(mark, tone),
                            name: &name,
                            detail: &about.join(" · "),
                            right: muted(format!("+{} -{}", file.additions, file.deletions)),
                            picked,
                            name_width: cells(&name).min(width.saturating_sub(24)),
                        }
                        .line(width),
                    ));
                }
                Item::Note(note_at) => {
                    let Some(note) = review.pending.notes.get(note_at) else { continue };
                    let adrift = !note.is_on(&detail.files);
                    let right = if adrift {
                        toned("not in the diff now", Tone::Bad)
                    } else if note.side == "LEFT" {
                        faint("old side")
                    } else {
                        Span::raw("")
                    };
                    lines.push((
                        Some(row),
                        Row {
                            mark: toned("●", if adrift { Tone::Bad } else { Tone::Warn }),
                            name: &format!("{}:{}", plain(&note.path), note.line),
                            detail: &first_line(&note.body),
                            right,
                            picked,
                            name_width: 0,
                        }
                        .line(width),
                    ));
                }
                Item::Description => {
                    let body_lines = detail.body.lines().count();
                    lines.push((
                        Some(row),
                        Row {
                            mark: faint("·"),
                            name: "Description",
                            detail: &first_line(&detail.body),
                            right: muted(count(body_lines, "line", "lines")),
                            picked,
                            name_width: 0,
                        }
                        .line(width),
                    ));
                }
            }
        }
        for note in detail
            .unread
            .iter()
            .map(|unread| plain(&unread.line()))
            .chain(Some(plain(&review.failures_note)).filter(|note| !note.is_empty()))
        {
            lines.push((
                None,
                Line::from(vec![Span::raw("   "), muted(clip(&note, width.saturating_sub(4)))]),
            ));
        }

        let under_text: Vec<String> = match items.get(at).copied() {
            Some(Item::Plan) => {
                let mut said = vec![
                    "v verdict · s summary · m merge · a send. On a file: enter, then c on a line writes a comment."
                        .to_owned(),
                ];
                let summary = review.pending.summary.trim();
                if !summary.is_empty() {
                    said.push(format!("Summary: {}", plain(summary)));
                }
                if let Some(step) = plan.iter().flat_map(|plan| &plan.steps).next() {
                    said.push(format!("{} {}", plain(&step.detail), plain(&step.risk)));
                }
                said
            }
            Some(Item::Check(check_at)) => detail
                .checks
                .get(check_at)
                .map_or_default(|check| {
                    vec![format!(
                        "{}: {} ({}){}",
                        plain(&check.name),
                        plain(&check.detail),
                        plain(&check.app),
                        if check.state == "failed" { ". Enter shows why it failed." } else { "" }
                    )]
                }),
            Some(Item::Passed) => vec!["Enter lists the checks that passed.".to_owned()],
            Some(Item::Review(review_at)) => detail
                .reviews
                .get(review_at)
                .map_or_default(|said| {
                    vec![
                        format!("{} {}. Enter shows it in full.", plain(&said.author), said.state.replace('_', " ")),
                        first_line(&said.body),
                    ]
                }),
            Some(Item::File(file_at)) => detail
                .files
                .get(file_at)
                .map_or_default(|file| {
                    vec![format!(
                        "{} ({}), +{} -{}. Enter opens its diff.",
                        plain(&file.path),
                        plain(&file.status),
                        file.additions,
                        file.deletions
                    )]
                }),
            Some(Item::Note(note_at)) => review
                .pending
                .notes
                .get(note_at)
                .map_or_default(|note| {
                    vec![
                        format!(
                            "Your comment on {}:{}, not sent. e edits it, x drops it, enter goes to the line.",
                            plain(&note.path),
                            note.line
                        ),
                        plain(&note.body),
                    ]
                }),
            Some(Item::Description) => vec!["Enter shows the description in full.".to_owned()],
            None => Vec::new(),
        };
        drop(review);
        self.listing.draw(f, list, lines);
        foot(f, under, &under_text);
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        if self.review.borrow().detail.is_none() {
            return match key.code {
                KeyCode::Char('r') => {
                    self.trouble = None;
                    self.read(cx);
                    Act::Redraw
                }
                _ => Act::Pass,
            };
        }
        if self.listing.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.open(),
            KeyCode::Char('v') => self.ask_verdict(),
            KeyCode::Char('s') => self.ask_summary(),
            KeyCode::Char('m') => self.ask_merge(),
            KeyCode::Char('a') => self.ask_send(),
            KeyCode::Char('e') => match self.note_here() {
                Some((path, line, side, body)) => {
                    let title = format!("Your comment on {}:{line}", plain(&path));
                    self.editing = Some((path, line, side));
                    Act::Prompt(Prompt {
                        title,
                        help: "Kept here until you send the review. Empty drops it.".to_owned(),
                        value: body,
                        secret: false,
                        tag: NOTE,
                    })
                }
                None => Act::Say(
                    "e edits a comment of yours: put the cursor on one.".to_owned(),
                    Tone::Plain,
                ),
            },
            KeyCode::Char('x') => match self.note_here() {
                Some((path, line, side, _)) => {
                    let mut review = self.review.borrow_mut();
                    review.pending.remove(&path, line, &side);
                    Self::kept(
                        review.keep(),
                        &format!("Dropped your comment on {}:{line}.", plain(&path)),
                    )
                }
                None => Act::Say(
                    "x drops a comment of yours: put the cursor on one.".to_owned(),
                    Tone::Plain,
                ),
            },
            KeyCode::Char('o') => {
                let review = self.review.borrow();
                // The address is put together here, from names that are names.
                if valid_name(&review.owner) && valid_name(&review.repo) {
                    Act::Open(format!(
                        "https://github.com/{}/{}/pull/{}",
                        review.owner, review.repo, review.number
                    ))
                } else {
                    Act::None
                }
            }
            KeyCode::Char('r') => {
                self.read(cx);
                Act::Redraw
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, cx: &Cx<'_>) -> Act {
        if !self.task.poll() {
            return Act::None;
        }
        match self.task.get_mut().and_then(Option::take) {
            Some(Ok(loaded)) => {
                self.trouble = None;
                self.review.borrow_mut().take(loaded.detail, loaded.failures, loaded.note);
            }
            Some(Err(trouble)) => self.trouble = Some(trouble),
            None => {}
        }
        // A question only while the page is the one in sight.
        let in_sight =
            self.drawn.is_some_and(|at| cx.clock.saturating_sub(at) < Duration::from_secs(1));
        if in_sight && !self.asked_moved && self.review.borrow().moved.is_some() {
            return Act::Many(vec![Act::Redraw, self.ask_moved()]);
        }
        Act::Redraw
    }

    fn reply(&mut self, reply: &Reply, cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Picked(VERDICT, at) => {
                let verdict = Verdict::ALL.get(*at).copied();
                let kept = {
                    let mut review = self.review.borrow_mut();
                    review.pending.verdict = verdict;
                    review.keep()
                };
                match (kept, verdict) {
                    (Err(why), _) => Act::Say(format!("It could not be kept: {why}"), Tone::Bad),
                    (Ok(()), Some(_)) => self.ask_summary(),
                    (Ok(()), None) => Act::Redraw,
                }
            }
            Reply::Text(SUMMARY, text) => {
                let mut review = self.review.borrow_mut();
                text.trim().clone_into(&mut review.pending.summary);
                Self::kept(review.keep(), "")
            }
            Reply::Picked(MERGE, at) => {
                self.merge = self.methods.get(*at).copied();
                Act::Redraw
            }
            Reply::Text(NOTE, text) => {
                let Some((path, line, side)) = self.editing.take() else { return Act::None };
                let mut review = self.review.borrow_mut();
                review.pending.put(&path, line, &side, text);
                Self::kept(review.keep(), "")
            }
            Reply::Picked(MOVED, at) => {
                let mut review = self.review.borrow_mut();
                match at {
                    0 => Self::kept(review.follow_head(), "Kept for the new commit."),
                    1 => Self::kept(review.drop_notes(), "Dropped."),
                    _ => Act::None,
                }
            }
            Reply::Yes(SEND) => match self.sending.take() {
                Some(command) => {
                    let name = self.review.borrow().name();
                    run(format!("Send to {name}"), &command, RAN)
                }
                None => Act::None,
            },
            Reply::No(SEND) => {
                self.sending = None;
                Act::None
            }
            Reply::Ran(RAN, code) => {
                // Whatever it did, the pull request and what is kept of
                // the review may be different now.
                if *code == Some(0) {
                    self.merge = None;
                }
                self.review.borrow_mut().reload();
                self.read(cx);
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, cx: &Cx<'_>) -> Act {
        if self.review.borrow().detail.is_none() && self.task.idle() {
            self.read(cx);
        }
        if !self.asked_moved && self.review.borrow().moved.is_some() {
            return self.ask_moved();
        }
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
        self.task.running()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;
    use skim::{model::Readiness, pending::Pending};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::tabs::{
            self,
            repos::fixtures::{detail, failure, screen, whole},
        },
    };

    fn page(dir: Option<PathBuf>) -> PullPage {
        let mut review = Review::open(dir, "o", "r", 12);
        review.take(detail(), vec![failure()], String::new());
        PullPage::over(review.shared())
    }

    fn press(page: &mut PullPage, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    /// Moves the cursor to the first row that is `item`.
    fn go(page: &mut PullPage, item: Item) {
        let at = items(&page.review.borrow()).iter().position(|i| *i == item).unwrap();
        page.listing.go(at);
    }

    #[test]
    fn the_page_shows_the_pull_request_its_checks_and_why_one_failed() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(None);
        let text = screen(&mut page, &cx, 120, 44).join("\n");
        for part in [
            "#12 Teach the parser about [1mtabs",
            "by someone · parser-tabs into main · +3 -1 in 2 files · head aaaaaaa",
            "checks failed: A check failed: test.",
            "Your review",
            "not started: v picks a verdict",
            "CHECKS",
            "test (required)",
            "step 4: Run cargo test",
            "assertion `left == right` failed",
            "lint",
            "REVIEWS",
            "reviewer",
            "changes requested",
            "FILES",
            "src/main.rs",
            "1 thread",
            "+2 -1",
            "docs/old.md",
            "Description",
            "Tabs were read as one space.",
        ] {
            assert!(text.contains(part), "{part}:\n{text}");
        }
        // Text from GitHub is data: the escape in the title is not passed on.
        assert!(!text.contains('\u{1b}'));
        assert_eq!(page.title(), "o/r#12");
        for (width, height) in [(34, 6), (70, 18), (100, 30), (220, 70)] {
            screen(&mut page, &cx, width, height);
        }
        // Over the repository's own page, the path names the repository already.
        assert_eq!(page.under_repo().title(), "#12");
    }

    #[test]
    fn enter_opens_what_the_cursor_is_on() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(None);
        screen(&mut page, &cx, 120, 44);
        go(&mut page, Item::Check(0));
        let Act::Push(mut why) = press(&mut page, &cx, KeyCode::Enter) else {
            panic!("the failure")
        };
        assert_eq!(why.title(), "test");
        // The runner's colours around the command are gone, whole.
        let read = screen(&mut *why, &cx, 100, 20).join("\n");
        assert!(read.contains("ran: cargo test --workspace\n"), "{read}");
        assert!(read.contains("assertion `left == right` failed"), "{read}");
        go(&mut page, Item::Check(1));
        assert!(matches!(press(&mut page, &cx, KeyCode::Enter), Act::Say(..)));
        go(&mut page, Item::Review(0));
        let Act::Push(said) = press(&mut page, &cx, KeyCode::Enter) else { panic!("the review") };
        assert_eq!(said.title(), "Review by reviewer");
        go(&mut page, Item::File(0));
        let Act::Push(diff) = press(&mut page, &cx, KeyCode::Enter) else { panic!("the diff") };
        assert_eq!(diff.title(), "src/main.rs");
        go(&mut page, Item::Description);
        let Act::Push(body) = press(&mut page, &cx, KeyCode::Enter) else { panic!("the body") };
        assert_eq!(body.title(), "Description");
        let Act::Open(address) = press(&mut page, &cx, KeyCode::Char('o')) else { panic!("opens") };
        assert_eq!(address, "https://github.com/o/r/pull/12");
    }

    #[test]
    fn a_review_is_kept_then_planned_then_asked_about_and_only_then_run() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let dir = tempfile::tempdir().unwrap();
        let mut page = page(Some(dir.path().to_owned()));
        screen(&mut page, &cx, 120, 44);
        // Nothing asked for yet, so nothing to send.
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(..)));
        page.review.borrow_mut().pending.put("src/main.rs", 2, "RIGHT", "Why four?");
        page.review.borrow_mut().keep().unwrap();

        let Act::Pick(pick) = press(&mut page, &cx, KeyCode::Char('v')) else { panic!("asks") };
        assert_eq!((pick.tag, pick.choices.len()), (VERDICT, 4));
        let Act::Prompt(prompt) = page.reply(&Reply::Picked(VERDICT, 2), &cx) else {
            panic!("asks")
        };
        assert_eq!(prompt.tag, SUMMARY);
        assert!(prompt.help.starts_with("Needed: say what has to change."), "{}", prompt.help);
        // Requesting changes without saying which is held, with the reason, and not asked about.
        let Act::Say(held, Tone::Warn) = press(&mut page, &cx, KeyCode::Char('a')) else {
            panic!()
        };
        assert!(held.contains("needs a summary"), "{held}");
        page.reply(&Reply::Text(SUMMARY, " Tabs are four wide. ".into()), &cx);

        // It is on disk, where the command that sends it reads it, and nothing was sent.
        let kept = Pending::load(dir.path(), "o", "r", 12).unwrap().unwrap();
        assert_eq!(kept.verdict, Some(Verdict::RequestChanges));
        assert_eq!(kept.summary, "Tabs are four wide.");
        assert_eq!(kept.notes.len(), 1);

        let text = screen(&mut page, &cx, 120, 44).join("\n");
        assert!(
            text.contains("request changes, 1 comment, a summary of 19 characters: not sent"),
            "{text}"
        );
        assert!(
            text.contains("would send: submit a review on o/r#12: request changes, 1 comment"),
            "{text}"
        );

        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let lines = whole(&ask.lines);
        assert!(ask.lines.iter().all(|row| cells(row) <= 56), "{:?}", ask.lines);
        assert_eq!((ask.tag, ask.risk, ask.word.as_deref()), (SEND, Risk::Changes, None));
        assert_eq!(lines[0], "submit a review on o/r#12: request changes, 1 comment");
        let runs = lines.last().unwrap();
        assert!(
            runs.starts_with("Runs: stockpot skim pr o/r#12 --review request-changes --head "),
            "{runs}"
        );
        assert!(runs.contains("--apply --expect "), "{runs}");
        // No is no: nothing runs, and a later yes with nothing asked runs nothing.
        assert!(matches!(page.reply(&Reply::No(SEND), &cx), Act::None));
        assert!(matches!(page.reply(&Reply::Yes(SEND), &cx), Act::None));

        let Act::Ask(_) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let Act::Run(run) = page.reply(&Reply::Yes(SEND), &cx) else { panic!("runs") };
        assert_eq!(run.tag, RAN);
        assert_eq!(run.program, None, "stockpot itself");
        let words: Vec<&str> = run.args.iter().map(String::as_str).collect();
        assert_eq!(&words[..5], ["skim", "pr", "o/r#12", "--review", "request-changes"]);
        assert_eq!(words[words.len() - 3], "--apply");
        // The summary is read from the kept file, not passed on a command line.
        assert!(!words.contains(&"--summary"));
        // The digest at the end is the plan's own: the command refuses to
        // act when what it reads then gives another.
        let review = page.review.borrow();
        let made = plan::pull_actions(
            review.detail.as_ref().unwrap(),
            &page.acts(&review),
            &["skim".to_owned()],
        );
        assert_eq!(words[words.len() - 1], made.digest);
        drop(review);

        // When the command sent it, the kept file is gone and the page starts over.
        Pending::forget(dir.path(), "o", "r", 12).unwrap();
        page.reply(&Reply::Ran(RAN, Some(0)), &cx);
        assert!(page.review.borrow().pending.is_empty());
        assert!(matches!(page.reply(&Reply::Ran("someone.else", Some(0)), &cx), Act::None));
    }

    #[test]
    fn a_merge_is_planned_only_when_it_is_ready_and_takes_a_typed_word() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let dir = tempfile::tempdir().unwrap();
        let mut page = page(Some(dir.path().to_owned()));
        screen(&mut page, &cx, 120, 44);
        // The fixture's checks failed: it says why instead of planning.
        let Act::Say(why, Tone::Warn) = press(&mut page, &cx, KeyCode::Char('m')) else { panic!() };
        assert!(why.contains("Not ready to merge (checks failed): A check failed: test."), "{why}");

        {
            let mut review = page.review.borrow_mut();
            let detail = review.detail.as_mut().unwrap();
            detail.summary.readiness.state = Readiness::Ready;
            detail.summary.readiness.why = "Every check passed.".to_owned();
            detail.merge_methods = vec!["squash".to_owned(), "rebase".to_owned()];
        }
        let Act::Pick(pick) = press(&mut page, &cx, KeyCode::Char('m')) else { panic!("asks") };
        assert_eq!(pick.tag, MERGE);
        assert_eq!(pick.choices.len(), 3, "the two allowed, and no merge: {:?}", pick.choices);
        page.reply(&Reply::Picked(MERGE, 1), &cx);
        assert_eq!(page.merge, Some(MergeMethod::Rebase));
        page.reply(&Reply::Picked(VERDICT, 1), &cx);
        let text = screen(&mut page, &cx, 120, 44).join("\n");
        assert!(
            text.contains("approve, 0 comments, no summary, then merge (rebase): not sent"),
            "{text}"
        );
        assert!(text.contains("would send: merge o/r#12 (rebase)"), "{text}");

        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("asks") };
        let lines = whole(&ask.lines);
        assert!(ask.lines.iter().all(|row| cells(row) <= 56), "{:?}", ask.lines);
        assert_eq!(
            (ask.risk, ask.word.as_deref(), ask.yes.as_str()),
            (Risk::Destroys, Some("merge"), "Merge")
        );
        assert!(
            lines.iter().any(|line| line.contains("A merge cannot be taken back")),
            "{lines:?}"
        );
        let Act::Run(run) = page.reply(&Reply::Yes(SEND), &cx) else { panic!("runs") };
        assert!(run.args.contains(&"--merge=rebase".to_owned()), "{:?}", run.args);
        // m again takes the merge out of the plan; the last choice plans none.
        page.merge = Some(MergeMethod::Squash);
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('m')), Act::Say(..)));
        assert_eq!(page.merge, None);
        press(&mut page, &cx, KeyCode::Char('m'));
        page.reply(&Reply::Picked(MERGE, 2), &cx);
        assert_eq!(page.merge, None);
    }

    #[test]
    fn a_comment_is_edited_and_dropped_from_the_page_and_one_off_the_diff_holds_the_review() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let dir = tempfile::tempdir().unwrap();
        let mut page = page(Some(dir.path().to_owned()));
        {
            let mut review = page.review.borrow_mut();
            review.pending.put("src/main.rs", 2, "RIGHT", "Why four?");
            review.pending.put("src/main.rs", 90, "RIGHT", "Far away");
            review.pending.verdict = Some(Verdict::Comment);
            review.keep().unwrap();
        }
        let text = screen(&mut page, &cx, 120, 44).join("\n");
        assert!(text.contains("YOUR COMMENTS, NOT SENT"), "{text}");
        assert!(text.contains("src/main.rs:90") && text.contains("not in the diff now"), "{text}");
        assert!(
            text.contains(
                "held: review o/r#12: 1 comment(s) are on lines that are not in the diff"
            ),
            "{text}"
        );
        let Act::Say(held, _) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("held") };
        assert!(held.starts_with("Not sent."), "{held}");

        // e and x want the cursor on a comment.
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('e')), Act::Say(..)));
        go(&mut page, Item::Note(1));
        assert!(page.hints(&cx).iter().any(|h| h.keys == "x"));
        let Act::Push(diff) = press(&mut page, &cx, KeyCode::Enter) else { panic!("goes there") };
        assert_eq!(diff.title(), "src/main.rs");
        press(&mut page, &cx, KeyCode::Char('x'));
        assert_eq!(page.review.borrow().pending.notes.len(), 1);
        go(&mut page, Item::Note(0));
        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Char('e')) else { panic!("asks") };
        assert_eq!((prompt.tag, prompt.value.as_str()), (NOTE, "Why four?"));
        page.reply(&Reply::Text(NOTE, "Why four and not eight?".into()), &cx);
        let kept = Pending::load(dir.path(), "o", "r", 12).unwrap().unwrap();
        assert_eq!(kept.notes[0].body, "Why four and not eight?");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Ask(_)));
    }

    #[test]
    fn a_moved_head_is_asked_about_while_the_page_is_in_sight() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let dir = tempfile::tempdir().unwrap();
        let mut review = Review::open(Some(dir.path().to_owned()), "o", "r", 12);
        review.take(detail(), Vec::new(), String::new());
        review.pending.put("src/main.rs", 2, "RIGHT", "Why four?");
        review.keep().unwrap();
        let mut moved = detail();
        moved.summary.head_sha = "b".repeat(40);
        review.take(moved, Vec::new(), String::new());
        let mut page = PullPage::over(review.shared());
        let Act::Pick(pick) = page.shown(&cx) else { panic!("asks when it comes into sight") };
        assert_eq!(pick.tag, MOVED);
        // Asked once; until it is answered the page says so and sends nothing.
        assert!(matches!(page.shown(&cx), Act::None));
        let text = screen(&mut page, &cx, 120, 44).join("\n");
        assert!(
            text.contains("1 comment written at aaaaaaa, and the head moved: enter decides"),
            "{text}"
        );
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Pick(_)));
        page.listing.go(0);
        assert!(matches!(press(&mut page, &cx, KeyCode::Enter), Act::Pick(_)));
        page.reply(&Reply::Picked(MOVED, 0), &cx);
        assert_eq!(page.review.borrow().moved, None);
        assert_eq!(
            Pending::load(dir.path(), "o", "r", 12).unwrap().unwrap().head_sha,
            "b".repeat(40)
        );
    }

    #[test]
    fn offline_or_refused_the_page_says_what_is_missing() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = PullPage::new("o", "r", 12, None);
        assert!(matches!(page.shown(&cx), Act::None));
        assert!(!page.busy(), "offline, nothing is read");
        let text = screen(&mut page, &cx, 80, 16).join("\n");
        assert!(text.contains("Offline"), "{text}");
        page.trouble = Some(Trouble::Refused(404, "Not Found".to_owned()));
        let text = screen(&mut page, &cx, 80, 16).join("\n");
        assert!(text.contains("GitHub said no") && text.contains("404: Not Found"), "{text}");
        for code in [KeyCode::Char('a'), KeyCode::Char('v'), KeyCode::Enter, KeyCode::Esc] {
            assert!(matches!(press(&mut page, &cx, code), Act::Pass));
        }
    }
}
