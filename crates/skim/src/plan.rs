//! A plan: the changes a command would make on GitHub, as a list of steps
//! that each say the exact request, the risk, and whether it can be
//! undone.
//!
//! Making a plan is pure: it is worked out from what `load` read and sends
//! nothing. `apply` is what runs one.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use shuck_gh::write::{MergeMethod, Request};

use crate::{
    load::PullDetail,
    model::{Kind, PullSummary, Readiness, Repo, Verdict},
    pending::{self, Pending},
};

/// What kind of change a step makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// Merge a pull request.
    Merge,
    /// Approve a pull request.
    Approve,
    /// Comment on a pull request.
    Comment,
    /// Submit a review of a pull request: a verdict, a summary and the
    /// comments on lines, in one request.
    Review,
    /// Change a setting of the repository.
    Fix,
}

/// What a pull request must still be when its step runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Must {
    /// Open, with the same head.
    Open,
    /// Open, with the same head, and ready to merge.
    Ready,
}

/// What a step was planned on. `apply` reads it again just before the
/// write and refuses the step when it is no longer so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ground {
    /// A pull request at one commit.
    Pull {
        /// Its number.
        number: u64,
        /// The head commit the plan was made for.
        head_sha: String,
        /// What it must still be.
        must: Must,
    },
    /// A posture check that read a certain value.
    Check {
        /// The check's id.
        id: String,
        /// What it read when the plan was made.
        read: String,
    },
}

/// One change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// The repository's owner.
    pub owner: String,
    /// The repository's name.
    pub repo: String,
    /// What kind of change it is.
    pub act: Act,
    /// What it does, in a line. Carries text from GitHub (a title), not
    /// yet made safe to print.
    pub title: String,
    /// What it was planned on, in words.
    pub detail: String,
    /// The one request it sends: method, path and body. Never a token.
    pub request: Request,
    /// What could go wrong.
    pub risk: String,
    /// Whether it can be undone.
    pub reversible: bool,
    /// How to undo it, or why it cannot be.
    pub undo: String,
    /// What `apply` checks again before sending.
    pub ground: Ground,
    /// The words after `stockpot` that apply this step and nothing else.
    pub command: Vec<String>,
}

/// Something that was asked for, or could have been, and is not planned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    /// What: `owner/repo#12`, or a check's id.
    pub subject: String,
    /// Why not. May carry text from GitHub.
    pub why: String,
}

/// What a command would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// What it is for, in a line.
    pub title: String,
    /// The changes, in the order they would be made.
    pub steps: Vec<Step>,
    /// What is not planned, and why.
    pub held: Vec<Held>,
    /// A fingerprint of the steps: their requests and what they were
    /// planned on. `--expect` takes it, so that what runs is what was shown.
    pub digest: String,
    /// The words after `stockpot` that run this plan.
    pub command: Vec<String>,
    /// Whether something held back was asked for by name, so that running
    /// the plan cannot do all that was asked.
    pub short: bool,
}

/// `value` as JSON with the keys of every object in order, so the same
/// request always reads, and hashes, the same.
#[must_use]
pub fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .filter_map(|key| {
                    map.get(key).map(|v| format!("{}:{}", Value::String(key.clone()), canonical(v)))
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => {
            format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(","))
        }
        other => other.to_string(),
    }
}

/// The first twelve hex digits of the SHA-256 of the steps' requests and
/// grounds.
fn digest(steps: &[Step]) -> String {
    let mut hash = Sha256::new();
    for step in steps {
        hash.update(canonical(&serde_json::json!([step.request, step.ground])).as_bytes());
        hash.update(b"\n");
    }
    hash.finalize().iter().take(6).fold(String::with_capacity(12), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

impl Plan {
    /// A plan of `steps`, run by `command` plus `--apply --expect <digest>`.
    #[must_use]
    pub fn new(
        title: &str,
        steps: Vec<Step>,
        held: Vec<Held>,
        command: &[String],
        short: bool,
    ) -> Self {
        let digest = digest(&steps);
        let mut command = command.to_vec();
        command.extend(["--apply".to_owned(), "--expect".to_owned(), digest.clone()]);
        Self { title: title.to_owned(), steps, held, digest, command, short }
    }
}

fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// The method to merge with: the one asked for when it is allowed, else
/// the first allowed one, else squash when what is allowed is not known.
///
/// # Errors
/// With the reason, when the method asked for is not allowed.
pub fn merge_method(asked: Option<MergeMethod>, allowed: &[String]) -> Result<MergeMethod, String> {
    let named = |name: &str| match name {
        "squash" => Some(MergeMethod::Squash),
        "rebase" => Some(MergeMethod::Rebase),
        "merge" => Some(MergeMethod::Merge),
        _ => None,
    };
    match asked {
        Some(method) if allowed.is_empty() || allowed.iter().any(|a| a == method.as_str()) => {
            Ok(method)
        }
        Some(method) => Err(format!(
            "A {} merge is not allowed here (allowed: {}).",
            method.as_str(),
            allowed.join(", ")
        )),
        None => Ok(allowed.iter().find_map(|a| named(a)).unwrap_or_default()),
    }
}

/// The step that merges `pull`, or why there is none. A merge is only
/// planned for a pull request that is ready now.
fn merge_step(
    owner: &str,
    repo: &str,
    pull: &PullSummary,
    allowed: &[String],
    asked: Option<MergeMethod>,
) -> Result<Step, String> {
    if !pull.readiness.is_ready() {
        return Err(format!("{}: {}", pull.readiness.state.as_str(), pull.readiness.why));
    }
    let method = merge_method(asked, allowed)?;
    let request = Request::merge(owner, repo, pull.number, &pull.head_sha, method)
        .map_err(|e| e.to_string())?;
    let name = format!("{owner}/{repo}#{}", pull.number);
    Ok(Step {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        act: Act::Merge,
        title: format!("merge {name} ({}): {}", method.as_str(), pull.title),
        detail: format!(
            "{} {} file(s), +{} -{}, head {}.",
            pull.readiness.why,
            pull.changed_files,
            pull.additions,
            pull.deletions,
            short_sha(&pull.head_sha)
        ),
        request,
        risk: format!(
            "It lands on {} at once, and whatever deploys from there follows.",
            pull.base_ref
        ),
        reversible: false,
        undo: "A merge cannot be taken back. Revert it with a new pull request.".to_owned(),
        ground: Ground::Pull {
            number: pull.number,
            head_sha: pull.head_sha.clone(),
            must: Must::Ready,
        },
        command: vec![
            "skim".to_owned(),
            "pr".to_owned(),
            name,
            format!("--merge={}", method.as_str()),
            "--head".to_owned(),
            pull.head_sha.clone(),
            "--apply".to_owned(),
        ],
    })
}

/// How `skim updates --merge-ready` chooses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MergeOptions {
    /// Plan major updates too.
    pub include_major: bool,
    /// The merge method to use; the repository's preferred one when unset.
    pub method: Option<MergeMethod>,
}

/// The plan that merges every update of `repos` that is ready. Majors are
/// held unless asked for; whatever is not ready is held with its reason.
/// `command` is what the person typed to get it, after `stockpot`.
#[must_use]
pub fn merge_ready(repos: &[Repo], options: MergeOptions, command: &[String]) -> Plan {
    let mut steps = Vec::new();
    let mut held = Vec::new();
    for repo in repos {
        for pull in &repo.updates {
            let subject = format!("{}#{}", repo.slug(), pull.number);
            let update = pull.update.as_ref();
            let major = update.is_some_and(|u| u.kind == Kind::Major || u.major);
            let other = update.is_none_or(|u| u.kind == Kind::Other);
            let step = if pull.readiness.state == Readiness::Ready
                && major
                && !options.include_major
            {
                Err("A major update is not merged unless asked for: add --include-major."
                    .to_owned())
            } else if pull.readiness.state == Readiness::Ready && other {
                Err(format!(
                    "skim cannot tell what kind of update it is. Look at it and merge it by number: stockpot skim pr {subject} --merge"
                ))
            } else {
                merge_step(&repo.owner, &repo.name, pull, &repo.merge_methods, options.method)
            };
            match step {
                Ok(step) => steps.push(step),
                Err(why) => held.push(Held { subject, why }),
            }
        }
    }
    Plan::new("merge the updates that are ready", steps, held, command, false)
}

/// What `skim pr` was asked to do to a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Acts {
    /// Approve it.
    pub approve: bool,
    /// Merge it: `Some(None)` leaves the method to the repository.
    pub merge: Option<Option<MergeMethod>>,
    /// Comment on it with this text.
    pub comment: Option<String>,
    /// Submit a review of it.
    pub review: Option<Reviewing>,
    /// Only if its head is still this commit (a full id, or its start).
    pub head: Option<String>,
}

/// A review to submit: what `skim pr --review` asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reviewing {
    /// What it says of the pull request as a whole.
    pub verdict: pending::Verdict,
    /// The review's own text.
    pub summary: String,
    /// The comments on lines that were kept for this pull request, with
    /// the commit they were written against.
    pub pending: Pending,
}

impl Acts {
    /// Whether anything was asked for.
    #[must_use]
    pub const fn any(&self) -> bool {
        self.approve || self.merge.is_some() || self.comment.is_some() || self.review.is_some()
    }
}

/// Why a review cannot be planned as it stands, or the step that submits
/// it. The comments go in the same request as the verdict, so one that
/// GitHub would refuse costs the whole review: such a review is held here.
// The refusals in order, then one `Step` literal: the halves would share every local.
#[allow(clippy::too_many_lines)]
fn review_step(detail: &PullDetail, asked: &Reviewing, alone: Vec<String>) -> Result<Step, String> {
    let pull = &detail.summary;
    let name = detail.name();
    let notes = &asked.pending.notes;
    let summary = asked.summary.trim();
    let written_at = asked.pending.head_sha.as_str();
    if !notes.is_empty() && !written_at.is_empty() && written_at != pull.head_sha {
        return Err(format!(
            "Your {} comment(s) were written at {} and its head is now {}. Open it in the screen (stockpot ui, Repos) to keep or drop them.",
            notes.len(),
            short_sha(written_at),
            short_sha(&pull.head_sha)
        ));
    }
    let lost = asked.pending.lost(&detail.files);
    if !lost.is_empty() {
        let lines: Vec<String> =
            lost.iter().map(|note| format!("{}:{}", note.path, note.line)).collect();
        return Err(format!(
            "{} comment(s) are on lines that are not in the diff ({}). Drop or move them first.",
            lost.len(),
            lines.join(", ")
        ));
    }
    match asked.verdict {
        pending::Verdict::RequestChanges if summary.is_empty() => {
            return Err(
                "A review that requests changes needs a summary: add --summary TEXT.".to_owned()
            );
        }
        pending::Verdict::Comment if summary.is_empty() && notes.is_empty() => {
            return Err(
                "A review that only comments needs a summary (--summary TEXT) or a comment on a line."
                    .to_owned(),
            );
        }
        // The same door as a bare approval: see below.
        pending::Verdict::Approve
            if pull.readiness.state == Readiness::Held && !pull.auto_merge.is_empty() =>
        {
            return Err(format!(
                "Auto-merge is armed ({}), so an approval could merge it, and it is held: {}",
                pull.auto_merge, pull.readiness.why
            ));
        }
        _ => {}
    }
    let draft = asked.pending.draft(asked.verdict, summary);
    let request = Request::review(&detail.owner, &detail.repo, pull.number, &pull.head_sha, &draft)
        .map_err(|e| e.to_string())?;
    let files: std::collections::BTreeSet<&str> =
        draft.comments.iter().map(|note| note.path.as_str()).collect();
    let on = match (draft.comments.len(), files.len()) {
        (0, _) => "No comments on lines.".to_owned(),
        (n, 1) => format!("{n} comment(s) on lines of 1 file."),
        (n, f) => format!("{n} comment(s) on lines of {f} files."),
    };
    Ok(Step {
        owner: detail.owner.clone(),
        repo: detail.repo.clone(),
        act: Act::Review,
        title: format!(
            "submit a review on {name}: {}, {}",
            asked.verdict.says(),
            match draft.comments.len() {
                1 => "1 comment".to_owned(),
                n => format!("{n} comments"),
            }
        ),
        detail: format!(
            "At {}. {on} {}",
            short_sha(&pull.head_sha),
            if summary.is_empty() {
                "No summary.".to_owned()
            } else {
                format!("A summary of {} character(s).", summary.chars().count())
            }
        ),
        request,
        risk: match asked.verdict {
            pending::Verdict::Approve if pull.auto_merge.is_empty() => {
                "Your approval may be the last thing a merge was waiting for.".to_owned()
            }
            pending::Verdict::Approve => format!(
                "Auto-merge is armed ({}): GitHub may merge it as soon as you approve.",
                pull.auto_merge
            ),
            pending::Verdict::RequestChanges => {
                "It blocks the merge until you approve or the review is dismissed.".to_owned()
            }
            pending::Verdict::Comment => {
                "Everyone who watches the pull request is told.".to_owned()
            }
        },
        reversible: true,
        undo: "Dismiss the review on GitHub, and edit or delete its comments there. That does not undo a merge it allowed."
            .to_owned(),
        ground: Ground::Pull {
            number: pull.number,
            head_sha: pull.head_sha.clone(),
            must: Must::Open,
        },
        command: alone,
    })
}

/// The plan for what was asked of one pull request: the comment first,
/// then the review or the approval, then the merge. `command` is what the
/// person typed.
// One block for each thing asked (comment, review, approval, merge), in the order they run.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn pull_actions(detail: &PullDetail, acts: &Acts, command: &[String]) -> Plan {
    let pull = &detail.summary;
    let (owner, repo) = (detail.owner.as_str(), detail.repo.as_str());
    let name = detail.name();
    let title = format!("{name}: {}", pull.title);
    let mut steps = Vec::new();
    let mut held = Vec::new();
    let hold_all = |why: String| {
        let held = vec![Held { subject: name.clone(), why }];
        Plan::new(&title, Vec::new(), held, command, true)
    };
    if let Some(head) =
        acts.head.as_deref().filter(|h| h.len() < 7 || !pull.head_sha.starts_with(*h))
    {
        return hold_all(format!(
            "Its head is now {}, not {head} as asked. Look at it again before changing it.",
            short_sha(&pull.head_sha)
        ));
    }
    if detail.merged || detail.state != "open" {
        return hold_all(
            if detail.merged { "It is already merged." } else { "It is closed." }.to_owned(),
        );
    }
    let open =
        Ground::Pull { number: pull.number, head_sha: pull.head_sha.clone(), must: Must::Open };
    let alone = |flags: &[&str]| {
        let mut words = vec!["skim".to_owned(), "pr".to_owned(), name.clone()];
        words.extend(flags.iter().map(|f| (*f).to_owned()));
        words.extend(["--head".to_owned(), pull.head_sha.clone(), "--apply".to_owned()]);
        words
    };
    if let Some(text) = &acts.comment {
        match Request::comment(owner, repo, pull.number, text) {
            Ok(request) => steps.push(Step {
                owner: owner.to_owned(),
                repo: repo.to_owned(),
                act: Act::Comment,
                title: format!("comment on {name}"),
                detail: format!("{} character(s), as you wrote them.", text.chars().count()),
                request,
                risk: "Everyone who watches the pull request is told.".to_owned(),
                reversible: true,
                undo: "Edit or delete the comment on GitHub.".to_owned(),
                ground: open.clone(),
                command: alone(&["--comment", text]),
            }),
            Err(e) => held.push(Held { subject: format!("comment on {name}"), why: e.to_string() }),
        }
    }
    if let Some(asked) = &acts.review {
        let mut flags = vec!["--review", asked.verdict.word()];
        if !asked.summary.trim().is_empty() {
            flags.extend(["--summary", asked.summary.trim()]);
        }
        match review_step(detail, asked, alone(&flags)) {
            Ok(step) => steps.push(step),
            Err(why) => held.push(Held { subject: format!("review {name}"), why }),
        }
    }
    // An approval can be the last thing an armed auto-merge waits for, so
    // approving what is held would merge it by another door.
    let armed_and_held = pull.readiness.state == Readiness::Held && !pull.auto_merge.is_empty();
    if acts.approve && armed_and_held {
        held.push(Held {
            subject: format!("approve {name}"),
            why: format!(
                "Auto-merge is armed ({}), so an approval could merge it, and it is held: {}",
                pull.auto_merge, pull.readiness.why
            ),
        });
    } else if acts.approve {
        match Request::approve(owner, repo, pull.number, &pull.head_sha) {
            Ok(request) => steps.push(Step {
                owner: owner.to_owned(),
                repo: repo.to_owned(),
                act: Act::Approve,
                title: format!("approve {name} at {}", short_sha(&pull.head_sha)),
                detail: format!(
                    "By {}, {} file(s), +{} -{}. It reads {}: {}",
                    pull.author,
                    pull.changed_files,
                    pull.additions,
                    pull.deletions,
                    pull.readiness.state.as_str(),
                    pull.readiness.why
                ),
                request,
                risk: if pull.auto_merge.is_empty() {
                    "Your approval may be the last thing a merge was waiting for.".to_owned()
                } else {
                    format!(
                        "Auto-merge is armed ({}): GitHub may merge it as soon as you approve.",
                        pull.auto_merge
                    )
                },
                reversible: true,
                undo: "Dismiss the review on GitHub. That does not undo a merge it allowed."
                    .to_owned(),
                ground: open,
                command: alone(&["--approve"]),
            }),
            Err(e) => held.push(Held { subject: format!("approve {name}"), why: e.to_string() }),
        }
    }
    let approves = acts.approve
        || acts.review.as_ref().is_some_and(|r| r.verdict == pending::Verdict::Approve);
    if let Some(asked) = acts.merge {
        match merge_step(owner, repo, pull, &detail.merge_methods, asked) {
            Ok(step) => steps.push(step),
            Err(why) if approves && pull.readiness.state == Readiness::Blocked => held.push(Held {
                subject: format!("merge {name}"),
                why: format!("{why} Apply the approval, then plan the merge again."),
            }),
            Err(why) => held.push(Held { subject: format!("merge {name}"), why }),
        }
    }
    let short = !held.is_empty();
    Plan::new(&title, steps, held, command, short)
}

/// The plan that fixes posture checks of `repo`: the ones named in `ids`,
/// or every one that has a fix when `ids` is empty. `command` is what the
/// person typed.
///
/// # Errors
/// With the reason, when an id names no check.
pub fn fixes(repo: &Repo, ids: &[String], command: &[String]) -> Result<Plan, String> {
    if let Some(unknown) = ids.iter().find(|id| !repo.posture.iter().any(|c| &c.id == *id)) {
        let known: Vec<&str> = repo.posture.iter().map(|c| c.id.as_str()).collect();
        return Err(format!(
            "There is no check named {unknown:?}. The checks are: {}.",
            known.join(", ")
        ));
    }
    let slug = repo.slug();
    let mut steps = Vec::new();
    let mut held = Vec::new();
    for check in &repo.posture {
        let named = ids.iter().any(|id| id == &check.id);
        match &check.fix {
            Some(fix) if named || ids.is_empty() => steps.push(Step {
                owner: repo.owner.clone(),
                repo: repo.name.clone(),
                act: Act::Fix,
                title: format!("{} on {slug}", fix.title),
                detail: format!("{} ({}) now reads: {}.", check.id, check.verdict.as_str(), check.read),
                request: fix.request.clone(),
                risk: fix.risk.clone(),
                reversible: fix.reversible,
                undo: fix.undo.clone(),
                ground: Ground::Check { id: check.id.clone(), read: check.read.clone() },
                command: vec![
                    "skim".to_owned(),
                    "secure".to_owned(),
                    slug.clone(),
                    "--fix".to_owned(),
                    check.id.clone(),
                    "--apply".to_owned(),
                ],
            }),
            None if named => held.push(Held {
                subject: check.id.clone(),
                why: match check.verdict {
                    Verdict::Pass => "It already passes.".to_owned(),
                    Verdict::NotApplicable => format!("It does not apply here: {}.", check.read),
                    Verdict::Unknown => {
                        format!("Its value could not be read, so nothing is planned: {}.", check.read)
                    }
                    Verdict::Warn | Verdict::Fail if !repo.admin => {
                        "The token may not administer this repository.".to_owned()
                    }
                    Verdict::Warn | Verdict::Fail => {
                        "No single request puts it right: it is changed by hand, in a ruleset or a file.".to_owned()
                    }
                },
            }),
            _ => {}
        }
    }
    let short = !held.is_empty();
    Ok(Plan::new(&format!("fix the posture of {slug}"), steps, held, command, short))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Check, Fix, Ready, Update};

    fn sha(c: char) -> String {
        c.to_string().repeat(40)
    }

    fn update(number: u64, kind: Kind, state: Readiness) -> PullSummary {
        PullSummary {
            number,
            title: format!("update {number}"),
            head_sha: sha('a'),
            base_ref: "main".into(),
            changed_files: 1,
            readiness: Ready {
                state,
                why: format!("because {}", state.as_str()),
                ..Ready::default()
            },
            update: Some(Update { kind, major: kind == Kind::Major, change: String::new() }),
            ..PullSummary::default()
        }
    }

    fn repo(updates: Vec<PullSummary>) -> Repo {
        Repo {
            owner: "o".into(),
            name: "r".into(),
            admin: true,
            merge_methods: vec!["squash".into()],
            updates,
            ..Repo::default()
        }
    }

    fn typed() -> Vec<String> {
        ["skim", "updates", "o/r", "--merge-ready"].iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn only_what_is_ready_is_planned_and_the_rest_says_why() {
        let r = repo(vec![
            update(1, Kind::Patch, Readiness::Ready),
            update(2, Kind::Major, Readiness::Ready),
            update(3, Kind::Security, Readiness::Held),
            update(4, Kind::Minor, Readiness::ChecksFailed),
            update(5, Kind::Other, Readiness::Ready),
            update(6, Kind::Lockfile, Readiness::ChecksPending),
            update(7, Kind::Digest, Readiness::Draft),
        ]);
        let plan = merge_ready(std::slice::from_ref(&r), MergeOptions::default(), &typed());
        assert_eq!(plan.steps.len(), 1);
        let step = &plan.steps[0];
        assert_eq!(step.request.line(), "PUT /repos/o/r/pulls/1/merge");
        // The merge carries the head it was planned for.
        let body = step.request.body.as_ref().unwrap();
        assert_eq!(
            (body["sha"].as_str(), body["merge_method"].as_str()),
            (Some(sha('a').as_str()), Some("squash"))
        );
        assert_eq!(step.ground, Ground::Pull { number: 1, head_sha: sha('a'), must: Must::Ready });
        assert!(!step.reversible);
        assert_eq!(
            step.command.join(" "),
            format!("skim pr o/r#1 --merge=squash --head {} --apply", sha('a'))
        );
        let why: Vec<_> = plan.held.iter().map(|h| (h.subject.as_str(), h.why.as_str())).collect();
        assert_eq!(
            why[0],
            ("o/r#2", "A major update is not merged unless asked for: add --include-major.")
        );
        assert_eq!(why[1], ("o/r#3", "held: because held"));
        assert_eq!(why[2], ("o/r#4", "checks_failed: because checks_failed"));
        assert!(why[3].1.starts_with("skim cannot tell what kind of update it is"));
        assert_eq!(why[4].1, "checks_pending: because checks_pending");
        assert_eq!(why[5].1, "draft: because draft");
        assert_eq!(
            plan.command.join(" "),
            format!("skim updates o/r --merge-ready --apply --expect {}", plan.digest)
        );
    }

    #[test]
    fn a_major_is_planned_only_when_asked_for() {
        let mut security = update(3, Kind::Security, Readiness::Ready);
        security.update.as_mut().unwrap().major = true;
        let r = repo(vec![update(2, Kind::Major, Readiness::Ready), security]);
        let plain = merge_ready(std::slice::from_ref(&r), MergeOptions::default(), &typed());
        // A security fix that crosses a major is a major too.
        assert_eq!((plain.steps.len(), plain.held.len()), (0, 2));
        let asked = MergeOptions { include_major: true, method: None };
        assert_eq!(merge_ready(&[r], asked, &typed()).steps.len(), 2);
    }

    #[test]
    fn the_digest_changes_when_what_would_be_sent_changes() {
        let plan = |head: char, state| {
            let mut u = update(1, Kind::Patch, state);
            u.head_sha = sha(head);
            merge_ready(&[repo(vec![u])], MergeOptions::default(), &typed()).digest
        };
        assert_eq!(plan('a', Readiness::Ready), plan('a', Readiness::Ready));
        assert_ne!(plan('a', Readiness::Ready), plan('b', Readiness::Ready));
        assert_ne!(plan('a', Readiness::Ready), plan('a', Readiness::Behind));
        assert_eq!(plan('a', Readiness::Ready).len(), 12);
    }

    #[test]
    fn the_same_request_reads_the_same_whatever_order_it_was_built_in() {
        let a: Value = serde_json::from_str(r#"{"b":[{"z":1,"a":"x\"y"}],"a":null}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"a":null,"b":[{"a":"x\"y","z":1}]}"#).unwrap();
        assert_eq!(canonical(&a), r#"{"a":null,"b":[{"a":"x\"y","z":1}]}"#);
        assert_eq!(canonical(&a), canonical(&b));
    }

    #[test]
    fn the_method_is_the_one_asked_for_only_where_it_is_allowed() {
        let squash = ["squash".to_owned()];
        assert_eq!(merge_method(None, &squash), Ok(MergeMethod::Squash));
        assert_eq!(
            merge_method(None, &["rebase".to_owned(), "merge".to_owned()]),
            Ok(MergeMethod::Rebase)
        );
        assert_eq!(merge_method(None, &[]), Ok(MergeMethod::Squash));
        assert_eq!(merge_method(Some(MergeMethod::Rebase), &[]), Ok(MergeMethod::Rebase));
        assert_eq!(
            merge_method(Some(MergeMethod::Rebase), &squash).unwrap_err(),
            "A rebase merge is not allowed here (allowed: squash)."
        );
        let r = repo(vec![update(1, Kind::Patch, Readiness::Ready)]);
        let options = MergeOptions { include_major: false, method: Some(MergeMethod::Merge) };
        let plan = merge_ready(&[r], options, &typed());
        assert!(plan.steps.is_empty() && plan.held[0].why.contains("not allowed here"));
    }

    fn detail(state: Readiness) -> PullDetail {
        PullDetail {
            owner: "o".into(),
            repo: "r".into(),
            summary: PullSummary { author: "dev".into(), ..update(12, Kind::Patch, state) },
            state: "open".into(),
            merge_methods: vec!["squash".into()],
            ..PullDetail::default()
        }
    }

    fn pr_typed() -> Vec<String> {
        ["skim", "pr", "o/r#12", "--approve", "--merge"].iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn what_was_asked_of_a_pull_request_is_planned_in_order() {
        let acts = Acts {
            approve: true,
            merge: Some(None),
            comment: Some("looks right".into()),
            ..Acts::default()
        };
        let plan = pull_actions(&detail(Readiness::Ready), &acts, &pr_typed());
        let lines: Vec<_> = plan.steps.iter().map(|s| s.request.line()).collect();
        assert_eq!(
            lines,
            [
                "POST /repos/o/r/issues/12/comments",
                "POST /repos/o/r/pulls/12/reviews",
                "PUT /repos/o/r/pulls/12/merge"
            ]
        );
        assert!(!plan.short && plan.held.is_empty());
        assert_eq!(
            plan.steps[1].ground,
            Ground::Pull { number: 12, head_sha: sha('a'), must: Must::Open }
        );
        assert_eq!(plan.steps[1].request.body.as_ref().unwrap()["commit_id"], sha('a'));
        assert!(plan.steps[0].reversible && plan.steps[1].reversible && !plan.steps[2].reversible);
        assert_eq!(
            plan.steps[0].command.join("|"),
            format!("skim|pr|o/r#12|--comment|looks right|--head|{}|--apply", sha('a'))
        );
    }

    /// A pull request whose diff is one file with an added, a removed and
    /// an unchanged line, and a review of it with a comment on each.
    fn reviewed(verdict: pending::Verdict, summary: &str) -> (PullDetail, Acts) {
        let mut d = detail(Readiness::Blocked);
        d.files = vec![crate::diff::FileDiff {
            path: "src/a.rs".into(),
            hunks: crate::diff::parse("@@ -1,2 +1,2 @@\n one\n-two\n+2"),
            ..crate::diff::FileDiff::default()
        }];
        let mut kept = Pending::new("o", "r", 12, &sha('a'));
        kept.put("src/a.rs", 2, "RIGHT", "why 2?");
        kept.put("src/a.rs", 2, "LEFT", "two was fine");
        let asked = Reviewing { verdict, summary: summary.to_owned(), pending: kept };
        (d, Acts { review: Some(asked), ..Acts::default() })
    }

    #[test]
    fn a_review_is_one_request_with_the_verdict_the_summary_and_every_comment() {
        let (d, acts) = reviewed(pending::Verdict::RequestChanges, "not yet");
        let plan = pull_actions(&d, &acts, &pr_typed());
        assert!(plan.held.is_empty() && !plan.short, "{:?}", plan.held);
        let [step] = plan.steps.as_slice() else { panic!("{:?}", plan.steps) };
        assert_eq!(step.act, Act::Review);
        assert_eq!(step.title, "submit a review on o/r#12: request changes, 2 comments");
        assert_eq!(step.request.line(), "POST /repos/o/r/pulls/12/reviews");
        let body = step.request.body.as_ref().unwrap();
        assert_eq!(body["event"], "REQUEST_CHANGES");
        assert_eq!(body["body"], "not yet");
        assert_eq!(body["commit_id"], sha('a'));
        let sent: Vec<_> = body["comments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["path"].as_str().unwrap(),
                    c["line"].as_u64().unwrap(),
                    c["side"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(sent, [("src/a.rs", 2, "RIGHT"), ("src/a.rs", 2, "LEFT")]);
        assert_eq!(step.ground, Ground::Pull { number: 12, head_sha: sha('a'), must: Must::Open });
        assert!(step.reversible);
        assert_eq!(
            step.command.join("|"),
            format!(
                "skim|pr|o/r#12|--review|request-changes|--summary|not yet|--head|{}|--apply",
                sha('a')
            )
        );
        // What would be sent is part of the digest: one more word in a
        // comment is another plan.
        let (d2, mut acts2) = reviewed(pending::Verdict::RequestChanges, "not yet");
        acts2.review.as_mut().unwrap().pending.put("src/a.rs", 2, "RIGHT", "why 2 here?");
        assert_ne!(pull_actions(&d2, &acts2, &pr_typed()).digest, plan.digest);
    }

    #[test]
    fn a_review_github_would_refuse_is_held_with_the_reason() {
        let why = |d: &PullDetail, acts: &Acts| {
            let plan = pull_actions(d, acts, &pr_typed());
            assert!(plan.steps.is_empty() && plan.short, "{:?}", plan.steps);
            assert_eq!(plan.held[0].subject, "review o/r#12");
            plan.held[0].why.clone()
        };
        // A comment on a line that is not in the diff.
        let (d, mut acts) = reviewed(pending::Verdict::Comment, "");
        acts.review.as_mut().unwrap().pending.put("src/a.rs", 90, "RIGHT", "where?");
        assert_eq!(
            why(&d, &acts),
            "1 comment(s) are on lines that are not in the diff (src/a.rs:90). Drop or move them first."
        );
        // Comments written against another head.
        let (d, mut acts) = reviewed(pending::Verdict::Comment, "");
        acts.review.as_mut().unwrap().pending.head_sha = sha('b');
        assert!(
            why(&d, &acts).starts_with(
                "Your 2 comment(s) were written at bbbbbbb and its head is now aaaaaaa."
            )
        );
        // Requesting changes with nothing said, and a comment that says nothing.
        let (d, acts) = reviewed(pending::Verdict::RequestChanges, "  ");
        assert!(why(&d, &acts).starts_with("A review that requests changes needs a summary"));
        let (d, mut acts) = reviewed(pending::Verdict::Comment, "");
        acts.review.as_mut().unwrap().pending.notes.clear();
        assert!(why(&d, &acts).starts_with("A review that only comments needs a summary"));
        // An approving review is an approval: the armed and held rule holds.
        let (mut d, acts) = reviewed(pending::Verdict::Approve, "");
        d.summary.readiness.state = Readiness::Held;
        d.summary.auto_merge = "squash".into();
        assert!(why(&d, &acts).starts_with("Auto-merge is armed (squash)"));
    }

    #[test]
    fn an_approving_review_with_no_comments_is_planned_and_a_merge_waits_for_it() {
        let (d, mut acts) = reviewed(pending::Verdict::Approve, "");
        acts.review.as_mut().unwrap().pending.notes.clear();
        acts.merge = Some(None);
        let plan = pull_actions(&d, &acts, &pr_typed());
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].title, "submit a review on o/r#12: approve, 0 comments");
        assert!(plan.steps[0].request.body.as_ref().unwrap().get("comments").is_none());
        assert!(plan.held[0].why.ends_with("Apply the approval, then plan the merge again."));
    }

    #[test]
    fn a_merge_is_never_planned_for_a_pull_request_that_is_not_ready() {
        for state in [
            Readiness::Held,
            Readiness::ChecksFailed,
            Readiness::ChecksPending,
            Readiness::Draft,
            Readiness::Unknown,
            Readiness::Behind,
            Readiness::Conflict,
            Readiness::Blocked,
        ] {
            let acts = Acts { merge: Some(None), ..Acts::default() };
            let plan = pull_actions(&detail(state), &acts, &pr_typed());
            assert!(plan.steps.is_empty(), "{state:?} was planned");
            assert!(plan.short);
            assert_eq!(plan.held[0].why, format!("{}: because {}", state.as_str(), state.as_str()));
        }
        // Blocked for want of the approval that is in the same plan: the
        // approval is planned, the merge waits, and it says what to do.
        let acts = Acts { approve: true, merge: Some(None), ..Acts::default() };
        let plan = pull_actions(&detail(Readiness::Blocked), &acts, &pr_typed());
        assert_eq!(plan.steps.len(), 1);
        assert!(plan.held[0].why.ends_with("Apply the approval, then plan the merge again."));
    }

    #[test]
    fn an_approval_that_could_merge_what_is_held_is_not_planned() {
        let acts = Acts { approve: true, ..Acts::default() };
        let mut held = detail(Readiness::Held);
        // Held, nothing armed: an approval merges nothing, so it is planned.
        assert_eq!(pull_actions(&held, &acts, &pr_typed()).steps.len(), 1);
        held.summary.auto_merge = "squash".into();
        let plan = pull_actions(&held, &acts, &pr_typed());
        assert!(plan.steps.is_empty() && plan.short);
        assert_eq!(
            plan.held[0].why,
            "Auto-merge is armed (squash), so an approval could merge it, and it is held: because held"
        );
        // Armed and not held: planned, and the risk says what may follow.
        let mut armed = detail(Readiness::Blocked);
        armed.summary.auto_merge = "squash".into();
        let plan = pull_actions(&armed, &acts, &pr_typed());
        assert!(plan.steps[0].risk.starts_with("Auto-merge is armed (squash)"));
    }

    #[test]
    fn a_moved_head_or_a_closed_pull_request_plans_nothing() {
        let acts = Acts { approve: true, head: Some(sha('b')), ..Acts::default() };
        let plan = pull_actions(&detail(Readiness::Ready), &acts, &pr_typed());
        assert!(plan.steps.is_empty() && plan.short);
        assert!(plan.held[0].why.starts_with("Its head is now aaaaaaa, not bbbb"));
        // The start of the head is enough, when it is long enough to mean it.
        let acts = Acts { approve: true, head: Some("aaaaaaa".into()), ..Acts::default() };
        assert_eq!(pull_actions(&detail(Readiness::Ready), &acts, &pr_typed()).steps.len(), 1);
        let acts = Acts { approve: true, head: Some("aa".into()), ..Acts::default() };
        let none = pull_actions(&detail(Readiness::Ready), &acts, &pr_typed());
        assert_eq!(none.steps, Vec::<Step>::new());
        let closed = PullDetail { state: "closed".into(), ..detail(Readiness::Unknown) };
        let acts = Acts { approve: true, ..Acts::default() };
        assert_eq!(pull_actions(&closed, &acts, &pr_typed()).held[0].why, "It is closed.");
    }

    fn check(id: &str, verdict: Verdict, fix: bool) -> Check {
        Check {
            id: id.into(),
            verdict,
            read: "disabled".into(),
            fix: fix.then(|| Fix {
                title: format!("turn on {id}"),
                request: Request::patch_repo("o", "r", &serde_json::json!({"x": id})).unwrap(),
                risk: "none".into(),
                reversible: true,
                undo: "turn it off".into(),
            }),
            ..Check::default()
        }
    }

    #[test]
    fn fixes_are_planned_for_what_can_be_fixed_and_the_rest_says_why() {
        let mut r = repo(vec![]);
        r.posture = vec![
            check("a", Verdict::Fail, true),
            check("b", Verdict::Warn, false),
            check("c", Verdict::Pass, false),
            check("d", Verdict::Unknown, false),
            check("e", Verdict::Warn, true),
        ];
        let typed: Vec<String> =
            ["skim", "secure", "o/r", "--fix"].iter().map(|s| (*s).to_owned()).collect();
        // No id: every check that has a fix, and nothing is "held".
        let all = fixes(&r, &[], &typed).unwrap();
        assert_eq!(all.steps.len(), 2);
        assert!(all.held.is_empty() && !all.short);
        assert_eq!(all.steps[0].title, "turn on a on o/r");
        assert_eq!(all.steps[0].ground, Ground::Check { id: "a".into(), read: "disabled".into() });
        assert_eq!(all.steps[0].command.join(" "), "skim secure o/r --fix a --apply");
        // By name: the ones without a fix say why.
        let ids: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| (*s).to_owned()).collect();
        let some = fixes(&r, &ids, &typed).unwrap();
        assert_eq!(some.steps.len(), 1);
        assert!(some.short);
        let why: Vec<_> = some.held.iter().map(|h| h.why.as_str()).collect();
        assert!(why[0].starts_with("No single request"));
        assert_eq!(why[1], "It already passes.");
        assert!(why[2].starts_with("Its value could not be read"));
        assert!(
            fixes(&r, &["nope".to_owned()], &typed)
                .unwrap_err()
                .contains("no check named \"nope\"")
        );
        r.admin = false;
        assert_eq!(
            fixes(&r, &["b".to_owned()], &typed).unwrap().held[0].why,
            "The token may not administer this repository."
        );
    }
}
