//! Whether a pull request can be merged now, worked out from what GitHub
//! said about it.
//!
//! A pure function: the same facts always give the same verdict, and a
//! fact that is missing gives `unknown`, never `ready`.

use std::fmt::Write as _;

use shuck_gh::{
    pulls::{Checks, Pull},
    settings::BranchRules,
};

use crate::model::{Ci, CiState, Readiness, Ready};

/// The checks of a commit, sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    /// How many passed. Skipped and neutral ones count.
    pub passed: usize,
    /// The names of the failed ones; a required one ends in " (required)".
    pub failed: Vec<String>,
    /// The names of the unfinished ones, and of required ones that have
    /// not started.
    pub pending: Vec<String>,
    /// Pending statuses of Renovate's own (`renovate/stability-days`): it
    /// is holding the update back on purpose.
    pub renovate: Vec<String>,
}

/// Sorts the checks of a commit. `rules` are the base branch's rules, when
/// they could be read: a required check that never started counts as
/// pending, because GitHub waits for it.
#[must_use]
pub fn tally(checks: &Checks, rules: Option<&BranchRules>) -> Tally {
    let required = rules.map_or(&[][..], |r| r.required_checks.as_slice());
    let is_required = |name: &str, app: u64| {
        required.iter().any(|r| r.context == name && (r.app_id == 0 || app == 0 || r.app_id == app))
    };
    let named = |name: &str, app: u64| {
        if is_required(name, app) { format!("{name} (required)") } else { name.to_owned() }
    };
    let mut out = Tally::default();
    for run in &checks.runs {
        if run.status != "completed" || run.conclusion.is_empty() {
            out.pending.push(named(&run.name, run.app_id));
        } else if matches!(run.conclusion.as_str(), "success" | "neutral" | "skipped") {
            out.passed = out.passed.saturating_add(1);
        } else {
            out.failed.push(named(&run.name, run.app_id));
        }
    }
    for status in &checks.statuses {
        match status.state.as_str() {
            "success" => out.passed = out.passed.saturating_add(1),
            "pending" if status.context.starts_with("renovate/") => {
                out.renovate.push(if status.description.is_empty() {
                    status.context.clone()
                } else {
                    format!("{} ({})", status.context, status.description)
                });
            }
            "pending" => out.pending.push(named(&status.context, 0)),
            _ => out.failed.push(named(&status.context, 0)),
        }
    }
    for want in required {
        let run = checks
            .runs
            .iter()
            .any(|r| r.name == want.context && (want.app_id == 0 || r.app_id == want.app_id));
        let status = checks.statuses.iter().any(|s| s.context == want.context);
        if !run && !status {
            out.pending.push(format!("{} (required, not started)", want.context));
        }
    }
    out
}

/// The checks of a commit, counted, for the default branch's line.
#[must_use]
pub fn ci(checks: &Checks) -> Ci {
    let t = tally(checks, None);
    let pending = t.pending.len().saturating_add(t.renovate.len());
    let state = match (t.failed.len(), pending, t.passed) {
        (1.., _, _) => CiState::Failing,
        (0, 1.., _) => CiState::Pending,
        (0, 0, 1..) => CiState::Passing,
        (0, 0, 0) => CiState::None,
    };
    Ci {
        sha: checks.sha.clone(),
        state,
        passed: t.passed,
        failed: t.failed.len(),
        pending,
        failing: t.failed,
    }
}

/// What readiness is worked out from.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// The pull request, read by itself (a list does not say whether it
    /// can merge).
    pub pull: &'a Pull,
    /// The checks of its head, or why they could not be read.
    pub checks: Result<&'a Checks, &'a str>,
    /// The rules of the base branch, when they could be read.
    pub rules: Option<&'a BranchRules>,
    /// The hold rule that matches it: its name and its reason.
    pub hold: Option<(&'a str, &'a str)>,
}

fn list(names: &[String]) -> String {
    const SHOWN: usize = 4;
    let mut out = names.iter().take(SHOWN).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > SHOWN {
        let _ = write!(out, " and {} more", names.len().saturating_sub(SHOWN));
    }
    out
}

/// What on the base branch could be blocking a merge that GitHub calls
/// blocked while every check passed.
fn blockers(rules: Option<&BranchRules>) -> String {
    let Some(rules) = rules else {
        return "A rule of the base branch blocks it; the rules could not be read.".to_owned();
    };
    let mut asks = Vec::new();
    if let Some(pr) = &rules.pull_request {
        if pr.approvals > 0 {
            asks.push(format!("{} approving review(s)", pr.approvals));
        }
        if pr.code_owner {
            asks.push("a review by a code owner".to_owned());
        }
        if pr.thread_resolution {
            asks.push("every review thread resolved".to_owned());
        }
        if pr.last_push_approval {
            asks.push("an approval of the last push".to_owned());
        }
    }
    if rules.has("required_signatures") {
        asks.push("signed commits".to_owned());
    }
    for kind in ["code_scanning", "code_quality", "required_deployments", "merge_queue"] {
        if rules.has(kind) {
            asks.push(kind.replace('_', " "));
        }
    }
    if asks.is_empty() {
        "A rule of the base branch blocks it.".to_owned()
    } else {
        format!("A rule of the base branch blocks it. The branch asks for: {}.", asks.join(", "))
    }
}

/// Whether the pull request can be merged now, and why not.
#[must_use]
pub fn readiness(facts: &Facts<'_>) -> Ready {
    let pull = facts.pull;
    let say = |state, why: &str| Ready { state, why: why.to_owned(), ..Ready::default() };
    if pull.merged {
        return say(Readiness::Unknown, "It is already merged.");
    }
    if pull.state != "open" {
        return say(Readiness::Unknown, "It is closed.");
    }
    if pull.draft || pull.mergeable_state == "draft" {
        return say(Readiness::Draft, "It is a draft.");
    }
    if let Some((name, why)) = facts.hold {
        return say(Readiness::Held, &format!("The rule {name} holds it: {why}"));
    }
    if pull.mergeable == Some(false) || pull.mergeable_state == "dirty" {
        return say(Readiness::Conflict, "It conflicts with its base branch.");
    }
    let checks = match facts.checks {
        Ok(checks) => checks,
        Err(why) => {
            return say(Readiness::Unknown, &format!("Its checks could not be read ({why})."));
        }
    };
    let t = tally(checks, facts.rules);
    let with = |state, why: String| Ready {
        state,
        why,
        failing: t.failed.clone(),
        pending: t.pending.clone(),
    };
    if !t.renovate.is_empty() {
        return with(
            Readiness::Held,
            format!("Renovate is holding it back: {}.", list(&t.renovate)),
        );
    }
    if !t.failed.is_empty() {
        return with(Readiness::ChecksFailed, format!("Failed: {}.", list(&t.failed)));
    }
    if !t.pending.is_empty() {
        return with(Readiness::ChecksPending, format!("Not finished: {}.", list(&t.pending)));
    }
    match (pull.mergeable, pull.mergeable_state.as_str()) {
        (_, "behind") => with(
            Readiness::Behind,
            "Its branch is behind the base and must be updated first.".to_owned(),
        ),
        (None, _) | (_, "unknown" | "") => with(
            Readiness::Unknown,
            "GitHub has not worked out yet whether it can merge. Ask again in a moment.".to_owned(),
        ),
        (_, "blocked") => with(Readiness::Blocked, blockers(facts.rules)),
        (Some(true), "clean" | "has_hooks") => with(
            Readiness::Ready,
            match t.passed {
                0 => "GitHub says it can merge. It has no checks.".to_owned(),
                n => format!("GitHub says it can merge and all {n} checks passed."),
            },
        ),
        (_, "unstable") => with(
            Readiness::Unknown,
            "GitHub says a check is not passing, and none is listed as failed.".to_owned(),
        ),
        (_, other) => with(Readiness::Unknown, format!("GitHub calls its state {other:?}.")),
    }
}

#[cfg(test)]
mod tests {
    use shuck_gh::{
        pulls::{CheckRun, StatusContext},
        settings::{PullRule, RequiredCheck},
    };

    use super::*;

    fn pull(state: &str) -> Pull {
        Pull {
            number: 12,
            state: "open".into(),
            mergeable: Some(true),
            mergeable_state: state.into(),
            head_sha: "a".repeat(40),
            ..Pull::default()
        }
    }

    fn run(name: &str, conclusion: &str) -> CheckRun {
        let status = if conclusion.is_empty() { "in_progress" } else { "completed" };
        CheckRun {
            name: name.into(),
            status: status.into(),
            conclusion: conclusion.into(),
            app_id: 15368,
            ..CheckRun::default()
        }
    }

    fn checks(runs: &[(&str, &str)]) -> Checks {
        Checks {
            sha: "a".repeat(40),
            runs: runs.iter().map(|(n, c)| run(n, c)).collect(),
            statuses: vec![],
        }
    }

    fn rules(required: &[&str]) -> BranchRules {
        BranchRules {
            kinds: vec!["required_status_checks".into()],
            required_checks: required
                .iter()
                .map(|c| RequiredCheck { context: (*c).into(), app_id: 15368 })
                .collect(),
            ..BranchRules::default()
        }
    }

    fn state(pull: &Pull, checks: &Checks, rules: Option<&BranchRules>) -> Ready {
        readiness(&Facts { pull, checks: Ok(checks), rules, hold: None })
    }

    #[test]
    fn green_and_clean_is_ready() {
        let green = checks(&[("Test", "success"), ("Docs", "skipped"), ("Lint", "neutral")]);
        let ready = state(&pull("clean"), &green, Some(&rules(&["Test"])));
        assert_eq!(ready.state, Readiness::Ready);
        assert_eq!(ready.why, "GitHub says it can merge and all 3 checks passed.");
        // No checks at all and GitHub agrees: ready, and it says so.
        let none = state(&pull("clean"), &checks(&[]), None);
        assert_eq!((none.state, none.why.contains("no checks")), (Readiness::Ready, true));
    }

    #[test]
    fn each_thing_in_the_way_has_its_own_word() {
        let green = checks(&[("Test", "success")]);
        let word = |p: &Pull, c: &Checks| state(p, c, Some(&rules(&["Test"]))).state;
        assert_eq!(word(&pull("behind"), &green), Readiness::Behind);
        assert_eq!(word(&pull("blocked"), &green), Readiness::Blocked);
        assert_eq!(word(&pull("dirty"), &green), Readiness::Conflict);
        assert_eq!(
            word(&Pull { mergeable: Some(false), ..pull("clean") }, &green),
            Readiness::Conflict
        );
        assert_eq!(word(&Pull { draft: true, ..pull("clean") }, &green), Readiness::Draft);
        assert_eq!(word(&pull("clean"), &checks(&[("Test", "failure")])), Readiness::ChecksFailed);
        assert_eq!(word(&pull("clean"), &checks(&[("Test", "")])), Readiness::ChecksPending);
        // GitHub still computing: never ready on a guess.
        assert_eq!(word(&Pull { mergeable: None, ..pull("unknown") }, &green), Readiness::Unknown);
        assert_eq!(word(&Pull { mergeable: None, ..pull("clean") }, &green), Readiness::Unknown);
        assert_eq!(word(&pull("unstable"), &green), Readiness::Unknown);
        assert_eq!(
            word(&Pull { state: "closed".into(), ..pull("clean") }, &green),
            Readiness::Unknown
        );
        assert_eq!(word(&Pull { merged: true, ..pull("clean") }, &green), Readiness::Unknown);
    }

    #[test]
    fn a_failed_required_check_is_named_as_required() {
        // shuck#448 as it stood: mergeable, blocked, semgrep failed.
        let live = checks(&[("Test", "success"), ("semgrep", "failure"), ("Extra", "cancelled")]);
        let ready = state(&pull("blocked"), &live, Some(&rules(&["Test", "semgrep"])));
        assert_eq!(ready.state, Readiness::ChecksFailed);
        assert_eq!(ready.failing, ["semgrep (required)", "Extra"]);
        assert_eq!(ready.why, "Failed: semgrep (required), Extra.");
    }

    #[test]
    fn a_required_check_that_never_started_is_waited_for() {
        let ready = state(
            &pull("blocked"),
            &checks(&[("Test", "success")]),
            Some(&rules(&["Test", "Build"])),
        );
        assert_eq!(ready.state, Readiness::ChecksPending);
        assert_eq!(ready.pending, ["Build (required, not started)"]);
        // The same name from another app does not satisfy it.
        let mut other = checks(&[("Build", "success"), ("Test", "success")]);
        other.runs[0].app_id = 99;
        let ready = state(&pull("blocked"), &other, Some(&rules(&["Test", "Build"])));
        assert_eq!(ready.pending, ["Build (required, not started)"]);
    }

    #[test]
    fn a_status_counts_like_a_check_and_renovates_own_is_a_hold() {
        let mut c = checks(&[("Test", "success")]);
        c.statuses = vec![StatusContext {
            context: "ci/legacy".into(),
            state: "error".into(),
            description: String::new(),
        }];
        assert_eq!(state(&pull("unstable"), &c, None).state, Readiness::ChecksFailed);
        c.statuses = vec![StatusContext {
            context: "renovate/stability-days".into(),
            state: "pending".into(),
            description: "Updates have not met minimum release age requirement".into(),
        }];
        let held = state(&pull("clean"), &c, None);
        assert_eq!(held.state, Readiness::Held);
        assert!(held.why.starts_with("Renovate is holding it back: renovate/stability-days"));
    }

    #[test]
    fn a_hold_rule_comes_before_the_checks_and_after_a_draft() {
        let green = checks(&[("Test", "success")]);
        let held = readiness(&Facts {
            pull: &pull("clean"),
            checks: Ok(&green),
            rules: None,
            hold: Some(("semgrep-pins", "It downgrades semgrep.")),
        });
        assert_eq!(held.state, Readiness::Held);
        assert_eq!(held.why, "The rule semgrep-pins holds it: It downgrades semgrep.");
    }

    #[test]
    fn checks_that_could_not_be_read_are_not_green() {
        let blind = readiness(&Facts {
            pull: &pull("clean"),
            checks: Err("403: no"),
            rules: None,
            hold: None,
        });
        assert_eq!(blind.state, Readiness::Unknown);
        assert_eq!(blind.why, "Its checks could not be read (403: no).");
    }

    #[test]
    fn blocked_says_what_the_branch_asks_for() {
        let mut r = rules(&["Test"]);
        r.kinds.push("required_signatures".into());
        r.pull_request =
            Some(PullRule { approvals: 1, thread_resolution: true, ..PullRule::default() });
        let ready = state(&pull("blocked"), &checks(&[("Test", "success")]), Some(&r));
        assert_eq!(
            ready.why,
            "A rule of the base branch blocks it. The branch asks for: 1 approving review(s), every review thread resolved, signed commits."
        );
        assert!(state(&pull("blocked"), &checks(&[]), None).why.contains("could not be read"));
    }

    #[test]
    fn the_default_branch_line_counts_the_checks() {
        let mixed = ci(&checks(&[("a", "success"), ("b", "failure"), ("c", "")]));
        assert_eq!(
            (mixed.state, mixed.passed, mixed.failed, mixed.pending),
            (CiState::Failing, 1, 1, 1)
        );
        assert_eq!(mixed.failing, ["b"]);
        assert_eq!(ci(&checks(&[("a", "success")])).state, CiState::Passing);
        assert_eq!(ci(&checks(&[("a", "")])).state, CiState::Pending);
        // No checks is "none", never "pending": the combined status of a
        // commit with no statuses says pending.
        assert_eq!(ci(&checks(&[])).state, CiState::None);
    }
}
