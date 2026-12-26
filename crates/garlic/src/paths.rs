//! Filesystem path resolution for garlic's runtime files.
//!
//! All garlic state lives under a single directory, normally `~/.garlic`. The
//! `GARLIC_DIR` environment variable overrides this — production users can
//! relocate it, and tests point it at a temp directory so they never touch the
//! real `~/.garlic/`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Locations of garlic's config, state, and version-cache files.
#[derive(Clone, Debug)]
pub struct Paths {
    dir: PathBuf,
}

impl Paths {
    /// Resolve paths from the environment: `$GARLIC_DIR` if it is an absolute
    /// path, else `$HOME/.garlic`.
    pub fn resolve() -> Paths {
        let dir =
            absolute(std::env::var_os("GARLIC_DIR")).unwrap_or_else(|| home_dir().join(".garlic"));
        Paths { dir }
    }

    /// Build paths rooted at an explicit directory (used by tests).
    pub fn with_dir(dir: impl Into<PathBuf>) -> Paths {
        Paths { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn config(&self) -> PathBuf {
        self.dir.join("config.toml")
    }

    pub fn state(&self) -> PathBuf {
        self.dir.join("state.toml")
    }

    /// Held while the state is read, changed and written. A file of its own,
    /// because `state.toml` is replaced by every write.
    pub fn state_lock(&self) -> PathBuf {
        self.dir.join("state.lock")
    }

    pub fn version_cache(&self) -> PathBuf {
        self.dir.join("version_cache.toml")
    }
}

/// Locations of the Claude Code files garlic's `setup` touches.
#[derive(Clone, Debug)]
pub struct ClaudePaths {
    dir: PathBuf,
}

impl ClaudePaths {
    /// Resolve `~/.claude` (honoring `$CLAUDE_HOME` for tests).
    pub fn resolve() -> ClaudePaths {
        let dir =
            absolute(std::env::var_os("CLAUDE_HOME")).unwrap_or_else(|| home_dir().join(".claude"));
        ClaudePaths { dir }
    }

    /// Build paths rooted at an explicit `.claude` directory (used by tests).
    pub fn with_dir(dir: impl Into<PathBuf>) -> ClaudePaths {
        ClaudePaths { dir: dir.into() }
    }

    pub fn settings(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    pub fn commands_dir(&self) -> PathBuf {
        self.dir.join("commands")
    }

    pub fn claude_md(&self) -> PathBuf {
        self.dir.join("CLAUDE.md")
    }
}

/// `value` as a directory, unless it is empty or relative: that would mean
/// whatever folder garlic happens to run in, such as a checkout.
fn absolute(value: Option<OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|dir| dir.is_absolute())
}

fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_or_relative_directory_is_ignored() {
        assert_eq!(absolute(None), None);
        for relative in ["", ".", "state", "../x"] {
            assert_eq!(absolute(Some(relative.into())), None, "{relative:?}");
        }
        let dir = std::env::temp_dir();
        assert_eq!(absolute(Some(dir.clone().into())), Some(dir));
    }
}
