//! Pull requests as a reviewer needs them: who opened one and what it is
//! labelled, whether GitHub thinks it merges, the files it changes with
//! their patches, the checks on its head, and the talk on it.

use color_eyre::eyre::{Result, WrapErr as _};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    gh::{Client, enc, flag, items, num, text, time},
    repos::repo_path,
};

/// One pull request. A listing fills everything but the merge fields, which
/// only the pull request itself carries (see [`Client::pull`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pull {
    /// Its number.
    pub number: u64,
    /// GraphQL's id for it, which turning on auto-merge needs.
    pub node_id: String,
    /// Its title.
    pub title: String,
    /// Its description, as Markdown.
    pub body: String,
    /// `open` or `closed`.
    pub state: String,
    /// It was merged.
    pub merged: bool,
    /// A draft.
    pub draft: bool,
    /// Who opened it.
    pub author: String,
    /// `User` or `Bot`.
    pub author_type: String,
    /// Its labels.
    pub labels: Vec<String>,
    /// The branch it comes from.
    pub head_ref: String,
    /// The commit at the head of that branch.
    pub head_sha: String,
    /// The branch it would merge into.
    pub base_ref: String,
    /// The method auto-merge is armed with (`squash`, `merge`, `rebase`);
    /// empty when it is not armed.
    pub auto_merge: String,
    /// When it last changed.
    pub updated_at: Option<Timestamp>,
    /// Where it is on the web.
    pub html_url: String,
    /// Whether it merges cleanly. `None` while GitHub is still working it
    /// out, and in a listing.
    pub mergeable: Option<bool>,
    /// GitHub's verdict: `clean`, `unstable`, `blocked`, `behind`, `dirty`,
    /// `draft`, `has_hooks` or `unknown`. Empty in a listing.
    pub mergeable_state: String,
    /// Lines added. 0 in a listing.
    pub additions: u64,
    /// Lines removed. 0 in a listing.
    pub deletions: u64,
    /// Files changed. 0 in a listing.
    pub changed_files: u64,
    /// Comments on the conversation. 0 in a listing.
    pub comments: u64,
    /// Comments on the diff. 0 in a listing.
    pub review_comments: u64,
}

fn pull(v: &Value) -> Pull {
    Pull {
        number: num(v, "/number"),
        node_id: text(v, "/node_id"),
        title: text(v, "/title"),
        body: text(v, "/body"),
        state: text(v, "/state"),
        merged: flag(v, "/merged") || v.pointer("/merged_at").is_some_and(Value::is_string),
        draft: flag(v, "/draft"),
        author: text(v, "/user/login"),
        author_type: text(v, "/user/type"),
        labels: items(v, "/labels").iter().map(|l| text(l, "/name")).collect(),
        head_ref: text(v, "/head/ref"),
        head_sha: text(v, "/head/sha"),
        base_ref: text(v, "/base/ref"),
        auto_merge: text(v, "/auto_merge/merge_method"),
        updated_at: time(v, "/updated_at"),
        html_url: text(v, "/html_url"),
        mergeable: v.pointer("/mergeable").and_then(Value::as_bool),
        mergeable_state: text(v, "/mergeable_state"),
        additions: num(v, "/additions"),
        deletions: num(v, "/deletions"),
        changed_files: num(v, "/changed_files"),
        comments: num(v, "/comments"),
        review_comments: num(v, "/review_comments"),
    }
}

/// One file a pull request changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PullFile {
    /// Its path now.
    pub path: String,
    /// Its path before, when it was renamed.
    pub previous_path: String,
    /// `added`, `removed`, `modified`, `renamed`, `copied`, `changed` or
    /// `unchanged`.
    pub status: String,
    /// Lines added.
    pub additions: u64,
    /// Lines removed.
    pub deletions: u64,
    /// The unified diff of this file, without the file header. Empty for a
    /// binary file and for one too large for GitHub to show.
    pub patch: String,
}

/// One check run on a commit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheckRun {
    /// Its name, which a required check is matched on.
    pub name: String,
    /// `queued`, `in_progress`, `completed` and a few rarer ones.
    pub status: String,
    /// `success`, `failure`, `skipped`, ... once completed.
    pub conclusion: String,
    /// The app that made it (15368 is GitHub Actions).
    pub app_id: u64,
    /// That app's short name.
    pub app: String,
    /// Where its details are.
    pub url: String,
}

/// One old-style commit status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusContext {
    /// Its context, which a required check is matched on.
    pub context: String,
    /// `success`, `pending`, `failure` or `error`.
    pub state: String,
    /// What it says about itself.
    pub description: String,
}

/// Everything that reported on one commit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Checks {
    /// The commit.
    pub sha: String,
    /// The check runs, the latest of each.
    pub runs: Vec<CheckRun>,
    /// The commit statuses, the latest of each context.
    pub statuses: Vec<StatusContext>,
}

/// One comment on a pull request's conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueComment {
    /// Comment id.
    pub id: u64,
    /// Who wrote it.
    pub author: String,
    /// The text, as Markdown.
    pub body: String,
    /// When it was written.
    pub created_at: Option<Timestamp>,
}

impl Client {
    /// The open pull requests of a repository, newest first. The merge
    /// fields are not in a listing; [`Client::pull`] has them.
    ///
    /// # Errors
    /// When the call fails.
    pub fn open_pulls(&self, owner: &str, repo: &str) -> Result<Vec<Pull>> {
        let all = self
            .pages(&format!("{}/pulls?state=open&per_page=100", repo_path(owner, repo)?), "")
            .wrap_err_with(|| format!("list the open pull requests of {owner}/{repo}"))?;
        Ok(all.iter().map(pull).collect())
    }

    /// One pull request with its merge fields. `mergeable` is `None` for a
    /// moment after a push while GitHub works it out: ask again.
    ///
    /// # Errors
    /// When the call fails.
    pub fn pull(&self, owner: &str, repo: &str, number: u64) -> Result<Pull> {
        let v = self
            .json(&format!("{}/pulls/{number}", repo_path(owner, repo)?))
            .wrap_err_with(|| format!("get pull request {owner}/{repo}#{number}"))?;
        Ok(pull(&v))
    }

    /// The files a pull request changes, with their patches. GitHub lists at
    /// most 3000.
    ///
    /// # Errors
    /// When the call fails.
    pub fn pull_files(&self, owner: &str, repo: &str, number: u64) -> Result<Vec<PullFile>> {
        let all = self
            .pages(&format!("{}/pulls/{number}/files?per_page=100", repo_path(owner, repo)?), "")
            .wrap_err_with(|| format!("list the files of {owner}/{repo}#{number}"))?;
        Ok(all
            .iter()
            .map(|f| PullFile {
                path: text(f, "/filename"),
                previous_path: text(f, "/previous_filename"),
                status: text(f, "/status"),
                additions: num(f, "/additions"),
                deletions: num(f, "/deletions"),
                patch: text(f, "/patch"),
            })
            .collect())
    }

    /// The check runs and commit statuses of `git_ref` (a commit, a branch
    /// or a tag). A commit nothing reported on answers with two empty lists.
    ///
    /// # Errors
    /// When a call fails.
    pub fn checks(&self, owner: &str, repo: &str, git_ref: &str) -> Result<Checks> {
        let commit = format!("{}/commits/{}", repo_path(owner, repo)?, enc(git_ref, true));
        let runs = self
            .pages(&format!("{commit}/check-runs?per_page=100"), "/check_runs")
            .wrap_err_with(|| format!("list check runs for {git_ref}"))?;
        let first = self
            .json(&format!("{commit}/status?per_page=100"))
            .wrap_err_with(|| format!("get combined status for {git_ref}"))?;
        Ok(Checks {
            sha: text(&first, "/sha"),
            runs: runs
                .iter()
                .map(|r| CheckRun {
                    name: text(r, "/name"),
                    status: text(r, "/status"),
                    conclusion: text(r, "/conclusion"),
                    app_id: num(r, "/app/id"),
                    app: text(r, "/app/slug"),
                    url: text(r, "/html_url"),
                })
                .collect(),
            statuses: items(&first, "/statuses")
                .iter()
                .map(|s| StatusContext {
                    context: text(s, "/context"),
                    state: text(s, "/state"),
                    description: text(s, "/description"),
                })
                .collect(),
        })
    }

    /// The comments on a pull request's conversation, oldest first.
    ///
    /// # Errors
    /// When the call fails.
    pub fn issue_comments(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> Result<Vec<IssueComment>> {
        let all = self
            .pages(
                &format!("{}/issues/{number}/comments?per_page=100", repo_path(owner, repo)?),
                "",
            )
            .wrap_err_with(|| format!("list the comments on {owner}/{repo}#{number}"))?;
        Ok(all
            .iter()
            .map(|c| IssueComment {
                id: num(c, "/id"),
                author: text(c, "/user/login"),
                body: text(c, "/body"),
                created_at: time(c, "/created_at"),
            })
            .collect())
    }

    /// The open issues of a repository that `creator` opened, pull requests
    /// left out: where Renovate's dashboard is looked for.
    ///
    /// # Errors
    /// When the call fails.
    pub fn open_issues_by(
        &self,
        owner: &str,
        repo: &str,
        creator: &str,
    ) -> Result<Vec<(u64, String)>> {
        let path = format!(
            "{}/issues?state=open&creator={}&per_page=100",
            repo_path(owner, repo)?,
            enc(creator, false)
        );
        let all = self
            .pages(&path, "")
            .wrap_err_with(|| format!("list the open issues of {owner}/{repo} by {creator}"))?;
        Ok(all
            .iter()
            .filter(|i| !i.get("pull_request").is_some_and(Value::is_object))
            .map(|i| (num(i, "/number"), text(i, "/title")))
            .collect())
    }
}
