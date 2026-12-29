//! One pull request under review: what GitHub says of it, and the review
//! being written. The pull request's page and its diff pages share one of
//! these. The review is kept in a file as it is written and is sent by
//! nothing in here: `stockpot skim pr ... --review` reads the same file.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use shuck_core::model::ReviewThread;
use skim::{
    load::{Failure, PullDetail},
    pending::Pending,
};

use super::common::short;
use crate::ui::kit::text::plain;

/// A review, as the pages of one pull request hold it.
pub(super) type SharedReview = Rc<RefCell<Review>>;

/// The pull request and the review of it that is not sent yet.
#[derive(Debug, Default)]
pub(super) struct Review {
    /// The repository's owner.
    pub owner: String,
    /// The repository's name.
    pub repo: String,
    /// The pull request's number.
    pub number: u64,
    /// What GitHub says of it, once that was read.
    pub detail: Option<PullDetail>,
    /// Why its failed checks failed, as far as that was read.
    pub failures: Vec<Failure>,
    /// Why the failures could not be read, when they could not.
    pub failures_note: String,
    /// The review being written.
    pub pending: Pending,
    /// Why the kept review cannot be used, when its file does not parse.
    pub broken: Option<String>,
    /// The commit the comments were written at, when the head is another now.
    pub moved: Option<String>,
    /// Where the review is kept.
    dir: Option<PathBuf>,
    /// Goes up with every change, so that a page knows to lay itself out again.
    pub version: u64,
}

impl Review {
    /// The review of `owner/repo#number`, with what is kept of it under `dir`.
    pub(super) fn open(dir: Option<PathBuf>, owner: &str, repo: &str, number: u64) -> Self {
        let mut review = Self {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            number,
            pending: Pending::new(owner, repo, number, ""),
            dir,
            ..Self::default()
        };
        review.reload();
        review
    }

    /// The review behind a handle its pages can share.
    pub(super) fn shared(self) -> SharedReview {
        Rc::new(RefCell::new(self))
    }

    /// `owner/repo#12`.
    pub(super) fn name(&self) -> String {
        format!("{}/{}#{}", self.owner, self.repo, self.number)
    }

    /// Whether there is a place to keep the review, which sending it needs:
    /// the command that sends it reads the comments from there.
    pub(super) const fn kept(&self) -> bool {
        self.dir.is_some()
    }

    /// Reads the kept review again: after a command that may have sent it.
    pub(super) fn reload(&mut self) {
        let fresh = || Pending::new(&self.owner, &self.repo, self.number, "");
        let kept = match &self.dir {
            Some(dir) => Pending::load(dir, &self.owner, &self.repo, self.number),
            None => return,
        };
        match kept {
            Ok(kept) => {
                self.pending = kept.unwrap_or_else(fresh);
                self.broken = None;
            }
            Err(e) => {
                self.pending = fresh();
                self.broken = Some(plain(&format!("{e:#}")));
            }
        }
        self.settle();
        self.version = self.version.saturating_add(1);
    }

    /// Writes the review down. The reason, when it could not be.
    pub(super) fn keep(&mut self) -> Result<(), String> {
        self.version = self.version.saturating_add(1);
        if let Some(why) = &self.broken {
            return Err(why.clone());
        }
        match &self.dir {
            Some(dir) => self.pending.save(dir).map_err(|e| plain(&format!("{e:#}"))),
            None => Ok(()),
        }
    }

    /// Takes in what was read of the pull request.
    pub(super) fn take(&mut self, detail: PullDetail, failures: Vec<Failure>, note: String) {
        self.detail = Some(detail);
        self.failures = failures;
        self.failures_note = note;
        self.settle();
        self.version = self.version.saturating_add(1);
    }

    /// Works out whether the comments were written at the head as it is
    /// now. A review with no comments on lines follows the head by itself:
    /// nothing in it is about one commit.
    fn settle(&mut self) {
        let Some(head) = self.detail.as_ref().map(|d| d.summary.head_sha.clone()) else { return };
        if self.pending.head_sha.is_empty() || self.pending.notes.is_empty() {
            self.pending.head_sha.clone_from(&head);
        }
        self.moved = (self.pending.head_sha != head).then(|| self.pending.head_sha.clone());
    }

    /// The question to ask when the pull request moved under the comments.
    pub(super) fn moved_question(&self) -> Option<(String, Vec<String>)> {
        let (was, detail) = (self.moved.as_ref()?, self.detail.as_ref()?);
        let all = self.pending.notes.len();
        let lost = self.pending.lost(&detail.files).len();
        Some((
            format!(
                "#{} moved: your {all} comment(s) were written at {}, its head is now {}",
                self.number,
                short(was),
                short(&detail.summary.head_sha)
            ),
            vec![
                format!(
                    "Keep them for the new commit ({} still on a line of the diff, {lost} not)",
                    all.saturating_sub(lost)
                ),
                "Drop them".to_owned(),
                "Decide later".to_owned(),
            ],
        ))
    }

    /// Says the comments are about the head as it is now.
    pub(super) fn follow_head(&mut self) -> Result<(), String> {
        if let Some(detail) = &self.detail {
            self.pending.head_sha.clone_from(&detail.summary.head_sha);
        }
        self.moved = None;
        self.keep()
    }

    /// Drops every comment on a line.
    pub(super) fn drop_notes(&mut self) -> Result<(), String> {
        self.pending.notes.clear();
        self.follow_head()
    }

    /// The review threads on `path` that others wrote, with their lines.
    pub(super) fn threads(&self, path: &str) -> Vec<&ReviewThread> {
        self.detail
            .iter()
            .flat_map(|detail| &detail.reviews)
            .flat_map(|review| &review.threads)
            .filter(|thread| thread.path == path)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tabs::repos::fixtures::detail;

    #[test]
    fn a_review_with_no_comments_follows_the_head_and_one_with_comments_asks() {
        let dir = tempfile::tempdir().unwrap();
        let mut review = Review::open(Some(dir.path().to_owned()), "o", "r", 12);
        assert!(review.pending.is_empty() && review.kept());
        review.take(detail(), Vec::new(), String::new());
        let first = review.detail.as_ref().unwrap().summary.head_sha.clone();
        assert_eq!(review.pending.head_sha, first);
        assert_eq!(review.moved, None);
        review.pending.put("src/main.rs", 2, "RIGHT", "why?");
        review.pending.put("src/gone.rs", 1, "RIGHT", "and this");
        review.keep().unwrap();
        assert_eq!(review.pending.lost(&detail().files).len(), 1);

        // The same review, opened again after a push to the pull request.
        let mut again = Review::open(Some(dir.path().to_owned()), "o", "r", 12);
        assert_eq!(again.pending.notes.len(), 2);
        let mut moved = detail();
        moved.summary.head_sha = "b".repeat(40);
        again.take(moved, Vec::new(), String::new());
        assert_eq!(again.moved.as_deref(), Some(first.as_str()));
        let (title, choices) = again.moved_question().unwrap();
        assert!(title.contains("written at aaaaaaa") && title.contains("now bbbbbbb"), "{title}");
        assert!(choices[0].contains("1 still on a line of the diff, 1 not"), "{choices:?}");
        again.follow_head().unwrap();
        assert_eq!(again.moved, None);
        let kept = Pending::load(dir.path(), "o", "r", 12).unwrap().unwrap();
        assert_eq!(kept.head_sha, "b".repeat(40));
        again.drop_notes().unwrap();
        assert_eq!(Pending::load(dir.path(), "o", "r", 12).unwrap(), None, "nothing left to keep");
    }

    #[test]
    fn a_kept_review_that_does_not_parse_is_said_and_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = Pending::path(dir.path(), "o", "r", 12).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        let mut review = Review::open(Some(dir.path().to_owned()), "o", "r", 12);
        assert!(review.broken.is_some());
        review.pending.put("a.rs", 1, "RIGHT", "x");
        assert!(review.keep().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn threads_are_found_by_the_file_they_are_on() {
        let mut review = Review::open(None, "o", "r", 12);
        assert!(!review.kept());
        review.take(detail(), Vec::new(), String::new());
        assert_eq!(review.threads("src/main.rs").len(), 1);
        assert_eq!(review.threads("README.md"), Vec::<&ReviewThread>::new());
        assert_eq!(review.name(), "o/r#12");
    }
}
