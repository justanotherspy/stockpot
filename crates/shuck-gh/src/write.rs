//! Changes on GitHub. Every one is a [`Request`]: built by a small function
//! here that says exactly what would be sent, so a plan can show it, and sent
//! by [`Client::send`], which sends it once.
//!
//! Nothing in this module can be reached by reading. [`Client::send`] takes
//! a [`Permit`], and the only thing in the workspace that is one is the
//! token `skim` makes for a step of a plan it is applying, for that step's
//! request and no other.

use color_eyre::eyre::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    gh::{Answer, Client},
    repos::repo_path,
    settings::ActionsPermissions,
};

/// Leave to send one write. Implement it only for a value that is made when
/// a person has said yes to a plan.
pub trait Permit {
    /// Whether this is leave to send exactly `request`.
    fn covers(&self, request: &Request) -> bool;
}

/// The method of a write. There is no `GET`: a [`Request`] always changes
/// something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    /// `PUT`.
    Put,
    /// `POST`.
    Post,
    /// `PATCH`.
    Patch,
    /// `DELETE`.
    Delete,
}

impl Method {
    /// The method as HTTP spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Put => "PUT",
            Self::Post => "POST",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }
}

/// How a pull request is merged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MergeMethod {
    /// One commit with every change.
    #[default]
    Squash,
    /// A merge commit.
    Merge,
    /// The commits replayed on the base.
    Rebase,
}

impl MergeMethod {
    /// The method as the REST API spells it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Squash => "squash",
            Self::Merge => "merge",
            Self::Rebase => "rebase",
        }
    }
}

/// A security feature that is turned on with a bare `PUT` and off with a
/// bare `DELETE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    /// Dependabot alerts.
    VulnerabilityAlerts,
    /// Dependabot's own security update pull requests.
    AutomatedSecurityFixes,
    /// Private vulnerability reporting.
    PrivateVulnerabilityReporting,
    /// Immutable releases.
    ImmutableReleases,
}

impl Feature {
    const fn path(self) -> &'static str {
        match self {
            Self::VulnerabilityAlerts => "vulnerability-alerts",
            Self::AutomatedSecurityFixes => "automated-security-fixes",
            Self::PrivateVulnerabilityReporting => "private-vulnerability-reporting",
            Self::ImmutableReleases => "immutable-releases",
        }
    }
}

/// One comment of a review, on a line of the diff.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewNote {
    /// The file.
    pub path: String,
    /// The line: in the new file for `RIGHT`, in the old one for `LEFT`.
    pub line: u64,
    /// `RIGHT` (an added or unchanged line) or `LEFT` (a removed line).
    /// Empty means `RIGHT`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub side: String,
    /// The first line of a comment on several lines; 0 for one line.
    #[serde(skip_serializing_if = "is_zero")]
    pub start_line: u64,
    /// The text.
    pub body: String,
}

// serde's `skip_serializing_if` hands the field over by reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// A review to submit in one request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewDraft {
    /// `COMMENT`, `APPROVE` or `REQUEST_CHANGES`.
    pub event: String,
    /// The review's own text.
    pub body: String,
    /// The comments on lines.
    pub comments: Vec<ReviewNote>,
}

/// One write, spelled out: what a plan shows and what is sent are this same
/// value. It never holds a token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The method.
    pub method: Method,
    /// The path on the API, from the leading slash.
    pub path: String,
    /// The JSON body, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

impl Request {
    /// `PUT /repos/o/r/pulls/12/merge`, as a plan prints it.
    #[must_use]
    pub fn line(&self) -> String {
        format!("{} {}", self.method.as_str(), self.path)
    }

    /// Merge a pull request, only if its head is still `head_sha`: GitHub
    /// answers 409 when the branch moved.
    ///
    /// # Errors
    /// When the repository name is not one.
    pub fn merge(
        owner: &str,
        repo: &str,
        number: u64,
        head_sha: &str,
        method: MergeMethod,
    ) -> Result<Self> {
        let Some(sha) = commit(head_sha) else {
            bail!("a merge needs the commit it was planned for, and {head_sha:?} is not one")
        };
        Ok(Self {
            method: Method::Put,
            path: format!("{}/pulls/{number}/merge", repo_path(owner, repo)?),
            body: Some(json!({"sha": sha, "merge_method": method.as_str()})),
        })
    }

    /// Approve a pull request at `head_sha`.
    ///
    /// # Errors
    /// When the repository name or the commit is not one.
    pub fn approve(owner: &str, repo: &str, number: u64, head_sha: &str) -> Result<Self> {
        let draft = ReviewDraft { event: "APPROVE".to_owned(), ..ReviewDraft::default() };
        Self::review(owner, repo, number, head_sha, &draft)
    }

    /// Submit a review, its comments on lines included, in one request.
    ///
    /// # Errors
    /// When the repository name, the commit or the review's event is not
    /// one, or a comment names no file, no line or says nothing.
    pub fn review(
        owner: &str,
        repo: &str,
        number: u64,
        head_sha: &str,
        draft: &ReviewDraft,
    ) -> Result<Self> {
        let Some(sha) = commit(head_sha) else {
            bail!("a review needs the commit it is about, and {head_sha:?} is not one")
        };
        if !matches!(draft.event.as_str(), "COMMENT" | "APPROVE" | "REQUEST_CHANGES") {
            bail!("a review is COMMENT, APPROVE or REQUEST_CHANGES, not {:?}", draft.event);
        }
        let mut body = Map::new();
        body.insert("commit_id".to_owned(), json!(sha));
        body.insert("event".to_owned(), json!(draft.event));
        if !draft.body.is_empty() {
            body.insert("body".to_owned(), json!(draft.body));
        }
        if !draft.comments.is_empty() {
            let mut notes = Vec::new();
            for note in &draft.comments {
                if note.path.is_empty() || note.line == 0 || note.body.trim().is_empty() {
                    bail!("a review comment needs a file, a line and some words");
                }
                let side = if note.side == "LEFT" { "LEFT" } else { "RIGHT" };
                let mut one = Map::new();
                one.insert("path".to_owned(), json!(note.path));
                one.insert("line".to_owned(), json!(note.line));
                one.insert("side".to_owned(), json!(side));
                one.insert("body".to_owned(), json!(note.body));
                if note.start_line != 0 && note.start_line < note.line {
                    one.insert("start_line".to_owned(), json!(note.start_line));
                    one.insert("start_side".to_owned(), json!(side));
                }
                notes.push(Value::Object(one));
            }
            body.insert("comments".to_owned(), Value::Array(notes));
        }
        Ok(Self {
            method: Method::Post,
            path: format!("{}/pulls/{number}/reviews", repo_path(owner, repo)?),
            body: Some(Value::Object(body)),
        })
    }

    /// Comment on a pull request's (or an issue's) conversation.
    ///
    /// # Errors
    /// When the repository name is not one, or there is nothing to say.
    pub fn comment(owner: &str, repo: &str, number: u64, text: &str) -> Result<Self> {
        if text.trim().is_empty() {
            bail!("a comment needs some words");
        }
        Ok(Self {
            method: Method::Post,
            path: format!("{}/issues/{number}/comments", repo_path(owner, repo)?),
            body: Some(json!({"body": text})),
        })
    }

    /// Merge the base branch into a pull request's branch, only if its head
    /// is still `head_sha`.
    ///
    /// # Errors
    /// When the repository name or the commit is not one.
    pub fn update_branch(owner: &str, repo: &str, number: u64, head_sha: &str) -> Result<Self> {
        let Some(sha) = commit(head_sha) else {
            bail!("an update needs the commit it was planned for, and {head_sha:?} is not one")
        };
        Ok(Self {
            method: Method::Put,
            path: format!("{}/pulls/{number}/update-branch", repo_path(owner, repo)?),
            body: Some(json!({"expected_head_sha": sha})),
        })
    }

    /// Add labels to a pull request (or an issue).
    ///
    /// # Errors
    /// When the repository name is not one, or no label is named.
    pub fn add_labels(owner: &str, repo: &str, number: u64, labels: &[String]) -> Result<Self> {
        if labels.is_empty() || labels.iter().any(|l| l.trim().is_empty()) {
            bail!("a label needs a name");
        }
        Ok(Self {
            method: Method::Post,
            path: format!("{}/issues/{number}/labels", repo_path(owner, repo)?),
            body: Some(json!({"labels": labels})),
        })
    }

    /// Close a pull request without merging it.
    ///
    /// # Errors
    /// When the repository name is not one.
    pub fn close(owner: &str, repo: &str, number: u64) -> Result<Self> {
        Ok(Self {
            method: Method::Patch,
            path: format!("{}/pulls/{number}", repo_path(owner, repo)?),
            body: Some(json!({"state": "closed"})),
        })
    }

    /// Arm auto-merge: GitHub merges the pull request itself once every
    /// requirement is met, if its head is still `head_sha`. REST cannot do
    /// this, so it is the one write that goes to GraphQL. `node_id` is the
    /// pull request's ([`crate::pulls::Pull::node_id`]).
    ///
    /// # Errors
    /// When the id or the commit is not one.
    pub fn auto_merge(node_id: &str, head_sha: &str, method: MergeMethod) -> Result<Self> {
        let Some(sha) = commit(head_sha) else {
            bail!("auto-merge needs the commit it was planned for, and {head_sha:?} is not one")
        };
        if node_id.is_empty()
            || !node_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-=".contains(&b))
        {
            bail!("{node_id:?} is not a pull request's id");
        }
        Ok(Self {
            method: Method::Post,
            path: "/graphql".to_owned(),
            body: Some(json!({
                "query": AUTO_MERGE,
                "variables": {
                    "pr": node_id,
                    "method": method.as_str().to_uppercase(),
                    "sha": sha,
                },
            })),
        })
    }

    /// Change fields of the repository itself: how it merges, or a switch of
    /// its `security_and_analysis` block.
    ///
    /// # Errors
    /// When the repository name is not one, or `fields` is not an object
    /// with something in it.
    pub fn patch_repo(owner: &str, repo: &str, fields: &Value) -> Result<Self> {
        if fields.as_object().is_none_or(serde_json::Map::is_empty) {
            bail!("a change to a repository needs a field to change");
        }
        Ok(Self {
            method: Method::Patch,
            path: repo_path(owner, repo)?,
            body: Some(fields.clone()),
        })
    }

    /// Turn a security feature on or off.
    ///
    /// # Errors
    /// When the repository name is not one.
    pub fn feature(owner: &str, repo: &str, feature: Feature, on: bool) -> Result<Self> {
        Ok(Self {
            method: if on { Method::Put } else { Method::Delete },
            path: format!("{}/{}", repo_path(owner, repo)?, feature.path()),
            body: None,
        })
    }

    /// Require, or stop requiring, that actions are pinned to a commit.
    /// GitHub wants `enabled` in every such request, so `now` (what was just
    /// read) supplies it; which actions are allowed is not sent, and stays.
    ///
    /// # Errors
    /// When the repository name is not one.
    pub fn sha_pinning(
        owner: &str,
        repo: &str,
        now: &ActionsPermissions,
        required: bool,
    ) -> Result<Self> {
        Ok(Self {
            method: Method::Put,
            path: format!("{}/actions/permissions", repo_path(owner, repo)?),
            body: Some(json!({ "enabled": now.enabled, "sha_pinning_required": required })),
        })
    }

    /// Set what a workflow's token may do by default (`read` or `write`),
    /// whether Actions may approve pull requests, or both. Only what is
    /// given is sent and GitHub leaves the rest, so two changes planned
    /// from one reading never undo each other.
    ///
    /// # Errors
    /// When the repository name is not one, the default is neither `read`
    /// nor `write`, or nothing is given.
    pub fn workflow_permissions(
        owner: &str,
        repo: &str,
        default: Option<&str>,
        can_approve: Option<bool>,
    ) -> Result<Self> {
        let mut body = Map::new();
        if let Some(default) = default {
            if !matches!(default, "read" | "write") {
                bail!("a workflow token's default is read or write");
            }
            body.insert("default_workflow_permissions".to_owned(), json!(default));
        }
        if let Some(can_approve) = can_approve {
            body.insert("can_approve_pull_request_reviews".to_owned(), json!(can_approve));
        }
        if body.is_empty() {
            bail!("nothing to change in the workflow permissions");
        }
        Ok(Self {
            method: Method::Put,
            path: format!("{}/actions/permissions/workflow", repo_path(owner, repo)?),
            body: Some(Value::Object(body)),
        })
    }

    /// Why `answer` means this request did not happen; `None` when it did.
    /// GraphQL answers 200 to a mutation it refused, and says so in the body.
    #[must_use]
    pub fn refused(&self, answer: &Answer) -> Option<String> {
        if !answer.ok() {
            let said = answer.message();
            let said = if said.is_empty() { "no reason given".to_owned() } else { said };
            return Some(format!("GitHub answered {}: {said}", answer.status));
        }
        if self.path == "/graphql" {
            let first = answer.body.pointer("/errors/0/message").and_then(Value::as_str)?;
            return Some(format!("GitHub refused: {first}"));
        }
        None
    }
}

const AUTO_MERGE: &str = "mutation($pr:ID!,$method:PullRequestMergeMethod!,$sha:GitObjectID!){enablePullRequestAutoMerge(input:{pullRequestId:$pr,mergeMethod:$method,expectedHeadOid:$sha}){pullRequest{number autoMergeRequest{mergeMethod}}}}";

/// `sha` when it is a full commit id, and nothing else.
fn commit(sha: &str) -> Option<&str> {
    (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then_some(sha)
}

impl Client {
    /// Sends one write and answers with what GitHub said, at any status. It
    /// is sent once: never again after an error, and not on to a redirect.
    ///
    /// # Errors
    /// When `permit` is not leave for exactly this request (nothing is sent
    /// then), or when no answer came back. No answer does not mean nothing
    /// happened: look before sending anything again.
    pub fn send(&self, permit: &impl Permit, request: &Request) -> Result<Answer> {
        if !permit.covers(request) {
            bail!("{} was not in the plan that was applied: not sent", request.line());
        }
        self.once(request.method.as_str(), &request.path, request.body.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "235d9522c01597bcaa801f705f80c92de32ad3f8";

    #[test]
    fn a_merge_carries_the_commit_it_was_planned_for() {
        let r = Request::merge("o", "r", 12, SHA, MergeMethod::Squash).unwrap();
        assert_eq!(r.line(), "PUT /repos/o/r/pulls/12/merge");
        assert_eq!(r.body, Some(json!({"sha": SHA, "merge_method": "squash"})));
        // A short or empty commit would let GitHub merge whatever is there now.
        assert!(Request::merge("o", "r", 12, "235d952", MergeMethod::Squash).is_err());
        assert!(Request::merge("o", "r", 12, "", MergeMethod::Squash).is_err());
    }

    #[test]
    fn a_name_cannot_point_a_write_somewhere_else() {
        for (owner, repo) in
            [("o", "r/../../x"), ("..", "r"), ("o", ""), ("o/p", "r"), ("o", "r?x")]
        {
            assert!(Request::close(owner, repo, 1).is_err(), "{owner} {repo}");
            assert!(Request::feature(owner, repo, Feature::ImmutableReleases, true).is_err());
        }
    }

    #[test]
    fn a_review_is_one_request_with_its_comments() {
        let draft = ReviewDraft {
            event: "COMMENT".into(),
            body: "Two things.".into(),
            comments: vec![
                ReviewNote {
                    path: "a.rs".into(),
                    line: 9,
                    body: "why?".into(),
                    ..Default::default()
                },
                ReviewNote {
                    path: "a.rs".into(),
                    line: 14,
                    start_line: 12,
                    side: "LEFT".into(),
                    body: "keep".into(),
                },
            ],
        };
        let r = Request::review("o", "r", 3, SHA, &draft).unwrap();
        assert_eq!(r.line(), "POST /repos/o/r/pulls/3/reviews");
        let body = r.body.unwrap();
        assert_eq!(body["commit_id"], SHA);
        assert_eq!(
            body["comments"][0],
            json!({"path":"a.rs","line":9,"side":"RIGHT","body":"why?"})
        );
        assert_eq!(body["comments"][1]["start_side"], "LEFT");
        let empty = ReviewDraft {
            event: "COMMENT".into(),
            comments: vec![ReviewNote::default()],
            ..Default::default()
        };
        assert!(Request::review("o", "r", 3, SHA, &empty).is_err());
        assert!(Request::review("o", "r", 3, SHA, &ReviewDraft::default()).is_err());
    }

    #[test]
    fn a_feature_is_put_on_and_deleted_off() {
        let on = Request::feature("o", "r", Feature::VulnerabilityAlerts, true).unwrap();
        assert_eq!((on.line().as_str(), &on.body), ("PUT /repos/o/r/vulnerability-alerts", &None));
        let off = Request::feature("o", "r", Feature::AutomatedSecurityFixes, false).unwrap();
        assert_eq!(off.line(), "DELETE /repos/o/r/automated-security-fixes");
    }

    #[test]
    fn graphql_says_no_with_a_200() {
        let r = Request::auto_merge("PR_kwDOabc", SHA, MergeMethod::Squash).unwrap();
        let no = Answer {
            status: 200,
            body: json!({"errors": [{"message": "Pull request is in clean status"}]}),
        };
        assert_eq!(r.refused(&no).unwrap(), "GitHub refused: Pull request is in clean status");
        let yes = Answer { status: 200, body: json!({"data": {}}) };
        assert_eq!(r.refused(&yes), None);
        let gone = Answer { status: 409, body: json!({"message": "Head branch was modified"}) };
        assert_eq!(
            Request::close("o", "r", 1).unwrap().refused(&gone).unwrap(),
            "GitHub answered 409: Head branch was modified"
        );
        assert!(Request::auto_merge("x y", SHA, MergeMethod::Squash).is_err());
    }
}
