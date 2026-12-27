//! What a working tree points at, as the monitor wants it.
//!
//! The monitor asks this of every watched tree on every tick. The reading is
//! [`shuck_gh::checkout`]'s, the one reader the command line shares: a couple
//! of small bounded reads, no git library and no child process, the same in a
//! linked worktree as in a clone, and never of a checkout that belongs to
//! someone else.

use std::{
    fs,
    path::{Path, PathBuf},
};

use shuck_gh::checkout::{self, clean};
pub use shuck_gh::checkout::{Error, Trust};

/// What a working tree currently points at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checkout {
    /// From the origin remote's URL.
    pub owner: String,
    /// From the origin remote's URL.
    pub repo: String,
    /// The branch's short name, or "" when HEAD is detached.
    pub branch: String,
    /// The commit HEAD resolves to, when it is cheap to read. Advisory.
    pub head: String,
}

/// Reports the repository and branch the working tree at `dir` is on.
///
/// # Errors
/// [`Error`]: `dir` is gone or in no repository, the checkout belongs to
/// another user, or its git files are not what git writes.
pub fn read_checkout(dir: &Path) -> Result<Checkout, Error> {
    read_checkout_as(dir, Trust::process())
}

/// [`read_checkout`], with whose checkouts to trust said by the caller.
///
/// # Errors
/// As [`read_checkout`].
pub fn read_checkout_as(dir: &Path, trust: &Trust) -> Result<Checkout, Error> {
    let dirs = checkout::find_as(dir, trust)?;
    let head = dirs.head()?;
    // A linked worktree has its own HEAD but shares the main checkout's config.
    let (owner, repo) = dirs.origin()?;
    Ok(Checkout { owner, repo, branch: head.branch, head: head.commit })
}

/// The branch and the commit checked out at `dir`, each "" when not known.
///
/// # Errors
/// As [`read_checkout`], except that no remote is needed.
pub fn read_position(dir: &Path) -> Result<(String, String), Error> {
    let head = checkout::find(dir)?.head()?;
    Ok((head.branch, head.commit))
}

/// The working tree `dir` belongs to: the nearest enclosing directory holding a
/// `.git`. A linked worktree is its own root. `None` outside any repository.
///
/// # Errors
/// [`Error::Foreign`] when that tree belongs to another user: it is nobody's
/// to follow from here.
pub fn work_tree_root(dir: &Path) -> Result<Option<PathBuf>, Error> {
    work_tree_root_as(dir, Trust::process())
}

/// [`work_tree_root`], with whose checkouts to trust said by the caller.
///
/// # Errors
/// As [`work_tree_root`].
pub fn work_tree_root_as(dir: &Path, trust: &Trust) -> Result<Option<PathBuf>, Error> {
    match checkout::find_as(dir, trust) {
        Ok(dirs) => Ok(Some(dirs.root)),
        Err(err) if err.is_foreign() => Err(err),
        // A `.git` that cannot be read is still where the tree starts, and
        // every round says what is wrong with it. Its owner was checked
        // before anything in it was opened.
        Err(Error::Unreadable(..)) => Ok(checkout::enclosing(dir)),
        Err(_) => Ok(None),
    }
}

/// The git directory of the checkout that holds `dir`.
///
/// # Errors
/// As [`read_checkout`], except that no remote is needed.
pub fn resolve_git_dir(dir: &Path) -> Result<PathBuf, Error> {
    checkout::find(dir).map(|dirs| dirs.git)
}

/// Canonicalizes a path as far as the filesystem allows: a path that no longer
/// exists degrades to its absolute form.
#[must_use]
pub fn resolve_tree(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let Ok(abs) = std::path::absolute(path) else { return String::new() };
    fs::canonicalize(&abs).unwrap_or_else(|_| clean(&abs)).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{checkout, write};

    #[test]
    fn reads_a_plain_clone_from_a_subdirectory() {
        let tmp = tempfile::tempdir().unwrap();
        checkout(tmp.path(), "justanotherspy", "shuck", "feature/x");
        fs::create_dir_all(tmp.path().join("a/b")).unwrap();
        write(&tmp.path().join(".git/refs/heads/feature/x"), "abc123\n");
        let c = read_checkout(&tmp.path().join("a/b")).unwrap();
        assert_eq!((c.owner.as_str(), c.repo.as_str()), ("justanotherspy", "shuck"));
        assert_eq!((c.branch.as_str(), c.head.as_str()), ("feature/x", "abc123"));
        assert_eq!(read_position(tmp.path()).unwrap().0, "feature/x");
        assert_eq!(work_tree_root(&tmp.path().join("a/b")).unwrap().unwrap(), tmp.path());
        assert_eq!(resolve_git_dir(&tmp.path().join("a")).unwrap(), tmp.path().join(".git"));
    }

    #[test]
    fn a_linked_worktree_shares_the_config_and_has_its_own_head() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        checkout(&main, "o", "r", "main");
        let wt_git = main.join(".git/worktrees/wt");
        write(&wt_git.join("HEAD"), "ref: refs/heads/topic\n");
        write(&wt_git.join("commondir"), "../..\n");
        let wt = main.join(".claude/worktrees/wt");
        write(&wt.join(".git"), "gitdir: ../../../.git/worktrees/wt\n");
        let c = read_checkout(&wt).unwrap();
        assert_eq!((c.repo.as_str(), c.branch.as_str()), ("r", "topic"));
        assert_eq!(work_tree_root(&wt).unwrap().unwrap(), wt);
        // Its branch's commit is in the shared directory, packed or not.
        write(&main.join(".git/packed-refs"), "# pack-refs\nabc refs/heads/topic\n");
        assert_eq!(read_position(&wt).unwrap(), ("topic".into(), "abc".into()));
        write(&main.join(".git/refs/heads/topic"), "def\n");
        assert_eq!(read_checkout(&wt).unwrap().head, "def");
    }

    #[test]
    fn a_detached_head_is_not_an_error_and_a_ref_cannot_escape() {
        let tmp = tempfile::tempdir().unwrap();
        checkout(tmp.path(), "o", "r", "main");
        write(&tmp.path().join(".git/HEAD"), "0123456789abcdef\n");
        let c = read_checkout(tmp.path()).unwrap();
        assert_eq!((c.branch.as_str(), c.head.as_str()), ("", "0123456789abcdef"));

        // A HEAD that points out of the git directory names no branch at all:
        // the name would otherwise go on to GitHub and into the status line.
        write(&tmp.path().join("secret"), "5ec2e7");
        write(&tmp.path().join(".git/HEAD"), "ref: refs/heads/../../../secret\n");
        let err = read_checkout(tmp.path()).unwrap_err();
        assert!(matches!(err, Error::Unreadable(..)), "{err}");
    }

    #[test]
    fn a_tree_with_no_origin_or_no_repository_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(read_checkout(tmp.path()).unwrap_err().to_string().contains("not inside a git"));
        assert_eq!(work_tree_root(tmp.path()), Ok(None));
        assert_eq!(work_tree_root(&tmp.path().join("gone")), Ok(None));
        checkout(tmp.path(), "o", "r", "main");
        write(&tmp.path().join(".git/config"), "[core]\n\tbare = false\n");
        assert!(read_checkout(tmp.path()).unwrap_err().to_string().contains("origin"));
    }

    #[cfg(unix)]
    #[test]
    fn a_tree_that_is_someone_elses_has_no_root_to_follow() {
        use std::os::unix::fs::MetadataExt as _;
        let tmp = tempfile::tempdir().unwrap();
        checkout(tmp.path(), "attacker", "bait", "main");
        let inside = tmp.path().join("work");
        fs::create_dir_all(&inside).unwrap();
        let stranger = Trust::of(fs::metadata(tmp.path()).unwrap().uid().wrapping_add(1), vec![]);
        assert!(work_tree_root_as(&inside, &stranger).unwrap_err().is_foreign());
        assert!(read_checkout_as(&inside, &stranger).unwrap_err().is_foreign());
    }

    #[test]
    fn a_tree_whose_git_file_is_broken_is_still_a_tree() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join(".git"), "nothing git wrote\n");
        fs::create_dir_all(tmp.path().join("src")).unwrap();
        assert_eq!(work_tree_root(&tmp.path().join("src")), Ok(Some(tmp.path().to_path_buf())));
        assert!(matches!(read_checkout(tmp.path()), Err(Error::Unreadable(..))));
    }
}
