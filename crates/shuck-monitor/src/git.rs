//! Reads what a working tree points at, straight from its git files.
//!
//! The monitor asks this of every watched tree on every tick, so it stays to a
//! couple of small reads with no git library and no child process, and works the
//! same way in a linked worktree (where `.git` is a file) as in a clone.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use color_eyre::{
    Result,
    eyre::{WrapErr as _, bail, eyre},
};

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
pub fn read_checkout(dir: &Path) -> Result<Checkout> {
    let (git_dir, common_dir) = resolve_git_dir(dir)?;
    let (branch, head) = read_head(&git_dir, &common_dir)?;
    // A linked worktree has its own HEAD but shares the main checkout's config.
    let url = origin_url(&common_dir.join("config"))?;
    let (owner, repo) = shuck_gh::target::parse_remote(&url)?;
    Ok(Checkout { owner, repo, branch, head })
}

/// The branch and the commit checked out at `dir`, each "" when not known.
pub fn read_position(dir: &Path) -> Result<(String, String)> {
    let (git_dir, common_dir) = resolve_git_dir(dir)?;
    read_head(&git_dir, &common_dir)
}

/// The working tree `dir` belongs to: the nearest enclosing directory holding a
/// `.git`. A linked worktree is its own root.
#[must_use]
pub fn work_tree_root(dir: &Path) -> Option<PathBuf> {
    let abs = std::path::absolute(dir).ok()?;
    abs.ancestors().find(|a| a.join(".git").exists()).map(Path::to_path_buf)
}

/// Walks up from `dir` to its repository and returns the git directory plus the
/// common directory that holds the shared config.
pub fn resolve_git_dir(dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let abs =
        std::path::absolute(dir).wrap_err_with(|| format!("resolve \"{}\"", dir.display()))?;
    // A worktree that was deleted is not the checkout around it.
    if !abs.is_dir() {
        bail!("{} is gone", abs.display());
    }
    for cur in abs.ancestors() {
        let candidate = cur.join(".git");
        let Ok(info) = fs::metadata(&candidate) else { continue };
        if info.is_dir() {
            return Ok((candidate.clone(), candidate));
        }
        let git_dir = read_git_file(&candidate)?;
        let common = common_dir_of(&git_dir);
        return Ok((git_dir, common));
    }
    bail!("{} is not inside a git repository", abs.display())
}

/// Resolves a `.git` file's `gitdir:` pointer to an absolute path.
fn read_git_file(path: &Path) -> Result<PathBuf> {
    let raw = fs::read_to_string(path).wrap_err_with(|| format!("read {}", path.display()))?;
    let Some(rest) = raw.trim().strip_prefix("gitdir:") else {
        bail!("{} does not name a git directory", path.display())
    };
    let base = path.parent().unwrap_or(path);
    Ok(clean(&base.join(rest.trim())))
}

/// The repository-wide git directory for a worktree's git directory.
fn common_dir_of(git_dir: &Path) -> PathBuf {
    match fs::read_to_string(git_dir.join("commondir")) {
        Ok(raw) if !raw.trim().is_empty() => clean(&git_dir.join(raw.trim())),
        _ => git_dir.to_path_buf(),
    }
}

/// Resolves `.` and `..` lexically, as Go's `filepath.Clean` does.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn short_branch(reference: &str) -> String {
    reference.strip_prefix("refs/heads/").unwrap_or(reference).to_owned()
}

/// The short branch name for a symbolic HEAD, or the commit for a detached one.
fn read_head(git_dir: &Path, common_dir: &Path) -> Result<(String, String)> {
    let raw = fs::read_to_string(git_dir.join("HEAD")).wrap_err("read HEAD")?;
    let line = raw.trim();
    let Some(reference) = line.strip_prefix("ref:").map(str::trim) else {
        return Ok((String::new(), line.to_owned()));
    };
    let head = read_ref(git_dir, reference)
        .or_else(|| read_ref(common_dir, reference))
        .or_else(|| packed_ref(common_dir, reference));
    Ok((short_branch(reference), head.unwrap_or_default()))
}

/// A loose ref's commit, refusing any ref that would escape the git directory.
fn read_ref(git_dir: &Path, reference: &str) -> Option<String> {
    let path = Path::new(reference);
    let safe = !reference.is_empty()
        && path.is_relative()
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    if !safe {
        return None;
    }
    fs::read_to_string(git_dir.join(path)).ok().map(|s| s.trim().to_owned())
}

/// A ref's commit from the file git packs them into.
fn packed_ref(common_dir: &Path, reference: &str) -> Option<String> {
    let all = fs::read_to_string(common_dir.join("packed-refs")).ok()?;
    all.lines()
        .filter_map(|line| line.split_once(' '))
        .find_map(|(sha, name)| (name == reference).then(|| sha.to_owned()))
}

/// The origin remote's first URL. Only `[remote "origin"]` matters here, so a
/// hand-rolled scan is enough.
fn origin_url(config: &Path) -> Result<String> {
    let raw = fs::read(config).wrap_err("read git config")?;
    let mut in_origin = false;
    for line in String::from_utf8_lossy(&raw).lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.starts_with('[') {
            in_origin = is_origin_section(line);
            continue;
        }
        if !in_origin {
            continue;
        }
        if let Some((key, val)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
            && !val.trim().is_empty()
        {
            return Ok(val.trim().to_owned());
        }
    }
    Err(eyre!("no \"origin\" remote with a URL"))
}

/// Accepts `[remote "origin"]` and the compact `[remote.origin]`.
fn is_origin_section(line: &str) -> bool {
    let inner = line.trim_matches(['[', ']']).trim();
    if let Some((name, sub)) = inner.split_once(' ') {
        return name.trim().eq_ignore_ascii_case("remote")
            && sub.trim().trim_matches('"') == "origin";
    }
    inner
        .split_once('.')
        .is_some_and(|(name, sub)| name.eq_ignore_ascii_case("remote") && sub == "origin")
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
        assert_eq!(work_tree_root(&tmp.path().join("a/b")).unwrap(), tmp.path());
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
        assert_eq!(work_tree_root(&wt).unwrap(), wt);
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

        write(&tmp.path().join("secret"), "s3cret");
        write(&tmp.path().join(".git/HEAD"), "ref: refs/heads/../../../secret\n");
        assert_eq!(read_checkout(tmp.path()).unwrap().head, "");
    }

    #[test]
    fn a_tree_with_no_origin_or_no_repository_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(read_checkout(tmp.path()).unwrap_err().to_string().contains("not inside a git"));
        checkout(tmp.path(), "o", "r", "main");
        write(&tmp.path().join(".git/config"), "[core]\n\tbare = false\n");
        assert!(read_checkout(tmp.path()).unwrap_err().to_string().contains("origin"));
    }
}
