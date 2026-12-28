//! What skim prints. Everything that came from GitHub (titles, names,
//! bodies, reasons, patches) goes through `shuck_core::plain` on its way
//! out, so nothing in it can steer the terminal.

use std::io::{self, Write};

use serde::Serialize;
use shuck_core::{
    model::{Review, SecuritySource, SourceStatus},
    plain::{one_line, plain},
};

use crate::{
    apply::{Outcome, StepReport},
    diff::{FileDiff, LineKind},
    load::PullDetail,
    model::{Alerts, Check, PullSummary, Repo, Verdict},
    pending::Pending,
    plan::{Plan, canonical},
};

/// The number in every JSON answer. It goes up when a field changes its
/// meaning or goes away, not when one is added.
pub const SCHEMA: u32 = 1;

/// Prints `value` as JSON. Control characters inside strings are escaped
/// by the encoder; what it lets through raw is taken out.
///
/// # Errors
/// When `out` cannot be written.
pub fn json(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    writeln!(out, "{}", plain(&text))
}

/// A word as a shell takes it: bare when it is plain, in single quotes
/// otherwise.
fn quoted(word: &str) -> String {
    let bare = |c: char| c.is_ascii_alphanumeric() || "_./:=#@%+,-".contains(c);
    if !word.is_empty() && !word.starts_with('#') && word.chars().all(bare) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// `words` as the command line that runs them: `stockpot skim ...`.
#[must_use]
pub fn command_line(words: &[String]) -> String {
    std::iter::once("stockpot".to_owned())
        .chain(words.iter().map(|w| quoted(&plain(w))))
        .collect::<Vec<_>>()
        .join(" ")
}

fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Rows as a table: every column but the last padded to its widest cell.
fn table(out: &mut impl Write, indent: &str, rows: &[Vec<String>]) -> io::Result<()> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|at| {
            rows.iter().filter_map(|r| r.get(at)).map(|c| c.chars().count()).max().unwrap_or(0)
        })
        .collect();
    for row in rows {
        let last = row.len().saturating_sub(1);
        let line: Vec<String> = row
            .iter()
            .zip(&widths)
            .enumerate()
            .map(
                |(at, (cell, width))| {
                    if at == last { cell.clone() } else { format!("{cell:<width$}") }
                },
            )
            .collect();
        writeln!(out, "{indent}{}", line.join("  ").trim_end())?;
    }
    Ok(())
}

fn unread_sources(alerts: &Alerts) -> usize {
    [&alerts.dependabot_source, &alerts.code_scanning_source, &alerts.secret_scanning_source]
        .iter()
        .filter(|s| matches!(s.status, SourceStatus::Forbidden | SourceStatus::Error))
        .count()
}

/// The alerts of a repository in a few words. A source that could not be
/// read is said, so that no alerts seen never reads as none there.
fn alerts_cell(alerts: &Alerts) -> String {
    if !alerts.asked {
        return "-".to_owned();
    }
    let unread = unread_sources(alerts);
    let seen = match (alerts.total(), alerts.urgent()) {
        (0, _) if unread == 3 => return "unread".to_owned(),
        (0, _) if unread > 0 => "none seen".to_owned(),
        (0, _) => "none".to_owned(),
        (total, 0) => format!("{total} open"),
        (total, urgent) => format!("{total} open, {urgent} urgent"),
    };
    if unread == 0 { seen } else { format!("{seen}, {unread} unread") }
}

fn posture_cell(repo: &Repo) -> String {
    use std::fmt::Write as _;

    if repo.posture.is_empty() {
        return "-".to_owned();
    }
    let applies = repo.posture.len().saturating_sub(repo.count(Verdict::NotApplicable));
    let mut cell = format!("{}/{applies}", repo.count(Verdict::Pass));
    for (verdict, word) in
        [(Verdict::Fail, "fail"), (Verdict::Warn, "warn"), (Verdict::Unknown, "unknown")]
    {
        let n = repo.count(verdict);
        if n > 0 {
            let _ = write!(cell, ", {n} {word}");
        }
    }
    cell
}

fn ci_cell(repo: &Repo) -> String {
    match repo.ci.failed {
        0 => repo.ci.state.as_str().to_owned(),
        n => format!("{} ({n})", repo.ci.state.as_str()),
    }
}

fn updates_cell(repo: &Repo) -> String {
    match repo.updates.len() {
        0 => "none".to_owned(),
        total => format!("{} ready of {total}", repo.ready_updates()),
    }
}

/// What could not be read: repositories that did not answer at all, and
/// the sources of the others that refused.
///
/// A refusal that hit several repositories is said once, with their names.
/// Nothing is printed when everything was read.
///
/// # Errors
/// When `out` cannot be written.
pub fn missing(
    out: &mut impl Write,
    repos: &[Repo],
    failed: &[(String, String)],
) -> io::Result<()> {
    let each = failed.iter().map(|(slug, why)| (one_line(slug), one_line(why))).chain(
        repos
            .iter()
            .flat_map(|r| r.unread.iter().map(move |u| (one_line(&r.slug()), one_line(&u.line())))),
    );
    let mut reasons: Vec<(String, Vec<String>)> = Vec::new();
    for (slug, why) in each {
        match reasons.iter_mut().find(|(reason, _)| *reason == why) {
            Some((_, slugs)) => slugs.push(slug),
            None => reasons.push((why, vec![slug])),
        }
    }
    if !reasons.is_empty() {
        writeln!(out, "\nNot everything could be read. What is missing is not known to be fine:")?;
    }
    for (reason, slugs) in reasons {
        match slugs.as_slice() {
            [one] => writeln!(out, "  {one}: {reason}")?,
            many => {
                writeln!(out, "  {reason}")?;
                writeln!(out, "    in {} repositories: {}", many.len(), many.join(", "))?;
            }
        }
    }
    Ok(())
}

/// One line a repository, the ones that need their owner first.
///
/// # Errors
/// When `out` cannot be written.
pub fn repos(out: &mut impl Write, repos: &[Repo], failed: &[(String, String)]) -> io::Result<()> {
    let mut sorted: Vec<&Repo> = repos.iter().collect();
    sorted.sort_by_key(|r| std::cmp::Reverse(r.need()));
    let one_owner =
        sorted.first().is_some_and(|first| sorted.iter().all(|r| r.owner == first.owner));
    let head = ["REPOSITORY", "CI", "UPDATES", "PRS", "ALERTS", "POSTURE"];
    let mut rows = vec![head.iter().map(|h| (*h).to_owned()).collect::<Vec<_>>()];
    rows.extend(sorted.iter().map(|r| {
        vec![
            one_line(&if one_owner { r.name.clone() } else { r.slug() }),
            ci_cell(r),
            updates_cell(r),
            r.pulls.len().to_string(),
            alerts_cell(&r.alerts),
            posture_cell(r),
        ]
    }));
    match (sorted.first(), one_owner) {
        (None, _) => writeln!(out, "No repositories.")?,
        (Some(first), true) => {
            writeln!(
                out,
                "{}: {}\n",
                one_line(&first.owner),
                plural(sorted.len(), "repository", "repositories")
            )?;
        }
        (Some(_), false) => {
            writeln!(out, "{}\n", plural(sorted.len(), "repository", "repositories"))?;
        }
    }
    if !sorted.is_empty() {
        table(out, "", &rows)?;
    }
    missing(out, repos, failed)
}

fn pull_rows(pull: &PullSummary, with_author: bool) -> (Vec<String>, String) {
    let kind = pull.update.as_ref().map_or_else(String::new, |u| {
        let major = if u.major && u.kind.as_str() != "major" { ", crosses a major" } else { "" };
        let change =
            if u.change.is_empty() { String::new() } else { format!(": {}", one_line(&u.change)) };
        format!("{}{major}{change}", u.kind.as_str())
    });
    let mut row = vec![format!("#{}", pull.number), pull.readiness.state.as_str().to_owned()];
    if with_author {
        row.push(one_line(&pull.author));
    }
    row.push(one_line(&pull.title));
    let mut why = one_line(&pull.readiness.why);
    if !kind.is_empty() {
        why = format!("{kind}. {why}");
    }
    (row, why)
}

fn pull_list(out: &mut impl Write, pulls: &[&PullSummary], with_author: bool) -> io::Result<()> {
    let rows: Vec<(Vec<String>, String)> =
        pulls.iter().map(|p| pull_rows(p, with_author)).collect();
    let cells: Vec<Vec<String>> = rows.iter().map(|(row, _)| row.clone()).collect();
    let mut lines = Vec::new();
    table(&mut lines, "  ", &cells)?;
    let text = String::from_utf8_lossy(&lines);
    for (line, (_, why)) in text.lines().zip(&rows) {
        writeln!(out, "{line}")?;
        if !why.is_empty() {
            writeln!(out, "        {why}")?;
        }
    }
    Ok(())
}

/// Renovate's open pull requests, each with its kind and whether it can
/// merge.
///
/// # Errors
/// When `out` cannot be written.
pub fn updates(
    out: &mut impl Write,
    repos: &[Repo],
    failed: &[(String, String)],
) -> io::Result<()> {
    for repo in repos {
        if repo.updates.is_empty() {
            writeln!(out, "{}: no updates waiting", one_line(&repo.slug()))?;
            continue;
        }
        writeln!(
            out,
            "{}: {}, {} ready",
            one_line(&repo.slug()),
            plural(repo.updates.len(), "update", "updates"),
            repo.ready_updates()
        )?;
        pull_list(out, &repo.updates.iter().collect::<Vec<_>>(), false)?;
    }
    missing(out, repos, failed)
}

/// Every open pull request, Renovate's and the others.
///
/// # Errors
/// When `out` cannot be written.
pub fn pulls(out: &mut impl Write, repos: &[Repo], failed: &[(String, String)]) -> io::Result<()> {
    for repo in repos {
        let all: Vec<&PullSummary> = repo.pulls.iter().chain(&repo.updates).collect();
        if all.is_empty() {
            writeln!(out, "{}: no open pull requests", one_line(&repo.slug()))?;
            continue;
        }
        writeln!(
            out,
            "{}: {}",
            one_line(&repo.slug()),
            plural(all.len(), "open pull request", "open pull requests")
        )?;
        pull_list(out, &all, true)?;
    }
    missing(out, repos, failed)
}

fn file_mark(status: &str) -> &'static str {
    match status {
        "added" => "A",
        "removed" => "D",
        "renamed" => "R",
        "copied" => "C",
        _ => "M",
    }
}

fn diff_of(out: &mut impl Write, file: &FileDiff) -> io::Result<()> {
    writeln!(
        out,
        "\n--- {} ({}, +{} -{})",
        one_line(&file.path),
        one_line(&file.status),
        file.additions,
        file.deletions
    )?;
    if file.no_patch {
        writeln!(out, "    GitHub sent no patch for it: it is binary, or too large.")?;
    }
    let number = |n: Option<u64>| n.map_or_else(String::new, |n| n.to_string());
    for hunk in &file.hunks {
        writeln!(out, "{}", one_line(&hunk.header()))?;
        for line in &hunk.lines {
            let mark = match line.kind {
                LineKind::Added => '+',
                LineKind::Removed => '-',
                LineKind::Context => ' ',
                LineKind::Note => '\\',
            };
            writeln!(
                out,
                "{:>5} {:>5} {mark}{}",
                number(line.old),
                number(line.new),
                plain(&line.text).replace('\n', " ")
            )?;
        }
    }
    Ok(())
}

fn reviews_of(out: &mut impl Write, reviews: &[Review], note: &str) -> io::Result<()> {
    writeln!(out, "\nReviews ({})", reviews.len())?;
    if reviews.is_empty() {
        writeln!(out, "  none")?;
    }
    for review in reviews {
        let when = review
            .submitted_at
            .map_or_else(String::new, |t| format!(", {}", t.strftime("%Y-%m-%d")));
        writeln!(out, "  {} by {}{when}", one_line(&review.state), one_line(&review.author))?;
        if let Some(first) = review.body.lines().find(|l| !l.trim().is_empty()) {
            writeln!(out, "      {}", one_line(first))?;
        }
        for thread in &review.threads {
            let state = match (thread.resolved, thread.outdated) {
                (true, _) => " (resolved)",
                (false, true) => " (outdated)",
                (false, false) => "",
            };
            writeln!(
                out,
                "      {}:{}{state}, {}",
                one_line(&thread.path),
                thread.line,
                plural(thread.total_comments, "comment", "comments")
            )?;
            for comment in &thread.comments {
                let first = comment.body.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
                writeln!(out, "        {}: {}", one_line(&comment.author), one_line(first))?;
            }
        }
    }
    if !note.is_empty() {
        writeln!(out, "  {}", one_line(note))?;
    }
    Ok(())
}

/// One pull request: what it is, its files, its checks, its reviews. With
/// `diff`, the patches too: of every file when it is empty, else of the
/// files whose path is, or ends with, it.
///
/// # Errors
/// When `out` cannot be written.
// One page printed top to bottom, a block for each part of the pull request.
#[allow(clippy::too_many_lines)]
pub fn pull(out: &mut impl Write, detail: &PullDetail, diff: Option<&str>) -> io::Result<()> {
    let p = &detail.summary;
    let state = if detail.merged { "merged" } else { detail.state.as_str() };
    writeln!(out, "{}  {}", one_line(&detail.name()), one_line(&p.title))?;
    let updated =
        p.updated_at.map_or_else(String::new, |t| format!(", updated {}", t.strftime("%Y-%m-%d")));
    writeln!(
        out,
        "  {}{}, by {}, {} into {}, head {}{updated}",
        one_line(state),
        if p.draft { " draft" } else { "" },
        one_line(&p.author),
        one_line(&p.head_ref),
        one_line(&p.base_ref),
        short_sha(&one_line(&p.head_sha)),
    )?;
    if !p.labels.is_empty() {
        writeln!(out, "  labels: {}", one_line(&p.labels.join(", ")))?;
    }
    if let Some(update) = &p.update {
        let change = if update.change.is_empty() {
            String::new()
        } else {
            format!(", {}", one_line(&update.change))
        };
        let major =
            if update.major && update.kind.as_str() != "major" { ", crosses a major" } else { "" };
        writeln!(out, "  update: {}{major}{change}", update.kind.as_str())?;
    }
    if !p.auto_merge.is_empty() {
        writeln!(out, "  auto-merge: armed ({})", one_line(&p.auto_merge))?;
    }
    writeln!(out, "  {}: {}", p.readiness.state.as_str(), one_line(&p.readiness.why))?;
    if !detail.merge_methods.is_empty() {
        writeln!(out, "  merge methods allowed: {}", one_line(&detail.merge_methods.join(", ")))?;
    }
    if !p.url.is_empty() {
        writeln!(out, "  {}", one_line(&p.url))?;
    }

    let described: Vec<&str> = detail.body.lines().filter(|l| !l.trim().is_empty()).collect();
    if !described.is_empty() {
        writeln!(out, "\nDescription")?;
        for line in described.iter().take(8) {
            writeln!(out, "  {}", one_line(line))?;
        }
        if described.len() > 8 {
            writeln!(out, "  ({} more lines)", described.len().saturating_sub(8))?;
        }
    }

    writeln!(out, "\nFiles ({}), +{} -{}", detail.files.len(), p.additions, p.deletions)?;
    let rows: Vec<Vec<String>> = detail
        .files
        .iter()
        .map(|f| {
            let from = if f.previous_path.is_empty() {
                String::new()
            } else {
                format!(" (was {})", one_line(&f.previous_path))
            };
            vec![
                file_mark(&f.status).to_owned(),
                format!("{}{from}", one_line(&f.path)),
                format!("+{} -{}", f.additions, f.deletions),
            ]
        })
        .collect();
    table(out, "  ", &rows)?;

    let count = |state: &str| detail.checks.iter().filter(|c| c.state == state).count();
    writeln!(
        out,
        "\nChecks ({}): {} failed, {} pending, {} passed",
        detail.checks.len(),
        count("failed"),
        count("pending"),
        count("passed")
    )?;
    let rows: Vec<Vec<String>> = detail
        .checks
        .iter()
        .map(|c| {
            let name = if c.required {
                format!("{} (required)", one_line(&c.name))
            } else {
                one_line(&c.name)
            };
            vec![one_line(&c.state), name, one_line(&c.detail), one_line(&c.app)]
        })
        .collect();
    table(out, "  ", &rows)?;

    reviews_of(out, &detail.reviews, &detail.reviews_note)?;

    if !detail.unread.is_empty() {
        writeln!(out, "\nNot everything could be read. What is missing is not known to be fine:")?;
        for unread in &detail.unread {
            writeln!(out, "  {}", one_line(&unread.line()))?;
        }
    }

    if let Some(wanted) = diff {
        let chosen: Vec<&FileDiff> = detail
            .files
            .iter()
            .filter(|f| wanted.is_empty() || f.path == wanted || f.path.ends_with(wanted))
            .collect();
        if chosen.is_empty() {
            writeln!(out, "\nNo changed file is named {}.", one_line(wanted))?;
        }
        for file in chosen {
            diff_of(out, file)?;
        }
    }
    Ok(())
}

/// The review of `detail` that was written and not sent: its comments on
/// lines, the verdict and the summary, and the line that plans sending it.
///
/// # Errors
/// When `out` cannot be written.
pub fn pending(out: &mut impl Write, detail: &PullDetail, pending: &Pending) -> io::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    writeln!(
        out,
        "\nYour review, not sent ({})",
        plural(pending.notes.len(), "comment", "comments")
    )?;
    let head = &detail.summary.head_sha;
    if !pending.notes.is_empty() && !pending.head_sha.is_empty() && &pending.head_sha != head {
        writeln!(
            out,
            "  written at {}, and the head is now {}: the lines may have moved",
            short_sha(&one_line(&pending.head_sha)),
            short_sha(&one_line(head))
        )?;
    }
    for note in &pending.notes {
        let side = if note.side == "LEFT" { " (old)" } else { "" };
        let off = if note.is_on(&detail.files) { "" } else { "  [not in the diff now]" };
        writeln!(
            out,
            "  {}:{}{side}  {}{off}",
            one_line(&note.path),
            note.line,
            one_line(&note.body)
        )?;
    }
    if let Some(verdict) = pending.verdict {
        writeln!(out, "  verdict: {}", verdict.says())?;
    }
    if !pending.summary.trim().is_empty() {
        writeln!(out, "  summary: {}", one_line(pending.summary.trim()))?;
    }
    let words = [
        "skim".to_owned(),
        "pr".to_owned(),
        detail.name(),
        "--review".to_owned(),
        pending.verdict.unwrap_or_default().word().to_owned(),
    ];
    writeln!(out, "  See the plan that sends it: {}", command_line(&words))
}

fn source_words(name: &str, count: usize, source: &SecuritySource) -> String {
    match source.status {
        SourceStatus::Ok => format!("{name}: {count} open"),
        SourceStatus::Disabled => format!("{name}: off"),
        SourceStatus::Forbidden | SourceStatus::Error => {
            format!("{name}: could not read ({})", one_line(&source.message))
        }
    }
}

fn check_lines(out: &mut impl Write, slug: &str, check: &Check) -> io::Result<()> {
    writeln!(
        out,
        "  {:<8} {}  {}",
        check.verdict.as_str(),
        one_line(&check.id),
        one_line(&check.title)
    )?;
    writeln!(out, "           read: {}", one_line(&check.read))?;
    if !matches!(check.verdict, Verdict::Pass | Verdict::NotApplicable) {
        writeln!(out, "           why:  {}", one_line(&check.why))?;
    }
    if let Some(fix) = &check.fix {
        let words = ["skim", "secure", slug, "--fix", &check.id].map(str::to_owned);
        writeln!(
            out,
            "           fix:  {} (see the plan: {})",
            one_line(&fix.title),
            command_line(&words)
        )?;
    }
    Ok(())
}

/// The security posture of each repository: every check, the ones that
/// need something first, then the open alerts.
///
/// # Errors
/// When `out` cannot be written.
pub fn secure(out: &mut impl Write, repos: &[Repo], failed: &[(String, String)]) -> io::Result<()> {
    for (at, repo) in repos.iter().enumerate() {
        if at > 0 {
            writeln!(out)?;
        }
        let slug = repo.slug();
        let counts: Vec<String> =
            [Verdict::Pass, Verdict::Warn, Verdict::Fail, Verdict::Unknown, Verdict::NotApplicable]
                .iter()
                .map(|v| format!("{} {}", repo.count(*v), v.as_str()))
                .collect();
        writeln!(out, "{}: {}", one_line(&slug), counts.join(", "))?;
        if !repo.admin {
            writeln!(
                out,
                "  The token may not administer it, so most settings cannot be read and none can be fixed."
            )?;
        }
        for verdict in
            [Verdict::Fail, Verdict::Warn, Verdict::Unknown, Verdict::Pass, Verdict::NotApplicable]
        {
            for check in repo.posture.iter().filter(|c| c.verdict == verdict) {
                check_lines(out, &slug, check)?;
            }
        }
        let a = &repo.alerts;
        if a.asked {
            writeln!(
                out,
                "  Alerts: {}. {}. {}. {}.",
                alerts_cell(a),
                source_words("Dependabot", a.dependabot, &a.dependabot_source),
                source_words("code scanning", a.code_scanning, &a.code_scanning_source),
                source_words("secret scanning", a.secrets, &a.secret_scanning_source)
            )?;
        }
    }
    missing(out, repos, failed)
}

/// Whether Renovate looks after each repository, and what looks off.
///
/// # Errors
/// When `out` cannot be written.
pub fn renovate(
    out: &mut impl Write,
    repos: &[Repo],
    failed: &[(String, String)],
) -> io::Result<()> {
    for repo in repos {
        let r = &repo.renovate;
        let slug = one_line(&repo.slug());
        if r.configured() {
            writeln!(out, "{slug}: Renovate is set up ({})", one_line(&r.config))?;
        } else {
            writeln!(out, "{slug}: Renovate is not set up")?;
        }
        if !r.extends.is_empty() {
            writeln!(out, "  extends: {}", one_line(&r.extends.join(", ")))?;
        }
        match (r.issues_read, r.dashboard) {
            (false, _) => writeln!(out, "  dashboard: could not be looked for")?,
            (true, 0) => writeln!(out, "  dashboard: no open dependency dashboard issue")?,
            (true, n) => writeln!(out, "  dashboard: issue #{n} is open")?,
        }
        if r.onboarding != 0 {
            writeln!(
                out,
                "  onboarding: pull request #{} is open and waits to be merged",
                r.onboarding
            )?;
        }
        writeln!(out, "  open updates: {} ({} ready)", repo.updates.len(), repo.ready_updates())?;
        if r.findings.is_empty() {
            writeln!(out, "  Nothing looks off.")?;
        } else {
            writeln!(out, "  Looks off:")?;
            for finding in &r.findings {
                writeln!(out, "    {}", one_line(finding))?;
            }
        }
    }
    missing(out, repos, failed)
}

fn held(out: &mut impl Write, plan: &Plan) -> io::Result<()> {
    if !plan.held.is_empty() {
        writeln!(out, "Not planned:")?;
        for held in &plan.held {
            writeln!(out, "  {}  {}", one_line(&held.subject), one_line(&held.why))?;
        }
        writeln!(out)?;
    }
    Ok(())
}

/// A plan: every step with the request it would send, its risk and how to
/// undo it, what is not planned and why, and last the line that says how
/// to run it.
///
/// # Errors
/// When `out` cannot be written.
pub fn plan(out: &mut impl Write, plan: &Plan) -> io::Result<()> {
    writeln!(
        out,
        "Plan: {} ({}, digest {})\n",
        one_line(&plan.title),
        plural(plan.steps.len(), "step", "steps"),
        plan.digest
    )?;
    for (at, step) in plan.steps.iter().enumerate() {
        writeln!(out, "{:>2}. {}", at.saturating_add(1), one_line(&step.title))?;
        writeln!(out, "      {}", one_line(&step.detail))?;
        writeln!(out, "      sends  {}", one_line(&step.request.line()))?;
        if let Some(body) = &step.request.body {
            writeln!(out, "             {}", one_line(&canonical(body)))?;
        }
        writeln!(out, "      risk   {}", one_line(&step.risk))?;
        let undo = if step.reversible { "undo   " } else { "undo   It cannot be undone. " };
        writeln!(out, "      {undo}{}", one_line(&step.undo))?;
        writeln!(out, "      alone  {}\n", command_line(&step.command))?;
    }
    held(out, plan)?;
    if plan.steps.is_empty() {
        writeln!(out, "Nothing was changed. There is nothing to run.")
    } else {
        writeln!(out, "Nothing was changed. To run this plan: {}", command_line(&plan.command))
    }
}

/// How an applied plan came out, a step at a time.
///
/// # Errors
/// When `out` cannot be written.
pub fn report(out: &mut impl Write, plan: &Plan, steps: &[StepReport]) -> io::Result<()> {
    writeln!(
        out,
        "Applying: {} ({})\n",
        one_line(&plan.title),
        plural(steps.len(), "step", "steps")
    )?;
    for (at, step) in steps.iter().enumerate() {
        writeln!(out, "{:>2}. {}", at.saturating_add(1), one_line(&step.title))?;
        writeln!(
            out,
            "      sent   {}",
            match &step.outcome {
                Outcome::Refused { .. } | Outcome::Skipped => "nothing".to_owned(),
                Outcome::Done { .. } | Outcome::Failed { .. } => one_line(&step.request),
            }
        )?;
        match &step.outcome {
            Outcome::Done { status, now } => {
                writeln!(out, "      done   ({status}) {}", one_line(now))?;
            }
            Outcome::Refused { why } => writeln!(out, "      refused  {}", one_line(why))?,
            Outcome::Failed { status, why } => {
                writeln!(out, "      failed ({status}) {}", one_line(why))?;
            }
            Outcome::Skipped => writeln!(out, "      skipped  An earlier step did not succeed.")?,
        }
    }
    writeln!(out)?;
    held(out, plan)?;
    let done = steps.iter().filter(|s| s.outcome.is_done()).count();
    writeln!(out, "{done} of {} done.", plural(steps.len(), "step", "steps"))
}

#[cfg(test)]
mod tests {
    use shuck_gh::write::{MergeMethod, Request};

    use super::*;
    use crate::{
        model::{Readiness, Ready, Unread, Update},
        plan::{Act, Ground, Held, Must, Step},
    };

    fn text(print: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> String {
        let mut out = Vec::new();
        print(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_command_line_can_be_pasted_into_a_shell() {
        let words = ["skim", "pr", "o/r#12", "--comment", "it's fine; rm -rf", "--merge=squash"]
            .map(str::to_owned);
        assert_eq!(
            command_line(&words),
            r"stockpot skim pr o/r#12 --comment 'it'\''s fine; rm -rf' --merge=squash"
        );
        assert_eq!(command_line(&[String::new(), "#x".to_owned()]), "stockpot '' '#x'");
    }

    #[test]
    fn unread_alerts_never_read_as_none() {
        let source = |status| SecuritySource { status, message: "no".into() };
        let all_ok = Alerts {
            asked: true,
            dependabot_source: source(SourceStatus::Ok),
            code_scanning_source: source(SourceStatus::Disabled),
            secret_scanning_source: source(SourceStatus::Ok),
            ..Alerts::default()
        };
        assert_eq!(alerts_cell(&all_ok), "none");
        let one_unread = Alerts { code_scanning_source: source(SourceStatus::Forbidden), ..all_ok };
        assert_eq!(alerts_cell(&one_unread), "none seen, 1 unread");
        // The default source is an error: nothing was read.
        assert_eq!(alerts_cell(&Alerts { asked: true, ..Alerts::default() }), "unread");
        let some = Alerts { dependabot: 3, high: 1, medium: 2, ..one_unread };
        assert_eq!(alerts_cell(&some), "3 open, 1 urgent, 1 unread");
        assert_eq!(alerts_cell(&Alerts::default()), "-");
    }

    fn update(number: u64, title: &str, state: Readiness) -> PullSummary {
        PullSummary {
            number,
            title: title.into(),
            readiness: Ready { state, why: "Because.".into(), ..Ready::default() },
            update: Some(Update {
                kind: crate::model::Kind::Patch,
                major: false,
                change: "1.0.0 to 1.0.1".into(),
            }),
            ..PullSummary::default()
        }
    }

    #[test]
    fn text_from_github_cannot_steer_the_terminal() {
        let repo = Repo {
            owner: "o".into(),
            name: "r\u{1b}[2J".into(),
            updates: vec![update(7, "bump \u{1b}]0;owned\u{7} x\u{202e}", Readiness::Ready)],
            unread: vec![Unread {
                what: "the rules".into(),
                status: 403,
                why: "no\u{9b}1m".into(),
            }],
            ..Repo::default()
        };
        let printed = [
            text(|out| {
                repos(out, std::slice::from_ref(&repo), &[("o/x".into(), "gone\u{1b}[1m".into())])
            }),
            text(|out| updates(out, std::slice::from_ref(&repo), &[])),
            text(|out| pulls(out, std::slice::from_ref(&repo), &[])),
            text(|out| secure(out, std::slice::from_ref(&repo), &[])),
            text(|out| renovate(out, std::slice::from_ref(&repo), &[])),
        ]
        .join("\n");
        assert!(!printed.contains(['\u{1b}', '\u{7}', '\u{9b}', '\u{202e}']), "{printed:?}");
        assert!(printed.contains("#7  ready  bump ]0;owned x"));
        assert!(printed.contains("patch: 1.0.0 to 1.0.1. Because."));
        assert!(printed.contains("o/r[2J: could not read the rules (403: no1m)"));
        assert!(printed.contains("o/x: gone[1m"));
    }

    #[test]
    fn the_repositories_that_need_you_come_first() {
        let quiet = Repo { owner: "o".into(), name: "quiet".into(), ..Repo::default() };
        let busy = Repo {
            owner: "o".into(),
            name: "busy".into(),
            updates: vec![update(1, "a", Readiness::Ready), update(2, "b", Readiness::Held)],
            ..Repo::default()
        };
        let printed = text(|out| repos(out, &[quiet, busy], &[]));
        let lines: Vec<&str> = printed.lines().collect();
        assert_eq!(lines[0], "o: 2 repositories");
        assert!(lines[2].starts_with("REPOSITORY  CI"));
        assert!(lines[3].starts_with("busy") && lines[3].contains("1 ready of 2"));
        assert!(lines[4].starts_with("quiet") && lines[4].contains("none"));
        assert_eq!(text(|out| repos(out, &[], &[])), "No repositories.\n");
    }

    #[test]
    fn a_plan_ends_with_how_to_run_it_and_says_what_it_sends() {
        let sha = "a".repeat(40);
        let step = Step {
            owner: "o".into(),
            repo: "r".into(),
            act: Act::Merge,
            title: "merge o/r#1 (squash): bump\u{1b}[2J".into(),
            detail: "Every check passed.".into(),
            request: Request::merge("o", "r", 1, &sha, MergeMethod::Squash).unwrap(),
            risk: "It lands on main.".into(),
            reversible: false,
            undo: "Revert it.".into(),
            ground: Ground::Pull { number: 1, head_sha: sha.clone(), must: Must::Ready },
            command: ["skim", "pr", "o/r#1", "--merge=squash", "--apply"]
                .map(str::to_owned)
                .to_vec(),
        };
        let typed = ["skim", "updates", "o/r", "--merge-ready"].map(str::to_owned);
        let held = vec![Held { subject: "o/r#2".into(), why: "A major.".into() }];
        let made =
            Plan::new("merge the updates that are ready", vec![step], held.clone(), &typed, false);
        let printed = text(|out| plan(out, &made));
        assert!(!printed.contains('\u{1b}'));
        assert!(printed.contains("      sends  PUT /repos/o/r/pulls/1/merge\n"));
        assert!(printed.contains(&format!(r#"{{"merge_method":"squash","sha":"{sha}"}}"#)));
        assert!(printed.contains("      undo   It cannot be undone. Revert it."));
        assert!(printed.contains("Not planned:\n  o/r#2  A major."));
        let last = printed.lines().last().unwrap();
        assert_eq!(
            last,
            format!(
                "Nothing was changed. To run this plan: stockpot skim updates o/r --merge-ready --apply --expect {}",
                made.digest
            )
        );
        let empty = Plan::new("merge the updates that are ready", vec![], held, &typed, false);
        assert!(
            text(|out| plan(out, &empty))
                .ends_with("Nothing was changed. There is nothing to run.\n")
        );
    }

    #[test]
    fn a_diff_is_numbered_on_both_sides() {
        let file = shuck_gh::pulls::PullFile {
            path: "a.txt".into(),
            status: "modified".into(),
            additions: 1,
            deletions: 1,
            patch: "@@ -1,2 +1,2 @@\n one\n-two\u{1b}[31m\n+2".into(),
            ..shuck_gh::pulls::PullFile::default()
        };
        let detail = PullDetail { files: vec![crate::diff::file(&file)], ..PullDetail::default() };
        let all = text(|out| pull(out, &detail, Some("")));
        assert!(all.contains("--- a.txt (modified, +1 -1)\n@@ -1,2 +1,2 @@\n    1     1  one\n    2       -two[31m\n          2 +2\n"), "{all}");
        assert!(
            text(|out| pull(out, &detail, Some("b.txt")))
                .contains("No changed file is named b.txt.")
        );
        assert!(!text(|out| pull(out, &detail, None)).contains("@@"));
    }
}
