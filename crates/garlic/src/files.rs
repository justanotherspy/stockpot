//! The one way garlic writes a file it must not lose.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

/// Replace `path` so that a crash or a full disk leaves the old file or the new
/// one, never part of one: a private temp file, fsync, rename. A link is
/// followed, so a file kept elsewhere (dotfiles) stays a link.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = resolve(path);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(&path).map_err(|e| e.error)?;
    Ok(())
}

/// The file itself when `path` is a link, one that dangles included.
fn resolve(path: &Path) -> PathBuf {
    if let Ok(file) = path.canonicalize() {
        return file;
    }
    match (path.parent(), path.read_link()) {
        (Some(dir), Ok(to)) => dir.join(to),
        _ => path.to_path_buf(),
    }
}

/// Create `dir` and its parents; new directories are private to the user. One
/// that is already there keeps its mode: `GARLIC_DIR` may name a shared one.
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Move a file that could not be parsed to `<name>.damaged-<n>`, where a person
/// can still get at what is in it.
pub fn set_aside(path: &Path) -> io::Result<()> {
    let mut n = 1_u32;
    let aside = loop {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".damaged-{n}"));
        let name = PathBuf::from(name);
        if fs::symlink_metadata(&name).is_err() {
            break name;
        }
        n += 1;
    };
    fs::rename(path, aside)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link() {
        let tmp = TempDir::new().unwrap();
        let link = tmp.path().join("link");
        for target in ["there", "dangling"] {
            let file = tmp.path().join(target);
            if target == "there" {
                fs::write(&file, "old").unwrap();
            }
            std::os::unix::fs::symlink(target, &link).unwrap();
            write_atomic(&link, b"new").unwrap();
            assert!(link.is_symlink());
            assert_eq!(fs::read(&file).unwrap(), b"new");
            fs::remove_file(&link).unwrap();
        }
    }

    #[test]
    fn a_failed_write_leaves_the_file_and_no_temp_file() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("taken");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("inside"), "kept").unwrap();
        assert!(write_atomic(&path, b"new").is_err());
        assert_eq!(fs::read(path.join("inside")).unwrap(), b"kept");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_second_damaged_file_does_not_replace_the_first() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("state.toml");
        for text in ["one", "two"] {
            fs::write(&path, text).unwrap();
            set_aside(&path).unwrap();
        }
        let read = |n: u32| fs::read(tmp.path().join(format!("state.toml.damaged-{n}"))).unwrap();
        assert_eq!((read(1), read(2)), (b"one".to_vec(), b"two".to_vec()));
    }
}
