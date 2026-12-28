//! The environment variables devup reads, gathered once so that tests can
//! hand in their own.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use color_eyre::eyre::{Result, eyre};

/// The parts of the process environment devup depends on. An empty variable
/// counts as unset, like the shell's `${VAR:-default}`.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `HOME`.
    pub home: Option<PathBuf>,
    /// `XDG_STATE_HOME`.
    pub state_home: Option<PathBuf>,
    /// `XDG_CONFIG_HOME`.
    pub config_home: Option<PathBuf>,
    /// `XDG_DATA_HOME`.
    pub data_home: Option<PathBuf>,
    /// `NVM_DIR`.
    pub nvm_dir: Option<PathBuf>,
    /// `GOPATH`.
    pub gopath: Option<PathBuf>,
    /// `PATH`, searched for the tools a module requires and handed to what is
    /// run. In WSL without the folders of Windows, on a Mac with Homebrew's, and
    /// with the folders that installers put programs in.
    pub path: Option<OsString>,
    /// `PATH` as it was given, for telling which tools a terminal finds.
    pub given_path: Option<OsString>,
    /// `DEVUP_MANIFEST`: a manifest file that wins over every other.
    pub manifest: Option<PathBuf>,
    /// `DEVUP_DIR`: a devup checkout to read (and self-update).
    pub dir: Option<PathBuf>,
    /// `DEVUP_SELF_UPDATED=1`: this run must not pull.
    pub self_updated: bool,
}

impl Env {
    /// Reads the process environment.
    #[must_use]
    pub fn from_process() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let path = |name: &str| var(name).map(PathBuf::from);
        let home = path("HOME");
        Self {
            path: var("PATH").map(|path| {
                let path = crate::system::with_brew(&crate::system::linux_path(&path));
                crate::system::with_installed(&path, home.as_deref())
            }),
            given_path: var("PATH"),
            home,
            state_home: path("XDG_STATE_HOME"),
            config_home: path("XDG_CONFIG_HOME"),
            data_home: path("XDG_DATA_HOME"),
            nvm_dir: path("NVM_DIR"),
            gopath: path("GOPATH"),
            manifest: path("DEVUP_MANIFEST"),
            dir: path("DEVUP_DIR"),
            self_updated: var("DEVUP_SELF_UPDATED").is_some_and(|value| value == "1"),
        }
    }

    /// Where the cadence stamps live: `${XDG_STATE_HOME:-~/.local/state}/devup`.
    ///
    /// # Errors
    ///
    /// When neither `XDG_STATE_HOME` nor `HOME` is set.
    pub fn state_dir(&self) -> Result<PathBuf> {
        let base = match (&self.state_home, &self.home) {
            (Some(state), _) => state.clone(),
            (None, Some(home)) => home.join(".local/state"),
            (None, None) => return Err(eyre!("HOME is not set")),
        };
        Ok(base.join("devup"))
    }

    /// The user's own manifest: `${XDG_CONFIG_HOME:-~/.config}/stockpot/devup.json`.
    #[must_use]
    pub fn user_manifest(&self) -> Option<PathBuf> {
        let base =
            self.config_home.clone().or_else(|| self.home.as_ref().map(|h| h.join(".config")))?;
        Some(base.join("stockpot/devup.json"))
    }

    /// A place as the manifest writes one: `~/x`, `$DATA/x` for
    /// `${XDG_DATA_HOME:-~/.local/share}/x`, `$NVM/x` for
    /// `${NVM_DIR:-~/.nvm}/x`, `$GOPATH/x` for the one Go goes by, or a full path. `None` when it cannot be told.
    #[must_use]
    pub fn place(&self, text: &str) -> Option<PathBuf> {
        let (root, rest) = text.split_once('/')?;
        let under_home = |dir: &str| self.home.as_ref().map(|home| home.join(dir));
        let root = match root {
            "" => PathBuf::from("/"),
            "~" => self.home.clone()?,
            "$DATA" => self.data_home.clone().or_else(|| under_home(".local/share"))?,
            "$NVM" => self.nvm_dir.clone().or_else(|| under_home(".nvm"))?,
            "$GOPATH" => {
                self.gopath.clone().or_else(|| self.go_env_gopath()).or_else(|| under_home("go"))?
            }
            _ => return None,
        };
        Some(root.join(rest))
    }

    /// The `GOPATH` that `go env -w` wrote down. On a Mac Go keeps that in the
    /// library folder, whatever `XDG_CONFIG_HOME` says.
    fn go_env_gopath(&self) -> Option<PathBuf> {
        let home = |dir: &str| self.home.as_ref().map(|home| home.join(dir));
        let config = if crate::system::mac() {
            home("Library/Application Support")
        } else {
            self.config_home.clone().or_else(|| home(".config"))
        };
        let text = std::fs::read_to_string(config?.join("go/env")).ok()?;
        let value = text.lines().find_map(|line| line.strip_prefix("GOPATH="))?.trim();
        (!value.is_empty()).then(|| value.into())
    }

    /// A path for people: `~` for the home directory.
    #[must_use]
    pub fn show(&self, path: &Path) -> String {
        match self.home.as_ref().and_then(|home| path.strip_prefix(home).ok()) {
            Some(rest) => format!("~/{}", rest.display()),
            None => path.display().to_string(),
        }
    }

    /// Whether `tool` is an executable on `PATH` (or, with a slash in it, an
    /// executable file). The same question as the shell's `command -v`, except
    /// that builtins and functions do not count.
    #[must_use]
    pub fn has_tool(&self, tool: &str) -> bool {
        if tool.is_empty() {
            return false;
        }
        if tool.contains('/') {
            return is_executable(Path::new(tool));
        }
        self.find(tool).is_some()
    }

    /// Whether the `tool` that runs is one Homebrew installed: its programs
    /// are links into `Cellar`, those of an app into `Caskroom`.
    #[must_use]
    pub fn from_brew(&self, tool: &str) -> bool {
        self.find(tool).and_then(|path| path.canonicalize().ok()).is_some_and(|path| {
            path.components().any(|part| {
                let part = part.as_os_str();
                part == "Cellar" || part == "Caskroom"
            })
        })
    }

    /// The first executable called `tool` on `PATH`.
    #[must_use]
    pub fn find(&self, tool: &str) -> Option<PathBuf> {
        std::env::split_paths(self.path.as_ref()?)
            .map(|dir| dir.join(tool))
            .find(|file| is_executable(file))
    }
}

/// Whether `path` is a file its mode lets someone execute.
#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Whether `path` is a file.
#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}
