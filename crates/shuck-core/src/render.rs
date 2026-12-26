//! Formats a [`Report`] into shuck's high-signal text output.

use std::{fmt::Write as _, io};

use crate::{
    golang::quote,
    model::{
        Annotation, Artifact, AuthorType, FailedStep, FailureClass, JobResult, OtherCheck, Report,
        Review, ReviewThread, RunInfo, RunningJob, StepKind, StepOverview, is_cancelled_conclusion,
    },
};

/// Writes the summary a person reads for `r`.
///
/// # Errors
/// When the writer fails.
pub fn report(w: &mut dyn io::Write, r: &Report) -> io::Result<()> {
    w.write_all(report_text(r).as_bytes())
}

/// Writes one job's failure detail: the same block `shuck logs` prints, so a
/// monitor event reads exactly like the command's output.
///
/// # Errors
/// When the writer fails.
pub fn job(w: &mut dyn io::Write, job: &JobResult) -> io::Result<()> {
    w.write_all(job_text(job).as_bytes())
}

/// [`job`] as a string.
#[must_use]
pub fn job_text(job: &JobResult) -> String {
    let mut out = String::new();
    write_job(&mut out, job);
    out
}

/// [`report`] as a string.
#[must_use]
pub fn report_text(r: &Report) -> String {
    let mut out = String::new();
    write_header(&mut out, r);

    if r.reviews_only {
        if !r.reviews_error.is_empty() {
            let _ = writeln!(out, "\n⚠ the reviews could not be read: {}", r.reviews_error);
        } else if r.reviews.is_empty() {
            out.push_str("\n(no reviews)\n");
        } else {
            write_reviews(&mut out, &r.reviews);
        }
        return out;
    }

    write_summary(&mut out, r);
    if !r.has_failures() && r.cancelled_jobs.is_empty() {
        match r.verdict() {
            "passing" => {
                let _ = writeln!(out, "\n✓ {}", all_clear_label(r));
            }
            "running" => out.push_str("\n⏳ no failures yet — some checks are still running\n"),
            _ if r.unverified.is_empty() => {
                out.push_str("\n? nothing failed, but no check has passed on this commit either\n");
            }
            _ => out.push_str("\n? nothing failed, but not everything ran\n"),
        }
    } else {
        for job in &r.failed_jobs {
            write_job(&mut out, job);
        }
        write_other(&mut out, &r.other_checks);
        write_cancelled(&mut out, &r.cancelled_jobs);
    }
    if !r.unverified.is_empty() {
        let _ = writeln!(out, "\nNot verified: {}", r.unverified.join(", "));
    }
    write_running(&mut out, &r.running_jobs);
    if !r.pending.is_empty() {
        let _ = writeln!(out, "\nNot finished: {}", r.pending.join(", "));
    }
    write_artifacts(&mut out, &r.artifacts);
    write_reviews(&mut out, &r.reviews);
    if !r.reviews_error.is_empty() {
        let _ = writeln!(out, "\n⚠ the reviews could not be read: {}", r.reviews_error);
    }
    out
}

/// Counts what was found, and warns when jobs are still running.
fn write_summary(out: &mut String, r: &Report) {
    let parts: Vec<String> = [
        (r.failed_jobs.len(), "failed"),
        (r.cancelled_jobs.len(), "cancelled"),
        (r.other_checks.len(), "other failed"),
        (r.running_jobs.len(), "running"),
        (r.pending.len(), "pending"),
    ]
    .iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, label)| format!("{n} {label}"))
    .collect();
    if parts.is_empty() {
        return;
    }
    let _ = writeln!(out, "\nSummary: {}", parts.join(", "));
    if r.has_failures() && !r.running_jobs.is_empty() {
        let n = r.running_jobs.len();
        let _ = writeln!(out, "⚠ {n} still running — failures shown may be incomplete");
    }
}

fn write_job(out: &mut String, job: &JobResult) {
    let _ = writeln!(out, "\nWorkflow: {} ({})", job.workflow_name, job.workflow_path);
    let _ = writeln!(out, "Job: {}  [{}]", job.name, job.conclusion);
    out.push_str("Steps:\n");
    for s in &job.steps {
        let _ = writeln!(out, "  {}. {} ({})", s.number, s.name, step_state(s));
    }
    write_annotations(out, &job.annotations);
    let cancelled = is_cancelled_conclusion(&job.conclusion);
    for step in &job.failed_steps {
        write_failed_step(out, step, cancelled);
    }
}

/// Annotations listed per job, so hundreds of warnings do not bury the
/// excerpt. `--json` has them all.
const MAX_RENDERED_ANNOTATIONS: usize = 20;

/// A job's failure and warning annotations. Notices are low signal and only in
/// `--json`.
fn write_annotations(out: &mut String, annotations: &[Annotation]) {
    let shown: Vec<&Annotation> =
        annotations.iter().filter(|a| a.level == "failure" || a.level == "warning").collect();
    if shown.is_empty() {
        return;
    }
    out.push_str("Annotations:\n");
    for a in shown.iter().take(MAX_RENDERED_ANNOTATIONS) {
        let symbol = if a.level == "failure" { "✗" } else { "⚠" };
        let _ = writeln!(out, "  {symbol} {} — {}", annotation_loc(a), annotation_text(a));
    }
    let more = shown.len().saturating_sub(MAX_RENDERED_ANNOTATIONS);
    if more > 0 {
        let _ = writeln!(out, "  … {more} more annotation{}", plural(more));
    }
}

/// `path:line[:col]`, the bare path, or the level when there is no path.
fn annotation_loc(a: &Annotation) -> String {
    if a.path.is_empty() {
        a.level.clone()
    } else if a.start_line == 0 {
        a.path.clone()
    } else if a.start_column > 0 {
        format!("{}:{}:{}", a.path, a.start_line, a.start_column)
    } else {
        format!("{}:{}", a.path, a.start_line)
    }
}

/// The first line of the message, after the title when there is one.
fn annotation_text(a: &Annotation) -> String {
    let msg = body_lines(&a.message).first().copied().unwrap_or(&a.message);
    if a.title.is_empty() || a.title == msg {
        msg.to_owned()
    } else if msg.is_empty() {
        a.title.clone()
    } else {
        format!("{}: {msg}", a.title)
    }
}

fn write_failed_step(out: &mut String, step: &FailedStep, cancelled: bool) {
    let (verdict, label) = if cancelled {
        ("cancelled", "logs before cancellation:")
    } else {
        ("failed", "error logs:")
    };
    let tag = class_tag(step.class);
    let _ = writeln!(out, "\n  ▸ Step {} — {} ({verdict}){tag}", step.number, step.name);
    if !step.command.is_empty() {
        out.push_str("    Step command:\n");
        let _ = writeln!(out, "      * {}:", command_label(step.kind));
        write_fenced(out, "        ", &step.command);
    }
    let _ = writeln!(out, "    {label}");
    write_fenced(out, "      ", &step.excerpt);
}

fn write_other(out: &mut String, checks: &[OtherCheck]) {
    if checks.is_empty() {
        return;
    }
    out.push_str("\nOther checks (no logs available):\n");
    for c in checks {
        let _ = write!(out, "  ✗ {} ({})", c.name, c.conclusion);
        if !c.url.is_empty() {
            let _ = write!(out, " — {}", c.url);
        }
        out.push('\n');
    }
}

/// Cancelled jobs: with log detail like a failed job, otherwise one line each
/// so they are not silently dropped.
fn write_cancelled(out: &mut String, jobs: &[JobResult]) {
    let (drilled, bare): (Vec<&JobResult>, Vec<&JobResult>) =
        jobs.iter().partition(|j| !j.failed_steps.is_empty());
    for job in drilled {
        write_job(out, job);
    }
    if bare.is_empty() {
        return;
    }
    out.push_str("\nCancelled (no logs available):\n");
    for job in bare {
        if job.workflow_name.is_empty() {
            let _ = writeln!(out, "  ⊘ {}", job.name);
        } else {
            let _ = writeln!(out, "  ⊘ {} ({})", job.name, job.workflow_name);
        }
    }
}

/// The artifacts a run uploaded, with size and expiry.
fn write_artifacts(out: &mut String, artifacts: &[Artifact]) {
    if artifacts.is_empty() {
        return;
    }
    out.push_str("\nArtifacts:\n");
    for a in artifacts {
        let mut detail = format_size(a.size_bytes);
        if a.expired {
            detail.push_str(", expired");
        } else if let Some(at) = a.expires_at {
            let _ = write!(detail, ", expires {}", at.strftime("%Y-%m-%d"));
        }
        let _ = write!(out, "  📦 {} ({detail})", a.name);
        if !a.path.is_empty() {
            let _ = write!(out, " — saved to {}", a.path);
        }
        out.push('\n');
    }
}

/// A byte count with a binary-prefix unit and one decimal.
#[must_use]
#[allow(clippy::cast_precision_loss)] // one decimal is shown
pub fn format_size(n: u64) -> String {
    const UNIT: u64 = 1024;
    if n < UNIT {
        return format!("{n} B");
    }
    let (mut div, mut unit) = (UNIT, 'K');
    let mut rest = n / UNIT;
    for next in ['M', 'G', 'T', 'P', 'E'] {
        if rest < UNIT {
            break;
        }
        div *= UNIT;
        rest /= UNIT;
        unit = next;
    }
    format!("{:.1} {unit}iB", n as f64 / div as f64)
}

fn write_running(out: &mut String, jobs: &[RunningJob]) {
    if jobs.is_empty() {
        return;
    }
    out.push_str("\nStill running:\n");
    for j in jobs {
        let _ = writeln!(out, "  ⏳ Job {} ({})", quote(&j.name), j.status);
    }
}

fn write_reviews(out: &mut String, reviews: &[Review]) {
    if reviews.is_empty() {
        return;
    }
    out.push_str("\nReviews:\n");
    for r in reviews {
        let (symbol, label) = match r.state.as_str() {
            "approved" => ("✔", "approved"),
            "changes_requested" => ("✗", "changes requested"),
            "dismissed" => ("⊘", "dismissed"),
            _ => ("💬", "commented"),
        };
        let _ = writeln!(out, "  {symbol} {label} — {}", author_label(&r.author, r.author_type));
        for line in body_lines(&r.body) {
            let _ = writeln!(out, "      {line}");
        }
        for thread in &r.threads {
            write_thread(out, thread);
        }
    }
}

fn write_thread(out: &mut String, t: &ReviewThread) {
    let loc = if t.line > 0 { format!("{}:{}", t.path, t.line) } else { t.path.clone() };
    if t.collapsed {
        let _ = writeln!(out, "      ▸ {loc}  ({})", t.collapse_reason);
        return;
    }
    let n = t.total_comments;
    let _ = writeln!(out, "      ▸ {loc}  ({n} comment{})", plural(n));
    for c in &t.comments {
        let lines = body_lines(&c.body);
        let head = lines.first().copied().unwrap_or_default();
        let _ = writeln!(out, "          {}: {head}", author_label(&c.author, c.author_type));
        for line in lines.iter().skip(1) {
            let _ = writeln!(out, "            {line}");
        }
    }
    let hidden = t.hidden_comments;
    if hidden > 0 {
        let _ = writeln!(out, "          … {hidden} more comment{}", plural(hidden));
    }
}

const fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// The non-empty lines of a body, without trailing spaces.
fn body_lines(body: &str) -> Vec<&str> {
    body.split('\n').map(|l| l.trim_end_matches(['\r', ' '])).filter(|l| !l.is_empty()).collect()
}

fn author_label(author: &str, kind: AuthorType) -> String {
    match kind {
        AuthorType::Bot => format!("{author} [bot]"),
        AuthorType::Ai => format!("{author} [AI]"),
        AuthorType::Human => author.to_owned(),
    }
}

fn write_fenced(out: &mut String, indent: &str, content: &str) {
    let _ = writeln!(out, "{indent}```");
    for line in content.trim_end_matches('\n').split('\n') {
        let _ = writeln!(out, "{indent}{line}");
    }
    let _ = writeln!(out, "{indent}```");
}

fn class_tag(class: FailureClass) -> String {
    match class {
        FailureClass::Unknown => String::new(),
        known => format!(" [{}]", known.as_str()),
    }
}

const fn command_label(kind: StepKind) -> &'static str {
    match kind {
        StepKind::Action => "action called",
        StepKind::Bash => "bash run",
        StepKind::Unknown => "command",
    }
}

fn step_state(s: &StepOverview) -> &str {
    if s.conclusion.is_empty() { &s.status } else { &s.conclusion }
}

/// The one-line target header: a PR, or a run when an Actions URL was given.
fn write_header(out: &mut String, r: &Report) {
    let _ = match &r.run {
        None => writeln!(
            out,
            "{}/{} PR #{} — {}   (commit {})",
            r.pr.owner,
            r.pr.repo,
            r.pr.number,
            r.pr.title,
            short_sha(&r.pr.head_sha)
        ),
        Some(run) => writeln!(
            out,
            "{}/{} {} — {}   (commit {})",
            run.owner,
            run.repo,
            run_label(run),
            if run.title.is_empty() { &run.workflow_name } else { &run.title },
            short_sha(&run.head_sha)
        ),
    };
}

fn all_clear_label(r: &Report) -> String {
    r.run.as_ref().map_or_else(
        || format!("all checks passing for PR #{}", r.pr.number),
        |run| format!("no failures in {}", run_label(run)),
    )
}

/// `run 123`, `job 456 (run 123)` or `run 123 (attempt 2)`.
fn run_label(run: &RunInfo) -> String {
    if run.job_id != 0 {
        format!("job {} (run {})", run.job_id, run.run_id)
    } else if run.attempt != 0 {
        format!("run {} (attempt {})", run.run_id, run.attempt)
    } else {
        format!("run {}", run.run_id)
    }
}

fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}
