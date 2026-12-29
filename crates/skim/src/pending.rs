//! A review that is being written and has not been sent: the comments on
//! lines, the verdict and the summary.
//!
//! It is kept in a small file in the state directory, one for each pull
//! request, with the head commit the comments were written against, so
//! that it outlives the screen and a pull request that moved can be told
//! from one that did not.
//!
//! Nothing here talks to GitHub. `plan` turns a pending review into the
//! one request that submits it, and `apply` sends it.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use clap::ValueEnum;
use color_eyre::eyre::{Result, WrapErr as _, bail, eyre};
use serde::{Deserialize, Serialize};
use shuck_gh::{
    repos::valid_name,
    write::{ReviewDraft, ReviewNote},
};

use crate::{diff::FileDiff, keep};

/// What a review says of the pull request as a whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// Comments only: neither a yes nor a no
    #[default]
    Comment,
    /// Approve it
    Approve,
    /// Ask for changes before it merges
    RequestChanges,
}

impl Verdict {
    /// Every verdict, in the order a person is offered them.
    pub const ALL: [Self; 3] = [Self::Comment, Self::Approve, Self::RequestChanges];

    /// The word on the command line: `comment`, `approve`, `request-changes`.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Approve => "approve",
            Self::RequestChanges => "request-changes",
        }
    }

    /// The word for a person: "request changes".
    #[must_use]
    pub const fn says(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Approve => "approve",
            Self::RequestChanges => "request changes",
        }
    }

    /// GitHub's word for it: `COMMENT`, `APPROVE`, `REQUEST_CHANGES`.
    #[must_use]
    pub const fn event(self) -> &'static str {
        match self {
            Self::Comment => "COMMENT",
            Self::Approve => "APPROVE",
            Self::RequestChanges => "REQUEST_CHANGES",
        }
    }
}

/// One comment on a line of the diff, not yet sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    /// The file, as the diff names it.
    pub path: String,
    /// The line: in the new file for `RIGHT`, in the old one for `LEFT`.
    pub line: u64,
    /// `RIGHT` (an added or unchanged line) or `LEFT` (a removed line).
    pub side: String,
    /// The words, as they were typed.
    pub body: String,
}

impl Note {
    fn is_at(&self, path: &str, line: u64, side: &str) -> bool {
        self.path == path && self.line == line && self.side == side
    }

    /// Whether the line it is on is a line of `files`' diff.
    #[must_use]
    pub fn is_on(&self, files: &[FileDiff]) -> bool {
        files.iter().filter(|file| file.path == self.path).any(|file| {
            file.hunks
                .iter()
                .flat_map(|hunk| &hunk.lines)
                .any(|line| line.anchor() == Some((self.side.as_str(), self.line)))
        })
    }
}

/// The review being written for one pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pending {
    /// The repository's owner.
    pub owner: String,
    /// The repository's name.
    pub repo: String,
    /// The pull request.
    pub number: u64,
    /// The head commit the comments were written against.
    pub head_sha: String,
    /// The verdict chosen, when one was.
    pub verdict: Option<Verdict>,
    /// The review's own text.
    pub summary: String,
    /// The comments on lines.
    pub notes: Vec<Note>,
}

impl Pending {
    /// An empty review of `owner/repo#number` at `head_sha`.
    #[must_use]
    pub fn new(owner: &str, repo: &str, number: u64, head_sha: &str) -> Self {
        Self {
            owner: owner.to_owned(),
            repo: repo.to_owned(),
            number,
            head_sha: head_sha.to_owned(),
            ..Self::default()
        }
    }

    /// Whether there is nothing in it worth keeping.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.verdict.is_none() && self.summary.trim().is_empty()
    }

    /// The comment on this line, when there is one.
    #[must_use]
    pub fn note(&self, path: &str, line: u64, side: &str) -> Option<&Note> {
        self.notes.iter().find(|note| note.is_at(path, line, side))
    }

    /// Keeps `body` as the comment on this line, in place of one that was
    /// there. Words that are only blanks take the comment away.
    pub fn put(&mut self, path: &str, line: u64, side: &str, body: &str) {
        if body.trim().is_empty() {
            self.remove(path, line, side);
            return;
        }
        let body = body.trim().to_owned();
        match self.notes.iter_mut().find(|note| note.is_at(path, line, side)) {
            Some(note) => note.body = body,
            None => {
                self.notes.push(Note { path: path.to_owned(), line, side: side.to_owned(), body });
            }
        }
    }

    /// Takes the comment on this line away. Whether there was one.
    pub fn remove(&mut self, path: &str, line: u64, side: &str) -> bool {
        let before = self.notes.len();
        self.notes.retain(|note| !note.is_at(path, line, side));
        self.notes.len() != before
    }

    /// The comments whose line is not in the diff of `files`: GitHub
    /// refuses a whole review over one of them.
    #[must_use]
    pub fn lost(&self, files: &[FileDiff]) -> Vec<&Note> {
        self.notes.iter().filter(|note| !note.is_on(files)).collect()
    }

    /// The review as it would be submitted with `verdict` and `summary`:
    /// the comments by file, then by line.
    #[must_use]
    pub fn draft(&self, verdict: Verdict, summary: &str) -> ReviewDraft {
        let mut notes: Vec<&Note> = self.notes.iter().collect();
        notes.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
        ReviewDraft {
            event: verdict.event().to_owned(),
            body: summary.trim().to_owned(),
            comments: notes
                .into_iter()
                .map(|note| ReviewNote {
                    path: note.path.clone(),
                    line: note.line,
                    side: note.side.clone(),
                    start_line: 0,
                    body: note.body.clone(),
                })
                .collect(),
        }
    }

    /// The file a pull request's pending review is kept in, under `dir`.
    ///
    /// # Errors
    /// When the owner or the repository is not a name GitHub gives out, so
    /// that neither can point outside `dir`.
    pub fn path(dir: &Path, owner: &str, repo: &str, number: u64) -> Result<PathBuf> {
        if !valid_name(owner) || !valid_name(repo) || number == 0 {
            bail!("{owner:?}/{repo:?}#{number} is not a pull request");
        }
        Ok(dir.join("reviews").join(owner).join(repo).join(format!("{number}.json")))
    }

    /// The pending review of a pull request, when one is kept.
    ///
    /// # Errors
    /// When the file is there and cannot be read, or does not parse: it is
    /// left as it is, never written over.
    pub fn load(dir: &Path, owner: &str, repo: &str, number: u64) -> Result<Option<Self>> {
        let path = Self::path(dir, owner, repo, number)?;
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(eyre!(e)).wrap_err_with(|| format!("read {}", path.display())),
        };
        let mut kept: Self = serde_json::from_str(&text).wrap_err_with(|| {
            format!(
                "{} is not a pending review. It was left as it is: fix it or delete it.",
                path.display()
            )
        })?;
        // The file's place says which pull request it is about, not its text.
        owner.clone_into(&mut kept.owner);
        repo.clone_into(&mut kept.repo);
        kept.number = number;
        Ok(Some(kept))
    }

    /// Keeps the review under `dir`. One with nothing in it takes its file
    /// away instead.
    ///
    /// # Errors
    /// When the file that is there does not parse (it is not written
    /// over), or the new one cannot be written.
    pub fn save(&self, dir: &Path) -> Result<()> {
        if self.is_empty() {
            return Self::forget(dir, &self.owner, &self.repo, self.number);
        }
        // Reading it first is what refuses to write over a broken file.
        Self::load(dir, &self.owner, &self.repo, self.number)?;
        let path = Self::path(dir, &self.owner, &self.repo, self.number)?;
        let text = serde_json::to_string_pretty(self).wrap_err("write the pending review")?;
        keep::write(&path, &format!("{text}\n"))
            .wrap_err_with(|| format!("write {}", path.display()))
    }

    /// Takes the pending review of a pull request away: it was sent, or
    /// dropped.
    ///
    /// # Errors
    /// When the file is there and cannot be removed.
    pub fn forget(dir: &Path, owner: &str, repo: &str, number: u64) -> Result<()> {
        let path = Self::path(dir, owner, repo, number)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(eyre!(e)).wrap_err_with(|| format!("remove {}", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff;

    const PATCH: &str = "@@ -1,3 +1,4 @@\n one\n-two\n+2\n+2.5\n three";

    fn files() -> Vec<FileDiff> {
        let mut file = FileDiff { path: "src/a.rs".to_owned(), ..FileDiff::default() };
        file.hunks = diff::parse(PATCH);
        vec![file]
    }

    #[test]
    fn a_comment_is_kept_by_line_and_replaced_in_place() {
        let mut p = Pending::new("o", "r", 12, "abc");
        assert!(p.is_empty());
        p.put("src/a.rs", 2, "RIGHT", "  why two?  ");
        p.put("src/a.rs", 2, "LEFT", "this was fine");
        p.put("src/a.rs", 2, "RIGHT", "why 2?");
        assert_eq!(p.notes.len(), 2);
        assert_eq!(p.note("src/a.rs", 2, "RIGHT").unwrap().body, "why 2?");
        // Blanks take it away again.
        p.put("src/a.rs", 2, "RIGHT", "   ");
        assert!(p.note("src/a.rs", 2, "RIGHT").is_none());
        assert!(p.remove("src/a.rs", 2, "LEFT"));
        assert!(!p.remove("src/a.rs", 2, "LEFT"));
        assert!(p.is_empty());
    }

    #[test]
    fn a_comment_off_the_diff_is_found_before_github_refuses_the_review() {
        let mut p = Pending::new("o", "r", 12, "abc");
        p.put("src/a.rs", 3, "RIGHT", "added line");
        p.put("src/a.rs", 2, "LEFT", "removed line");
        p.put("src/a.rs", 1, "RIGHT", "context line");
        assert_eq!(p.lost(&files()), Vec::<&Note>::new());
        p.put("src/a.rs", 40, "RIGHT", "not in any hunk");
        p.put("src/b.rs", 1, "RIGHT", "not a file of the diff");
        // The old file's line 3 is unchanged, and an unchanged line is
        // commented on the right side only.
        p.put("src/a.rs", 3, "LEFT", "the wrong side of an unchanged line");
        let lost: Vec<(&str, u64)> =
            p.lost(&files()).iter().map(|n| (n.path.as_str(), n.line)).collect();
        assert_eq!(lost, [("src/a.rs", 40), ("src/b.rs", 1), ("src/a.rs", 3)]);
    }

    #[test]
    fn the_draft_is_the_comments_in_order_with_githubs_words() {
        let mut p = Pending::new("o", "r", 12, "abc");
        p.put("b.rs", 9, "RIGHT", "second file");
        p.put("a.rs", 7, "LEFT", "later line");
        p.put("a.rs", 2, "RIGHT", "earlier line");
        let draft = p.draft(Verdict::RequestChanges, " not yet \n");
        assert_eq!(draft.event, "REQUEST_CHANGES");
        assert_eq!(draft.body, "not yet");
        let order: Vec<(&str, u64, &str)> =
            draft.comments.iter().map(|c| (c.path.as_str(), c.line, c.side.as_str())).collect();
        assert_eq!(order, [("a.rs", 2, "RIGHT"), ("a.rs", 7, "LEFT"), ("b.rs", 9, "RIGHT")]);
    }

    #[test]
    fn it_outlives_the_process_and_an_empty_one_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Pending::load(dir.path(), "o", "r", 12).unwrap(), None);
        let mut p = Pending::new("o", "r", 12, "abc123");
        p.put("src/a.rs", 2, "RIGHT", "why?");
        p.verdict = Some(Verdict::Approve);
        p.summary = "fine".to_owned();
        p.save(dir.path()).unwrap();
        let path = Pending::path(dir.path(), "o", "r", 12).unwrap();
        assert!(path.ends_with("reviews/o/r/12.json"));
        assert_eq!(Pending::load(dir.path(), "o", "r", 12).unwrap(), Some(p.clone()));
        // Another pull request has a file of its own.
        assert_eq!(Pending::load(dir.path(), "o", "r", 13).unwrap(), None);
        p.notes.clear();
        p.verdict = None;
        p.summary.clear();
        p.save(dir.path()).unwrap();
        assert!(!path.exists());
        Pending::forget(dir.path(), "o", "r", 12).unwrap();
    }

    #[test]
    fn a_file_that_does_not_parse_is_refused_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = Pending::path(dir.path(), "o", "r", 12).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{ not json").unwrap();
        let err = Pending::load(dir.path(), "o", "r", 12).unwrap_err();
        assert!(format!("{err:#}").contains("is not a pending review"), "{err:#}");
        let mut p = Pending::new("o", "r", 12, "abc");
        p.put("a.rs", 1, "RIGHT", "hello");
        assert!(p.save(dir.path()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn a_name_cannot_point_outside_the_directory() {
        let dir = Path::new("/state");
        assert!(Pending::path(dir, "..", "r", 1).is_err());
        assert!(Pending::path(dir, "o", "a/b", 1).is_err());
        assert!(Pending::path(dir, "o", "r", 0).is_err());
    }
}
