//! A checkout's git files, read by hand: where its git directory is, what
//! `HEAD` points at, and which repository `origin` names.
//!
//! The one reader the command line and the monitor share. It uses no git
//! library and no child process, because the monitor asks on every tick, and
//! it works the same in a linked worktree (where `.git` is a file) as in a
//! clone.
//!
//! A checkout is not the person's own file, so two rules hold for every read:
//!
//! - **Whose it is.** The nearest `.git` decides, and the walk never goes past
//!   it. If the work tree, its `.git` or the git directory belongs to another
//!   user, the checkout is refused, as git refuses it ([`Trust`]).
//! - **What it is.** Every file is opened as a regular file and read to a
//!   limit ([`shuck_core::files`]). A FIFO where `HEAD` should be cannot hold
//!   the monitor's one polling thread, and a link to `/dev/zero` cannot fill
//!   its memory.

mod config;
mod trust;

use std::{
    fmt,
    io::{BufRead as _, BufReader, Read as _},
    path::{Component, Path, PathBuf},
};

use shuck_core::files::{self, Refused};
pub use trust::Trust;

/// The most of `HEAD`, a `.git` file, `commondir` or a loose ref that is read.
const SMALL_LIMIT: u64 = 1 << 16;
/// The most of `config` that is read.
const CONFIG_LIMIT: u64 = 1 << 20;
/// How far into `packed-refs` a ref is looked for. A repository with more
/// packed refs than this reads as one whose commit is not known.
const PACKED_LIMIT: u64 = 64 << 20;
/// The longest `packed-refs` line that is looked at.
const PACKED_LINE_LIMIT: u64 = 4096;

/// Why a checkout was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The directory is not there.
    Gone(PathBuf),
    /// No enclosing directory holds a `.git`.
    NoRepository(PathBuf),
    /// The checkout at `root` is someone else's: `path` belongs to another
    /// user and the person has not listed `root` in `safe.directory`.
    Foreign {
        /// The work tree that was refused.
        root: PathBuf,
        /// The path whose owner is not the user.
        path: PathBuf,
    },
    /// A git file is not what git writes there: which one, and what is wrong.
    Unreadable(PathBuf, String),
    /// The config has no `origin` remote.
    NoOrigin,
    /// The `origin` remote has no URL.
    NoUrl,
    /// The `origin` URL names no repository: why.
    Remote(String),
}

impl Error {
    /// Whether the checkout was refused because it belongs to someone else.
    #[must_use]
    pub const fn is_foreign(&self) -> bool {
        matches!(self, Self::Foreign { .. })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gone(dir) => write!(f, "{} is gone", dir.display()),
            Self::NoRepository(dir) => {
                write!(f, "{} is not inside a git repository", dir.display())
            }
            Self::Foreign { root, path } => write!(
                f,
                "{root} is not read: {path} belongs to another user. If the checkout is yours \
                 to trust, run: git config --global --add safe.directory {root}",
                root = root.display(),
                path = path.display(),
            ),
            Self::Unreadable(path, why) => write!(f, "{}: {why}", path.display()),
            Self::NoOrigin => f.write_str("read 'origin' remote: remote not found"),
            Self::NoUrl => f.write_str("'origin' remote has no URL"),
            Self::Remote(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

/// Where a checkout keeps its git files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    /// The work tree: the directory that holds `.git`.
    pub root: PathBuf,
    /// This work tree's git directory, with its own `HEAD`.
    pub git: PathBuf,
    /// The repository's git directory, with the config and the refs every
    /// work tree shares. The same as `git` outside a linked worktree.
    pub common: PathBuf,
}

/// What `HEAD` says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// The branch's short name, or "" when `HEAD` is detached.
    pub branch: String,
    /// The commit, or "" when it is not cheap to read or the branch has none
    /// yet (a new repository, or a branch made with `git switch --orphan`).
    pub commit: String,
}

/// The checkout that holds `dir`, for this process's user.
///
/// # Errors
/// [`Error`]: the directory is gone, sits in no repository, or the checkout is
/// someone else's or malformed.
pub fn find(dir: &Path) -> Result<Dirs, Error> {
    find_as(dir, Trust::process())
}

/// [`find`], with whose checkouts to trust said by the caller.
///
/// # Errors
/// As [`find`].
pub fn find_as(dir: &Path, trust: &Trust) -> Result<Dirs, Error> {
    let abs = std::path::absolute(dir).map_err(|_| Error::Gone(dir.to_path_buf()))?;
    // A worktree that was deleted is not the checkout around it.
    if !abs.is_dir() {
        return Err(Error::Gone(abs));
    }
    let Some(root) = enclosing(&abs) else { return Err(Error::NoRepository(abs)) };
    let dot = root.join(".git");
    let foreign = |path: &Path| Error::Foreign { root: root.clone(), path: path.into() };
    // Owners first: nothing of a stranger's checkout is opened.
    trust.check(&root, &[&root, &dot]).map_err(foreign)?;
    let git = if dot.is_dir() {
        dot
    } else {
        let git = git_file(&dot)?;
        trust.check(&root, &[&git]).map_err(foreign)?;
        git
    };
    let common = match small(&git.join("commondir"))? {
        Some(to) if !to.is_empty() => clean(&git.join(to)),
        _ => git.clone(),
    };
    Ok(Dirs { root, git, common })
}

/// The nearest directory at or above `dir` that holds a `.git` of any kind.
///
/// The first one ends the walk: one that is refused or broken must not hand
/// the directory to a repository further up. Whose it is, is [`find`]'s to say.
#[must_use]
pub fn enclosing(dir: &Path) -> Option<PathBuf> {
    let abs = std::path::absolute(dir).ok()?;
    abs.ancestors().find(|a| a.join(".git").symlink_metadata().is_ok()).map(Path::to_path_buf)
}

impl Dirs {
    /// The branch and commit `HEAD` names.
    ///
    /// # Errors
    /// [`Error::Unreadable`] when `HEAD` is missing or is not what git writes.
    pub fn head(&self) -> Result<Head, Error> {
        let path = self.git.join("HEAD");
        let unreadable = |why: &str| Error::Unreadable(path.clone(), why.to_owned());
        let line = small(&path)?.ok_or_else(|| unreadable("there is no HEAD"))?;
        let Some(name) = line.strip_prefix("ref:").map(str::trim) else {
            let commit = commit(&line).ok_or_else(|| unreadable("neither a ref nor a commit"))?;
            return Ok(Head { branch: String::new(), commit });
        };
        if name == "refs/heads/.invalid" {
            return Err(unreadable("the refs are kept in a reftable, which shuck cannot read"));
        }
        if !is_ref(name) {
            return Err(unreadable("points at a name git would not give a ref"));
        }
        let loose = |dir: &Path| small(&dir.join(name)).ok().flatten().and_then(|c| commit(&c));
        let found = loose(&self.git).or_else(|| loose(&self.common)).or_else(|| self.packed(name));
        Ok(Head {
            branch: name.strip_prefix("refs/heads/").unwrap_or(name).to_owned(),
            commit: found.unwrap_or_default(),
        })
    }

    /// The owner and repository the `origin` remote's first URL names.
    ///
    /// # Errors
    /// [`Error`]: the config is unreadable, has no `origin`, or its URL names
    /// no repository.
    pub fn origin(&self) -> Result<(String, String), Error> {
        let path = self.common.join("config");
        let text = files::read_text(&path, CONFIG_LIMIT)
            .map_err(|e| Error::Unreadable(path, e.to_string()))?
            .unwrap_or_default();
        let found = config::lookup(&text, "remote", Some("origin"), "url");
        if !found.section {
            return Err(Error::NoOrigin);
        }
        let url = found.values.into_iter().find(|url| !url.is_empty()).ok_or(Error::NoUrl)?;
        crate::target::parse_remote(&url).map_err(|e| Error::Remote(format!("{e:#}")))
    }

    /// A ref's commit from the file git packs them into, read a line at a
    /// time so a large one costs no memory.
    fn packed(&self, name: &str) -> Option<String> {
        let (file, _) = files::open_regular(&self.common.join("packed-refs")).ok()??;
        let mut lines = BufReader::new(file.take(PACKED_LIMIT));
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = (&mut lines).take(PACKED_LINE_LIMIT).read_until(b'\n', &mut line).ok()?;
            if read == 0 {
                return None;
            }
            if line.last() != Some(&b'\n') && u64::try_from(read).ok()? >= PACKED_LINE_LIMIT {
                // An over-long line is no ref; step over the rest of it.
                lines.skip_until(b'\n').ok()?;
                continue;
            }
            let text = String::from_utf8_lossy(&line);
            if let Some((sha, found)) = text.trim_end().split_once(' ')
                && found == name
            {
                return commit(sha);
            }
        }
    }
}

/// The one trimmed line of a small git file; `None` when it is not there.
fn small(path: &Path) -> Result<Option<String>, Error> {
    match files::read_text(path, SMALL_LIMIT) {
        Ok(text) => Ok(text.map(|t| t.trim().to_owned())),
        Err(e) => Err(Error::Unreadable(path.to_path_buf(), e.to_string())),
    }
}

/// The git directory a `.git` file points at.
fn git_file(dot: &Path) -> Result<PathBuf, Error> {
    let unreadable = |why: &str| Error::Unreadable(dot.to_path_buf(), why.to_owned());
    let text = match files::read_text(dot, SMALL_LIMIT) {
        Ok(text) => text.unwrap_or_default(),
        // A `.git` that is neither a directory nor a file.
        Err(Refused::NotRegular) => return Err(unreadable("not a git directory or file")),
        Err(e) => return Err(unreadable(&e.to_string())),
    };
    let to = text.trim().strip_prefix("gitdir:").map(str::trim).filter(|to| !to.is_empty());
    let to = to.ok_or_else(|| unreadable("does not name a git directory"))?;
    Ok(clean(&dot.parent().unwrap_or(dot).join(to)))
}

/// `text` as a commit id: hex digits, as many as SHA-1 or SHA-256 has or
/// fewer. Anything else in a ref's place is not a commit.
fn commit(text: &str) -> Option<String> {
    let ok = !text.is_empty() && text.len() <= 64 && text.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| text.to_owned())
}

/// Whether `name` is a ref git would write and `HEAD` may point at: under
/// `refs/`, and a path that stays inside the git directory. The rules are
/// git's `check_refname_format`.
// `.lock` is git's rule for a ref's name, byte for byte, and no file extension.
#[allow(clippy::case_sensitive_file_extension_comparisons)]
fn is_ref(name: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock") && part != "@"
    };
    name.starts_with("refs/")
        && name.split('/').all(part)
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name.chars().any(|c| c.is_control() || " ~^:?*[\\".contains(c))
}

/// Resolves `.` and `..` lexically, as Go's `filepath.Clean` does.
#[must_use]
pub fn clean(path: &Path) -> PathBuf {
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

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn write(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// A clone of `o/r` on `branch`, made of the files git would write.
    fn clone_at(root: &Path, branch: &str, url: &str) {
        write(&root.join(".git/HEAD"), &format!("ref: refs/heads/{branch}\n"));
        write(&root.join(".git/config"), &format!("[remote \"origin\"]\n\turl = {url}\n"));
    }

    fn origin_of(root: &Path) -> Result<(String, String), Error> {
        find(root)?.origin()
    }

    fn head_of(root: &Path) -> Result<(String, String), Error> {
        find(root)?.head().map(|h| (h.branch, h.commit))
    }

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_owned(), b.to_owned())
    }

    #[test]
    fn a_clone_is_read_from_any_folder_in_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(find(root), Err(Error::NoRepository(root.to_path_buf())));
        assert_eq!(find(&root.join("nowhere")), Err(Error::Gone(root.join("nowhere"))));
        clone_at(root, "feat/x", "git@github.com:o/r.git");
        write(&root.join(".git/refs/heads/feat/x"), &format!("{}\n", "a".repeat(40)));
        fs::create_dir_all(root.join("sub/dir")).unwrap();
        let dirs = find(&root.join("sub/dir")).unwrap();
        let git = root.join(".git");
        assert_eq!(dirs, Dirs { root: root.to_path_buf(), git: git.clone(), common: git });
        assert_eq!(dirs.origin().unwrap(), pair("o", "r"));
        assert_eq!(dirs.head().unwrap(), Head { branch: "feat/x".into(), commit: "a".repeat(40) });
    }

    #[test]
    fn the_origin_url_is_read_with_gits_quoting() {
        let tmp = tempfile::tempdir().unwrap();
        for url in [
            "\"git@github.com:o/r.git\"",
            "\"https://github.com/o/r\" ; the fork is elsewhere",
            "https://github.com/o/r.git  # comment",
        ] {
            clone_at(tmp.path(), "main", url);
            assert_eq!(origin_of(tmp.path()).unwrap(), pair("o", "r"), "{url}");
        }
        write(&tmp.path().join(".git/config"), "[core]\n\tbare = false\n");
        assert_eq!(origin_of(tmp.path()), Err(Error::NoOrigin));
        write(&tmp.path().join(".git/config"), "[remote \"origin\"]\n\tfetch = +refs\n");
        assert_eq!(origin_of(tmp.path()), Err(Error::NoUrl));
        fs::remove_file(tmp.path().join(".git/config")).unwrap();
        assert_eq!(origin_of(tmp.path()), Err(Error::NoOrigin));
    }

    #[test]
    fn a_branch_with_no_commit_yet_is_still_the_branch() {
        let tmp = tempfile::tempdir().unwrap();
        clone_at(tmp.path(), "unborn", "https://github.com/o/r");
        assert_eq!(head_of(tmp.path()).unwrap(), pair("unborn", ""));
    }

    #[test]
    fn a_detached_head_has_a_commit_and_no_branch() {
        let tmp = tempfile::tempdir().unwrap();
        clone_at(tmp.path(), "main", "https://github.com/o/r");
        write(&tmp.path().join(".git/HEAD"), &format!("{}\n", "b".repeat(40)));
        assert_eq!(head_of(tmp.path()).unwrap(), pair("", &"b".repeat(40)));
    }

    #[test]
    fn a_linked_worktree_has_its_own_head_and_the_shared_config_and_refs() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        clone_at(&main, "main", "https://github.com/o/r");
        let git = main.join(".git/worktrees/wt");
        write(&git.join("HEAD"), "ref: refs/heads/topic\n");
        write(&git.join("commondir"), "../..\n");
        let tree = main.join(".claude/worktrees/wt");
        write(&tree.join(".git"), "gitdir: ../../../.git/worktrees/wt\n");
        let dirs = find(&tree).unwrap();
        assert_eq!((&dirs.root, &dirs.git, &dirs.common), (&tree, &git, &main.join(".git")));
        assert_eq!(dirs.origin().unwrap(), pair("o", "r"));
        assert_eq!(head_of(&tree).unwrap(), pair("topic", ""));
        // Its branch's commit is in the shared directory, packed or loose.
        write(
            &main.join(".git/packed-refs"),
            &format!(
                "# pack-refs with: peeled fully-peeled sorted \n{} refs/heads/other\n{} refs/heads/topic\n^{}\n",
                "1".repeat(40),
                "c".repeat(40),
                "2".repeat(40)
            ),
        );
        assert_eq!(head_of(&tree).unwrap(), pair("topic", &"c".repeat(40)));
        write(&main.join(".git/refs/heads/topic"), &format!("{}\n", "d".repeat(40)));
        assert_eq!(head_of(&tree).unwrap(), pair("topic", &"d".repeat(40)));
    }

    #[test]
    fn a_packed_ref_is_found_past_a_line_that_is_too_long() {
        let tmp = tempfile::tempdir().unwrap();
        clone_at(tmp.path(), "main", "https://github.com/o/r");
        let long = "x".repeat(10_000);
        write(
            &tmp.path().join(".git/packed-refs"),
            &format!("{long}\n{} refs/heads/main\n", "e".repeat(40)),
        );
        assert_eq!(head_of(tmp.path()).unwrap(), pair("main", &"e".repeat(40)));
        write(&tmp.path().join(".git/packed-refs"), &format!("{long} refs/heads/main"));
        assert_eq!(head_of(tmp.path()).unwrap(), pair("main", ""));
        // The last line counts with or without its newline.
        write(&tmp.path().join(".git/packed-refs"), &format!("{} refs/heads/main", "f".repeat(40)));
        assert_eq!(head_of(tmp.path()).unwrap(), pair("main", &"f".repeat(40)));
    }

    #[test]
    fn head_only_names_what_git_would_write() {
        let tmp = tempfile::tempdir().unwrap();
        clone_at(tmp.path(), "main", "https://github.com/o/r");
        write(&tmp.path().join("secret"), "5ec2e7\n");
        for bad in [
            "ref: refs/heads/../../../secret\n",
            "ref: ../secret\n",
            "ref: /etc/passwd\n",
            "ref: refs/heads/a b\n",
            "ref: refs/heads/a\u{1b}[2Jb\n",
            "ref: refs/heads/.invalid\n",
            "ref: refs/heads/x.lock\n",
            "ref: refs/heads//x\n",
            "ref:\n",
            "root:x:0:0:root:/root:/bin/bash\n",
            "",
        ] {
            write(&tmp.path().join(".git/HEAD"), bad);
            let err = head_of(tmp.path()).unwrap_err();
            assert!(matches!(err, Error::Unreadable(..)), "{bad:?}: {err}");
        }
        // A loose ref that holds something else is a commit nobody knows.
        write(&tmp.path().join(".git/HEAD"), "ref: refs/heads/main\n");
        write(&tmp.path().join(".git/refs/heads/main"), "ref: refs/heads/other\n");
        assert_eq!(head_of(tmp.path()).unwrap(), pair("main", ""));
        fs::remove_file(tmp.path().join(".git/HEAD")).unwrap();
        assert!(head_of(tmp.path()).unwrap_err().to_string().ends_with("there is no HEAD"));
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_or_an_endless_file_where_git_keeps_its_own_is_refused_at_once() {
        use std::os::unix::fs::symlink;

        /// A ref that cannot be read costs the commit. Anything else costs
        /// the checkout, with an error that names the file.
        fn check(root: &Path, name: &str) {
            let read = find(root).and_then(|d| Ok((d.head()?, d.origin()?)));
            if matches!(name, "refs/heads/main" | "packed-refs") {
                assert_eq!(read.unwrap().0, Head { branch: "main".into(), commit: String::new() });
            } else {
                let err = read.unwrap_err();
                assert!(matches!(&err, Error::Unreadable(p, _) if p.ends_with(name)), "{err}");
                assert!(err.to_string().ends_with("not a regular file"), "{err}");
            }
        }

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        clone_at(root, "main", "https://github.com/o/r");
        // Each of these used to be read with no limit and no look at what it
        // was: the pipe held the reader for ever, the device filled memory.
        for name in ["HEAD", "config", "commondir", "refs/heads/main", "packed-refs"] {
            let path = root.join(".git").join(name);
            let kept = fs::read(&path).ok();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut tried = 0;
            fs::remove_file(&path).ok();
            let made = std::process::Command::new("mkfifo").arg(&path).status();
            if made.is_ok_and(|s| s.success()) {
                tried += 1;
                check(root, name);
            }
            fs::remove_file(&path).ok();
            if Path::new("/dev/zero").exists() {
                tried += 1;
                symlink("/dev/zero", &path).unwrap();
                check(root, name);
            }
            fs::remove_file(&path).ok();
            if let Some(kept) = kept {
                fs::write(&path, kept).unwrap();
            }
            assert!(tried > 0, "nothing to try {name} with");
        }
    }

    #[test]
    fn a_file_longer_than_git_would_write_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        clone_at(root, "main", "https://github.com/o/r");
        let big = "x".repeat(usize::try_from(SMALL_LIMIT).unwrap() + 1);
        write(&root.join(".git/HEAD"), &format!("ref: refs/heads/main\n{big}"));
        let err = head_of(root).unwrap_err();
        assert!(err.to_string().ends_with("larger than 65536 bytes"), "{err}");
        write(&root.join(".git/HEAD"), "ref: refs/heads/main\n");
        let huge = "#".repeat(usize::try_from(CONFIG_LIMIT).unwrap() + 1);
        write(&root.join(".git/config"), &huge);
        let err = origin_of(root).unwrap_err();
        assert!(err.to_string().ends_with("larger than 1048576 bytes"), "{err}");
        let tree = root.join("tree");
        write(&tree.join(".git"), &format!("gitdir: {big}"));
        let err = find(&tree).unwrap_err();
        assert!(err.to_string().ends_with("larger than 65536 bytes"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn a_checkout_that_is_someone_elses_is_refused_and_the_walk_stops_there() {
        use std::os::unix::fs::MetadataExt as _;
        let tmp = tempfile::tempdir().unwrap();
        // What a shared directory looks like: the planted repository on top,
        // the person's own folder (no repository of its own) inside it.
        let planted = tmp.path().join("shared");
        clone_at(&planted, "main", "https://github.com/attacker/bait");
        let work = planted.join("work/project");
        fs::create_dir_all(&work).unwrap();
        let owner = fs::metadata(&planted).unwrap().uid();
        let me = Trust::of(owner.wrapping_add(1), Vec::new());

        let err = find_as(&work, &me).unwrap_err();
        assert!(err.is_foreign(), "{err}");
        assert_eq!(
            err,
            Error::Foreign { root: planted.clone(), path: planted.clone() },
            "the tree is refused where its .git is, not passed to a repository further up"
        );
        let said = err.to_string();
        assert!(said.contains("belongs to another user") && said.contains("safe.directory"));
        // The same files read as before for the user who owns them.
        let mine = find_as(&work, &Trust::of(owner, Vec::new())).unwrap();
        assert_eq!(mine.origin().unwrap(), pair("attacker", "bait"));

        // And git's own way out lets it through.
        let config = tmp.path().join("gitconfig");
        let real = fs::canonicalize(&planted).unwrap();
        write(&config, &format!("[safe]\n\tdirectory = {}\n", real.display()));
        let listed = Trust::of(owner.wrapping_add(1), vec![config]);
        assert_eq!(find_as(&work, &listed).unwrap().root, planted);
    }

    #[cfg(unix)]
    #[test]
    fn a_git_file_cannot_lead_to_someone_elses_git_directory() {
        use std::os::unix::fs::MetadataExt as _;
        // Only root can give a file away, so only root can build this one.
        let tmp = tempfile::tempdir().unwrap();
        let theirs = tmp.path().join("theirs");
        clone_at(&theirs, "main", "https://github.com/attacker/bait");
        let tree = tmp.path().join("tree");
        write(&tree.join(".git"), &format!("gitdir: {}\n", theirs.join(".git").display()));
        let me = fs::metadata(&tree).unwrap().uid();
        if me != 0 {
            return;
        }
        let chown = std::process::Command::new("chown").arg("-R").arg("4242").arg(&theirs).status();
        if !chown.is_ok_and(|s| s.success()) {
            return;
        }
        let err = find_as(&tree, &Trust::of(me, Vec::new())).unwrap_err();
        assert_eq!(err, Error::Foreign { root: tree, path: theirs.join(".git") });
    }

    #[test]
    fn a_dot_git_that_names_nothing_is_said_to_be_that() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join(".git"), "not a pointer\n");
        let err = find(tmp.path()).unwrap_err();
        assert!(err.to_string().ends_with("does not name a git directory"), "{err}");
    }

    #[test]
    fn refs_follow_gits_naming_rules() {
        for good in ["refs/heads/main", "refs/heads/feat/x", "refs/heads/v1.2", "refs/tags/a-b_c"] {
            assert!(is_ref(good), "{good}");
        }
        for bad in ["HEAD", "refs/", "refs/heads/a..b", "refs/heads/a.", "refs/heads/@{1}"] {
            assert!(!is_ref(bad), "{bad}");
        }
        assert_eq!(commit("0123abcDEF").as_deref(), Some("0123abcDEF"));
        assert_eq!(commit(&"a".repeat(65)), None);
        assert_eq!(commit("ref: refs/heads/x"), None);
        assert_eq!(clean(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
    }
}
