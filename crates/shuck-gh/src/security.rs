//! The repository's security alerts: code scanning, secret scanning and
//! Dependabot. A source that is off or not allowed is an outcome, not an
//! error, so one closed door never hides the other sources.

use color_eyre::eyre::Report;
use serde_json::Value;
use shuck_core::model::{
    CodeScanningAlert, DependabotAlert, SecretLocation, SecretScanningAlert, SecuritySeverity,
    SecuritySource, SourceStatus,
};

use crate::gh::{Client, api_status, num, text};

const DISABLED: &str = "not enabled or no access";
const FORBIDDEN: &str = "token lacks access (needs security_events / repo scope)";

const fn ok() -> SecuritySource {
    SecuritySource { status: SourceStatus::Ok, message: String::new() }
}

/// 404 means off or invisible, 403 means the token may not look.
fn classify_err(err: &Report) -> SecuritySource {
    match api_status(err) {
        Some(404) => {
            SecuritySource { status: SourceStatus::Disabled, message: DISABLED.to_owned() }
        }
        Some(403) => {
            SecuritySource { status: SourceStatus::Forbidden, message: FORBIDDEN.to_owned() }
        }
        _ => SecuritySource { status: SourceStatus::Error, message: format!("{err:#}") },
    }
}

fn not_applicable(state: &str) -> SecuritySource {
    SecuritySource {
        status: SourceStatus::Disabled,
        message: format!("state \"{state}\" not applicable to this source"),
    }
}

/// Every severity vocabulary GitHub uses, on shuck's one scale.
fn normalize_severity(s: &str) -> SecuritySeverity {
    match s.trim().to_lowercase().as_str() {
        "critical" => SecuritySeverity::Critical,
        "high" | "error" => SecuritySeverity::High,
        "medium" | "moderate" => SecuritySeverity::Medium,
        "low" => SecuritySeverity::Low,
        "warning" => SecuritySeverity::Warning,
        "note" => SecuritySeverity::Note,
        _ => SecuritySeverity::Unknown,
    }
}

/// The `state=` filter of a source that knows `states`; `None` when the asked
/// state means nothing to it.
fn state_query(state: &str, states: &[&str]) -> Option<String> {
    if state == "all" {
        return Some(String::new());
    }
    states.contains(&state).then(|| format!("&state={state}"))
}

fn code_scanning(a: &Value) -> CodeScanningAlert {
    let level = normalize_severity(&text(a, "/rule/security_severity_level"));
    let severity = if level == SecuritySeverity::Unknown {
        normalize_severity(&text(a, "/rule/severity"))
    } else {
        level
    };
    CodeScanningAlert {
        number: num(a, "/number"),
        state: text(a, "/state"),
        severity,
        rule_id: text(a, "/rule/id"),
        description: text(a, "/rule/description"),
        tool: text(a, "/tool/name"),
        path: text(a, "/most_recent_instance/location/path"),
        start_line: num(a, "/most_recent_instance/location/start_line"),
        end_line: num(a, "/most_recent_instance/location/end_line"),
        message: text(a, "/most_recent_instance/message/text"),
        html_url: text(a, "/html_url"),
    }
}

fn dependabot(a: &Value) -> DependabotAlert {
    DependabotAlert {
        number: num(a, "/number"),
        state: text(a, "/state"),
        severity: normalize_severity(&text(a, "/security_advisory/severity")),
        ecosystem: text(a, "/dependency/package/ecosystem"),
        package: text(a, "/dependency/package/name"),
        manifest_path: text(a, "/dependency/manifest_path"),
        vulnerable_versions: text(a, "/security_vulnerability/vulnerable_version_range"),
        fixed_version: text(a, "/security_vulnerability/first_patched_version/identifier"),
        ghsa_id: text(a, "/security_advisory/ghsa_id"),
        cve_id: text(a, "/security_advisory/cve_id"),
        summary: text(a, "/security_advisory/summary"),
        html_url: text(a, "/html_url"),
    }
}

impl Client {
    /// Code scanning (`CodeQL` and the like) alerts in `state`.
    #[must_use]
    pub fn list_code_scanning_alerts(
        &self,
        owner: &str,
        repo: &str,
        state: &str,
    ) -> (Vec<CodeScanningAlert>, SecuritySource) {
        let Some(q) = state_query(state, &["open", "dismissed", "fixed"]) else {
            return (Vec::new(), not_applicable(state));
        };
        match self.pages(&format!("/repos/{owner}/{repo}/code-scanning/alerts?per_page=100{q}"), "")
        {
            Ok(all) => (all.iter().map(code_scanning).collect(), ok()),
            Err(e) => (Vec::new(), classify_err(&e)),
        }
    }

    /// Secret scanning alerts in `state`, with their file locations. The raw
    /// secret is never kept.
    #[must_use]
    pub fn list_secret_scanning_alerts(
        &self,
        owner: &str,
        repo: &str,
        state: &str,
    ) -> (Vec<SecretScanningAlert>, SecuritySource) {
        let Some(q) = state_query(state, &["open", "resolved"]) else {
            return (Vec::new(), not_applicable(state));
        };
        let path = format!("/repos/{owner}/{repo}/secret-scanning/alerts?per_page=100{q}");
        match self.pages(&path, "") {
            Ok(all) => {
                let alerts = all.iter().map(|a| SecretScanningAlert {
                    number: num(a, "/number"),
                    state: text(a, "/state"),
                    secret_type: text(a, "/secret_type"),
                    display_name: text(a, "/secret_type_display_name"),
                    resolution: text(a, "/resolution"),
                    locations: self.secret_locations(owner, repo, num(a, "/number")),
                    html_url: text(a, "/html_url"),
                });
                (alerts.collect(), ok())
            }
            Err(e) => (Vec::new(), classify_err(&e)),
        }
    }

    /// Dependabot alerts in `state`.
    #[must_use]
    pub fn list_dependabot_alerts(
        &self,
        owner: &str,
        repo: &str,
        state: &str,
    ) -> (Vec<DependabotAlert>, SecuritySource) {
        let Some(q) = state_query(state, &["open", "dismissed", "fixed"]) else {
            return (Vec::new(), not_applicable(state));
        };
        match self.pages(&format!("/repos/{owner}/{repo}/dependabot/alerts?per_page=100{q}"), "") {
            Ok(all) => (all.iter().map(dependabot).collect(), ok()),
            Err(e) => (Vec::new(), classify_err(&e)),
        }
    }

    /// Where one secret was found, in files. Best effort: a failure costs the
    /// locations, never the alert.
    fn secret_locations(&self, owner: &str, repo: &str, number: u64) -> Vec<SecretLocation> {
        let path =
            format!("/repos/{owner}/{repo}/secret-scanning/alerts/{number}/locations?per_page=100");
        self.pages(&path, "")
            .unwrap_or_default()
            .iter()
            .filter(|l| !text(l, "/details/path").is_empty())
            .map(|l| SecretLocation {
                path: text(l, "/details/path"),
                start_line: num(l, "/details/start_line"),
                end_line: num(l, "/details/end_line"),
            })
            .collect()
    }
}
