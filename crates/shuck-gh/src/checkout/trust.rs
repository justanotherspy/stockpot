//! Whose checkouts this process reads: git's own ownership rule.
//!
//! git refuses a repository that belongs to another user unless the person
//! listed it in `safe.directory` (CVE-2022-24765). Without the same rule here,
//! a `.git` planted in a shared ancestor such as `/tmp` would name the
//! repository the monitor polls with the person's token.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use shuck_core::files;

use super::config;

/// The most of a git config file that is read for `safe.directory`.
const CONFIG_LIMIT: u64 = 1 << 20;

/// Who may own a checkout this process reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trust {
    /// The user the process runs as. `None` when that could not be learnt,
    /// and then no checkout is trusted.
    uid: Option<u32>,
    /// `SUDO_UID`: git lets root read the checkouts of whoever ran `sudo`.
    sudo_uid: Option<u32>,
    /// The git config files that may list `safe.directory`.
    configs: Vec<PathBuf>,
    /// The home directory a `~/` in `safe.directory` stands for.
    home: Option<PathBuf>,
}

impl Trust {
    /// This process's own: its user, `SUDO_UID` when it runs as root, and the
    /// system's and the person's git config (`/etc/gitconfig`,
    /// `$XDG_CONFIG_HOME/git/config` or `~/.config/git/config`, `~/.gitconfig`).
    /// The config files are read again each time a checkout turns out to be
    /// someone else's, so a new `safe.directory` needs no restart.
    #[must_use]
    pub fn process() -> &'static Self {
        static OURS: OnceLock<Trust> = OnceLock::new();
        OURS.get_or_init(|| {
            let var =
                |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
            let home = var("HOME");
            let xdg = var("XDG_CONFIG_HOME")
                .filter(|dir| dir.is_absolute())
                .or_else(|| home.as_ref().map(|h| h.join(".config")));
            let configs = [
                Some(PathBuf::from("/etc/gitconfig")),
                xdg.map(|dir| dir.join("git").join("config")),
                home.as_ref().map(|h| h.join(".gitconfig")),
            ];
            let uid = uid::of_process();
            let sudo_uid = std::env::var("SUDO_UID").ok().and_then(|v| v.parse().ok());
            Self { uid, sudo_uid, configs: configs.into_iter().flatten().collect(), home }
        })
    }

    /// The trust of user `uid`, with these git config files and no `sudo`.
    #[must_use]
    pub const fn of(uid: u32, configs: Vec<PathBuf>) -> Self {
        Self { uid: Some(uid), sudo_uid: None, configs, home: None }
    }

    /// Whether the checkout rooted at `root` may be read: every one of `paths`
    /// (the work tree, its `.git`, the git directory a `.git` file names)
    /// belongs to the user, or the person listed `root` in `safe.directory`.
    /// On refusal, the path that belongs to someone else.
    pub(super) fn check<'a>(&self, root: &Path, paths: &[&'a Path]) -> Result<(), &'a Path> {
        match paths.iter().find(|path| !self.owns(path)) {
            Some(foreign) if !self.listed(root) => Err(*foreign),
            _ => Ok(()),
        }
    }

    /// git's `is_path_owned_by_current_uid`: the owner of the path itself, not
    /// of what a link leads to.
    #[cfg(unix)]
    fn owns(&self, path: &Path) -> bool {
        use std::os::unix::fs::MetadataExt as _;
        let (Some(me), Ok(meta)) = (self.uid, fs::symlink_metadata(path)) else { return false };
        meta.uid() == me || (me == 0 && self.sudo_uid == Some(meta.uid()))
    }

    /// Without a user id to compare there is no rule to apply.
    #[cfg(not(unix))]
    #[allow(clippy::unused_self, reason = "the Unix build reads the user from it")]
    fn owns(&self, path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok()
    }

    /// Whether the config files list `root` in `safe.directory`: its real
    /// path, a `/*` prefix of it, or `*`. An empty value forgets what came
    /// before it, as in git.
    fn listed(&self, root: &Path) -> bool {
        let Ok(real) = fs::canonicalize(root) else { return false };
        let mut safe = false;
        for path in &self.configs {
            let Ok(Some(text)) = files::read_text(path, CONFIG_LIMIT) else { continue };
            for value in config::lookup(&text, "safe", None, "directory").values {
                if value.is_empty() {
                    safe = false;
                } else if value == "*" || self.names(&value, &real) {
                    safe = true;
                }
            }
        }
        safe
    }

    /// Whether one `safe.directory` value names the real path `real`.
    fn names(&self, value: &str, real: &Path) -> bool {
        let expanded = match (value.strip_prefix("~/"), &self.home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(value),
        };
        if !expanded.is_absolute() {
            return false;
        }
        if expanded.file_name().is_some_and(|name| name == "*") {
            return expanded
                .parent()
                .and_then(|dir| fs::canonicalize(dir).ok())
                .is_some_and(|dir| real != dir && real.starts_with(dir));
        }
        fs::canonicalize(&expanded).is_ok_and(|listed| listed == real)
    }
}

/// Learning the user id without `libc`.
#[cfg(unix)]
mod uid {
    use std::{
        fs,
        os::unix::fs::MetadataExt as _,
        path::Path,
        sync::atomic::{AtomicU32, Ordering},
    };

    use shuck_core::files;

    /// The effective user id of this process.
    pub(super) fn of_process() -> Option<u32> {
        from_proc().or_else(from_probe)
    }

    /// The effective id from Linux's `/proc/self/status`: the second number
    /// of its `Uid:` line (real, effective, saved, file system).
    pub(super) fn from_proc() -> Option<u32> {
        let status = files::read_text(Path::new("/proc/self/status"), 1 << 16).ok()??;
        let ids = status.lines().find_map(|line| line.strip_prefix("Uid:"))?;
        ids.split_whitespace().nth(1)?.parse().ok()
    }

    /// The owner of a file this process has just made, for a system with no
    /// `/proc`. The file is created under a name nobody else can have made a
    /// link at, and its owner is read from the handle, not from the name.
    pub(super) fn from_probe() -> Option<u32> {
        static SEQ: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir();
        (0..4).find_map(|_| {
            let name = format!(
                ".shuck-uid-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            );
            let path = dir.join(name);
            let file = fs::OpenOptions::new().write(true).create_new(true).open(&path).ok()?;
            let owner = file.metadata().ok().map(|meta| meta.uid());
            let _ = fs::remove_file(&path);
            owner
        })
    }
}

/// No user ids to compare off Unix.
#[cfg(not(unix))]
mod uid {
    pub(super) const fn of_process() -> Option<u32> {
        None
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::os::unix::fs::MetadataExt as _;

    use super::*;

    /// The owner of a directory this test made: the user the tests run as.
    fn me(dir: &Path) -> u32 {
        fs::metadata(dir).unwrap().uid()
    }

    #[test]
    fn the_process_knows_who_it_runs_as() {
        let tmp = tempfile::tempdir().unwrap();
        let mine = me(tmp.path());
        assert_eq!(uid::from_probe(), Some(mine));
        if Path::new("/proc/self/status").exists() {
            assert_eq!(uid::from_proc(), Some(mine));
        }
        assert_eq!(Trust::process().uid, Some(mine));
    }

    #[test]
    fn a_path_is_trusted_when_the_user_owns_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mine = me(root);
        assert_eq!(Trust::of(mine, Vec::new()).check(root, &[root]), Ok(()));
        let other = Trust::of(mine.wrapping_add(1), Vec::new());
        assert_eq!(other.check(root, &[root]), Err(root));
        // A user who cannot be named trusts nothing, and neither does a path
        // that cannot be looked at.
        assert_eq!(Trust::default().check(root, &[root]), Err(root));
        let missing = root.join("missing");
        let missing = missing.as_path();
        assert_eq!(Trust::of(mine, Vec::new()).check(root, &[missing]), Err(missing));
    }

    #[test]
    fn root_also_reads_the_checkouts_of_whoever_ran_sudo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let owner = me(root);
        let sudo = |uid, sudo_uid| Trust { uid: Some(uid), sudo_uid, ..Trust::default() };
        // Only root gets the allowance, and only for that one user.
        if owner != 0 {
            assert_eq!(sudo(0, Some(owner)).check(root, &[root]), Ok(()));
            assert_eq!(sudo(0, Some(owner.wrapping_add(1))).check(root, &[root]), Err(root));
            assert_eq!(sudo(0, None).check(root, &[root]), Err(root));
        }
        let stranger = owner.wrapping_add(1).max(1);
        assert_eq!(sudo(stranger, Some(owner)).check(root, &[root]), Err(root));
    }

    #[test]
    fn safe_directory_lets_a_listed_checkout_through() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("work").join("tree");
        fs::create_dir_all(&root).unwrap();
        let real = fs::canonicalize(&root).unwrap();
        let config = tmp.path().join("gitconfig");
        let stranger = me(&root).wrapping_add(1);
        let listed = |text: String| {
            fs::write(&config, text).unwrap();
            Trust::of(stranger, vec![tmp.path().join("absent"), config.clone()])
                .check(&root, &[root.as_path()])
                .is_ok()
        };
        assert!(!listed(String::new()));
        assert!(listed(format!("[safe]\n\tdirectory = {}\n", real.display())));
        assert!(listed(format!("[safe]\n\tdirectory = \"{}\"\n", real.display())));
        assert!(listed("[safe]\n\tdirectory = *\n".to_owned()));
        let parent = real.parent().unwrap().display().to_string();
        assert!(listed(format!("[safe]\n\tdirectory = {parent}/*\n")));
        // The directory itself is not under its own `/*`, a sibling is not
        // the checkout, and a relative path names nothing.
        assert!(!listed(format!("[safe]\n\tdirectory = {}/*\n", real.display())));
        assert!(!listed(format!("[safe]\n\tdirectory = {parent}\n")));
        assert!(!listed("[safe]\n\tdirectory = work/tree\n".to_owned()));
        // An empty value forgets the list so far.
        assert!(!listed(format!("[safe]\n\tdirectory = {}\n\tdirectory =\n", real.display())));
        assert!(!listed(format!("[core]\n\tdirectory = {}\n", real.display())));
    }

    #[test]
    fn a_home_relative_entry_is_read_against_the_home_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("src");
        fs::create_dir_all(&root).unwrap();
        let config = tmp.path().join("gitconfig");
        fs::write(&config, "[safe]\n\tdirectory = ~/src\n").unwrap();
        let trust = Trust {
            uid: Some(me(&root).wrapping_add(1)),
            configs: vec![config],
            home: Some(tmp.path().to_path_buf()),
            ..Trust::default()
        };
        assert_eq!(trust.check(&root, &[root.as_path()]), Ok(()));
    }
}
