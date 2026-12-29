//! Turns a raw Actions job log and its step metadata into failure detail.
//!
//! The detail is what shuck reports: which steps failed, what they ran, the
//! error excerpt and a heuristic class. Also distils review comments for the
//! monitor.
//!
//! Steps are paired with log sections by order: failed API steps with the
//! sections that carry `##[error]`, or the whole log when none does.

use std::fmt::Write as _;

use serde::Serialize;

use crate::{
    classify::classify,
    golang::quote,
    logs,
    model::{
        FailedStep, FailureClass, StepOverview, is_cancelled_conclusion, is_drillable_conclusion,
    },
};

/// Tunes distillation. [`Default`] is the documented defaults.
#[derive(Debug, Clone)]
pub struct Options {
    /// How much of a failing section survives into the excerpt.
    pub extract: logs::Options,
    /// Lines of a step's command that are kept; zero means no limit.
    pub max_command_lines: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            extract: logs::default_options(),
            max_command_lines: logs::DEFAULT_MAX_COMMAND_LINES,
        }
    }
}

/// One failed or cancelled job's raw material.
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// Names the job in the summary; empty falls back to `job`.
    pub job_name: String,
    /// The job's terminal conclusion.
    pub job_conclusion: String,
    /// The job's ordered step list from the Actions API.
    pub steps: Vec<StepOverview>,
    /// The whole plain-text job log, timestamps included.
    pub raw_log: String,
    /// Tuning.
    pub options: Options,
}

/// The distilled failure.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CiResult {
    /// The per-step detail the report renders.
    #[serde(serialize_with = "steps_omitting_unknown")]
    pub failed_steps: Vec<FailedStep>,
    /// An agent-ready summary: a header and one line per failed step.
    pub summary: String,
}

/// Go leaves an unknown class out of the JSON.
fn steps_omitting_unknown<S: serde::Serializer>(
    steps: &[FailedStep],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Step<'a> {
        number: u64,
        name: &'a str,
        command: &'a str,
        kind: &'a str,
        #[serde(skip_serializing_if = "str::is_empty")]
        class: &'a str,
        excerpt: &'a str,
    }
    serializer.collect_seq(steps.iter().map(|s| Step {
        number: s.number,
        name: &s.name,
        command: &s.command,
        kind: s.kind.as_str(),
        class: s.class.as_str(),
        excerpt: &s.excerpt,
    }))
}

/// Distils a failed job's log into per-step failure detail.
///
/// Go returned an error for negative knobs; here they cannot be written, so
/// this cannot fail.
#[must_use]
pub fn ci_failure(input: &Input) -> CiResult {
    let sections = logs::parse(&input.raw_log);
    let errors: Vec<&logs::Section> = sections.iter().filter(|s| s.has_error).collect();
    let failed: Vec<&StepOverview> =
        input.steps.iter().filter(|s| is_drillable_conclusion(&s.conclusion)).collect();

    if errors.is_empty() {
        let all: Vec<&str> =
            sections.iter().flat_map(|s| s.body.iter().map(String::as_str)).collect();
        let mut step = FailedStep {
            name: failed.first().map_or_else(|| "(job log)".to_owned(), |s| s.name.clone()),
            number: failed.first().map_or(0, |s| s.number),
            excerpt: logs::extract(&all, &input.options.extract),
            ..FailedStep::default()
        };
        step.class = classify(&step, &input.job_conclusion);
        let steps = vec![step];
        return CiResult { summary: summarize(input, &steps), failed_steps: steps };
    }

    // A cancelled job marks every queued step "cancelled", but only the one
    // that was interrupted has an error section.
    let n = if is_cancelled_conclusion(&input.job_conclusion) {
        errors.len()
    } else {
        errors.len().max(failed.len())
    };
    let steps: Vec<FailedStep> = (0..n)
        .map(|i| {
            let mut step = FailedStep {
                name: failed.get(i).map_or_else(|| "(unnamed step)".to_owned(), |s| s.name.clone()),
                number: failed.get(i).map_or(0, |s| s.number),
                ..FailedStep::default()
            };
            if let Some(section) = errors.get(i) {
                step.command =
                    logs::clamp_command(&section.full_command(), input.options.max_command_lines);
                step.kind = section.kind();
                step.excerpt = logs::extract(&section.body, &input.options.extract);
                step.class = classify(&step, &input.job_conclusion);
            } else {
                "(no matching error log section found)".clone_into(&mut step.excerpt);
            }
            step
        })
        .collect();
    CiResult { summary: summarize(input, &steps), failed_steps: steps }
}

/// Caps a step's one-line headline in the summary.
const HEADLINE_MAX_CHARS: usize = 120;

/// A header naming the job, then one line per failed step.
fn summarize(input: &Input, steps: &[FailedStep]) -> String {
    let job = or(&input.job_name, "job");
    let conclusion = or(&input.job_conclusion, "failure");
    let mut out = format!("{job}: {conclusion} — {} failed step(s)", steps.len());
    for step in steps {
        let _ = write!(out, "\n- {}", step.name);
        if step.number > 0 {
            let _ = write!(out, " (step {})", step.number);
        }
        if step.class != FailureClass::Unknown {
            let _ = write!(out, " [{}]", step.class.as_str());
        }
        let line = headline(&step.excerpt);
        if !line.is_empty() {
            let _ = write!(out, ": {line}");
        }
    }
    out
}

/// The first line matching the error pattern, else the first non-blank line.
fn headline(excerpt: &str) -> String {
    let pattern = logs::default_pattern();
    let mut lines = excerpt.split('\n').map(str::trim).filter(|l| !l.is_empty());
    let first = lines.clone().next().unwrap_or_default();
    truncate(lines.find(|l| pattern.is_match(l)).unwrap_or(first), HEADLINE_MAX_CHARS)
}

/// Caps `s` at `n` characters, with an ellipsis when it was longer.
fn truncate(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", s.get(..i).unwrap_or_default()),
        None => s.to_owned(),
    }
}

const fn or<'a>(s: &'a str, fallback: &'a str) -> &'a str {
    if s.is_empty() { fallback } else { s }
}

/// Holds a summary to a byte budget. Returns the text and whether it was cut.
///
/// Whole lines are kept from the start, falling back to a cut inside the first
/// line, then `note` goes on its own line. The result is never over `limit`
/// bytes; a limit of zero means no limit.
#[must_use]
pub fn cap_summary(summary: &str, limit: usize, note: &str) -> (String, bool) {
    if limit == 0 || summary.len() <= limit {
        return (summary.to_owned(), false);
    }
    let suffix = if note.is_empty() { String::new() } else { format!("\n{note}") };
    let budget = limit.saturating_sub(suffix.len());
    if budget == 0 {
        // The marker matters more than the content it annotates.
        return (cut_chars(note, limit).to_owned(), true);
    }
    let mut head = cut_chars(summary, budget);
    if let Some(i) = head.rfind('\n').filter(|i| *i > 0) {
        head = head.get(..i).unwrap_or(head);
    }
    (format!("{head}{suffix}"), true)
}

/// At most `n` bytes of `s`, never splitting a character.
fn cut_chars(s: &str, n: usize) -> &str {
    (0..=n.min(s.len())).rev().find_map(|i| s.get(..i)).unwrap_or_default()
}

/// File lines shown above and below a commented range.
pub const DEFAULT_CONTEXT_LINES: usize = 10;

/// One earlier comment of the thread a review comment replies to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadComment {
    /// The commenter's login; empty falls back to `reviewer`.
    pub author: String,
    /// The comment as written.
    pub body: String,
}

/// One review comment plus the fetched material that gives it context.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewCommentInput {
    /// The author's login; empty falls back to `reviewer`.
    pub reviewer: String,
    /// The file the comment is anchored to.
    pub path: String,
    /// The last line of the commented range; 0 for a file-level comment.
    pub line: u64,
    /// The first line of a multi-line range; 0 for a single line.
    pub start_line: u64,
    /// The diff side, `RIGHT` or `LEFT`. File context is shown only for the
    /// head side, where the line numbers line up.
    pub side: String,
    /// The comment as written.
    pub body: String,
    /// The diff hunk GitHub anchors the comment to.
    pub diff_hunk: String,
    /// The earlier comments of the thread, oldest first.
    pub thread: Vec<ThreadComment>,
    /// The whole file at the PR head; empty leaves the diff hunk alone.
    pub file_content: String,
    /// File lines above and below the range; 0 means the default.
    pub context_lines: usize,
}

/// The distilled comment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReviewCommentResult {
    /// Who wrote it.
    pub reviewer: String,
    /// The file.
    pub path: String,
    /// The commented range, `12` or `10–14`; empty for a file-level comment.
    pub lines: String,
    /// The agent-ready text.
    pub summary: String,
}

/// Distils one review comment: a header, the body, the earlier thread, the
/// diff hunk and the file around it.
#[must_use]
pub fn review_comment(input: &ReviewCommentInput) -> ReviewCommentResult {
    let reviewer = or(&input.reviewer, "reviewer").to_owned();
    let loc = comment_loc(&input.path, input.start_line, input.line);
    let mut out = format!("Reviewer {reviewer} commented on {loc}:");
    write_comment(&mut out, input);
    let window = context_window(input);
    if !window.is_empty() {
        let n = context_lines_or(input.context_lines);
        let _ = write!(out, "\n\nFile context at head (±{n} lines):\n{window}");
    }
    ReviewCommentResult {
        reviewer,
        path: input.path.clone(),
        lines: lines_label(input.start_line, input.line),
        summary: out,
    }
}

/// One submitted review with its inline comments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReviewInput {
    /// The author's login; empty falls back to `reviewer`.
    pub reviewer: String,
    /// The verdict as GitHub reports it, any case.
    pub state: String,
    /// The review's top-level text.
    pub body: String,
    /// The inline comments in order, shown with their hunk only.
    pub comments: Vec<ReviewCommentInput>,
}

/// The distilled review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReviewResult {
    /// Who wrote it.
    pub reviewer: String,
    /// The lowercased verdict.
    pub verdict: String,
    /// How many inline comments it carries.
    pub comments: usize,
    /// The agent-ready text.
    pub summary: String,
}

/// Distils one submitted review into a single event, never one per comment.
#[must_use]
pub fn review(input: &ReviewInput) -> ReviewResult {
    let reviewer = or(&input.reviewer, "reviewer").to_owned();
    let state = input.state.trim().to_lowercase();
    let verdict = or(&state, "commented").to_owned();

    let mut out = format!(
        "Reviewer {reviewer} {} — {} inline comment(s)",
        verdict_phrase(&verdict),
        input.comments.len()
    );
    let body = input.body.trim();
    if !body.is_empty() {
        let _ = write!(out, "\n{body}");
    }
    for c in &input.comments {
        let _ = write!(out, "\n\n{}:", comment_loc(&c.path, c.start_line, c.line));
        write_comment(&mut out, c);
    }
    ReviewResult { reviewer, verdict, comments: input.comments.len(), summary: out }
}

/// The comment text, the quoted earlier thread, and the diff hunk.
fn write_comment(out: &mut String, c: &ReviewCommentInput) {
    let _ = write!(out, "\n{}", or(c.body.trim(), "(no comment text)"));
    if !c.thread.is_empty() {
        let _ =
            write!(out, "\n\nIn reply to {} earlier comment(s) in this thread:", c.thread.len());
        for t in &c.thread {
            let quoted = t.body.trim().replace('\n', "\n> ");
            let _ = write!(out, "\n> {}: {quoted}", or(&t.author, "reviewer"));
        }
    }
    let hunk = c.diff_hunk.trim_end_matches('\n');
    if !hunk.is_empty() {
        let _ = write!(out, "\n\nDiff hunk:\n{hunk}");
    }
}

/// The numbered file lines around the commented range, or nothing when there
/// is nothing trustworthy to show.
fn context_window(input: &ReviewCommentInput) -> String {
    if input.file_content.is_empty() || input.line == 0 || input.side.eq_ignore_ascii_case("LEFT") {
        return String::new();
    }
    let mut lines: Vec<&str> = input.file_content.split('\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let as_index = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
    let end = as_index(input.line);
    let start = match as_index(input.start_line) {
        0 => end,
        first => first.min(end),
    };
    if start > lines.len() {
        return String::new();
    }
    let n = context_lines_or(input.context_lines);
    let lo = start.saturating_sub(n).max(1);
    let hi = end.saturating_add(n).min(lines.len());
    let width = hi.to_string().len();
    let window: Vec<String> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| (i.saturating_add(1), line))
        .filter(|(i, _)| (lo..=hi).contains(i))
        .map(|(i, line)| format!("{i:>width$} | {line}"))
        .collect();
    window.join("\n")
}

const fn context_lines_or(n: usize) -> usize {
    if n == 0 { DEFAULT_CONTEXT_LINES } else { n }
}

/// `path:lines`, or the bare path for a file-level comment.
fn comment_loc(path: &str, start: u64, end: u64) -> String {
    let path = or(path, "(unknown file)");
    let lines = lines_label(start, end);
    if lines.is_empty() { path.to_owned() } else { format!("{path}:{lines}") }
}

/// `12` or `10–14`; empty without a line anchor.
fn lines_label(start: u64, end: u64) -> String {
    if end == 0 {
        String::new()
    } else if start > 0 && start != end {
        format!("{start}–{end}")
    } else {
        end.to_string()
    }
}

fn verdict_phrase(verdict: &str) -> String {
    match verdict {
        "approved" => "approved the pull request".to_owned(),
        "changes_requested" => "requested changes".to_owned(),
        "commented" => "commented on the pull request".to_owned(),
        other => format!("submitted a {} review", quote(other)),
    }
}
