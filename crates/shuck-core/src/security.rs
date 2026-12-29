//! Sorts and renders a repository's security alerts (code scanning, secret
//! scanning, Dependabot) as text and JSON. The GitHub layer fetches them.

use std::{collections::BTreeMap, fmt::Write as _, io};

use serde::Serialize;

use crate::{
    golang,
    model::{
        CodeScanningAlert, DependabotAlert, SecretScanningAlert, SecurityReport, SecuritySeverity,
        SecuritySource, SourceStatus, severity_rank,
    },
};

/// Most severe first.
const SEVERITY_ORDER: [SecuritySeverity; 7] = [
    SecuritySeverity::Critical,
    SecuritySeverity::High,
    SecuritySeverity::Medium,
    SecuritySeverity::Low,
    SecuritySeverity::Warning,
    SecuritySeverity::Note,
    SecuritySeverity::Unknown,
];

/// Orders each alert list by severity, most severe first, then by number.
pub fn sort(r: &mut SecurityReport) {
    let key = |severity, number| (std::cmp::Reverse(severity_rank(severity)), number);
    r.code_scanning_alerts.sort_by_key(|a| key(a.severity, a.number));
    r.dependabot_alerts.sort_by_key(|a| key(a.severity, a.number));
    r.secret_scanning_alerts.sort_by_key(|a| a.number);
}

/// A tally of a report's alerts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// All alerts.
    pub total: usize,
    /// Every severity is present, zero when absent. Secret scanning alerts
    /// carry no severity and count as unknown.
    pub by_severity: BTreeMap<SecuritySeverity, usize>,
    /// Code scanning alerts.
    pub code_scanning: usize,
    /// Secret scanning alerts.
    pub secret_scanning: usize,
    /// Dependabot alerts.
    pub dependabot: usize,
}

/// Tallies a report by severity and by source.
#[must_use]
pub fn count(r: &SecurityReport) -> Counts {
    let mut by_severity: BTreeMap<_, usize> = SEVERITY_ORDER.iter().map(|s| (*s, 0)).collect();
    let severities = r
        .code_scanning_alerts
        .iter()
        .map(|a| a.severity)
        .chain(r.dependabot_alerts.iter().map(|a| a.severity))
        .chain(r.secret_scanning_alerts.iter().map(|_| SecuritySeverity::Unknown));
    for severity in severities {
        let seen = by_severity.entry(severity).or_default();
        *seen = seen.saturating_add(1);
    }
    Counts {
        total: r.total_alerts(),
        by_severity,
        code_scanning: r.code_scanning_alerts.len(),
        secret_scanning: r.secret_scanning_alerts.len(),
        dependabot: r.dependabot_alerts.len(),
    }
}

/// Bumped only on a breaking change; new fields keep it.
pub const SCHEMA_VERSION: u32 = 1;

/// Writes the security summary a person reads.
///
/// # Errors
/// When the writer fails.
pub fn render(w: &mut dyn io::Write, r: &SecurityReport) -> io::Result<()> {
    w.write_all(render_text(r).as_bytes())
}

/// [`render`] as a string.
#[must_use]
pub fn render_text(r: &SecurityReport) -> String {
    let mut out = format!("{}/{} — security alerts ({})\n", r.owner, r.repo, r.state);
    let c = count(r);
    let filter = if r.state == "all" { String::new() } else { format!("{} ", r.state) };

    if c.total == 0 {
        let _ = writeln!(out, "\nSummary: no {filter}alerts");
    } else {
        let severities: Vec<String> = SEVERITY_ORDER
            .iter()
            .filter_map(|s| Some((c.by_severity.get(s).copied().filter(|n| *n > 0)?, s)))
            .map(|(n, s)| format!("{n} {}", s.as_str()))
            .collect();
        let alerts = if c.total == 1 { "alert" } else { "alerts" };
        let _ = writeln!(out, "\nSummary: {} {alerts} — {}", c.total, severities.join(", "));
    }

    section(&mut out, "Dependabot", &r.dependabot, &r.dependabot_alerts, write_dependabot);
    section(
        &mut out,
        "Code scanning",
        &r.code_scanning,
        &r.code_scanning_alerts,
        write_code_scanning,
    );
    section(
        &mut out,
        "Secret scanning",
        &r.secret_scanning,
        &r.secret_scanning_alerts,
        write_secret,
    );

    let all_ok = [&r.code_scanning, &r.secret_scanning, &r.dependabot]
        .iter()
        .all(|s| s.status == SourceStatus::Ok);
    if c.total == 0 && all_ok {
        let _ = writeln!(out, "\n✓ No {filter}security alerts.");
    }
    out
}

/// One source's alerts, or a line saying why there are none to show.
fn section<A>(
    out: &mut String,
    name: &str,
    source: &SecuritySource,
    alerts: &[A],
    write: impl Fn(&mut String, &A),
) {
    let said = |fallback: &str| {
        if source.message.is_empty() { fallback.to_owned() } else { source.message.clone() }
    };
    let _ = match source.status {
        SourceStatus::Ok => {
            if !alerts.is_empty() {
                let _ = writeln!(out, "\n{name} ({}):", alerts.len());
                for alert in alerts {
                    write(out, alert);
                }
            }
            Ok(())
        }
        SourceStatus::Disabled => {
            writeln!(out, "\n{name}: {} — skipped.", said("not enabled or no access"))
        }
        SourceStatus::Forbidden => {
            writeln!(out, "\n{name}: {} — skipped.", said("token lacks access"))
        }
        SourceStatus::Error => writeln!(out, "\n{name}: error — {}", said("could not fetch")),
    };
}

/// An indented detail line, unless there is nothing to say.
fn detail(out: &mut String, label: &str, text: &str) {
    if !text.is_empty() {
        let _ = writeln!(out, "      {label}{text}");
    }
}

fn write_dependabot(out: &mut String, a: &DependabotAlert) {
    let _ = write!(out, "  ● {}", a.severity.as_str());
    for (before, text) in [("  ", &a.ecosystem), ("  ", &a.package), (" → ", &a.fixed_version)] {
        if !text.is_empty() {
            let _ = write!(out, "{before}{text}");
        }
    }
    let ids: Vec<&str> =
        [&a.ghsa_id, &a.cve_id].into_iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
    if !ids.is_empty() {
        let _ = write!(out, "   {}", ids.join("  "));
    }
    out.push('\n');
    if !a.summary.is_empty() {
        let _ = writeln!(out, "      {}", first_line(&a.summary));
    }
    detail(out, "vulnerable: ", &a.vulnerable_versions);
    detail(out, "manifest: ", &a.manifest_path);
    detail(out, "", &a.html_url);
}

fn write_code_scanning(out: &mut String, a: &CodeScanningAlert) {
    let _ = write!(out, "  ● {}  {}", a.severity.as_str(), a.rule_id);
    if !a.tool.is_empty() {
        let _ = write!(out, "   [{}]", a.tool);
    }
    out.push('\n');
    detail(out, "", &location_label(&a.path, a.start_line, a.end_line));
    let message = first_line(&a.message);
    if !message.is_empty() {
        detail(out, "", message);
    } else if !a.description.is_empty() {
        let _ = writeln!(out, "      {}", first_line(&a.description));
    }
    detail(out, "", &a.html_url);
}

fn write_secret(out: &mut String, a: &SecretScanningAlert) {
    let name = if a.display_name.is_empty() { &a.secret_type } else { &a.display_name };
    let _ = write!(out, "  ● {name}");
    if !a.secret_type.is_empty() && a.secret_type != *name {
        let _ = write!(out, " ({})", a.secret_type);
    }
    if !a.state.is_empty() {
        let _ = write!(out, "  [{}]", a.state);
    }
    out.push('\n');
    for loc in &a.locations {
        detail(out, "", &location_label(&loc.path, loc.start_line, loc.end_line));
    }
    detail(out, "resolution: ", &a.resolution);
    detail(out, "", &a.html_url);
}

/// `path:start-end`, `path:start` or `path`; empty without a path.
fn location_label(path: &str, start: u64, end: u64) -> String {
    if path.is_empty() || start == 0 {
        path.to_owned()
    } else if end > start {
        format!("{path}:{start}-{end}")
    } else {
        format!("{path}:{start}")
    }
}

fn first_line(s: &str) -> &str {
    s.split('\n').map(str::trim).find(|l| !l.is_empty()).unwrap_or_default()
}

/// The shape `shuck security --json` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Document {
    pub schema_version: u32,
    pub repo: Repo,
    pub state: String,
    pub summary: SummaryDoc,
    pub sources: SourcesDoc,
    pub code_scanning_alerts: Vec<CodeScanningAlert>,
    pub secret_scanning_alerts: Vec<SecretScanningAlert>,
    pub dependabot_alerts: Vec<DependabotAlert>,
}

/// The inspected repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Repo {
    pub owner: String,
    pub repo: String,
}

/// Counts in total, by severity and by source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct SummaryDoc {
    pub total: usize,
    /// Keyed by severity name, in Go's alphabetical order.
    pub by_severity: BTreeMap<String, usize>,
    pub by_source: SourceCountsDoc,
}

/// How many alerts each source returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct SourceCountsDoc {
    pub code_scanning: usize,
    pub secret_scanning: usize,
    pub dependabot: usize,
}

/// How each source answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct SourcesDoc {
    pub code_scanning: SecuritySource,
    pub secret_scanning: SecuritySource,
    pub dependabot: SecuritySource,
}

/// Projects a report onto the stable JSON view.
#[must_use]
pub fn new_document(r: &SecurityReport) -> Document {
    let c = count(r);
    Document {
        schema_version: SCHEMA_VERSION,
        repo: Repo { owner: r.owner.clone(), repo: r.repo.clone() },
        state: r.state.clone(),
        summary: SummaryDoc {
            total: c.total,
            by_severity: c.by_severity.iter().map(|(s, n)| (s.as_str().to_owned(), *n)).collect(),
            by_source: SourceCountsDoc {
                code_scanning: c.code_scanning,
                secret_scanning: c.secret_scanning,
                dependabot: c.dependabot,
            },
        },
        sources: SourcesDoc {
            code_scanning: r.code_scanning.clone(),
            secret_scanning: r.secret_scanning.clone(),
            dependabot: r.dependabot.clone(),
        },
        code_scanning_alerts: r.code_scanning_alerts.clone(),
        secret_scanning_alerts: r.secret_scanning_alerts.clone(),
        dependabot_alerts: r.dependabot_alerts.clone(),
    }
}

/// Writes the report as an indented JSON document.
///
/// # Errors
/// When the writer fails.
pub fn encode_json(w: &mut dyn io::Write, r: &SecurityReport) -> io::Result<()> {
    golang::encode_json(w, &new_document(r))
}
