//! Where Claude Code keeps its setup on this machine: the config root, the
//! state file, the managed directory, and the repositories to look at. All
//! of it is a parameter, so a test hands in temporary directories.

use std::{
    collections::VecDeque,
    ffi::OsString,
    path::{Path, PathBuf},
};

use color_eyre::{Result, eyre::eyre};
use serde::Serialize;

use crate::model::{Scope, ser};

/// The variable that moves Claude Code's config root.
pub const CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";

/// How deep `repos_under` looks below the folder it is given.
pub const REPO_DEPTH: usize = 3;

/// The most repositories one look takes in.
const MAX_REPOS: usize = 300;

/// The most folders `repos_under` opens before it stops.
const MAX_FOLDERS: usize = 5000;

/// Folders that never hold a repository worth listing.
const SKIPPED: [&str; 4] = ["node_modules", "target", "vendor", "dist"];

/// What of the process's environment decides where to look.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `CLAUDE_CONFIG_DIR`, when set and not empty.
    pub config_dir: Option<PathBuf>,
    /// The home directory.
    pub home: Option<PathBuf>,
    /// The directory the command was started in.
    pub cwd: PathBuf,
    /// `PATH`.
    pub path: Option<OsString>,
}

impl Env {
    /// The environment of this process.
    #[must_use]
    pub fn from_process() -> Self {
        let set = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        Self {
            config_dir: set(CONFIG_DIR_ENV).map(PathBuf::from),
            home: set("HOME").map(PathBuf::from),
            cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            path: set("PATH"),
        }
    }
}

/// Where to look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Roots {
    /// The config root: `~/.claude`, or `CLAUDE_CONFIG_DIR`.
    #[serde(serialize_with = "ser::path")]
    pub config: PathBuf,
    /// The state file: `~/.claude.json`, or `.claude.json` in `CLAUDE_CONFIG_DIR`.
    #[serde(serialize_with = "ser::path")]
    pub state: PathBuf,
    /// Where an administrator's settings are.
    #[serde(serialize_with = "ser::path")]
    pub managed: PathBuf,
    /// The main project: the repository a change is planned for.
    #[serde(serialize_with = "ser::path")]
    pub project: PathBuf,
    /// More repositories to look at.
    #[serde(serialize_with = "ser::paths")]
    pub repos: Vec<PathBuf>,
    /// The `claude` program, when there is one. Looking never starts it.
    #[serde(serialize_with = "ser::opt_path")]
    pub claude: Option<PathBuf>,
    /// Where programs are looked for, for `doctor`.
    #[serde(skip)]
    pub path: Vec<PathBuf>,
    /// The home directory, for a `~` in a command.
    #[serde(skip)]
    pub home: Option<PathBuf>,
    /// Whether `CLAUDE_CONFIG_DIR` named the config root. A `claude` that is
    /// started for a change is given the same answer.
    #[serde(skip)]
    pub config_from_env: bool,
}

impl Roots {
    /// The roots this process's environment gives, for the repository
    /// around `dir` (or around the current directory).
    ///
    /// # Errors
    ///
    /// When neither `CLAUDE_CONFIG_DIR` nor a home directory is known.
    pub fn from_env(dir: Option<&Path>) -> Result<Self> {
        Self::resolve(&Env::from_process(), dir)
    }

    /// [`Self::from_env`] for an environment that is handed in.
    ///
    /// # Errors
    ///
    /// When neither a config directory nor a home directory is known.
    pub fn resolve(env: &Env, dir: Option<&Path>) -> Result<Self> {
        let (config, state) = match (&env.config_dir, &env.home) {
            (Some(dir), _) => (dir.clone(), dir.join(".claude.json")),
            (None, Some(home)) => (home.join(".claude"), home.join(".claude.json")),
            (None, None) => {
                return Err(eyre!(
                    "no home directory: set HOME, or {CONFIG_DIR_ENV} to Claude Code's folder"
                ));
            }
        };
        let path: Vec<PathBuf> = env
            .path
            .as_ref()
            .map(|path| std::env::split_paths(path).filter(|dir| dir.is_absolute()).collect())
            .unwrap_or_default();
        // In WSL a `claude` in a folder of Windows is the one of Windows.
        let linux = env.path.as_ref().map(|path| devup::linux_path(path)).unwrap_or_default();
        let linux: Vec<PathBuf> =
            std::env::split_paths(&linux).filter(|dir| dir.is_absolute()).collect();
        let dir = dir.map_or_else(|| env.cwd.clone(), |dir| env.cwd.join(dir));
        Ok(Self {
            config,
            state,
            managed: managed_dir(),
            project: repo_root(&dir),
            repos: Vec::new(),
            claude: find_program("claude", &linux),
            path,
            home: env.home.clone(),
            config_from_env: env.config_dir.is_some(),
        })
    }

    /// Roots made of two folders and nothing else on the machine: a config
    /// root (with its state file and its managed settings inside it) and a
    /// project. For tests, and for looking at a copy.
    #[must_use]
    pub fn at(config: impl Into<PathBuf>, project: impl Into<PathBuf>) -> Self {
        let config = config.into();
        Self {
            state: config.join(".claude.json"),
            managed: config.join("managed"),
            config,
            project: project.into(),
            repos: Vec::new(),
            claude: None,
            path: Vec::new(),
            home: None,
            config_from_env: true,
        }
    }

    /// The same roots with these repositories to look at as well.
    #[must_use]
    pub fn with_repos(mut self, repos: impl IntoIterator<Item = PathBuf>) -> Self {
        for repo in repos {
            if repo != self.project && !self.repos.contains(&repo) && self.repos.len() < MAX_REPOS {
                self.repos.push(repo);
            }
        }
        self
    }

    /// The same roots with another repository as the main project.
    #[must_use]
    pub fn with_project(mut self, project: impl Into<PathBuf>) -> Self {
        self.project = project.into();
        self.repos.retain(|repo| *repo != self.project);
        self
    }

    /// Every repository to look at, the main project first.
    #[must_use]
    pub fn projects(&self) -> Vec<&Path> {
        std::iter::once(self.project.as_path())
            .chain(self.repos.iter().map(PathBuf::as_path))
            .collect()
    }

    /// The settings file of a scope, for the main project. None for a scope
    /// that has no file a person edits.
    #[must_use]
    pub fn settings_file(&self, scope: Scope) -> Option<PathBuf> {
        match scope {
            Scope::User => Some(self.config.join("settings.json")),
            Scope::Project => Some(project_settings(&self.project)),
            Scope::Local => Some(local_settings(&self.project)),
            Scope::Managed | Scope::Plugin => None,
        }
    }
}

/// A repository's shared settings file.
pub(crate) fn project_settings(project: &Path) -> PathBuf {
    project.join(".claude").join("settings.json")
}

/// A repository's settings file for this machine only.
pub(crate) fn local_settings(project: &Path) -> PathBuf {
    project.join(".claude").join("settings.local.json")
}

/// Where an administrator's settings are on this system.
fn managed_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/ClaudeCode")
    } else {
        PathBuf::from("/etc/claude-code")
    }
}

/// The top of the git repository `dir` is in, or `dir` itself when it is in
/// none. Claude Code keeps a repository's settings at its top.
#[must_use]
pub fn repo_root(dir: &Path) -> PathBuf {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    dir.ancestors()
        .find(|up| up.join(".git").exists())
        .map_or_else(|| dir.clone(), Path::to_path_buf)
}

/// Every git repository below `dir`, down to `depth` folders, in name order.
/// A repository is not looked into for more, and hidden folders and the
/// usual build folders are passed by. Links are not followed.
#[must_use]
pub fn repos_under(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut found = Vec::new();
    let mut queue = VecDeque::from([(dir, 0_usize)]);
    let mut opened = 0_usize;
    while let Some((here, level)) = queue.pop_front() {
        if here.join(".git").exists() {
            found.push(here);
            if found.len() >= MAX_REPOS {
                break;
            }
            continue;
        }
        opened += 1;
        if level >= depth || opened > MAX_FOLDERS {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&here) else { continue };
        let mut below: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                !name.starts_with('.') && !SKIPPED.contains(&name.as_ref())
            })
            .map(|entry| entry.path())
            .collect();
        below.sort();
        queue.extend(below.into_iter().map(|path| (path, level + 1)));
    }
    found.sort();
    found
}

/// The program called `name` in the first folder of `path` that has it.
/// Only folders named by a full path count, and only a file that can be run.
#[must_use]
pub fn find_program(name: &str, path: &[PathBuf]) -> Option<PathBuf> {
    path.iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| runnable(candidate))
}

/// Whether `path` is a file that can be run.
pub(crate) fn runnable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &Path, config: Option<&Path>) -> Env {
        Env {
            config_dir: config.map(Path::to_path_buf),
            home: Some(home.to_path_buf()),
            cwd: home.to_path_buf(),
            path: None,
        }
    }

    #[test]
    fn the_config_dir_variable_moves_the_state_file_too() {
        let home = tempfile::tempdir().unwrap();
        let plain = Roots::resolve(&env(home.path(), None), None).unwrap();
        assert_eq!(plain.config, home.path().join(".claude"));
        assert_eq!(plain.state, home.path().join(".claude.json"));
        assert!(!plain.config_from_env);

        let moved = home.path().join("elsewhere");
        let roots = Roots::resolve(&env(home.path(), Some(&moved)), None).unwrap();
        assert_eq!(roots.config, moved);
        assert_eq!(roots.state, moved.join(".claude.json"));
        assert!(roots.config_from_env);
    }

    #[test]
    fn without_a_home_or_a_config_dir_there_is_nowhere_to_look() {
        let none = Env { cwd: PathBuf::from("/"), ..Env::default() };
        let error = Roots::resolve(&none, None).unwrap_err().to_string();
        assert!(error.contains("CLAUDE_CONFIG_DIR"), "{error}");
    }

    #[test]
    fn the_project_is_the_top_of_the_repository() {
        let home = tempfile::tempdir().unwrap();
        let repo = home.path().join("code/soup");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src/deep")).unwrap();
        let roots =
            Roots::resolve(&env(home.path(), None), Some(Path::new("code/soup/src/deep"))).unwrap();
        assert_eq!(roots.project, repo);
        // A folder in no repository is its own project.
        std::fs::create_dir_all(home.path().join("loose")).unwrap();
        let roots = Roots::resolve(&env(home.path(), None), Some(Path::new("loose"))).unwrap();
        assert_eq!(roots.project, home.path().join("loose"));
    }

    #[test]
    fn repositories_are_found_below_a_folder_but_not_inside_one() {
        let top = tempfile::tempdir().unwrap();
        for repo in ["a", "group/b", "group/deeper/c", "a/inner", ".hidden/d", "node_modules/e"] {
            std::fs::create_dir_all(top.path().join(repo).join(".git")).unwrap();
        }
        std::fs::create_dir_all(top.path().join("one/two/three/four/.git")).unwrap();
        let found = repos_under(top.path(), REPO_DEPTH);
        let names: Vec<String> = found
            .iter()
            .map(|path| path.strip_prefix(top.path()).unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a", "group/b", "group/deeper/c"]);
        // The folder itself may be the repository.
        assert_eq!(repos_under(&top.path().join("a"), REPO_DEPTH), [top.path().join("a")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_is_only_found_by_a_full_path_and_only_when_it_runs() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("claude");
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        let path = [PathBuf::from("relative"), dir.path().to_path_buf()];
        assert_eq!(find_program("claude", &path), None, "not executable yet");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_program("claude", &path), Some(tool));
        assert_eq!(find_program("claude", &[PathBuf::from(".")]), None);
    }

    #[test]
    fn extra_repositories_never_repeat_the_project() {
        let roots = Roots::at("/cfg", "/a").with_repos(["/a".into(), "/b".into(), "/b".into()]);
        assert_eq!(roots.projects(), [Path::new("/a"), Path::new("/b")]);
        let moved = roots.with_project("/b");
        assert_eq!(moved.projects(), [Path::new("/b")]);
    }
}
