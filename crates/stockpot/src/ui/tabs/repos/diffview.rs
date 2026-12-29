//! One file's diff: hunks, numbered lines, the review threads that are on
//! them, and the comments being written. A comment made here is kept on
//! this machine and marked on its line; nothing on this page sends it.
//!
//! A diff can be thousands of lines. The page is laid out once per width as
//! a list of small rows that only say where their text is; the text of a
//! row is made safe and styled when the row is on screen, not before.

use std::collections::HashMap;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use shuck_core::model::ReviewThread;
use skim::{
    diff::{self, FileDiff, LineKind},
    pending::Note,
};
use unicode_width::UnicodeWidthChar;

use super::{
    listing::{foot, with_foot},
    review::{Review, SharedReview},
};
use crate::{
    theme,
    ui::{
        kit::{
            draw::{accent, faint, muted, strong, toned, top},
            text::{cells, clip, fold, plain},
        },
        view::{Act, Cx, Hint, Prompt, Reply, Tone, View, hint},
    },
};

const NOTE: &str = "repos.diff.note";
const FIND: &str = "repos.diff.find";

/// How far one press moves a diff sideways, in cells.
const SIDEWAYS: usize = 8;
/// How many lines of one comment are shown under a line of the diff.
const SAID_LINES: usize = 8;

/// Who a line under a line of the diff is by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Voice {
    /// The person's own comment, not sent.
    Mine,
    /// The name over a comment someone else wrote.
    Name,
    /// The words of a comment someone else wrote.
    Words,
    /// A note about a thread: resolved, outdated, more comments.
    Aside,
}

/// One row of the page. A row says where its text is, not what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    /// A hunk's header.
    Hunk(usize),
    /// A piece of a line of a hunk: `take` characters of its text from
    /// `skip`. A long line that is wrapped has several, and `first` is the
    /// one the cursor stops on.
    Code { hunk: usize, line: usize, skip: usize, take: usize, first: bool },
    /// A line of a comment, under the line it is on.
    Said(Voice, String),
    /// Something to say that is no line of the diff.
    Info(String),
}

/// A file's diff as rows, for one width.
#[derive(Debug, Default)]
struct Laid {
    rows: Vec<Row>,
    /// The rows the cursor stops on: the first piece of each line.
    stops: Vec<usize>,
    /// How wide a line number is.
    digits: usize,
}

/// A line's text as it is shown: tabs as four spaces, and nothing that
/// could move the cursor or change a colour.
fn shown(text: &str) -> String {
    plain(&text.replace('\t', "    "))
}

/// `text` cut into pieces of at most `room` cells, as `(skip, take)` in
/// characters. A text that fits, or an empty one, is one piece.
fn pieces(text: &str, room: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let (mut start, mut count, mut used) = (0_usize, 0_usize, 0_usize);
    for c in text.chars() {
        let wide = c.width().unwrap_or(0);
        if used.saturating_add(wide) > room && count > 0 {
            out.push((start, count));
            start = start.saturating_add(count);
            (count, used) = (0, 0);
        }
        count = count.saturating_add(1);
        used = used.saturating_add(wide);
    }
    out.push((start, count));
    out
}

/// The part of `text` that starts `from` cells in and is at most `room` wide.
fn window(text: &str, from: usize, room: usize) -> String {
    let mut out = String::new();
    let (mut at, mut used) = (0_usize, 0_usize);
    for c in text.chars() {
        let wide = c.width().unwrap_or(0);
        if at >= from {
            if used.saturating_add(wide) > room {
                break;
            }
            out.push(c);
            used = used.saturating_add(wide);
        }
        at = at.saturating_add(wide);
    }
    out
}

/// The rows a comment someone else's thread adds under its line.
fn thread_rows(thread: &ReviewThread, room: usize, rows: &mut Vec<Row>) {
    if thread.collapsed {
        let first = thread.comments.first();
        let by = first.map_or_else(String::new, |c| format!("{}: ", plain(&c.author)));
        let said = first.map_or_else(String::new, |c| plain(c.body.lines().next().unwrap_or("")));
        let text = format!("{by}{said} ({})", plain(&thread.collapse_reason));
        rows.push(Row::Said(Voice::Aside, clip(&text, room)));
        return;
    }
    for comment in &thread.comments {
        rows.push(Row::Said(Voice::Name, format!("{}:", plain(&comment.author))));
        let lines: Vec<String> = comment
            .body
            .lines()
            .map(shown)
            .filter(|line| !line.trim().is_empty())
            .flat_map(|line| fold(&line, room))
            .collect();
        let more = lines.len().saturating_sub(SAID_LINES);
        rows.extend(lines.into_iter().take(SAID_LINES).map(|line| Row::Said(Voice::Words, line)));
        if more > 0 {
            rows.push(Row::Said(Voice::Aside, format!("{more} more lines: see the review")));
        }
    }
    if thread.hidden_comments > 0 {
        rows.push(Row::Said(
            Voice::Aside,
            format!("and {} more in this thread", thread.hidden_comments),
        ));
    }
}

/// Lays `file` out for a page `width` cells wide: every hunk, every line
/// (wrapped when `wrap`), and under each line what was said about it.
fn lay(
    file: &FileDiff,
    notes: &[Note],
    threads: &[&ReviewThread],
    width: usize,
    wrap: bool,
) -> Laid {
    let most = file
        .hunks
        .iter()
        .map(|h| {
            h.old_start.saturating_add(h.old_lines).max(h.new_start.saturating_add(h.new_lines))
        })
        .max()
        .unwrap_or(0);
    let digits = most.to_string().len().max(2);
    let room = width.saturating_sub(gutter(digits)).max(8);
    let said_room = room.saturating_sub(2).max(8);

    // Where each line number of either side is, to hang threads on.
    let (mut new_at, mut old_at) = (HashMap::new(), HashMap::new());
    for (h, hunk) in file.hunks.iter().enumerate() {
        for (l, line) in hunk.lines.iter().enumerate() {
            match line.anchor() {
                Some(("RIGHT", number)) => {
                    new_at.entry(number).or_insert((h, l));
                }
                Some((_, number)) => {
                    old_at.entry(number).or_insert((h, l));
                }
                None => {}
            }
        }
    }
    let mut hung: HashMap<(usize, usize), Vec<&ReviewThread>> = HashMap::new();
    let mut adrift = Vec::new();
    for thread in threads {
        match new_at.get(&thread.line).or_else(|| old_at.get(&thread.line)) {
            Some(place) => hung.entry(*place).or_default().push(*thread),
            None => adrift.push(*thread),
        }
    }
    let mine: HashMap<(&str, u64), &Note> =
        notes.iter().map(|note| ((note.side.as_str(), note.line), note)).collect();

    let mut laid = Laid { digits, ..Laid::default() };
    if file.hunks.is_empty() {
        laid.rows.push(Row::Info(if file.no_patch {
            "GitHub sent no patch for this file: it is binary, or too large to show.".to_owned()
        } else {
            "Nothing in this file's patch could be read as a diff.".to_owned()
        }));
    }
    if !adrift.is_empty() {
        laid.rows.push(Row::Info("Threads on lines that are not in this diff:".to_owned()));
        for thread in adrift {
            laid.rows.push(Row::Said(Voice::Aside, format!("line {}", thread.line)));
            thread_rows(thread, said_room, &mut laid.rows);
        }
    }
    for (h, hunk) in file.hunks.iter().enumerate() {
        laid.rows.push(Row::Hunk(h));
        for (l, line) in hunk.lines.iter().enumerate() {
            laid.stops.push(laid.rows.len());
            if wrap {
                for (part, (skip, take)) in pieces(&shown(&line.text), room).into_iter().enumerate()
                {
                    laid.rows.push(Row::Code { hunk: h, line: l, skip, take, first: part == 0 });
                }
            } else {
                laid.rows.push(Row::Code {
                    hunk: h,
                    line: l,
                    skip: 0,
                    take: usize::MAX,
                    first: true,
                });
            }
            if let Some(note) = line.anchor().and_then(|anchor| mine.get(&anchor)) {
                laid.rows.push(Row::Said(Voice::Mine, "you, not sent:".to_owned()));
                laid.rows.extend(
                    note.body
                        .lines()
                        .map(shown)
                        .flat_map(|text| fold(&text, said_room))
                        .map(|text| Row::Said(Voice::Mine, text)),
                );
            }
            for thread in hung.get(&(h, l)).into_iter().flatten() {
                thread_rows(thread, said_room, &mut laid.rows);
            }
        }
    }
    laid
}

/// How many cells stand before a line's text: the cursor, both numbers, a
/// mark for a comment and the sign.
const fn gutter(digits: usize) -> usize {
    digits.saturating_mul(2).saturating_add(7)
}

/// A file of a pull request, as a diff to read and comment on.
pub(super) struct DiffPage {
    review: SharedReview,
    file: usize,
    laid: Laid,
    /// What the rows were laid out for: the file, the review's version,
    /// the width, and whether long lines wrap.
    laid_for: Option<(usize, u64, usize, bool)>,
    /// Which stop the cursor is on.
    at: usize,
    /// The first row in sight.
    top: usize,
    /// How far the text is moved sideways, when long lines do not wrap.
    shift: usize,
    wrap: bool,
    /// What was last looked for.
    find: String,
    /// The line to start on: its side and number.
    want: Option<(String, u64)>,
    /// The line the last prompt was about.
    editing: Option<(String, u64)>,
    /// Where the rows were drawn, for the mouse.
    area: Rect,
}

impl DiffPage {
    /// The diff of the review's `file`th file, with the cursor on `want`
    /// (a side and a line) when that line is in it.
    pub(super) fn new(review: SharedReview, file: usize, want: Option<(String, u64)>) -> Self {
        Self {
            review,
            file,
            laid: Laid::default(),
            laid_for: None,
            at: 0,
            top: 0,
            shift: 0,
            wrap: true,
            find: String::new(),
            want,
            editing: None,
            area: Rect::default(),
        }
    }

    /// Lays the rows out again when the file, the review or the width changed.
    fn fit(&mut self, width: usize) {
        let handle = self.review.clone();
        let review = handle.borrow();
        let wanted = (self.file, review.version, width, self.wrap);
        if self.laid_for == Some(wanted) {
            return;
        }
        // The line the cursor is on, to find it again in the new rows.
        let was = self.laid.stops.get(self.at).and_then(|row| match self.laid.rows.get(*row) {
            Some(Row::Code { hunk, line, .. }) => Some((*hunk, *line)),
            _ => None,
        });
        let same_file = self.laid_for.is_some_and(|(file, ..)| file == self.file);
        self.laid = review
            .detail
            .as_ref()
            .and_then(|detail| detail.files.get(self.file))
            .map_or_else(Laid::default, |file| {
                let notes: Vec<Note> =
                    review.pending.notes.iter().filter(|n| n.path == file.path).cloned().collect();
                lay(file, &notes, &review.threads(&file.path), width, self.wrap)
            });
        self.laid_for = Some(wanted);
        if let (true, Some(was)) = (same_file, was) {
            self.at = self.stop_of(was).unwrap_or(self.at);
        }
        if let Some((side, number)) = self.want.take() {
            let file = review.detail.as_ref().and_then(|detail| detail.files.get(self.file));
            let found = self.laid.stops.iter().position(|row| {
                self.line_of(file, *row).and_then(diff::Line::anchor)
                    == Some((side.as_str(), number))
            });
            self.at = found.unwrap_or(self.at);
        }
        self.at = self.at.min(self.laid.stops.len().saturating_sub(1));
    }

    /// The stop that is line `line` of hunk `hunk`.
    fn stop_of(&self, (hunk, line): (usize, usize)) -> Option<usize> {
        self.laid.stops.iter().position(|row| {
            matches!(self.laid.rows.get(*row), Some(Row::Code { hunk: h, line: l, .. }) if (*h, *l) == (hunk, line))
        })
    }

    /// The line of the diff that row `row` shows.
    fn line_of<'a>(&self, file: Option<&'a FileDiff>, row: usize) -> Option<&'a diff::Line> {
        match self.laid.rows.get(row) {
            Some(Row::Code { hunk, line, .. }) => file?.hunks.get(*hunk)?.lines.get(*line),
            _ => None,
        }
    }

    /// The hunk the cursor is in.
    fn hunk_here(&self) -> Option<usize> {
        match self.laid.rows.get(*self.laid.stops.get(self.at)?) {
            Some(Row::Code { hunk, .. }) => Some(*hunk),
            _ => None,
        }
    }

    /// The cursor's line: its side and number for a comment, and its path.
    fn anchor_here(&self, review: &Review) -> Option<(String, &'static str, u64)> {
        let file = review.detail.as_ref()?.files.get(self.file)?;
        let line = self.line_of(Some(file), *self.laid.stops.get(self.at)?)?;
        let (side, number) = line.anchor()?;
        Some((file.path.clone(), side, number))
    }

    /// Moves the cursor by `by` lines, or the page when it has no lines.
    fn step(&mut self, by: isize) {
        if self.laid.stops.is_empty() {
            self.top =
                self.top.saturating_add_signed(by).min(self.laid.rows.len().saturating_sub(1));
            return;
        }
        self.at = self.at.saturating_add_signed(by).min(self.laid.stops.len().saturating_sub(1));
    }

    /// The first line of the next hunk, or of this one or the one before.
    fn hunk(&mut self, forward: bool) -> Act {
        let Some(here) = self.hunk_here() else { return Act::None };
        let first_of = |hunk: usize| self.stop_of((hunk, 0));
        let target = if forward {
            here.checked_add(1).and_then(first_of)
        } else if first_of(here) == Some(self.at) {
            here.checked_sub(1).and_then(first_of)
        } else {
            first_of(here)
        };
        match target {
            Some(stop) => {
                self.at = stop;
                Act::Redraw
            }
            None if forward => {
                Act::Say("This is the last hunk of the file.".to_owned(), Tone::Plain)
            }
            None => Act::Say("This is the first hunk of the file.".to_owned(), Tone::Plain),
        }
    }

    /// Another file of the pull request.
    fn other_file(&mut self, forward: bool) -> Act {
        let files = self.review.borrow().detail.as_ref().map_or(0, |detail| detail.files.len());
        let next = if forward { self.file.checked_add(1) } else { self.file.checked_sub(1) };
        match next.filter(|next| *next < files) {
            Some(next) => {
                self.file = next;
                (self.at, self.top, self.shift) = (0, 0, 0);
                self.laid_for = None;
                Act::Redraw
            }
            None if forward => Act::Say("This is the last file.".to_owned(), Tone::Plain),
            None => Act::Say("This is the first file.".to_owned(), Tone::Plain),
        }
    }

    /// The next line, or the one before, with what was looked for in it.
    fn seek(&mut self, forward: bool) -> Act {
        if self.find.is_empty() {
            return Act::Say("/ looks for something first.".to_owned(), Tone::Plain);
        }
        let needle = self.find.to_lowercase();
        let handle = self.review.clone();
        let review = handle.borrow();
        let file = review.detail.as_ref().and_then(|detail| detail.files.get(self.file));
        let count = self.laid.stops.len();
        // Every stop once, from the one after the cursor round to the cursor.
        let hit = (1..=count)
            .filter_map(|by| {
                let turned = if forward {
                    self.at.saturating_add(by)
                } else {
                    self.at.saturating_add(count).saturating_sub(by)
                };
                turned.checked_rem(count)
            })
            .find(|stop| {
                self.laid
                    .stops
                    .get(*stop)
                    .and_then(|row| self.line_of(file, *row))
                    .is_some_and(|line| line.text.to_lowercase().contains(&needle))
            });
        match hit {
            Some(stop) => {
                self.at = stop;
                Act::Redraw
            }
            None => {
                Act::Say(format!("No line of this file has {:?}.", plain(&self.find)), Tone::Warn)
            }
        }
    }

    /// Asks for the comment on the cursor's line.
    fn comment(&mut self, must_exist: bool) -> Act {
        let review = self.review.borrow();
        if review.moved.is_some() {
            return Act::Say(
                "The pull request moved since your comments were written. Go back to its page (esc) and say what to do with them first."
                    .to_owned(),
                Tone::Warn,
            );
        }
        let Some((path, side, number)) = self.anchor_here(&review) else {
            return Act::Say(
                "A comment goes on a line of the diff: this is none.".to_owned(),
                Tone::Plain,
            );
        };
        let kept = review.pending.note(&path, number, side).map(|note| note.body.clone());
        if must_exist && kept.is_none() {
            return Act::Say(
                "There is no comment of yours on this line: c writes one.".to_owned(),
                Tone::Plain,
            );
        }
        drop(review);
        self.editing = Some((side.to_owned(), number));
        Act::Prompt(Prompt {
            title: format!(
                "Comment on {}:{number}{}",
                plain(&path),
                if side == "LEFT" { " (the old side)" } else { "" }
            ),
            help: "Kept on this machine and marked on the line. It is sent with your review, from the pull request's page. Empty drops it."
                .to_owned(),
            value: kept.unwrap_or_default(),
            secret: false,
            tag: NOTE,
        })
    }

    /// Drops the comment on the cursor's line.
    fn drop_comment(&self) -> Act {
        let mut review = self.review.borrow_mut();
        let Some((path, side, number)) = self.anchor_here(&review) else { return Act::None };
        if !review.pending.remove(&path, number, side) {
            return Act::Say("There is no comment of yours on this line.".to_owned(), Tone::Plain);
        }
        match review.keep() {
            Ok(()) => Act::Say(format!("Dropped your comment on line {number}."), Tone::Plain),
            Err(why) => Act::Say(format!("It could not be kept: {why}"), Tone::Bad),
        }
    }

    /// Keeps the cursor's line in sight, with its hunk's header when the
    /// line is the hunk's first and what was said under it when that fits.
    fn scroll(&mut self, height: usize) {
        let rows = self.laid.rows.len();
        if let Some(row) = self.laid.stops.get(self.at).copied() {
            let next = self.laid.stops.get(self.at.saturating_add(1)).copied().unwrap_or(rows);
            let last = next.saturating_sub(1).max(row);
            // A hunk's header stands right over its first line.
            let lead = if matches!(self.laid.rows.get(row.wrapping_sub(1)), Some(Row::Hunk(_))) {
                row.saturating_sub(1)
            } else {
                row
            };
            if last >= self.top.saturating_add(height) && last.saturating_sub(lead) < height {
                self.top = last.saturating_add(1).saturating_sub(height);
            }
            if row >= self.top.saturating_add(height) {
                self.top = row.saturating_add(1).saturating_sub(height);
            }
            if lead < self.top {
                self.top = lead;
            }
        }
        self.top = self.top.min(rows.saturating_sub(height));
    }

    /// One row as a line of the screen.
    fn line(
        &self,
        review: &Review,
        file: &FileDiff,
        row: &Row,
        picked: bool,
        width: usize,
    ) -> Line<'static> {
        let digits = self.laid.digits;
        let indent = gutter(digits);
        let room = width.saturating_sub(indent);
        match row {
            Row::Hunk(hunk) => {
                let header = file.hunks.get(*hunk).map_or_default(diff::Hunk::header);
                Line::from(Span::styled(
                    format!(" {}", clip(&plain(&header), width.saturating_sub(2))),
                    Style::new().fg(theme::accent()),
                ))
            }
            Row::Info(text) => {
                Line::from(vec![Span::raw("  "), muted(clip(text, width.saturating_sub(3)))])
            }
            Row::Said(voice, text) => {
                let said = clip(text, room.saturating_sub(2));
                let (bar, words) = match voice {
                    Voice::Mine => (toned("● ", Tone::Warn), toned(said, Tone::Warn)),
                    Voice::Name => (faint("│ "), strong(said)),
                    Voice::Words => (faint("│ "), muted(said)),
                    Voice::Aside => (faint("│ "), faint(said)),
                };
                Line::from(vec![Span::raw(" ".repeat(indent)), bar, words])
            }
            Row::Code { hunk, line, skip, take, first } => {
                let Some(code) = file.hunks.get(*hunk).and_then(|h| h.lines.get(*line)) else {
                    return Line::default();
                };
                let text = shown(&code.text);
                let text = if self.wrap {
                    text.chars().skip(*skip).take(*take).collect()
                } else {
                    window(&text, self.shift, room)
                };
                let (sign, ink) = match code.kind {
                    LineKind::Added => ("+", theme::good()),
                    LineKind::Removed => ("-", theme::bad()),
                    LineKind::Context => (" ", theme::text()),
                    LineKind::Note => (" ", theme::faint()),
                };
                let mut style = Style::new().fg(ink);
                if !self.find.is_empty()
                    && code.text.to_lowercase().contains(&self.find.to_lowercase())
                {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }
                let number = |n: Option<u64>| match n {
                    Some(n) if *first => format!("{n:>digits$}"),
                    _ => " ".repeat(digits),
                };
                let noted = code
                    .anchor()
                    .is_some_and(|(side, n)| review.pending.note(&file.path, n, side).is_some());
                let mark = match (*first, noted) {
                    (true, true) => toned("●", Tone::Warn),
                    _ => Span::raw(" "),
                };
                let ground = if picked { theme::picked() } else { theme::back() };
                Line::from(vec![
                    if picked && *first { accent("▌") } else { Span::raw(" ") },
                    faint(number(code.old)),
                    Span::raw(" "),
                    faint(number(code.new)),
                    Span::raw(" "),
                    mark,
                    Span::styled(
                        format!(" {} ", if *first { sign } else { " " }),
                        Style::new().fg(ink),
                    ),
                    Span::styled(text, style),
                ])
                .style(Style::new().bg(ground))
            }
        }
    }
}

impl View for DiffPage {
    fn title(&self) -> String {
        let review = self.review.borrow();
        review
            .detail
            .as_ref()
            .and_then(|detail| detail.files.get(self.file))
            .map_or_else(|| "diff".to_owned(), |file| plain(&file.path))
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = vec![
            hint("↑↓", "line"),
            hint("[ ]", "hunk"),
            hint("n N", "file"),
            hint("c", "comment"),
        ];
        let review = self.review.borrow();
        let noted = self
            .anchor_here(&review)
            .is_some_and(|(path, side, number)| review.pending.note(&path, number, side).is_some());
        if noted {
            hints.push(hint("e", "edit"));
            hints.push(hint("x", "drop"));
        }
        hints.push(hint("/", "find"));
        if !self.find.is_empty() {
            hints.push(hint(". ,", "next, last"));
        }
        hints.push(hint("w", if self.wrap { "no wrap" } else { "wrap" }));
        if !self.wrap {
            hints.push(hint("←→", "sideways"));
        }
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, _cx: &Cx<'_>) {
        let (head, rest) = top(area, 2.min(area.height));
        let (list, under) = with_foot(rest, 3, 4);
        let width = usize::from(list.width);
        self.fit(width);
        let height = usize::from(list.height);
        self.scroll(height);
        self.area = list;

        let handle = self.review.clone();
        let review = handle.borrow();
        let Some(file) = review.detail.as_ref().and_then(|detail| detail.files.get(self.file))
        else {
            crate::ui::kit::draw::empty(
                f,
                area,
                "No such file",
                "This file is not among the changed files now. Esc goes back.",
            );
            return;
        };
        let files = review.detail.as_ref().map_or(0, |detail| detail.files.len());
        let cursor = self.laid.stops.get(self.at).copied();
        let here = self.hunk_here().map_or_else(String::new, |hunk| {
            format!(" · hunk {} of {}", hunk.saturating_add(1), file.hunks.len())
        });
        let shifted = if self.wrap || self.shift == 0 {
            String::new()
        } else {
            format!(" · from column {}", self.shift.saturating_add(1))
        };
        let mine = review.pending.notes.iter().filter(|note| note.path == file.path).count();
        let noted =
            if mine == 0 { String::new() } else { format!(" · {mine} of yours, not sent") };
        let name = clip(&plain(&file.path), usize::from(head.width).saturating_sub(4));
        let facts = format!(
            "{} · +{} -{} · file {} of {files}{here}{shifted}{noted}",
            plain(&file.status),
            file.additions,
            file.deletions,
            self.file.saturating_add(1)
        );
        let room = usize::from(head.width).saturating_sub(cells(&name).saturating_add(6));
        f.render_widget(
            Paragraph::new(vec![
                Line::default(),
                Line::from(vec![
                    Span::raw("  "),
                    strong(name),
                    Span::raw("  "),
                    muted(clip(&facts, room)),
                ]),
            ]),
            head,
        );

        // Only the rows in sight are made into text.
        let lines: Vec<Line<'static>> = self
            .laid
            .rows
            .iter()
            .enumerate()
            .skip(self.top)
            .take(height)
            .map(|(at, row)| {
                let picked = match (row, cursor.and_then(|c| self.laid.rows.get(c))) {
                    (Row::Code { hunk, line, .. }, Some(Row::Code { hunk: h, line: l, .. })) => {
                        (hunk, line) == (h, l)
                    }
                    _ => Some(at) == cursor,
                };
                self.line(&review, file, row, picked, width)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);

        let said = match self.anchor_here(&review) {
            Some((path, side, number)) => review.pending.note(&path, number, side).map_or_else(
                || {
                    vec![format!(
                        "Line {number}{}. c writes a comment on it; it is kept here and sent with your review.",
                        if side == "LEFT" { " of the old file" } else { "" }
                    )]
                },
                |note| {
                    vec![
                        format!("Your comment on line {number}, not sent. e edits it, x drops it."),
                        plain(&note.body),
                    ]
                },
            ),
            None if self.laid.stops.is_empty() => {
                vec!["There are no lines to comment on here.".to_owned()]
            }
            None => vec!["This line cannot be commented on.".to_owned()],
        };
        foot(f, under, &said);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        let page =
            isize::try_from(usize::from(self.area.height).saturating_sub(2).max(1)).unwrap_or(10);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.step(1),
            KeyCode::Up | KeyCode::Char('k') => self.step(-1),
            KeyCode::PageDown | KeyCode::Char(' ') => self.step(page),
            KeyCode::PageUp => self.step(page.saturating_neg()),
            KeyCode::Char('d') if ctrl => self.step(page / 2),
            KeyCode::Char('u') if ctrl => self.step((page / 2).saturating_neg()),
            KeyCode::Home | KeyCode::Char('g') => self.step(isize::MIN / 2),
            KeyCode::End | KeyCode::Char('G') => self.step(isize::MAX / 2),
            KeyCode::Char(']') => return self.hunk(true),
            KeyCode::Char('[') => return self.hunk(false),
            KeyCode::Char('n') => return self.other_file(true),
            KeyCode::Char('N') => return self.other_file(false),
            KeyCode::Char('/') => {
                return Act::Prompt(Prompt {
                    title: "Find in this file's diff".to_owned(),
                    help: "Capitals and small letters count as the same. Empty looks for the last thing again."
                        .to_owned(),
                    value: String::new(),
                    secret: false,
                    tag: FIND,
                });
            }
            KeyCode::Char('.') => return self.seek(true),
            KeyCode::Char(',') => return self.seek(false),
            KeyCode::Char('w') => {
                self.wrap = !self.wrap;
                self.shift = 0;
            }
            KeyCode::Right | KeyCode::Char('>') if !self.wrap => {
                self.shift = self.shift.saturating_add(SIDEWAYS);
            }
            KeyCode::Left | KeyCode::Char('<') if !self.wrap => {
                self.shift = self.shift.saturating_sub(SIDEWAYS);
            }
            KeyCode::Right | KeyCode::Left | KeyCode::Char('<' | '>') => {
                return Act::Say(
                    "Long lines are wrapped: w turns that off, then the arrows move sideways."
                        .to_owned(),
                    Tone::Plain,
                );
            }
            KeyCode::Char('c') | KeyCode::Enter => return self.comment(false),
            KeyCode::Char('e') => return self.comment(true),
            KeyCode::Char('x') => return self.drop_comment(),
            _ => return Act::Pass,
        }
        Act::Redraw
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Text(NOTE, text) => {
                let Some((side, number)) = self.editing.take() else { return Act::None };
                let mut review = self.review.borrow_mut();
                let Some(path) = review
                    .detail
                    .as_ref()
                    .and_then(|d| d.files.get(self.file))
                    .map(|f| f.path.clone())
                else {
                    return Act::None;
                };
                review.pending.put(&path, number, &side, text);
                match review.keep() {
                    Ok(()) => Act::Redraw,
                    Err(why) => Act::Say(format!("It could not be kept: {why}"), Tone::Bad),
                }
            }
            Reply::No(NOTE) => {
                self.editing = None;
                Act::None
            }
            Reply::Text(FIND, text) => {
                if !text.trim().is_empty() {
                    text.trim().clone_into(&mut self.find);
                }
                self.seek(true)
            }
            _ => Act::None,
        }
    }

    fn wheel(&mut self, down: bool) {
        self.step(if down { 3 } else { -3 });
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if !self.area.contains((x, y).into()) {
            return Act::None;
        }
        let row = self.top.saturating_add(usize::from(y.saturating_sub(self.area.y)));
        let Some(Row::Code { hunk, line, .. }) = self.laid.rows.get(row) else { return Act::None };
        match self.stop_of((*hunk, *line)) {
            Some(stop) => {
                self.at = stop;
                Act::Redraw
            }
            None => Act::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use skim::{diff::parse, pending::Pending};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::tabs::{
            self,
            repos::fixtures::{detail, screen},
        },
    };

    fn page(dir: Option<std::path::PathBuf>) -> DiffPage {
        let mut review = Review::open(dir, "o", "r", 12);
        review.take(detail(), Vec::new(), String::new());
        DiffPage::new(review.shared(), 0, None)
    }

    fn press(page: &mut DiffPage, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    /// The line the cursor is on: its side and number.
    fn here(page: &DiffPage) -> Option<(&'static str, u64)> {
        let review = page.review.borrow();
        page.anchor_here(&review).map(|(_, side, number)| (side, number))
    }

    #[test]
    fn the_diff_shows_numbers_signs_hunks_and_the_thread_on_its_line() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(None);
        let text = screen(&mut page, &cx, 100, 30);
        let all = text.join("\n");
        for part in [
            "src/main.rs  modified · +2 -1 · file 1 of 2 · hunk 1 of 2",
            " @@ -1,4 +1,5 @@ fn main() {",
            " 1  1     fn main() {",
            "  2      -     let width = 1;",
            "     2   +     let width = 4;",
            "│ reviewer:",
            "│ Is four right [2Jfor every editor?",
            " @@ -40,3 +41,3 @@ fn run(width: usize) {",
            " 41      -     old();",
            "    42   +     new();",
            "\\ No newline at end of file",
            "Line 1. c writes a comment on it",
        ] {
            assert!(all.contains(part), "{part}:\n{all}");
        }
        // The tab is four spaces, and the escape code in the line is not passed on.
        assert!(all.contains("     3   +     let    tabs = [31mtrue;"), "{all}");
        assert!(!all.contains('\u{1b}'));
        assert_eq!(page.title(), "src/main.rs");
        for (width, height) in [(34, 6), (70, 18), (220, 70), (20, 3)] {
            screen(&mut page, &cx, width, height);
        }
    }

    #[test]
    fn the_cursor_moves_by_line_by_hunk_and_by_file() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(None);
        screen(&mut page, &cx, 100, 30);
        assert_eq!(here(&page), Some(("RIGHT", 1)));
        press(&mut page, &cx, KeyCode::Char('j'));
        assert_eq!(here(&page), Some(("LEFT", 2)), "a removed line is on the old side");
        press(&mut page, &cx, KeyCode::Down);
        assert_eq!(here(&page), Some(("RIGHT", 2)));
        press(&mut page, &cx, KeyCode::Char('k'));
        assert_eq!(here(&page), Some(("LEFT", 2)));
        press(&mut page, &cx, KeyCode::Char(']'));
        assert_eq!(here(&page), Some(("RIGHT", 41)), "the first line of the next hunk");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char(']')), Act::Say(..)));
        press(&mut page, &cx, KeyCode::Char('j'));
        press(&mut page, &cx, KeyCode::Char('['));
        assert_eq!(here(&page), Some(("RIGHT", 41)), "back to the top of this hunk");
        press(&mut page, &cx, KeyCode::Char('['));
        assert_eq!(here(&page), Some(("RIGHT", 1)));
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('[')), Act::Say(..)));
        press(&mut page, &cx, KeyCode::Char('G'));
        assert_eq!(here(&page), None, "git's note about the newline is no line to comment on");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('c')), Act::Say(..)));
        press(&mut page, &cx, KeyCode::Char('g'));
        assert_eq!(here(&page), Some(("RIGHT", 1)));

        assert!(matches!(press(&mut page, &cx, KeyCode::Char('N')), Act::Say(..)));
        press(&mut page, &cx, KeyCode::Char('n'));
        assert_eq!(page.title(), "docs/old.md");
        let text = screen(&mut page, &cx, 100, 30).join("\n");
        assert!(text.contains("docs/old.md  renamed · +1 -0 · file 2 of 2"), "{text}");
        assert!(text.contains("+ See the new page."), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('n')), Act::Say(..)));
        press(&mut page, &cx, KeyCode::Char('N'));
        assert_eq!(page.title(), "src/main.rs");
        // Keys the page has no use for go on to the screen.
        for code in [KeyCode::Esc, KeyCode::Char('r'), KeyCode::Char('t')] {
            assert!(matches!(press(&mut page, &cx, code), Act::Pass));
        }
    }

    #[test]
    fn a_comment_is_kept_marked_on_its_line_and_sent_by_nothing_here() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let dir = tempfile::tempdir().unwrap();
        let mut page = page(Some(dir.path().to_owned()));
        screen(&mut page, &cx, 100, 30);
        press(&mut page, &cx, KeyCode::Char('j'));
        press(&mut page, &cx, KeyCode::Char('j'));
        // e and x want a comment to be there.
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('e')), Act::Say(..)));
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('x')), Act::Say(..)));
        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Char('c')) else { panic!("asks") };
        assert_eq!(
            (prompt.tag, prompt.title.as_str(), prompt.value.as_str()),
            (NOTE, "Comment on src/main.rs:2", "")
        );
        // The answer is kept in the file, and no act goes anywhere but the screen.
        assert!(matches!(
            page.reply(&Reply::Text(NOTE, "Why four?\nEight is common too.".into()), &cx),
            Act::Redraw
        ));
        let kept = Pending::load(dir.path(), "o", "r", 12).unwrap().unwrap();
        assert_eq!(kept.notes.len(), 1);
        assert_eq!((kept.notes[0].line, kept.notes[0].side.as_str()), (2, "RIGHT"));
        assert_eq!(kept.head_sha, "a".repeat(40));
        assert_eq!(kept.verdict, None, "a comment alone plans no review");

        let text = screen(&mut page, &cx, 100, 30).join("\n");
        assert!(text.contains("▌    2 ● +     let width = 4;"), "{text}");
        assert!(
            text.contains("● you, not sent:") && text.contains("● Eight is common too."),
            "{text}"
        );
        assert!(text.contains("1 of yours, not sent"), "{text}");
        assert!(
            text.contains("Your comment on line 2, not sent. e edits it, x drops it."),
            "{text}"
        );
        assert!(page.hints(&cx).iter().any(|h| h.keys == "x"));
        assert_eq!(
            here(&page),
            Some(("RIGHT", 2)),
            "the cursor stays on its line when rows are added"
        );

        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Char('e')) else { panic!("asks") };
        assert_eq!(prompt.value, "Why four?\nEight is common too.");
        // Leaving the prompt changes nothing; an empty answer drops the comment.
        page.reply(&Reply::No(NOTE), &cx);
        assert_eq!(page.review.borrow().pending.notes.len(), 1);
        press(&mut page, &cx, KeyCode::Char('e'));
        page.reply(&Reply::Text(NOTE, "  ".into()), &cx);
        assert_eq!(Pending::load(dir.path(), "o", "r", 12).unwrap(), None);
        // A removed line takes its comment on the old side.
        press(&mut page, &cx, KeyCode::Char('k'));
        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Char('c')) else { panic!("asks") };
        assert_eq!(prompt.title, "Comment on src/main.rs:2 (the old side)");
        page.reply(&Reply::Text(NOTE, "Was one ever right?".into()), &cx);
        assert_eq!(page.review.borrow().pending.notes[0].side, "LEFT");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('x')), Act::Say(..)));
        assert_eq!(page.review.borrow().pending.notes, Vec::<Note>::new());
    }

    #[test]
    fn the_page_opens_on_a_comments_line_and_refuses_new_ones_when_the_head_moved() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut review = Review::open(None, "o", "r", 12);
        review.take(detail(), Vec::new(), String::new());
        review.pending.put("src/main.rs", 42, "RIGHT", "Name it.");
        let review = review.shared();
        let mut page = DiffPage::new(review.clone(), 0, Some(("RIGHT".to_owned(), 42)));
        screen(&mut page, &cx, 100, 12);
        assert_eq!(here(&page), Some(("RIGHT", 42)));
        let mut moved = detail();
        moved.summary.head_sha = "b".repeat(40);
        review.borrow_mut().take(moved, Vec::new(), String::new());
        screen(&mut page, &cx, 100, 12);
        let Act::Say(why, Tone::Warn) = press(&mut page, &cx, KeyCode::Char('c')) else {
            panic!("refuses")
        };
        assert!(why.contains("moved since your comments were written"), "{why}");
    }

    #[test]
    fn find_goes_to_the_next_line_with_the_words_and_round_again() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(None);
        screen(&mut page, &cx, 100, 30);
        assert!(
            matches!(press(&mut page, &cx, KeyCode::Char('.')), Act::Say(..)),
            "nothing looked for yet"
        );
        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Char('/')) else { panic!("asks") };
        assert_eq!(prompt.tag, FIND);
        page.reply(&Reply::Text(FIND, "WIDTH".into()), &cx);
        assert_eq!(here(&page), Some(("LEFT", 2)));
        press(&mut page, &cx, KeyCode::Char('.'));
        assert_eq!(here(&page), Some(("RIGHT", 2)));
        press(&mut page, &cx, KeyCode::Char('.'));
        assert_eq!(here(&page), Some(("RIGHT", 4)));
        press(&mut page, &cx, KeyCode::Char('.'));
        assert_eq!(here(&page), Some(("LEFT", 2)), "round to the top");
        press(&mut page, &cx, KeyCode::Char(','));
        assert_eq!(here(&page), Some(("RIGHT", 4)));
        // An empty answer looks for the last thing again; a miss says so and stays.
        page.reply(&Reply::Text(FIND, String::new()), &cx);
        assert_eq!(here(&page), Some(("LEFT", 2)));
        let Act::Say(miss, Tone::Warn) = page.reply(&Reply::Text(FIND, "nowhere".into()), &cx)
        else {
            panic!()
        };
        assert!(miss.contains("\"nowhere\""), "{miss}");
        assert_eq!(here(&page), Some(("LEFT", 2)));
    }

    #[test]
    fn a_long_line_wraps_or_moves_sideways() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page(None);
        let wrapped = screen(&mut page, &cx, 100, 30).join("\n");
        assert!(wrapped.contains("to be read to its end."), "{wrapped}");
        assert!(
            matches!(press(&mut page, &cx, KeyCode::Right), Act::Say(..)),
            "wrapped lines do not move"
        );
        press(&mut page, &cx, KeyCode::Char('w'));
        let cut = screen(&mut page, &cx, 100, 30).join("\n");
        assert!(!cut.contains("to be read to its end."), "{cut}");
        assert!(cut.contains(" 40 41         // The widest line of the file goes on"), "{cut}");
        for _ in 0..10 {
            press(&mut page, &cx, KeyCode::Right);
        }
        let moved = screen(&mut page, &cx, 100, 30).join("\n");
        assert!(moved.contains("to be read to its end."), "{moved}");
        assert!(moved.contains("from column 81"), "{moved}");
        for _ in 0..12 {
            press(&mut page, &cx, KeyCode::Left);
        }
        assert_eq!(page.shift, 0);
    }

    #[test]
    fn a_long_diff_is_laid_out_once_and_only_the_rows_in_sight_are_drawn() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut patch = String::from("@@ -1,6000 +1,6000 @@");
        for n in 0..6000 {
            let _ = write!(patch, "\n+line number {n}");
        }
        let mut big = detail();
        big.files[0].hunks = parse(&patch);
        let mut review = Review::open(None, "o", "r", 12);
        review.take(big, Vec::new(), String::new());
        let mut page = DiffPage::new(review.shared(), 0, None);
        screen(&mut page, &cx, 100, 30);
        assert_eq!(page.laid.stops.len(), 6000);
        let before = page.laid_for;
        press(&mut page, &cx, KeyCode::End);
        let text = screen(&mut page, &cx, 100, 30).join("\n");
        assert_eq!(page.laid_for, before, "moving the cursor lays nothing out again");
        assert!(text.contains("line number 5999") && !text.contains("line number 5900"), "{text}");
        press(&mut page, &cx, KeyCode::PageUp);
        press(&mut page, &cx, KeyCode::PageUp);
        let text = screen(&mut page, &cx, 100, 30).join("\n");
        assert!(text.contains("line number 5960"), "{text}");
        // A click puts the cursor on the line under it.
        let y = page.area.y + 3;
        assert!(matches!(page.click(10, y, &cx), Act::Redraw));
        assert_eq!(page.laid.stops.get(page.at).copied(), Some(page.top + 3));
        page.wheel(true);
        assert_eq!(page.laid.stops.get(page.at).copied(), Some(page.top + 6));
    }

    #[test]
    fn a_file_without_a_patch_says_so_and_threads_off_the_diff_are_listed() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut odd = detail();
        odd.files[0].hunks.clear();
        odd.files[0].no_patch = true;
        let mut review = Review::open(None, "o", "r", 12);
        review.take(odd, Vec::new(), String::new());
        let mut page = DiffPage::new(review.shared(), 0, None);
        let text = screen(&mut page, &cx, 100, 20).join("\n");
        assert!(text.contains("GitHub sent no patch for this file"), "{text}");
        assert!(text.contains("Threads on lines that are not in this diff:"), "{text}");
        assert!(text.contains("│ line 2") && text.contains("│ reviewer:"), "{text}");
        assert!(text.contains("There are no lines to comment on here."), "{text}");
        for code in [
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char(']'),
            KeyCode::Char('c'),
            KeyCode::Char('x'),
        ] {
            press(&mut page, &cx, code);
        }
        // A file that is gone from the pull request draws a page that says so.
        let mut gone = DiffPage::new(page.review.clone(), 7, None);
        let text = screen(&mut gone, &cx, 80, 12).join("\n");
        assert!(text.contains("No such file"), "{text}");
        assert_eq!(gone.title(), "diff");
    }

    #[test]
    fn pieces_and_windows_cut_by_cells() {
        assert_eq!(pieces("", 4), [(0, 0)]);
        assert_eq!(pieces("abcd", 4), [(0, 4)]);
        assert_eq!(pieces("abcdef", 4), [(0, 4), (4, 2)]);
        // A wide character is never cut in two.
        assert_eq!(pieces("ab日本", 3), [(0, 2), (2, 1), (3, 1)]);
        assert_eq!(window("abcdef", 2, 3), "cde");
        assert_eq!(window("abcdef", 9, 3), "");
        assert_eq!(shown("a\tb\u{1b}[0m"), "a    b[0m");
    }
}
