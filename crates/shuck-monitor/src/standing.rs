//! The last known standing of a checkout's pull request, for a status line.
//!
//! The daemon writes one small file per watched checkout after every round.
//! Reading it costs that file and the checkout's HEAD: no daemon round trip, no
//! network, no child process.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{
    git::{read_position, resolve_tree, work_tree_root},
    poll::PrState,
    store::{Paths, read_json, short_hash},
};

/// Where a checkout's pull request stood the last time the monitor looked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Standing {
    /// The repository's owner.
    pub owner: String,
    /// The repository's name.
    pub repo: String,
    /// The pull request's number.
    pub number: u64,
    /// The pull request's title.
    pub title: String,
    /// The commit the checks belong to.
    pub head_sha: String,
    /// `passing`, `failing`, `running` or `unknown`. A commit with no checks, or
    /// with a cancelled one and nothing red, is `unknown`: neither is a pass.
    pub verdict: String,
    /// The checks that are red on this commit, by name.
    pub failed: Vec<String>,
    /// How many checks are in flight.
    pub running: usize,
    /// Review events no reader of the feed has been handed yet.
    pub unread_reviews: usize,
    /// When the monitor last read the checks. Old means that it is not running,
    /// or that GitHub does not answer.
    pub checked_at: Option<Timestamp>,
    /// The checkout is at another commit than the checks belong to. Worked out
    /// when it is read.
    #[serde(skip)]
    pub moved_on: bool,
}

impl Standing {
    /// The standing a poll state amounts to.
    #[must_use]
    pub fn of(st: &PrState) -> Self {
        let verdict = if !st.failing.is_empty() || st.verdict == "failed" {
            "failing"
        } else if st.running > 0 || st.pending > 0 {
            "running"
        } else if st.green {
            "passing"
        } else {
            "unknown"
        };
        Self {
            owner: st.owner.clone(),
            repo: st.repo.clone(),
            number: st.number,
            title: st.title.clone(),
            head_sha: st.head_sha.clone(),
            verdict: verdict.to_owned(),
            failed: st.failing.clone(),
            running: st.running.saturating_add(st.pending),
            unread_reviews: st.unread_reviews.len(),
            checked_at: st.checked,
            moved_on: false,
        }
    }
}

/// The file's shape: the standing plus the checkout and branch it is for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub tree: String,
    pub branch: String,
    #[serde(flatten)]
    pub standing: Standing,
}

/// The state file for the checkout whose resolved root is `tree`.
pub(crate) fn file_for(paths: &Paths, tree: &str) -> PathBuf {
    paths.standings.join(format!("{}.json", short_hash(tree)))
}

/// The resolved root of the checkout a path sits in.
pub(crate) fn tree_of(dir: &Path) -> Option<String> {
    work_tree_root(dir).ok().flatten().map(|root| resolve_tree(&root.to_string_lossy()))
}

/// The last standing the monitor wrote for the checkout `dir` is in.
///
/// `None` when nothing watches the checkout, when its branch has no pull
/// request, or when the branch checked out now is not the one the state is for.
#[must_use]
pub fn last_known(dir: &Path) -> Option<Standing> {
    let base = shuck_gh::cache::base().ok()?;
    last_known_in(&base.join("monitor"), dir)
}

/// [`last_known`] against an explicit monitor state directory.
#[must_use]
pub fn last_known_in(state_dir: &Path, dir: &Path) -> Option<Standing> {
    let tree = tree_of(dir)?;
    let mut record: Record = read_json(&file_for(&Paths::new(state_dir), &tree)).ok()?;
    let (branch, head) = read_position(dir).ok()?;
    let seen = &record.standing.head_sha;
    record.standing.moved_on = !head.is_empty() && !seen.is_empty() && head != *seen;
    (record.tree == tree && branch == record.branch).then_some(record.standing)
}
