//! A repository's security alerts, from the cache while fresh.

use std::time::Duration;

use color_eyre::eyre::{Result, bail};
use jiff::Timestamp;
use shuck_core::{
    model::{SecurityReport, SourceStatus},
    plain::one_line,
};
use shuck_gh::{
    cache,
    gh::{Client, is_not_found},
    token,
};

const TTL: Duration = Duration::from_secs(3600);

/// The states `--state` takes.
#[must_use]
pub(crate) fn valid_state(s: &str) -> bool {
    matches!(s, "open" | "all" | "dismissed" | "fixed" | "resolved")
}

const fn statuses(r: &SecurityReport) -> [SourceStatus; 3] {
    [r.code_scanning.status, r.secret_scanning.status, r.dependabot.status]
}

/// Whether any source could be read.
#[must_use]
pub(crate) fn any_source_ok(r: &SecurityReport) -> bool {
    statuses(r).contains(&SourceStatus::Ok)
}

/// Whether anything found is still open, whatever states were asked for.
#[must_use]
pub(crate) fn has_open_alerts(r: &SecurityReport) -> bool {
    r.code_scanning_alerts.iter().any(|a| a.state == "open")
        || r.dependabot_alerts.iter().any(|a| a.state == "open")
        || r.secret_scanning_alerts.iter().any(|a| a.state == "open")
}

/// Fetches, sorts and caches a repository's alerts.
///
/// # Errors
/// When the state is not one, every source failed, or the repository does not
/// exist. A source that is off or forbidden is part of the report.
pub(crate) fn security(
    owner: &str,
    repo: &str,
    state: &str,
    token: &str,
    refresh: bool,
) -> Result<SecurityReport> {
    let state = state.trim().to_lowercase();
    let state = if state.is_empty() { "open" } else { state.as_str() };
    if !valid_state(state) {
        bail!("invalid state {state:?} (want: open|all|dismissed|fixed|resolved)");
    }
    if let Ok(dir) = cache::security_dir(owner, repo) {
        let _ = cache::purge(TTL, dir);
    }
    let client = Client::new(&token::discover(token));
    let mut current = String::new();
    if !refresh
        && let Ok(Some((report, sha, at))) =
            cache::load_security_report::<SecurityReport>(owner, repo, state)
        && fresh(at, TTL)
    {
        match client.default_branch_sha(owner, repo) {
            Ok(now) if now != sha => current = now,
            _ => return Ok(report),
        }
    }

    let (code_scanning_alerts, code_scanning) =
        client.list_code_scanning_alerts(owner, repo, state);
    let (secret_scanning_alerts, secret_scanning) =
        client.list_secret_scanning_alerts(owner, repo, state);
    let (dependabot_alerts, dependabot) = client.list_dependabot_alerts(owner, repo, state);
    let mut report = SecurityReport {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        state: state.to_owned(),
        code_scanning,
        secret_scanning,
        dependabot,
        code_scanning_alerts,
        secret_scanning_alerts,
        dependabot_alerts,
        checked_at: Some(Timestamp::now()),
    };
    shuck_core::security::sort(&mut report);

    if statuses(&report).iter().all(|s| *s == SourceStatus::Error) {
        bail!("could not fetch security alerts for {owner}/{repo}: {}", report.dependabot.message);
    }
    // A repository that does not exist answers 404 everywhere, which would
    // read as every source being off: a false all-clear.
    if !any_source_ok(&report)
        && let Err(e) = client.default_branch_sha(owner, repo)
        && is_not_found(&e)
    {
        bail!("repository {owner}/{repo} not found (or not visible to this token)");
    }
    if !statuses(&report).contains(&SourceStatus::Error) {
        if current.is_empty() {
            current = client.default_branch_sha(owner, repo).unwrap_or_default();
        }
        // Only the command line reads alerts; a library caller would be handed this.
        if let Err(e) = cache::save_security_report(owner, repo, state, &report, &current) {
            let why = one_line(&format!("{e:#}"));
            crate::complain(&format!("shuck: warning: could not write security cache: {why}"));
        }
    }
    Ok(report)
}

/// Whether `at` is less than `ttl` ago.
pub(crate) fn fresh(at: Timestamp, ttl: Duration) -> bool {
    Timestamp::now().duration_since(at).as_secs() < i64::try_from(ttl.as_secs()).unwrap_or(i64::MAX)
}
