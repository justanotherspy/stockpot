//! Repositories: the ones an owner has, and one repository's own settings
//! (how it merges, what its security features are set to).

use color_eyre::eyre::{Result, WrapErr as _, bail};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gh::{Client, enc, flag, items, num, text, time};

/// Whether `name` can be an owner or a repository name. It goes into a
/// request path, so a slash, a dot-dot or anything else that could point the
/// request somewhere else is refused before a request is made.
#[must_use]
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !matches!(name, "." | "..")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// `/repos/{owner}/{repo}`, once both names are known to be names.
///
/// # Errors
/// When either is not a name GitHub could have given out.
pub fn repo_path(owner: &str, repo: &str) -> Result<String> {
    if !valid_name(owner) || !valid_name(repo) {
        bail!("{owner:?}/{repo:?} is not a repository name");
    }
    Ok(format!("/repos/{owner}/{repo}"))
}

/// How a repository lets pull requests merge.
// Each field is one setting GitHub answers with, and each is on or off.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MergeSettings {
    /// Squash merges are allowed.
    pub squash: bool,
    /// Merge commits are allowed.
    pub merge_commit: bool,
    /// Rebase merges are allowed.
    pub rebase: bool,
    /// Auto-merge can be turned on for a pull request.
    pub auto_merge: bool,
    /// The head branch is deleted after a merge.
    pub delete_branch_on_merge: bool,
    /// The "update branch" button is offered.
    pub update_branch: bool,
}

/// One switch of the `security_and_analysis` block.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Switch {
    /// GitHub says `enabled`.
    On,
    /// GitHub says `disabled`.
    Off,
    /// The key is missing or says something else: not known, and not "off".
    #[default]
    Unknown,
}

impl Switch {
    fn read(v: &Value, key: &str) -> Self {
        match text(v, &format!("/security_and_analysis/{key}/status")).as_str() {
            "enabled" => Self::On,
            "disabled" => Self::Off,
            _ => Self::Unknown,
        }
    }
}

/// The `security_and_analysis` block. GitHub shows it to admins only, and
/// not at all where the plan does not have the features.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecuritySettings {
    /// Secret scanning.
    pub secret_scanning: Switch,
    /// Push protection: a push that holds a secret is refused.
    pub push_protection: Switch,
    /// Generic (non-provider) secret patterns.
    pub non_provider_patterns: Switch,
    /// Dependabot's own security update pull requests.
    pub dependabot_security_updates: Switch,
}

/// One repository, as a listing or the repository itself describes it.
// The fields are GitHub's own, and each flag is a fact of its own.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoInfo {
    /// Who owns it.
    pub owner: String,
    /// Its name.
    pub name: String,
    /// `User` or `Organization`.
    pub owner_type: String,
    /// Not public.
    pub private: bool,
    /// A fork of another repository.
    pub fork: bool,
    /// Archived: read-only.
    pub archived: bool,
    /// Disabled by GitHub.
    pub disabled: bool,
    /// The default branch.
    pub default_branch: String,
    /// The last push.
    pub pushed_at: Option<Timestamp>,
    /// Whether the token may administer it. Settings can only be read and
    /// changed where this is true.
    pub admin: bool,
    /// Whether the token may push to it (and so merge).
    pub push: bool,
    /// Open issues and pull requests together, as GitHub counts them.
    pub open_issues: u64,
    /// How it merges. Only the repository itself says; a listing does not.
    pub merge: Option<MergeSettings>,
    /// Its security switches. `None` when GitHub did not show the block.
    pub security: Option<SecuritySettings>,
}

impl RepoInfo {
    /// `owner/name`.
    #[must_use]
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

fn repo_info(v: &Value) -> RepoInfo {
    let merge = v.get("allow_squash_merge").is_some_and(Value::is_boolean).then(|| MergeSettings {
        squash: flag(v, "/allow_squash_merge"),
        merge_commit: flag(v, "/allow_merge_commit"),
        rebase: flag(v, "/allow_rebase_merge"),
        auto_merge: flag(v, "/allow_auto_merge"),
        delete_branch_on_merge: flag(v, "/delete_branch_on_merge"),
        update_branch: flag(v, "/allow_update_branch"),
    });
    let security =
        v.get("security_and_analysis").is_some_and(Value::is_object).then(|| SecuritySettings {
            secret_scanning: Switch::read(v, "secret_scanning"),
            push_protection: Switch::read(v, "secret_scanning_push_protection"),
            non_provider_patterns: Switch::read(v, "secret_scanning_non_provider_patterns"),
            dependabot_security_updates: Switch::read(v, "dependabot_security_updates"),
        });
    RepoInfo {
        owner: text(v, "/owner/login"),
        name: text(v, "/name"),
        owner_type: text(v, "/owner/type"),
        private: flag(v, "/private"),
        fork: flag(v, "/fork"),
        archived: flag(v, "/archived"),
        disabled: flag(v, "/disabled"),
        default_branch: text(v, "/default_branch"),
        pushed_at: time(v, "/pushed_at"),
        admin: flag(v, "/permissions/admin"),
        push: flag(v, "/permissions/push"),
        open_issues: num(v, "/open_issues_count"),
        merge,
        security,
    }
}

impl Client {
    /// One repository with its merge and security settings.
    ///
    /// # Errors
    /// When the name is not one, or the call fails.
    pub fn repo(&self, owner: &str, repo: &str) -> Result<RepoInfo> {
        let v = self
            .json(&repo_path(owner, repo)?)
            .wrap_err_with(|| format!("get repository {owner}/{repo}"))?;
        Ok(repo_info(&v))
    }

    /// The repositories of `owner` that are not archived, forks included,
    /// most recently pushed first. The token's own listing is asked first
    /// (it knows every private repository the token can see); where that is
    /// refused or has none of this owner's, the search does it.
    ///
    /// # Errors
    /// When both ways fail.
    pub fn list_repos(&self, owner: &str) -> Result<Vec<RepoInfo>> {
        if !crate::repos::valid_name(owner) {
            bail!("{owner:?} is not an owner name");
        }
        let mine = self
            .pages("/user/repos?affiliation=owner,organization_member&per_page=100", "")
            .map(|all| {
                all.iter()
                    .map(repo_info)
                    .filter(|r| r.owner.eq_ignore_ascii_case(owner) && !r.archived)
                    .collect::<Vec<_>>()
            })
            .ok()
            .filter(|found| !found.is_empty());
        let mut found = if let Some(found) = mine {
            found
        } else {
            let q = enc(&format!("user:{owner} archived:false fork:true"), false);
            self.pages(&format!("/search/repositories?q={q}&per_page=100"), "/items")
                .wrap_err_with(|| format!("list the repositories of {owner}"))?
                .iter()
                .map(repo_info)
                .collect()
        };
        found.sort_by(|a, b| b.pushed_at.cmp(&a.pushed_at).then_with(|| a.name.cmp(&b.name)));
        Ok(found)
    }

    /// The open issues and pull requests a search finds, as raw items. A
    /// search is one call for a whole owner, where a listing is one a
    /// repository. `query` is in GitHub's search syntax.
    ///
    /// # Errors
    /// When the call fails.
    pub fn search_issues(&self, query: &str) -> Result<Vec<Found>> {
        let q = enc(query, false);
        let all = self
            .pages(&format!("/search/issues?q={q}&per_page=100"), "/items")
            .wrap_err("search issues and pull requests")?;
        Ok(all
            .iter()
            .map(|i| {
                let url = text(i, "/repository_url");
                let mut parts = url.rsplit('/');
                let (name, owner) = (parts.next().unwrap_or_default(), parts.next());
                Found {
                    owner: owner.unwrap_or_default().to_owned(),
                    repo: name.to_owned(),
                    number: num(i, "/number"),
                    title: text(i, "/title"),
                    author: text(i, "/user/login"),
                    labels: items(i, "/labels").iter().map(|l| text(l, "/name")).collect(),
                    draft: flag(i, "/draft"),
                    pull_request: i.get("pull_request").is_some_and(Value::is_object),
                    updated_at: time(i, "/updated_at"),
                }
            })
            .collect())
    }
}

/// One issue or pull request a search found. It has no head: a search does
/// not say what commit a pull request is at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Found {
    /// Repository owner.
    pub owner: String,
    /// Repository name.
    pub repo: String,
    /// Issue or pull request number.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// Who opened it.
    pub author: String,
    /// Its labels.
    pub labels: Vec<String>,
    /// A draft pull request.
    pub draft: bool,
    /// A pull request, not an issue.
    pub pull_request: bool,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
}
