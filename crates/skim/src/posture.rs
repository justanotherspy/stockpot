//! The security posture of one repository: a list of checks, each with
//! what was read, how it came out, why it matters and, where one request
//! can put it right, the fix.
//!
//! Pure: the facts are read elsewhere (`load`) and handed in, so every
//! rule is tested without a network.
//!
//! A fact that could not be read makes its check `unknown` with the
//! reason. It never makes it pass.

use std::fmt::Write as _;

use serde_json::{Value, json};
use shuck_core::model::SourceStatus;
use shuck_gh::{
    repos::{RepoInfo, Switch},
    settings::{ActionsPermissions, BranchRules, Protection, Ruleset, WorkflowPermissions},
    write::{Feature, Request},
};

use crate::model::{Alerts, Check, Fix, Renovate, Unread, Verdict};

/// Something that was asked for: the answer, or why there is none.
pub type Read<T> = Result<T, Unread>;

/// Everything the posture checks look at.
#[derive(Debug, Clone)]
pub struct Facts {
    /// The repository, with its merge and security settings when the token
    /// may see them.
    pub repo: RepoInfo,
    /// The rules in force on the default branch, from every ruleset.
    pub rules: Read<BranchRules>,
    /// The rulesets behind those rules, with who may bypass them.
    pub rulesets: Read<Vec<Ruleset>>,
    /// The older branch protection. Only read when no ruleset covers the
    /// default branch.
    pub protection: Option<Read<Protection>>,
    /// Whether Dependabot alerts are on.
    pub vulnerability_alerts: Read<bool>,
    /// Whether private vulnerability reporting is on.
    pub private_reporting: Read<bool>,
    /// The state of code scanning's default setup: `configured` or
    /// `not-configured`.
    pub code_scanning_setup: Read<String>,
    /// Whether releases are immutable.
    pub immutable_releases: Read<bool>,
    /// What Actions may run.
    pub actions: Read<ActionsPermissions>,
    /// What a workflow's token may do by default.
    pub workflow: Read<WorkflowPermissions>,
    /// The names in the root, in `.github` and in `docs`.
    pub files: Read<Files>,
    /// What is wrong with CODEOWNERS; `None` when there is no such file.
    pub codeowners_errors: Option<Read<Vec<String>>>,
    /// Whether Renovate looks after the repository.
    pub renovate: Renovate,
    /// The open security alerts.
    pub alerts: Alerts,
}

/// The file names the checks look for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    /// Names in the root.
    pub root: Vec<String>,
    /// Names in `.github`.
    pub github: Vec<String>,
    /// Names in `docs`.
    pub docs: Vec<String>,
    /// Names in `.github/workflows`.
    pub workflows: Vec<String>,
}

impl Files {
    /// Where `name` is, looking in the three places GitHub looks.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<String> {
        let has = |names: &[String]| names.iter().any(|n| n.eq_ignore_ascii_case(name));
        if has(&self.github) {
            Some(format!(".github/{name}"))
        } else if has(&self.root) {
            Some(name.to_owned())
        } else if has(&self.docs) {
            Some(format!("docs/{name}"))
        } else {
            None
        }
    }
}

/// A check before it is decided.
struct Spec {
    id: &'static str,
    title: &'static str,
    why: &'static str,
}

impl Spec {
    fn is(&self, verdict: Verdict, read: impl Into<String>) -> Check {
        Check {
            id: self.id.to_owned(),
            title: self.title.to_owned(),
            verdict,
            read: read.into(),
            why: self.why.to_owned(),
            fix: None,
        }
    }

    /// The check for something that could not be read: unknown, or not
    /// applicable when GitHub says the plan does not offer it.
    fn unread(&self, unread: &Unread) -> Check {
        if unread.why.contains("Upgrade to GitHub") {
            self.is(
                Verdict::NotApplicable,
                format!("not on this repository's plan ({})", unread.reason()),
            )
        } else {
            self.is(Verdict::Unknown, unread.line())
        }
    }
}

fn with_fix(mut check: Check, admin: bool, fix: Option<Fix>) -> Check {
    // Only for what is known to be off: a fix is planned against a value
    // that was read, and applied only while that value still stands.
    if admin && matches!(check.verdict, Verdict::Warn | Verdict::Fail) {
        check.fix = fix;
    }
    check
}

fn fix(
    title: &str,
    request: color_eyre::Result<Request>,
    risk: &str,
    undo: Option<&str>,
) -> Option<Fix> {
    Some(Fix {
        title: title.to_owned(),
        request: request.ok()?,
        risk: risk.to_owned(),
        reversible: undo.is_some(),
        undo: undo.unwrap_or("It cannot be undone.").to_owned(),
    })
}

/// A `PATCH` of one `security_and_analysis` switch.
fn analysis(repo: &RepoInfo, key: &str, on: bool) -> color_eyre::Result<Request> {
    let status = if on { "enabled" } else { "disabled" };
    let mut inner = serde_json::Map::new();
    inner.insert(key.to_owned(), json!({ "status": status }));
    Request::patch_repo(
        &repo.owner,
        &repo.name,
        &json!({ "security_and_analysis": Value::Object(inner) }),
    )
}

const NO_SETTINGS: &str =
    "GitHub did not say (the token must administer the repository, and the plan must offer it)";

fn switch(spec: &Spec, repo: &RepoInfo, key: &str, off: Verdict, what: &str) -> Check {
    let state = repo.security.as_ref().map(|s| match key {
        "secret_scanning" => s.secret_scanning,
        "secret_scanning_push_protection" => s.push_protection,
        "secret_scanning_non_provider_patterns" => s.non_provider_patterns,
        _ => s.dependabot_security_updates,
    });
    let check = match state {
        Some(Switch::On) => spec.is(Verdict::Pass, "enabled"),
        Some(Switch::Off) => spec.is(off, "disabled"),
        Some(Switch::Unknown) | None => spec.is(Verdict::Unknown, NO_SETTINGS),
    };
    let undo = format!(
        "Turn it off again in the repository's security settings, or with a PATCH that sets {key} to disabled."
    );
    with_fix(
        check,
        repo.admin,
        fix(
            &format!("turn on {what}"),
            analysis(repo, key, true),
            "None known: it only adds scanning.",
            Some(&undo),
        ),
    )
}

fn secret_scanning(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "secret-scanning",
        title: "Secret scanning is on",
        why: "A token or key committed by mistake is found and reported before someone else finds it.",
    };
    switch(&SPEC, &f.repo, "secret_scanning", Verdict::Fail, "secret scanning")
}

fn push_protection(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "push-protection",
        title: "Push protection is on",
        why: "A push that carries a known kind of secret is stopped before it lands.",
    };
    switch(&SPEC, &f.repo, "secret_scanning_push_protection", Verdict::Fail, "push protection")
}

fn non_provider_patterns(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "non-provider-patterns",
        title: "Generic secret patterns are scanned for",
        why: "Passwords and private keys have no vendor's format; the generic patterns catch them.",
    };
    switch(
        &SPEC,
        &f.repo,
        "secret_scanning_non_provider_patterns",
        Verdict::Warn,
        "scanning for generic secrets",
    )
}

fn dependabot_alerts(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "dependabot-alerts",
        title: "Dependabot alerts are on",
        why: "Without them a dependency with a known vulnerability goes unnoticed.",
    };
    let check = match &f.vulnerability_alerts {
        Ok(true) => SPEC.is(Verdict::Pass, "enabled"),
        Ok(false) => SPEC.is(Verdict::Fail, "disabled"),
        Err(unread) => SPEC.unread(unread),
    };
    let request = Request::feature(&f.repo.owner, &f.repo.name, Feature::VulnerabilityAlerts, true);
    let undo = "Turn them off again with a DELETE of the same path.";
    with_fix(
        check,
        f.repo.admin,
        fix("turn on Dependabot alerts", request, "None known: it only adds alerts.", Some(undo)),
    )
}

fn dependabot_updates(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "dependabot-updates",
        title: "One tool opens security updates",
        why: "Renovate and Dependabot both opening a pull request for the same fix makes duplicates; with neither, a vulnerable dependency stays.",
    };
    let state = f.repo.security.as_ref().map(|s| s.dependabot_security_updates);
    let renovate = f.renovate.configured();
    let (owner, name) = (&f.repo.owner, &f.repo.name);
    match (state, renovate) {
        (Some(Switch::On), true) => with_fix(
            SPEC.is(
                Verdict::Warn,
                "Dependabot security updates are enabled, and Renovate is configured",
            ),
            f.repo.admin,
            fix(
                "turn off Dependabot security updates",
                Request::feature(owner, name, Feature::AutomatedSecurityFixes, false),
                "Security fixes then come from Renovate alone: check that it opens them here.",
                Some("Turn them on again with a PUT of the same path."),
            ),
        ),
        (Some(Switch::Off), true) => SPEC.is(Verdict::Pass, "Renovate alone"),
        (Some(Switch::On), false) => SPEC.is(Verdict::Pass, "Dependabot alone"),
        (Some(Switch::Off), false) => with_fix(
            SPEC.is(
                Verdict::Warn,
                "Dependabot security updates are disabled, and Renovate is not configured",
            ),
            f.repo.admin,
            fix(
                "turn on Dependabot security updates",
                Request::feature(owner, name, Feature::AutomatedSecurityFixes, true),
                "Dependabot will open pull requests for vulnerable dependencies.",
                Some("Turn them off again with a DELETE of the same path."),
            ),
        ),
        (Some(Switch::Unknown) | None, _) => SPEC.is(Verdict::Unknown, NO_SETTINGS),
    }
}

fn code_scanning(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "code-scanning",
        title: "Code scanning runs",
        why: "Static analysis finds injection bugs and the like before they ship.",
    };
    // By file name only: the workflows are not read.
    let workflow = f.files.as_ref().ok().and_then(|files| {
        files.workflows.iter().find(|n| n.to_ascii_lowercase().contains("codeql")).cloned()
    });
    match (&f.code_scanning_setup, workflow) {
        (Ok(state), Some(file)) if state == "configured" => SPEC.is(
            Verdict::Warn,
            format!("default setup is configured and a workflow is named {file}: GitHub rejects results when both run"),
        ),
        (Ok(state), None) if state == "configured" => SPEC.is(Verdict::Pass, "default setup is configured"),
        (_, Some(file)) => SPEC.is(Verdict::Pass, format!("a workflow named {file}")),
        (Ok(state), None) if f.repo.private => SPEC.is(
            Verdict::NotApplicable,
            format!("default setup is {state}; on a private repository it needs a paid plan"),
        ),
        (Ok(state), None) => {
            SPEC.is(Verdict::Warn, format!("default setup is {state}, and no workflow is named codeql"))
        }
        (Err(unread), None) => SPEC.unread(unread),
    }
}

fn private_reporting(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "private-reporting",
        title: "Vulnerabilities can be reported in private",
        why: "Someone who finds a vulnerability needs a way to tell you that is not a public issue.",
    };
    if f.repo.private {
        return SPEC
            .is(Verdict::NotApplicable, "a private repository takes no reports from outside");
    }
    let check = match &f.private_reporting {
        Ok(true) => SPEC.is(Verdict::Pass, "enabled"),
        Ok(false) => SPEC.is(Verdict::Warn, "disabled"),
        Err(unread) => SPEC.unread(unread),
    };
    let request =
        Request::feature(&f.repo.owner, &f.repo.name, Feature::PrivateVulnerabilityReporting, true);
    let undo = "Turn it off again with a DELETE of the same path.";
    with_fix(
        check,
        f.repo.admin,
        fix(
            "turn on private vulnerability reporting",
            request,
            "None known: reports arrive as private advisories.",
            Some(undo),
        ),
    )
}

fn security_policy(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "security-policy",
        title: "There is a SECURITY.md",
        why: "It tells someone who finds a vulnerability where to report it.",
    };
    match &f.files {
        Ok(files) => files.find("SECURITY.md").map_or_else(
            || SPEC.is(Verdict::Warn, "no SECURITY.md in the root, .github or docs"),
            |path| SPEC.is(Verdict::Pass, path),
        ),
        Err(unread) => SPEC.unread(unread),
    }
}

fn codeowners(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "codeowners",
        title: "CODEOWNERS is there and sound",
        why: "Code owners are asked to review what they own; a file with errors asks nobody.",
    };
    let files = match &f.files {
        Ok(files) => files,
        Err(unread) => return SPEC.unread(unread),
    };
    let Some(path) = files.find("CODEOWNERS") else {
        return SPEC.is(Verdict::Warn, "no CODEOWNERS in .github, the root or docs");
    };
    match &f.codeowners_errors {
        Some(Ok(errors)) if errors.is_empty() => SPEC.is(Verdict::Pass, path),
        Some(Ok(errors)) => SPEC.is(
            Verdict::Fail,
            format!("{path} has {} error(s): {}", errors.len(), errors.join("; ")),
        ),
        Some(Err(unread)) => {
            SPEC.is(Verdict::Unknown, format!("{path} is there; {}", unread.line()))
        }
        None => {
            SPEC.is(Verdict::Unknown, format!("{path} is there; its errors were not asked for"))
        }
    }
}

/// What guards the default branch, from rulesets or from the older branch
/// protection.
// Each flag is one protection GitHub reports by itself, and one check reads each.
#[allow(clippy::struct_excessive_bools)]
struct Guard {
    source: &'static str,
    force_push_blocked: bool,
    deletion_blocked: bool,
    pull_request: bool,
    /// Stale approvals dismissed and threads resolved; `None` when the
    /// source does not say.
    review_rules: Option<(bool, bool)>,
    checks: usize,
    checks_without_app: usize,
    signatures: bool,
    linear: bool,
    /// Whether admins are held to the older protection; `None` for rulesets.
    enforce_admins: Option<bool>,
}

/// What guards the default branch: `Ok(None)` when nothing does.
fn guard(f: &Facts) -> Result<Option<Guard>, &Unread> {
    let rules = f.rules.as_ref()?;
    if !rules.kinds.is_empty() {
        return Ok(Some(Guard {
            source: "rulesets",
            force_push_blocked: rules.has("non_fast_forward"),
            deletion_blocked: rules.has("deletion"),
            pull_request: rules.pull_request.is_some(),
            review_rules: rules
                .pull_request
                .as_ref()
                .map(|p| (p.dismiss_stale, p.thread_resolution)),
            checks: rules.required_checks.len(),
            checks_without_app: rules.required_checks.iter().filter(|c| c.app_id == 0).count(),
            signatures: rules.has("required_signatures"),
            linear: rules.has("required_linear_history"),
            enforce_admins: None,
        }));
    }
    match &f.protection {
        Some(Ok(p)) => Ok(Some(Guard {
            source: "branch protection",
            force_push_blocked: !p.allow_force_pushes,
            deletion_blocked: !p.allow_deletions,
            pull_request: p.pull_request,
            review_rules: None,
            checks: p.required_checks.len(),
            checks_without_app: p.required_checks.iter().filter(|c| c.app_id == 0).count(),
            signatures: p.required_signatures,
            linear: p.linear_history,
            enforce_admins: Some(p.enforce_admins),
        })),
        // 404 is GitHub's "Branch not protected".
        Some(Err(unread)) if unread.status != 404 => Err(unread),
        Some(Err(_)) | None => Ok(None),
    }
}

/// A check about one rule of the default branch.
fn guarded(spec: &Spec, f: &Facts, missing: Verdict, rule: impl Fn(&Guard) -> bool) -> Check {
    match guard(f) {
        Err(unread) => spec.unread(unread),
        Ok(None) => spec.is(missing, format!("nothing protects {}", f.repo.default_branch)),
        Ok(Some(g)) if rule(&g) => spec.is(Verdict::Pass, format!("set by {}", g.source)),
        Ok(Some(g)) => spec.is(missing, format!("not set by {}", g.source)),
    }
}

fn branch_rules(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "branch-rules",
        title: "The default branch is protected",
        why: "An unprotected default branch can be pushed to, rewritten or deleted by anyone who can write.",
    };
    match guard(f) {
        Err(unread) => SPEC.unread(unread),
        Ok(Some(g)) => SPEC.is(Verdict::Pass, format!("{} on {}", g.source, f.repo.default_branch)),
        Ok(None) => SPEC.is(Verdict::Fail, format!("nothing protects {}", f.repo.default_branch)),
    }
}

fn no_force_push(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "no-force-push",
        title: "Force pushes are blocked",
        why: "A force push rewrites history that reviews and releases relied on.",
    };
    guarded(&SPEC, f, Verdict::Fail, |g| g.force_push_blocked)
}

fn no_deletion(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "no-deletion",
        title: "The default branch cannot be deleted",
        why: "Deleting it takes every open pull request and the history's anchor with it.",
    };
    guarded(&SPEC, f, Verdict::Fail, |g| g.deletion_blocked)
}

fn pr_required(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "pr-required",
        title: "Changes go through a pull request",
        why: "A change that goes through a pull request is seen by CI, and by a person, before it lands.",
    };
    guarded(&SPEC, f, Verdict::Fail, |g| g.pull_request)
}

fn review_rules(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "review-rules",
        title: "Stale approvals are dismissed and threads resolved",
        why: "An approval should not outlive the code it approved, and an open thread should not be merged over.",
    };
    match guard(f) {
        Err(unread) => SPEC.unread(unread),
        Ok(None) => SPEC.is(Verdict::Warn, format!("nothing protects {}", f.repo.default_branch)),
        Ok(Some(g)) => match g.review_rules {
            Some((true, true)) => SPEC.is(Verdict::Pass, "both are set"),
            Some((stale, threads)) => SPEC.is(
                Verdict::Warn,
                format!(
                    "dismiss stale reviews: {}, require resolved threads: {}",
                    if stale { "on" } else { "off" },
                    if threads { "on" } else { "off" }
                ),
            ),
            None if !g.pull_request => SPEC.is(Verdict::Warn, "no pull request rule"),
            None => SPEC.is(Verdict::Unknown, format!("not said by {}", g.source)),
        },
    }
}

fn status_checks(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "status-checks",
        title: "Checks are required before a merge",
        why: "Required checks are what keeps a red build out of the default branch.",
    };
    match guard(f) {
        Err(unread) => SPEC.unread(unread),
        Ok(None) => SPEC.is(Verdict::Fail, format!("nothing protects {}", f.repo.default_branch)),
        Ok(Some(g)) if g.checks == 0 => SPEC.is(Verdict::Fail, format!("no check is required by {}", g.source)),
        Ok(Some(g)) if g.checks_without_app > 0 => SPEC.is(
            Verdict::Warn,
            format!(
                "{} required, {} of them from any app: anything that can post a status can satisfy those",
                g.checks, g.checks_without_app
            ),
        ),
        Ok(Some(g)) => SPEC.is(Verdict::Pass, format!("{} required, each tied to its app", g.checks)),
    }
}

fn signed_commits(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "signed-commits",
        title: "Commits must be signed",
        why: "A signature shows who really made a commit.",
    };
    guarded(&SPEC, f, Verdict::Warn, |g| g.signatures)
}

fn linear_history(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "linear-history",
        title: "History is linear",
        why: "In a linear history a bad change is one commit to find and one to revert.",
    };
    guarded(&SPEC, f, Verdict::Warn, |g| g.linear)
}

fn admin_bypass(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "admin-bypass",
        title: "Nobody skips the rules without a pull request",
        why: "A rule its admins can always skip protects only when they remember not to.",
    };
    let g = match guard(f) {
        Err(unread) => return SPEC.unread(unread),
        Ok(None) => return SPEC.is(Verdict::NotApplicable, "there are no rules to bypass"),
        Ok(Some(g)) => g,
    };
    if let Some(enforced) = g.enforce_admins {
        return if enforced {
            SPEC.is(Verdict::Pass, "branch protection includes administrators")
        } else {
            SPEC.is(Verdict::Warn, "branch protection does not include administrators")
        };
    }
    let rulesets = match &f.rulesets {
        Ok(rulesets) => rulesets,
        Err(unread) => return SPEC.unread(unread),
    };
    let mut modes = Vec::new();
    for ruleset in rulesets {
        match &ruleset.bypass {
            None => {
                return SPEC.is(
                    Verdict::Unknown,
                    format!("GitHub did not say who may bypass the ruleset {:?} (it tells only those who can edit it)", ruleset.name),
                );
            }
            Some(actors) => {
                modes.extend(actors.iter().map(|a| (a.mode.as_str(), a.actor_type.as_str())));
            }
        }
    }
    let names = |mode: &str| {
        modes.iter().filter(|(m, _)| *m == mode).map(|(_, who)| *who).collect::<Vec<_>>().join(", ")
    };
    if modes.iter().any(|(m, _)| *m == "exempt") {
        SPEC.is(Verdict::Fail, format!("exempt from the rules: {}", names("exempt")))
    } else if modes.iter().any(|(m, _)| *m == "always") {
        SPEC.is(Verdict::Warn, format!("may always bypass: {}", names("always")))
    } else if modes.is_empty() {
        SPEC.is(Verdict::Pass, "no one may bypass")
    } else {
        SPEC.is(
            Verdict::Pass,
            format!("bypass only through a pull request: {}", names("pull_request")),
        )
    }
}

fn merge_methods(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "merge-methods",
        title: "Squash only, and merged branches are deleted",
        why: "One merge method keeps history predictable, and a branch left behind is one more thing to push to by mistake.",
    };
    let Some(m) = &f.repo.merge else { return SPEC.is(Verdict::Unknown, NO_SETTINGS) };
    let mut on = Vec::new();
    for (allowed, name) in
        [(m.squash, "squash"), (m.merge_commit, "merge commit"), (m.rebase, "rebase")]
    {
        if allowed {
            on.push(name);
        }
    }
    let read = format!(
        "allowed: {}; delete branch on merge: {}",
        if on.is_empty() { "none".to_owned() } else { on.join(", ") },
        if m.delete_branch_on_merge { "on" } else { "off" }
    );
    let good = m.squash && !m.merge_commit && !m.rebase && m.delete_branch_on_merge;
    let request = Request::patch_repo(
        &f.repo.owner,
        &f.repo.name,
        &json!({
            "allow_squash_merge": true,
            "allow_merge_commit": false,
            "allow_rebase_merge": false,
            "delete_branch_on_merge": true
        }),
    );
    with_fix(
        SPEC.is(if good { Verdict::Pass } else { Verdict::Warn }, read),
        f.repo.admin,
        fix(
            "allow squash merges only, and delete merged branches",
            request,
            "Pull requests can then only be squashed, and auto-merge armed with another method stops working.",
            Some("Allow the other methods again in the repository's settings."),
        ),
    )
}

fn sha_pinning(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "sha-pinning",
        title: "Actions must be pinned to a commit",
        why: "A tag can be moved to other code; a commit SHA cannot.",
    };
    let actions = match &f.actions {
        Ok(actions) => actions,
        Err(unread) => return SPEC.unread(unread),
    };
    let check = match actions.sha_pinning_required {
        Some(true) => SPEC.is(Verdict::Pass, "required"),
        Some(false) => SPEC.is(Verdict::Warn, "not required"),
        None => SPEC.is(Verdict::Unknown, "GitHub did not say"),
    };
    with_fix(
        check,
        f.repo.admin,
        fix(
            "require actions to be pinned to a commit",
            Request::sha_pinning(&f.repo.owner, &f.repo.name, actions, true),
            "A workflow that uses an action by tag or branch stops running until it is pinned. Run `stockpot shuck pins` first.",
            Some("Turn the requirement off again in the repository's Actions settings."),
        ),
    )
}

fn workflow_fix(
    f: &Facts,
    title: &str,
    default: Option<&str>,
    approve: Option<bool>,
    risk: &str,
) -> Option<Fix> {
    fix(
        title,
        Request::workflow_permissions(&f.repo.owner, &f.repo.name, default, approve),
        risk,
        Some("Set it back in the repository's Actions settings."),
    )
}

fn token_default(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "token-default",
        title: "A workflow's token can only read by default",
        why: "A workflow that never asked for write access should not have it when an action it uses turns out to be hostile.",
    };
    let workflow = match &f.workflow {
        Ok(workflow) => workflow,
        Err(unread) => return SPEC.unread(unread),
    };
    let check = match workflow.default_permissions.as_str() {
        "read" => SPEC.is(Verdict::Pass, "read"),
        "write" => SPEC.is(Verdict::Fail, "write"),
        other => SPEC.is(Verdict::Unknown, format!("GitHub said {other:?}")),
    };
    let risk = "A workflow that writes without a permissions block of its own starts to fail.";
    let title = "make the workflow token read-only by default";
    with_fix(check, f.repo.admin, workflow_fix(f, title, Some("read"), None, risk))
}

fn actions_approve(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "actions-approve",
        title: "Actions cannot approve pull requests",
        why: "A workflow that can approve can satisfy a required review all by itself.",
    };
    let workflow = match &f.workflow {
        Ok(workflow) => workflow,
        Err(unread) => return SPEC.unread(unread),
    };
    let check = if workflow.can_approve_reviews {
        SPEC.is(Verdict::Fail, "allowed")
    } else {
        SPEC.is(Verdict::Pass, "not allowed")
    };
    let risk = "A workflow that approves or opens pull requests with the workflow token stops being able to.";
    let title = "stop Actions from approving pull requests";
    with_fix(check, f.repo.admin, workflow_fix(f, title, None, Some(false), risk))
}

fn immutable_releases(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "immutable-releases",
        title: "Releases are immutable",
        why: "A published release whose files or tag can be replaced is not something a user can trust.",
    };
    let check = match &f.immutable_releases {
        Ok(true) => SPEC.is(Verdict::Pass, "enabled"),
        Ok(false) => SPEC.is(Verdict::Warn, "disabled"),
        Err(unread) => SPEC.unread(unread),
    };
    with_fix(
        check,
        f.repo.admin,
        fix(
            "make releases immutable",
            Request::feature(&f.repo.owner, &f.repo.name, Feature::ImmutableReleases, true),
            "A release pipeline that publishes first and uploads its files after stops working: files must go on a draft.",
            Some(
                "Turn it off again with a DELETE of the same path; releases published meanwhile stay immutable.",
            ),
        ),
    )
}

fn open_alerts(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "open-alerts",
        title: "No security alert is open",
        why: "An open alert is a known way in that has not been closed.",
    };
    let a = &f.alerts;
    if !a.asked {
        return SPEC.is(Verdict::Unknown, "the alerts were not asked for");
    }
    let sources = [
        ("Dependabot", &a.dependabot_source),
        ("code scanning", &a.code_scanning_source),
        ("secret scanning", &a.secret_scanning_source),
    ];
    let blind: Vec<String> = sources
        .iter()
        .filter(|(_, s)| matches!(s.status, SourceStatus::Forbidden | SourceStatus::Error))
        .map(|(name, s)| {
            if s.message.is_empty() {
                (*name).to_owned()
            } else {
                format!("{name} ({})", s.message)
            }
        })
        .collect();
    let off: Vec<&str> = sources
        .iter()
        .filter(|(_, s)| s.status == SourceStatus::Disabled)
        .map(|(n, _)| *n)
        .collect();
    let mut read = if a.total() == 0 {
        "none open in what could be read".to_owned()
    } else {
        format!(
            "{} open: {} critical, {} high, {} medium, {} low, {} secret(s)",
            a.total(),
            a.critical,
            a.high,
            a.medium,
            a.low,
            a.secrets
        )
    };
    if !blind.is_empty() {
        let _ = write!(read, "; could not read: {}", blind.join(", "));
    }
    if !off.is_empty() {
        let _ = write!(read, "; not turned on: {}", off.join(", "));
    }
    let verdict = if a.urgent() > 0 {
        Verdict::Fail
    } else if a.total() > 0 {
        Verdict::Warn
    } else if blind.is_empty() {
        Verdict::Pass
    } else {
        // Nothing found where nothing could be seen is not an all clear.
        Verdict::Unknown
    };
    SPEC.is(verdict, read)
}

fn renovate(f: &Facts) -> Check {
    const SPEC: Spec = Spec {
        id: "renovate",
        title: "Renovate keeps dependencies current",
        why: "Dependencies nobody updates collect known vulnerabilities.",
    };
    let r = &f.renovate;
    if r.configured() {
        let extends =
            if r.extends.is_empty() { "nothing".to_owned() } else { r.extends.join(", ") };
        SPEC.is(Verdict::Pass, format!("{}, extends {extends}", r.config))
    } else if r.onboarding > 0 {
        SPEC.is(Verdict::Warn, format!("not set up yet: #{} waits to be merged", r.onboarding))
    } else if let Err(unread) = &f.files {
        SPEC.unread(unread)
    } else {
        SPEC.is(Verdict::Warn, "no Renovate config file")
    }
}

/// The checks that can carry a fix, for a list to pick from. Whether one
/// does depends on what was read: a check that passes, or one the token may
/// not change, has none.
pub const FIXABLE: &[&str] = &[
    "secret-scanning",
    "push-protection",
    "non-provider-patterns",
    "dependabot-alerts",
    "dependabot-updates",
    "private-reporting",
    "merge-methods",
    "sha-pinning",
    "token-default",
    "actions-approve",
    "immutable-releases",
];

/// Every posture check of one repository, in a fixed order.
#[must_use]
pub fn checks(f: &Facts) -> Vec<Check> {
    vec![
        secret_scanning(f),
        push_protection(f),
        non_provider_patterns(f),
        dependabot_alerts(f),
        dependabot_updates(f),
        open_alerts(f),
        code_scanning(f),
        private_reporting(f),
        security_policy(f),
        branch_rules(f),
        pr_required(f),
        status_checks(f),
        review_rules(f),
        no_force_push(f),
        no_deletion(f),
        signed_commits(f),
        linear_history(f),
        admin_bypass(f),
        codeowners(f),
        merge_methods(f),
        sha_pinning(f),
        token_default(f),
        actions_approve(f),
        immutable_releases(f),
        renovate(f),
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    use shuck_core::model::SecuritySource;
    use shuck_gh::{
        repos::{MergeSettings, SecuritySettings},
        settings::{Bypass, PullRule, RequiredCheck},
    };

    use super::*;

    fn no(status: u16, why: &str) -> Unread {
        Unread { what: "it".into(), status, why: why.into() }
    }

    /// A repository with everything as the checks want it.
    pub(crate) fn sound() -> Facts {
        let ok = SecuritySource { status: SourceStatus::Ok, message: String::new() };
        Facts {
            repo: RepoInfo {
                owner: "o".into(),
                name: "r".into(),
                admin: true,
                default_branch: "main".into(),
                merge: Some(MergeSettings {
                    squash: true,
                    delete_branch_on_merge: true,
                    ..MergeSettings::default()
                }),
                security: Some(SecuritySettings {
                    secret_scanning: Switch::On,
                    push_protection: Switch::On,
                    non_provider_patterns: Switch::On,
                    dependabot_security_updates: Switch::Off,
                }),
                ..RepoInfo::default()
            },
            rules: Ok(BranchRules {
                kinds: [
                    "deletion",
                    "non_fast_forward",
                    "required_signatures",
                    "required_linear_history",
                    "pull_request",
                    "required_status_checks",
                ]
                .iter()
                .map(|k| (*k).to_owned())
                .collect(),
                ruleset_ids: vec![9],
                pull_request: Some(PullRule {
                    dismiss_stale: true,
                    thread_resolution: true,
                    ..PullRule::default()
                }),
                required_checks: vec![RequiredCheck { context: "Test".into(), app_id: 15368 }],
                strict_checks: false,
            }),
            rulesets: Ok(vec![Ruleset {
                id: 9,
                name: "main".into(),
                bypass: Some(vec![Bypass {
                    actor_type: "RepositoryRole".into(),
                    actor_id: 5,
                    mode: "pull_request".into(),
                }]),
                ..Ruleset::default()
            }]),
            protection: None,
            vulnerability_alerts: Ok(true),
            private_reporting: Ok(true),
            code_scanning_setup: Ok("not-configured".into()),
            immutable_releases: Ok(true),
            actions: Ok(ActionsPermissions {
                enabled: true,
                allowed_actions: "all".into(),
                sha_pinning_required: Some(true),
            }),
            workflow: Ok(WorkflowPermissions {
                default_permissions: "read".into(),
                can_approve_reviews: false,
            }),
            files: Ok(Files {
                root: vec!["SECURITY.md".into(), "renovate.json".into()],
                github: vec!["CODEOWNERS".into(), "workflows".into()],
                docs: vec![],
                workflows: vec!["ci.yml".into(), "codeql.yml".into()],
            }),
            codeowners_errors: Some(Ok(vec![])),
            renovate: Renovate {
                config: "renovate.json".into(),
                extends: vec!["local>o/renovate".into()],
                dashboard: 3,
                issues_read: true,
                ..Renovate::default()
            },
            alerts: Alerts {
                asked: true,
                dependabot_source: ok.clone(),
                code_scanning_source: ok.clone(),
                secret_scanning_source: ok,
                ..Alerts::default()
            },
        }
    }

    fn one(f: &Facts, id: &str) -> Check {
        checks(f).into_iter().find(|c| c.id == id).unwrap_or_else(|| panic!("no check {id}"))
    }

    fn verdict(f: &Facts, id: &str) -> Verdict {
        one(f, id).verdict
    }

    #[test]
    fn a_sound_repository_passes_every_check_and_offers_no_fix() {
        let all = checks(&sound());
        assert_eq!(all.len(), 25);
        for check in &all {
            assert_eq!(check.verdict, Verdict::Pass, "{}: {}", check.id, check.read);
            assert!(check.fix.is_none(), "{} offers a fix while passing", check.id);
            assert!(!check.why.is_empty() && !check.title.is_empty());
        }
        let mut ids: Vec<_> = all.iter().map(|c| c.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 25, "two checks share an id");
    }

    #[test]
    fn the_list_of_fixable_checks_is_the_checks_that_offer_a_fix() {
        let mut f = sound();
        f.repo.security = Some(SecuritySettings {
            secret_scanning: Switch::Off,
            push_protection: Switch::Off,
            non_provider_patterns: Switch::Off,
            dependabot_security_updates: Switch::On,
        });
        f.repo.merge =
            Some(MergeSettings { squash: true, merge_commit: true, ..MergeSettings::default() });
        f.vulnerability_alerts = Ok(false);
        f.private_reporting = Ok(false);
        f.immutable_releases = Ok(false);
        f.actions = Ok(ActionsPermissions {
            enabled: true,
            allowed_actions: "all".into(),
            sha_pinning_required: Some(false),
        });
        f.workflow = Ok(WorkflowPermissions {
            default_permissions: "write".into(),
            can_approve_reviews: true,
        });
        let offered: Vec<String> =
            checks(&f).into_iter().filter(|c| c.fix.is_some()).map(|c| c.id).collect();
        assert_eq!(offered, FIXABLE);
        // Every other check is one no single request puts right.
        let mut bare = f;
        bare.rules = Ok(BranchRules::default());
        bare.rulesets = Ok(vec![]);
        bare.files = Ok(Files::default());
        let offered: Vec<String> =
            checks(&bare).into_iter().filter(|c| c.fix.is_some()).map(|c| c.id).collect();
        assert_eq!(offered, FIXABLE);
    }

    #[test]
    fn what_could_not_be_read_is_unknown_and_never_a_pass() {
        let mut f = sound();
        let refused = no(403, "Resource not accessible by integration");
        f.repo.security = None;
        f.repo.merge = None;
        f.rules = Err(refused.clone());
        f.rulesets = Err(refused.clone());
        f.vulnerability_alerts = Err(refused.clone());
        f.private_reporting = Err(refused.clone());
        f.immutable_releases = Err(refused.clone());
        f.actions = Err(refused.clone());
        f.workflow = Err(refused.clone());
        f.files = Err(refused.clone());
        f.code_scanning_setup = Err(refused);
        f.renovate = Renovate::default();
        f.alerts.code_scanning_source =
            SecuritySource { status: SourceStatus::Forbidden, message: "403".into() };
        for check in checks(&f) {
            assert_eq!(check.verdict, Verdict::Unknown, "{}: {}", check.id, check.read);
            assert!(check.fix.is_none(), "{} offers a fix for a value it could not read", check.id);
        }
        assert_eq!(
            one(&f, "branch-rules").read,
            "could not read it (403: Resource not accessible by integration)"
        );
        assert!(one(&f, "open-alerts").read.contains("could not read: code scanning (403)"));
    }

    #[test]
    fn a_plan_that_does_not_offer_rules_is_not_a_failure() {
        let mut f = sound();
        f.rules = Err(no(
            403,
            "Upgrade to GitHub Pro or make this repository public to enable this feature.",
        ));
        for id in ["branch-rules", "pr-required", "no-force-push", "admin-bypass", "status-checks"]
        {
            assert_eq!(verdict(&f, id), Verdict::NotApplicable, "{id}");
        }
        assert!(one(&f, "branch-rules").read.starts_with("not on this repository's plan (403"));
    }

    #[test]
    fn switches_that_are_off_fail_or_warn_with_the_exact_request() {
        let mut f = sound();
        f.repo.security = Some(SecuritySettings {
            secret_scanning: Switch::Off,
            push_protection: Switch::Off,
            non_provider_patterns: Switch::Off,
            dependabot_security_updates: Switch::On,
        });
        f.vulnerability_alerts = Ok(false);
        f.private_reporting = Ok(false);
        f.immutable_releases = Ok(false);
        let secret = one(&f, "secret-scanning");
        assert_eq!(secret.verdict, Verdict::Fail);
        let fix = secret.fix.unwrap();
        assert_eq!(fix.request.line(), "PATCH /repos/o/r");
        assert_eq!(
            fix.request.body.unwrap(),
            json!({"security_and_analysis": {"secret_scanning": {"status": "enabled"}}})
        );
        assert!(fix.reversible);
        assert_eq!(verdict(&f, "push-protection"), Verdict::Fail);
        assert_eq!(verdict(&f, "non-provider-patterns"), Verdict::Warn);
        let line = |id: &str| one(&f, id).fix.unwrap().request.line();
        assert_eq!(line("dependabot-alerts"), "PUT /repos/o/r/vulnerability-alerts");
        assert_eq!(line("private-reporting"), "PUT /repos/o/r/private-vulnerability-reporting");
        assert_eq!(line("immutable-releases"), "PUT /repos/o/r/immutable-releases");
        // Renovate is configured: Dependabot's updates are the second tool.
        assert_eq!(line("dependabot-updates"), "DELETE /repos/o/r/automated-security-fixes");
        f.renovate = Renovate::default();
        assert_eq!(verdict(&f, "dependabot-updates"), Verdict::Pass);
        f.repo.security.as_mut().unwrap().dependabot_security_updates = Switch::Off;
        assert_eq!(line_of(&f, "dependabot-updates"), "PUT /repos/o/r/automated-security-fixes");
    }

    fn line_of(f: &Facts, id: &str) -> String {
        one(f, id).fix.unwrap().request.line()
    }

    #[test]
    fn a_fix_is_only_offered_to_someone_who_can_apply_it() {
        let mut f = sound();
        f.repo.admin = false;
        f.vulnerability_alerts = Ok(false);
        let check = one(&f, "dependabot-alerts");
        assert_eq!((check.verdict, check.fix), (Verdict::Fail, None));
    }

    #[test]
    fn an_unprotected_branch_fails_the_rules_that_matter() {
        let mut f = sound();
        f.rules = Ok(BranchRules::default());
        f.protection = Some(Err(no(404, "Branch not protected")));
        assert_eq!(verdict(&f, "branch-rules"), Verdict::Fail);
        assert_eq!(one(&f, "branch-rules").read, "nothing protects main");
        assert_eq!(verdict(&f, "pr-required"), Verdict::Fail);
        assert_eq!(verdict(&f, "status-checks"), Verdict::Fail);
        assert_eq!(verdict(&f, "signed-commits"), Verdict::Warn);
        assert_eq!(verdict(&f, "admin-bypass"), Verdict::NotApplicable);
        // The older protection counts when no ruleset does.
        f.protection = Some(Ok(Protection {
            pull_request: true,
            required_checks: vec![RequiredCheck { context: "Test".into(), app_id: 0 }],
            enforce_admins: false,
            ..Protection::default()
        }));
        assert_eq!(one(&f, "branch-rules").read, "branch protection on main");
        assert_eq!(verdict(&f, "no-force-push"), Verdict::Pass);
        assert_eq!(verdict(&f, "status-checks"), Verdict::Warn);
        assert_eq!(verdict(&f, "admin-bypass"), Verdict::Warn);
        assert_eq!(verdict(&f, "review-rules"), Verdict::Unknown);
        // It could not be read at all: unknown.
        f.protection = Some(Err(no(500, "boom")));
        assert_eq!(verdict(&f, "branch-rules"), Verdict::Unknown);
    }

    #[test]
    fn who_may_bypass_decides_the_bypass_check() {
        let mut f = sound();
        let with = |f: &mut Facts, mode: Option<&str>| {
            f.rulesets = Ok(vec![Ruleset {
                name: "main".into(),
                bypass: mode.map(|m| {
                    vec![Bypass {
                        actor_type: "RepositoryRole".into(),
                        actor_id: 5,
                        mode: m.into(),
                    }]
                }),
                ..Ruleset::default()
            }]);
        };
        with(&mut f, Some("always"));
        assert_eq!(verdict(&f, "admin-bypass"), Verdict::Warn);
        assert_eq!(one(&f, "admin-bypass").read, "may always bypass: RepositoryRole");
        with(&mut f, Some("exempt"));
        assert_eq!(verdict(&f, "admin-bypass"), Verdict::Fail);
        with(&mut f, None);
        assert_eq!(verdict(&f, "admin-bypass"), Verdict::Unknown);
        f.rulesets = Ok(vec![Ruleset { bypass: Some(vec![]), ..Ruleset::default() }]);
        assert_eq!(one(&f, "admin-bypass").read, "no one may bypass");
    }

    #[test]
    fn actions_settings_are_fixed_without_touching_the_rest() {
        let mut f = sound();
        f.actions = Ok(ActionsPermissions {
            enabled: true,
            allowed_actions: "selected".into(),
            sha_pinning_required: Some(false),
        });
        f.workflow = Ok(WorkflowPermissions {
            default_permissions: "write".into(),
            can_approve_reviews: true,
        });
        let pin = one(&f, "sha-pinning").fix.unwrap();
        assert_eq!(pin.request.line(), "PUT /repos/o/r/actions/permissions");
        // Which actions are allowed is not sent, so it stays as it is.
        assert_eq!(
            pin.request.body.unwrap(),
            json!({"enabled": true, "sha_pinning_required": true})
        );
        let token = one(&f, "token-default");
        assert_eq!(token.verdict, Verdict::Fail);
        let body = token.fix.unwrap().request.body.unwrap();
        // Each fix sends its own switch only, so applying both in a row
        // cannot put the first one back.
        assert_eq!(body, json!({"default_workflow_permissions": "read"}));
        let body = one(&f, "actions-approve").fix.unwrap().request.body.unwrap();
        assert_eq!(body, json!({"can_approve_pull_request_reviews": false}));
    }

    #[test]
    fn alerts_decide_by_the_worst_and_by_what_was_seen() {
        let mut f = sound();
        f.alerts.medium = 2;
        f.alerts.dependabot = 2;
        assert_eq!(verdict(&f, "open-alerts"), Verdict::Warn);
        f.alerts.secrets = 1;
        assert_eq!(verdict(&f, "open-alerts"), Verdict::Fail);
        let mut f = sound();
        f.alerts.secret_scanning_source =
            SecuritySource { status: SourceStatus::Disabled, message: String::new() };
        assert_eq!(verdict(&f, "open-alerts"), Verdict::Pass);
        assert!(one(&f, "open-alerts").read.ends_with("not turned on: secret scanning"));
        f.alerts.asked = false;
        assert_eq!(verdict(&f, "open-alerts"), Verdict::Unknown);
    }

    #[test]
    fn files_and_scanning_are_judged_by_what_is_there() {
        let mut f = sound();
        f.codeowners_errors = Some(Ok(vec![".github/CODEOWNERS line 3: Unknown owner".into()]));
        assert_eq!(verdict(&f, "codeowners"), Verdict::Fail);
        f.files = Ok(Files::default());
        assert_eq!(verdict(&f, "codeowners"), Verdict::Warn);
        assert_eq!(verdict(&f, "security-policy"), Verdict::Warn);
        // No codeql workflow and no default setup, on a public repository.
        assert_eq!(verdict(&f, "code-scanning"), Verdict::Warn);
        f.repo.private = true;
        assert_eq!(verdict(&f, "code-scanning"), Verdict::NotApplicable);
        assert_eq!(verdict(&f, "private-reporting"), Verdict::NotApplicable);
        let mut both = sound();
        both.code_scanning_setup = Ok("configured".into());
        assert_eq!(verdict(&both, "code-scanning"), Verdict::Warn);
        both.files = Ok(Files::default());
        assert_eq!(verdict(&both, "code-scanning"), Verdict::Pass);
        let mut merge = sound();
        merge.repo.merge =
            Some(MergeSettings { squash: true, merge_commit: true, ..MergeSettings::default() });
        let check = one(&merge, "merge-methods");
        assert_eq!(check.verdict, Verdict::Warn);
        assert_eq!(check.read, "allowed: squash, merge commit; delete branch on merge: off");
        assert_eq!(check.fix.unwrap().request.line(), "PATCH /repos/o/r");
        let mut none = sound();
        none.renovate = Renovate { onboarding: 1, ..Renovate::default() };
        assert_eq!(one(&none, "renovate").read, "not set up yet: #1 waits to be merged");
    }
}
