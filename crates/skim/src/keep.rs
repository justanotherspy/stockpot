//! The small files skim keeps between runs: where they live, and the one
//! way they are written.
//!
//! A file is written whole to a temporary file beside it and renamed into
//! place, so a reader never sees half of one, and it keeps the mode it had.

use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

/// The directory for what stockpot keeps: `$XDG_STATE_HOME/stockpot` when
/// that is an absolute path, else `~/.local/state/stockpot`. The same place
/// the screen keeps its own notes in.
#[must_use]
pub fn state_dir(state_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    state_home
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|h| h.join(".local").join("state")))
        .map(|dir| dir.join("stockpot"))
}

/// [`state_dir`] for the person at the keyboard, from the environment.
#[must_use]
pub fn state_dir_env() -> Option<PathBuf> {
    let dir = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    state_dir(dir("XDG_STATE_HOME"), dir("HOME"))
}

#[cfg(unix)]
fn private(file: &fs::File, like: Option<&fs::Metadata>) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = like.map_or(0o600, |meta| meta.permissions().mode() & 0o777);
    file.set_permissions(fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn private(_file: &fs::File, _like: Option<&fs::Metadata>) -> io::Result<()> {
    Ok(())
}

/// Writes `text` as the whole of `path`: to a temporary file in the same
/// directory, then renamed over it.
///
/// A file that was there keeps its mode; a new one is readable by its
/// owner only. The directory is made when it is missing.
///
/// # Errors
/// When the directory cannot be made or the file cannot be written.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("the file has no directory"))?;
    fs::create_dir_all(dir)?;
    let name = path.file_name().ok_or_else(|| io::Error::other("the file has no name"))?;
    let mut temp_name = std::ffi::OsString::from(".");
    temp_name.push(name);
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp = dir.join(temp_name);
    let before = fs::metadata(path).ok();
    let written = (|| {
        let mut file = fs::File::create(&temp)?;
        private(&file, before.as_ref())?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if written.is_err() {
        // What is left of a write that failed is of no use to anyone.
        let _ = fs::remove_file(&temp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_directory_follows_xdg_and_falls_back_to_home() {
        let home = Some(PathBuf::from("/home/you"));
        assert_eq!(
            state_dir(Some("/var/state".into()), home.clone()),
            Some(PathBuf::from("/var/state/stockpot"))
        );
        // A relative XDG value is not a place: the specification says to ignore it.
        assert_eq!(
            state_dir(Some("state".into()), home.clone()),
            Some(PathBuf::from("/home/you/.local/state/stockpot"))
        );
        assert_eq!(state_dir(None, home), Some(PathBuf::from("/home/you/.local/state/stockpot")));
        assert_eq!(state_dir(None, None), None);
    }

    #[test]
    fn a_write_replaces_the_whole_file_and_leaves_nothing_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep").join("note.json");
        write(&path, "one").unwrap();
        write(&path, "two").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "two");
        let beside: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(beside, ["note.json"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_new_file_is_private_and_an_old_one_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.json");
        write(&path, "one").unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        write(&path, "two").unwrap();
        assert_eq!(mode(&path), 0o640);
    }
}
