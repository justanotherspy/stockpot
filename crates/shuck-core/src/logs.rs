//! Parses GitHub Actions job logs into per-step sections and extracts the
//! high-signal error excerpt from a section's output.

use std::sync::LazyLock;

use regex::Regex;

use crate::{golang::must_regex, model::StepKind};

/// The ISO-8601 timestamp GitHub prepends to every log line.
static TS_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| must_regex(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z "));

/// An action reference: `actions/checkout@v4`, `owner/repo/sub@sha`.
static ACTION_REF: LazyLock<Regex> = LazyLock::new(|| must_regex(r"^[\w.-]+/[\w./-]+@\S+$"));

static DEFAULT_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    must_regex(r"(?i)(error|fail(ed|ure)?|fatal|panic|exception|\berr\b|##\[error\])")
});

static DEFAULT_NOISE_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    must_regex(&format!(
        r"(?i)^\s*({})",
        [
            r"ok\s+\S+",                     // go test: a package that passed
            r"\?\s+\S+\s+\[no test files\]", // go test: a package without tests
            r"---\s*PASS:",                  // go test -v
            r"===\s*(RUN|CONT|PAUSE)\b",     // go test -v scaffolding
            r"PASS\s+\S",                    // jest: PASS  src/foo.test.ts
            r"[✓✔√]\s",                      // jest, vitest, mocha ticks
            r"\S+::\S+\s+PASSED",            // pytest -v
            r"test\s+\S+\s+\.\.\.\s*ok\b",   // cargo test
            r"(Compiling|Downloading|Downloaded|Fresh|Updating)\s+\S", // cargo progress
            r"added\s+\d+\s+packages",       // npm install
        ]
        .join("|")
    ))
});

/// Matches the variations of error and failure tokens an excerpt is built on.
#[must_use]
pub fn default_pattern() -> Regex {
    DEFAULT_PATTERN.clone()
}

/// Matches the lines a build or test runner prints about work that succeeded.
///
/// Anchored on purpose: `ok` or `PASS` means "this unit passed" only at the
/// head of a line. A line that also matches the failure pattern is always kept.
#[must_use]
pub fn default_noise_pattern() -> Regex {
    DEFAULT_NOISE_PATTERN.clone()
}

/// Removes GitHub's per-line timestamp from a raw job log.
#[must_use]
pub fn strip_timestamps(raw: &str) -> String {
    raw.split('\n').map(strip_timestamp).collect::<Vec<_>>().join("\n")
}

fn strip_timestamp(line: &str) -> &str {
    TS_PREFIX.find(line).and_then(|m| line.get(m.end()..)).unwrap_or(line)
}

/// One step's region of a job log, from one `##[group]` marker to the next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Section {
    /// The text after `##[group]`, such as `Run actions/checkout@v4`.
    pub header: String,
    /// The echoed command and environment, between group and endgroup.
    pub pre: Vec<String>,
    /// The output after `##[endgroup]`.
    pub body: Vec<String>,
    /// The output carries an `##[error]` marker.
    pub has_error: bool,
}

impl Section {
    /// The step's command without the leading `Run `: the header line only.
    #[must_use]
    pub fn command(&self) -> &str {
        self.header.strip_prefix("Run ").unwrap_or(&self.header)
    }

    /// The whole command: the echoed script of a shell run, or an action's
    /// reference followed by the inputs GitHub echoed.
    #[must_use]
    pub fn full_command(&self) -> String {
        if self.kind() == StepKind::Action {
            if self.pre.is_empty() {
                return self.command().to_owned();
            }
            return format!("{}\n{}", self.command(), self.pre.join("\n"));
        }
        let script: Vec<&str> =
            self.pre.iter().map(String::as_str).take_while(|l| !is_step_meta(l)).collect();
        if script.is_empty() {
            return self.command().to_owned();
        }
        script.join("\n")
    }

    /// Whether the command is an action or a shell run.
    #[must_use]
    pub fn kind(&self) -> StepKind {
        let cmd = self.command();
        if cmd.is_empty() {
            return StepKind::Unknown;
        }
        if !cmd.contains([' ', '\t', '\n']) && ACTION_REF.is_match(cmd) {
            return StepKind::Action;
        }
        StepKind::Bash
    }
}

/// The step-config keys GitHub echoes right after a run step's script.
fn is_step_meta(line: &str) -> bool {
    ["shell:", "env:", "with:"].iter().any(|key| line.starts_with(key))
}

/// How many lines of a failed step's command are shown before it is cut.
pub const DEFAULT_MAX_COMMAND_LINES: usize = 30;

/// Limits `cmd` to `max_lines` lines and says how many were dropped. Zero
/// means no limit.
#[must_use]
pub fn clamp_command(cmd: &str, max_lines: usize) -> String {
    let total = cmd.split('\n').count();
    if max_lines == 0 || cmd.is_empty() || total <= max_lines {
        return cmd.to_owned();
    }
    let kept: Vec<&str> = cmd.split('\n').take(max_lines).collect();
    format!("{}\n… ({} more lines) …", kept.join("\n"), total.saturating_sub(max_lines))
}

/// Splits a raw job log into ordered sections without timestamps. Lines before
/// the first `##[group]` become a leading section with an empty header.
#[must_use]
pub fn parse(raw: &str) -> Vec<Section> {
    let mut sections = Vec::new();
    let mut cur = Section::default();
    let mut in_group = false;
    // `raw` always has a first line, so the section before the first group
    // exists unless the log opens with a group.
    let mut have_cur = false;

    for line in raw.split('\n').map(strip_timestamp) {
        if let Some(header) = line.strip_prefix("##[group]") {
            if have_cur {
                sections.push(std::mem::take(&mut cur));
            }
            cur = Section { header: header.to_owned(), ..Section::default() };
            have_cur = true;
            in_group = true;
            continue;
        }
        if line.starts_with("##[endgroup]") {
            in_group = false;
            continue;
        }
        if line.contains("##[error]") {
            cur.has_error = true;
        }
        have_cur = true;
        if in_group {
            cur.pre.push(line.to_owned());
        } else {
            cur.body.push(line.to_owned());
        }
    }
    if have_cur {
        sections.push(cur);
    }
    sections
}

/// Only the sections whose output carries an error marker.
#[must_use]
pub fn error_sections(sections: &[Section]) -> Vec<Section> {
    sections.iter().filter(|s| s.has_error).cloned().collect()
}

/// How much of a section's output to surface.
#[derive(Debug, Clone)]
pub struct Options {
    /// Logs with at most this many lines are returned whole.
    pub short_threshold: usize,
    /// Lines kept on each side of a match.
    pub context: usize,
    /// Lines tailed when a long log has no match.
    pub tail: usize,
    /// The error matcher; `None` means [`default_pattern`].
    pub pattern: Option<Regex>,
    /// Lines reporting success, collapsed when the log has a failure to show
    /// instead; `None` turns the collapse off, which is what `--full` wants.
    pub noise: Option<Regex>,
}

/// The documented defaults.
#[must_use]
pub fn default_options() -> Options {
    Options {
        short_threshold: 100,
        context: 10,
        tail: 100,
        pattern: Some(default_pattern()),
        noise: Some(default_noise_pattern()),
    }
}

impl Default for Options {
    fn default() -> Self {
        default_options()
    }
}

/// Reduces a section's output to its high-signal excerpt.
///
/// Success lines are collapsed when there is failure signal to keep instead;
/// short logs are then returned whole; long logs keep the context around each
/// match, or their tail when nothing matches.
#[must_use]
pub fn extract<S: AsRef<str>>(lines: &[S], opts: &Options) -> String {
    let pattern = opts.pattern.as_ref().unwrap_or(&DEFAULT_PATTERN);
    let lines: Vec<&str> = lines.iter().map(AsRef::as_ref).collect();
    let lines = trim_blank_edges(&lines);
    if lines.is_empty() {
        return String::new();
    }
    // A log with no failure signal is one shuck has not understood, so it is
    // never thinned on a guess about which lines are boring.
    let kept: Vec<String> = match &opts.noise {
        Some(noise) if lines.iter().any(|l| pattern.is_match(l)) => {
            collapse_noise(lines, noise, pattern)
        }
        _ => lines.iter().map(|l| (*l).to_owned()).collect(),
    };
    let n = kept.len();
    if n <= opts.short_threshold {
        return kept.join("\n");
    }

    let hits: Vec<usize> =
        kept.iter().enumerate().filter(|(_, l)| pattern.is_match(l)).map(|(i, _)| i).collect();
    if hits.is_empty() {
        let start = n.saturating_sub(opts.tail);
        let mut out: Vec<String> = Vec::with_capacity(opts.tail.min(n).saturating_add(1));
        if start > 0 {
            out.push(ellipsis(start));
        }
        out.extend(kept.iter().skip(start).cloned());
        return out.join("\n");
    }
    render_windows(&kept, &merge_windows(&hits, opts.context, n))
}

/// A half-open range of lines.
struct Window {
    start: usize,
    end: usize,
}

fn merge_windows(hits: &[usize], context: usize, n: usize) -> Vec<Window> {
    let mut windows: Vec<Window> = Vec::new();
    for hit in hits {
        let start = hit.saturating_sub(context);
        let end = hit.saturating_add(context).saturating_add(1).min(n);
        match windows.last_mut() {
            Some(last) if start <= last.end => last.end = last.end.max(end),
            _ => windows.push(Window { start, end }),
        }
    }
    windows
}

fn render_windows(lines: &[String], windows: &[Window]) -> String {
    let mut out = String::new();
    let mut prev_end = 0;
    for w in windows {
        let gap = w.start.saturating_sub(prev_end);
        if gap > 0 {
            out.push_str(&ellipsis(gap));
            out.push('\n');
        }
        out.push_str(&lines.get(w.start..w.end).unwrap_or_default().join("\n"));
        out.push('\n');
        prev_end = w.end;
    }
    let tail = lines.len().saturating_sub(prev_end);
    if tail > 0 {
        out.push_str(&ellipsis(tail));
        out.push('\n');
    }
    out.trim_end_matches('\n').to_owned()
}

/// Replaces each run of success lines with one line saying how many went. A
/// line that also matches the failure pattern is kept, every time.
fn collapse_noise(lines: &[&str], noise: &Regex, signal: &Regex) -> Vec<String> {
    let mut out = Vec::with_capacity(lines.len());
    let mut run = 0_usize;
    for line in lines {
        if noise.is_match(line) && !signal.is_match(line) {
            run = run.saturating_add(1);
            continue;
        }
        if run > 0 {
            out.push(quiet_ellipsis(run));
            run = 0;
        }
        out.push((*line).to_owned());
    }
    if run > 0 {
        out.push(quiet_ellipsis(run));
    }
    out
}

fn ellipsis(n: usize) -> String {
    format!("… ({n} lines omitted) …")
}

/// Names what was dropped, so a collapsed run reads as a deliberate cut.
fn quiet_ellipsis(n: usize) -> String {
    if n == 1 {
        return "… (1 passing/progress line omitted) …".to_owned();
    }
    format!("… ({n} passing/progress lines omitted) …")
}

fn trim_blank_edges<'a, 'b>(lines: &'a [&'b str]) -> &'a [&'b str] {
    let start = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(lines.len());
    let end =
        lines.iter().rposition(|l| !l.trim().is_empty()).map_or(start, |i| i.saturating_add(1));
    lines.get(start..end).unwrap_or_default()
}
