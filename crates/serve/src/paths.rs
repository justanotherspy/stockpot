//! Where the server keeps its files, and the one way a file is written.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

// Create a directory and its parents; new directories are private to the
// user. garlic's own, which makes `~/.garlic` the same way.
pub use garlic::files::create_private_dir;

/// `$XDG_DATA_HOME/stockpot/serve`, else `~/.local/share/stockpot/serve`.
/// `None` when neither `XDG_DATA_HOME` (absolute) nor a home is known.
#[must_use]
pub fn default_data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::home_dir()
                .filter(|h| !h.as_os_str().is_empty())
                .map(|h| h.join(".local").join("share"))
        })?;
    Some(base.join("stockpot").join("serve"))
}

/// Write `bytes` to `dir/name` so that a crash leaves the old file or the new
/// one, never half of one: a private temp file, fsync, rename, fsync the
/// directory.
///
/// garlic has a `write_atomic` of its own, and the two differ on purpose:
/// garlic's replaces a file a person may keep as a link (dotfiles) and follows
/// the link; this one writes a name inside a directory the server owns, and
/// syncs the directory, because a queued drop must survive a power cut.
///
/// # Errors
/// When any step fails; the temp file is removed then.
pub fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let temp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = write_synced(&temp, bytes).and_then(|()| fs::rename(&temp, dir.join(name)));
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    sync_dir(dir)
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Make a rename in `dir` durable (a no-op where directories cannot be synced).
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Remove temp files a crash left in `dir`, once they are an hour old (a
/// younger one may belong to a running `stockpot drop retry`).
pub fn sweep_temp_files(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') && name.ends_with(".tmp") && older_than(&entry, 3600) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Whether `entry` was last written more than `seconds` ago. A stamp in the
/// future (the clock moved) counts as old.
#[must_use]
pub fn older_than(entry: &fs::DirEntry, seconds: u64) -> bool {
    entry
        .metadata()
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().map_or(true, |age| age.as_secs() > seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_replaces_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        write_atomic(dir.path(), "a.json", b"one").unwrap();
        write_atomic(dir.path(), "a.json", b"two").unwrap();
        assert_eq!(fs::read(dir.path().join("a.json")).unwrap(), b"two");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn files_and_directories_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a/b");
        create_private_dir(&dir).unwrap();
        write_atomic(&dir, "x", b"x").unwrap();
        assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(dir.join("x")).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
