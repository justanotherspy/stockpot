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
    /// `PATH`, searched for the tools a module requires and handed to what is
    /// run. In WSL without the folders of Windows.
    pub path: Option<OsString>,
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
        Self {
            home: path("HOME"),
            state_home: path("XDG_STATE_HOME"),
            config_home: path("XDG_CONFIG_HOME"),
            path: var("PATH").map(|path| crate::system::linux_path(&path)),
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
        self.path
            .as_ref()
            .is_some_and(|path| std::env::split_paths(path).any(|d| is_executable(&d.join(tool))))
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
