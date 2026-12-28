//! What protects a repository: the rules on a branch, the rulesets behind
//! them, legacy branch protection, and the security features that have an
//! endpoint of their own. Every call here only reads.
//!
//! The same status means different things on different paths (a 404 on
//! branch protection is "not protected", on another path it is "you may not
//! look"), so these calls keep GitHub's status and words in the error
//! ([`crate::gh::api_status`], [`crate::gh::api_message`]) and the caller
//! decides what it means. Nothing here turns a refusal into "off".

use color_eyre::eyre::{Result, WrapErr as _};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    gh::{Client, enc, flag, items, num, text},
    repos::repo_path,
};

/// A check a branch requires before a merge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequiredCheck {
    /// The check run's name or the status's context.
    pub context: String,
    /// The app that must report it; 0 when any may.
    pub app_id: u64,
}

/// What the `pull_request` rule asks of a pull request.
// Each field is one parameter of GitHub's rule, and each is on or off.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PullRule {
    /// Approvals needed.
    pub approvals: u64,
    /// A push dismisses earlier approvals.
    pub dismiss_stale: bool,
    /// Every review thread has to be resolved.
    pub thread_resolution: bool,
    /// A code owner has to approve.
    pub code_owner: bool,
    /// Someone other than the last pusher has to approve.
    pub last_push_approval: bool,
    /// The merge methods allowed; empty when the rule does not say.
    pub merge_methods: Vec<String>,
}

/// The rules in force on one branch, from every active ruleset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BranchRules {
    /// The rule types present: `deletion`, `non_fast_forward`,
    /// `required_signatures`, `required_linear_history`, `pull_request`,
    /// `required_status_checks` and others.
    pub kinds: Vec<String>,
    /// The rulesets they come from.
    pub ruleset_ids: Vec<u64>,
    /// What the `pull_request` rule asks, when there is one.
    pub pull_request: Option<PullRule>,
    /// The checks required, from every `required_status_checks` rule.
    pub required_checks: Vec<RequiredCheck>,
    /// The branch has to be up to date with its base before a merge.
    pub strict_checks: bool,
}

impl BranchRules {
    /// Whether a rule of this type is in force.
    #[must_use]
    pub fn has(&self, kind: &str) -> bool {
        self.kinds.iter().any(|k| k == kind)
    }
}

fn branch_rules(all: &[Value]) -> BranchRules {
    let mut out = BranchRules::default();
    for rule in all {
        let kind = text(rule, "/type");
        let id = num(rule, "/ruleset_id");
        if id != 0 && !out.ruleset_ids.contains(&id) {
            out.ruleset_ids.push(id);
        }
        let p = "/parameters";
        match kind.as_str() {
            "pull_request" => {
                // Two rulesets may each have one: the stricter of each wins.
                let had = out.pull_request.take().unwrap_or_default();
                let mut methods: Vec<String> = items(rule, &format!("{p}/allowed_merge_methods"))
                    .iter()
                    .filter_map(|m| m.as_str().map(str::to_owned))
                    .collect();
                if !had.merge_methods.is_empty() {
                    methods.retain(|m| had.merge_methods.contains(m));
                }
                out.pull_request = Some(PullRule {
                    approvals: had
                        .approvals
                        .max(num(rule, &format!("{p}/required_approving_review_count"))),
                    dismiss_stale: had.dismiss_stale
                        || flag(rule, &format!("{p}/dismiss_stale_reviews_on_push")),
                    thread_resolution: had.thread_resolution
                        || flag(rule, &format!("{p}/required_review_thread_resolution")),
                    code_owner: had.code_owner
                        || flag(rule, &format!("{p}/require_code_owner_review")),
                    last_push_approval: had.last_push_approval
                        || flag(rule, &format!("{p}/require_last_push_approval")),
                    merge_methods: methods,
                });
            }
            "required_status_checks" => {
                out.strict_checks |=
                    flag(rule, &format!("{p}/strict_required_status_checks_policy"));
                for c in items(rule, &format!("{p}/required_status_checks")) {
                    let check = RequiredCheck {
                        context: text(c, "/context"),
                        app_id: num(c, "/integration_id"),
                    };
                    if !out.required_checks.contains(&check) {
                        out.required_checks.push(check);
                    }
                }
            }
            _ => {}
        }
        if !kind.is_empty() && !out.has(&kind) {
            out.kinds.push(kind);
        }
    }
    out
}

/// Who may go around a ruleset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bypass {
    /// `RepositoryRole`, `Team`, `Integration`, `OrganizationAdmin`,
    /// `DeployKey` or `User`.
    pub actor_type: String,
    /// The actor's id (repository role 5 is admin).
    pub actor_id: u64,
    /// `always`, `pull_request` or `exempt`.
    pub mode: String,
}

/// One ruleset. A listing fills the first five fields; the rest needs
/// [`Client::ruleset`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ruleset {
    /// Its id.
    pub id: u64,
    /// Its name.
    pub name: String,
    /// `branch`, `tag` or `push`.
    pub target: String,
    /// `active`, `evaluate` or `disabled`.
    pub enforcement: String,
    /// `Repository` or `Organization`.
    pub source_type: String,
    /// The rule types in it.
    pub rules: Vec<String>,
    /// The refs it covers (`~DEFAULT_BRANCH`, `refs/tags/v*`).
    pub includes: Vec<String>,
    /// Who may go around it. GitHub only says to someone who may edit the
    /// ruleset; `None` when it did not say.
    pub bypass: Option<Vec<Bypass>>,
}

fn ruleset(v: &Value) -> Ruleset {
    let strings = |path: &str| {
        items(v, path).iter().filter_map(|s| s.as_str().map(str::to_owned)).collect::<Vec<_>>()
    };
    Ruleset {
        id: num(v, "/id"),
        name: text(v, "/name"),
        target: text(v, "/target"),
        enforcement: text(v, "/enforcement"),
        source_type: text(v, "/source_type"),
        rules: items(v, "/rules").iter().map(|r| text(r, "/type")).collect(),
        includes: strings("/conditions/ref_name/include"),
        bypass: v.get("bypass_actors").and_then(Value::as_array).map(|all| {
            all.iter()
                .map(|b| Bypass {
                    actor_type: text(b, "/actor_type"),
                    actor_id: num(b, "/actor_id"),
                    mode: text(b, "/bypass_mode"),
                })
                .collect()
        }),
    }
}

/// Legacy branch protection, the part a merge and a posture check read.
// Each field is one setting of GitHub's protection, and each is on or off.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Protection {
    /// The checks required.
    pub required_checks: Vec<RequiredCheck>,
    /// The branch has to be up to date before a merge.
    pub strict_checks: bool,
    /// Admins are held to it too.
    pub enforce_admins: bool,
    /// Pull requests are required (the review block is present).
    pub pull_request: bool,
    /// Approvals needed.
    pub approvals: u64,
    /// Force pushes are allowed.
    pub allow_force_pushes: bool,
    /// The branch may be deleted.
    pub allow_deletions: bool,
    /// Commits have to be signed.
    pub required_signatures: bool,
    /// Merge commits are refused.
    pub linear_history: bool,
}

/// What GitHub Actions may do in a repository.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActionsPermissions {
    /// Actions is on.
    pub enabled: bool,
    /// `all`, `local_only` or `selected`.
    pub allowed_actions: String,
    /// Actions have to be pinned to a full commit. `None` when GitHub did
    /// not say.
    pub sha_pinning_required: Option<bool>,
}

/// What a workflow's own token may do by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkflowPermissions {
    /// `read` or `write`.
    pub default_permissions: String,
    /// Actions may approve pull requests.
    pub can_approve_reviews: bool,
}

impl Client {
    /// GETs a path that has to answer 200, keeping any other answer as an
    /// [`crate::gh::ApiError`].
    fn read(&self, path: &str) -> Result<Value> {
        let answer = self.once("GET", path, None)?;
        if answer.status == 200 {
            Ok(answer.body)
        } else {
            Err(self.refusal("GET", path, &answer).into())
        }
    }

    /// The rules in force on `branch`, from every active ruleset at every
    /// level. An unprotected branch answers with none.
    ///
    /// # Errors
    /// When the call fails (403 on a private repository of a free plan).
    pub fn branch_rules(&self, owner: &str, repo: &str, branch: &str) -> Result<BranchRules> {
        let path = format!(
            "{}/rules/branches/{}?per_page=100",
            repo_path(owner, repo)?,
            enc(branch, true)
        );
        let all = self
            .pages(&path, "")
            .wrap_err_with(|| format!("list the rules on {branch} of {owner}/{repo}"))?;
        Ok(branch_rules(&all))
    }

    /// The repository's rulesets, without their rules.
    ///
    /// # Errors
    /// When the call fails.
    pub fn rulesets(&self, owner: &str, repo: &str) -> Result<Vec<Ruleset>> {
        let path =
            format!("{}/rulesets?includes_parents=true&per_page=100", repo_path(owner, repo)?);
        let all = self
            .pages(&path, "")
            .wrap_err_with(|| format!("list the rulesets of {owner}/{repo}"))?;
        Ok(all.iter().map(ruleset).collect())
    }

    /// One ruleset with its rules, the refs it covers and who may bypass it.
    ///
    /// # Errors
    /// When the call fails.
    pub fn ruleset(&self, owner: &str, repo: &str, id: u64) -> Result<Ruleset> {
        let v = self
            .json(&format!("{}/rulesets/{id}", repo_path(owner, repo)?))
            .wrap_err_with(|| format!("get ruleset {id} of {owner}/{repo}"))?;
        Ok(ruleset(&v))
    }

    /// Legacy protection of `branch`.
    ///
    /// # Errors
    /// 404 with the message `Branch not protected` when it has none; 403 on
    /// a plan without the feature; otherwise when the call fails.
    pub fn branch_protection(&self, owner: &str, repo: &str, branch: &str) -> Result<Protection> {
        let path = format!("{}/branches/{}/protection", repo_path(owner, repo)?, enc(branch, true));
        let v = self
            .read(&path)
            .wrap_err_with(|| format!("get the protection of {branch} in {owner}/{repo}"))?;
        let checks = "/required_status_checks";
        let mut required: Vec<RequiredCheck> = items(&v, &format!("{checks}/checks"))
            .iter()
            .map(|c| RequiredCheck { context: text(c, "/context"), app_id: num(c, "/app_id") })
            .collect();
        for context in items(&v, &format!("{checks}/contexts")).iter().filter_map(Value::as_str) {
            if !required.iter().any(|c| c.context == context) {
                required.push(RequiredCheck { context: context.to_owned(), app_id: 0 });
            }
        }
        let reviews = "/required_pull_request_reviews";
        Ok(Protection {
            required_checks: required,
            strict_checks: flag(&v, &format!("{checks}/strict")),
            enforce_admins: flag(&v, "/enforce_admins/enabled"),
            pull_request: v.pointer(reviews).is_some_and(Value::is_object),
            approvals: num(&v, &format!("{reviews}/required_approving_review_count")),
            allow_force_pushes: flag(&v, "/allow_force_pushes/enabled"),
            allow_deletions: flag(&v, "/allow_deletions/enabled"),
            required_signatures: flag(&v, "/required_signatures/enabled"),
            linear_history: flag(&v, "/required_linear_history/enabled"),
        })
    }

    /// Whether people can report a vulnerability in private.
    ///
    /// # Errors
    /// When the call fails (404 on a private repository, which cannot have it).
    pub fn private_vulnerability_reporting(&self, owner: &str, repo: &str) -> Result<bool> {
        let path = format!("{}/private-vulnerability-reporting", repo_path(owner, repo)?);
        let v = self.read(&path).wrap_err("get private vulnerability reporting")?;
        Ok(flag(&v, "/enabled"))
    }

    /// The state of code scanning's default setup: `configured` or
    /// `not-configured`. It says nothing about a workflow that runs `CodeQL`.
    ///
    /// # Errors
    /// When the call fails (403 where code scanning is not on the plan).
    pub fn code_scanning_default_setup(&self, owner: &str, repo: &str) -> Result<String> {
        let path = format!("{}/code-scanning/default-setup", repo_path(owner, repo)?);
        let v = self.read(&path).wrap_err("get code scanning default setup")?;
        Ok(text(&v, "/state"))
    }

    /// Whether a published release can no longer be changed.
    ///
    /// # Errors
    /// When the call fails.
    pub fn immutable_releases(&self, owner: &str, repo: &str) -> Result<bool> {
        let path = format!("{}/immutable-releases", repo_path(owner, repo)?);
        let v = self.read(&path).wrap_err("get immutable releases")?;
        Ok(flag(&v, "/enabled"))
    }

    /// Whether Dependabot alerts are on. GitHub answers 204 for on and 404
    /// with its own words for off; a 404 that says anything else is an
    /// error, not "off".
    ///
    /// # Errors
    /// When the call fails or the answer is neither.
    pub fn vulnerability_alerts(&self, owner: &str, repo: &str) -> Result<bool> {
        let path = format!("{}/vulnerability-alerts", repo_path(owner, repo)?);
        let answer = self.once("GET", &path, None).wrap_err("get Dependabot alerts")?;
        match answer.status {
            204 => Ok(true),
            404 if answer.message().to_lowercase().contains("alerts are disabled") => Ok(false),
            _ => Err(self.refusal("GET", &path, &answer).into()),
        }
    }

    /// What Actions may do: whether it is on, which actions may run, and
    /// whether they have to be pinned.
    ///
    /// # Errors
    /// When the call fails.
    pub fn actions_permissions(&self, owner: &str, repo: &str) -> Result<ActionsPermissions> {
        let path = format!("{}/actions/permissions", repo_path(owner, repo)?);
        let v = self.read(&path).wrap_err("get Actions permissions")?;
        Ok(ActionsPermissions {
            enabled: flag(&v, "/enabled"),
            allowed_actions: text(&v, "/allowed_actions"),
            sha_pinning_required: v.get("sha_pinning_required").and_then(Value::as_bool),
        })
    }

    /// What a workflow's token may do by default.
    ///
    /// # Errors
    /// When the call fails.
    pub fn workflow_permissions(&self, owner: &str, repo: &str) -> Result<WorkflowPermissions> {
        let path = format!("{}/actions/permissions/workflow", repo_path(owner, repo)?);
        let v = self.read(&path).wrap_err("get workflow permissions")?;
        Ok(WorkflowPermissions {
            default_permissions: text(&v, "/default_workflow_permissions"),
            can_approve_reviews: flag(&v, "/can_approve_pull_request_reviews"),
        })
    }

    /// What is wrong with the CODEOWNERS file, one line each; none when it
    /// is sound.
    ///
    /// # Errors
    /// When the call fails.
    pub fn codeowners_errors(&self, owner: &str, repo: &str) -> Result<Vec<String>> {
        let path = format!("{}/codeowners/errors", repo_path(owner, repo)?);
        let v = self.read(&path).wrap_err("get CODEOWNERS errors")?;
        Ok(items(&v, "/errors")
            .iter()
            .map(|e| format!("{} line {}: {}", text(e, "/path"), num(e, "/line"), text(e, "/kind")))
            .collect())
    }

    /// The names in a directory of the default branch (`""` is the root),
    /// files and folders alike. A directory that is not there answers with
    /// none.
    ///
    /// # Errors
    /// When the call fails for another reason than a missing directory.
    pub fn dir_names(&self, owner: &str, repo: &str, dir: &str) -> Result<Vec<String>> {
        // No slash after `contents` for the root: a path that ends in one is
        // refused by some proxies as not canonical.
        let dir = dir.trim_matches('/');
        let at = if dir.is_empty() { String::new() } else { format!("/{}", enc(dir, true)) };
        let path = format!("{}/contents{at}", repo_path(owner, repo)?);
        let answer = self.once("GET", &path, None).wrap_err_with(|| format!("list {dir:?}"))?;
        match answer.status {
            200 => Ok(items(&answer.body, "").iter().map(|e| text(e, "/name")).collect()),
            404 => Ok(Vec::new()),
            _ => Err(self.refusal("GET", &path, &answer).into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn rules_from_two_rulesets_add_up_to_the_stricter() {
        let all = json!([
            {"type": "deletion", "ruleset_id": 1},
            {"type": "pull_request", "ruleset_id": 1, "parameters": {
                "required_approving_review_count": 0,
                "dismiss_stale_reviews_on_push": true,
                "allowed_merge_methods": ["squash", "merge"]}},
            {"type": "pull_request", "ruleset_id": 2, "parameters": {
                "required_approving_review_count": 2,
                "required_review_thread_resolution": true,
                "allowed_merge_methods": ["squash"]}},
            {"type": "required_status_checks", "ruleset_id": 2, "parameters": {
                "strict_required_status_checks_policy": true,
                "required_status_checks": [
                    {"context": "Test", "integration_id": 15368},
                    {"context": "Test", "integration_id": 15368},
                    {"context": "legacy"}]}},
        ]);
        let rules = branch_rules(all.as_array().unwrap());
        assert_eq!(rules.kinds, ["deletion", "pull_request", "required_status_checks"]);
        assert_eq!(rules.ruleset_ids, [1, 2]);
        let pr = rules.pull_request.unwrap();
        assert_eq!((pr.approvals, pr.dismiss_stale, pr.thread_resolution), (2, true, true));
        assert_eq!(pr.merge_methods, ["squash"]);
        assert!(rules.strict_checks);
        assert_eq!(
            rules.required_checks,
            [
                RequiredCheck { context: "Test".into(), app_id: 15368 },
                RequiredCheck { context: "legacy".into(), app_id: 0 }
            ]
        );
    }

    #[test]
    fn a_ruleset_that_hides_its_bypass_list_is_not_one_without_bypass() {
        let hidden = ruleset(&json!({"id": 1, "name": "main", "rules": [{"type": "deletion"}]}));
        assert_eq!(hidden.bypass, None);
        let shown = ruleset(&json!({"id": 1, "bypass_actors": [
            {"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"}]}));
        assert_eq!(shown.bypass.unwrap().first().unwrap().mode, "always");
    }
}
