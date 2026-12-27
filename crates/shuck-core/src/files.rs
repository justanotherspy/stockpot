//! The two careful ways shuck touches a file: a bounded read that only ever
//! opens a regular file, and a write that lands whole or not at all.
//!
//! A checkout is not the person's own file. An unpacked archive can hold a
//! FIFO where git keeps `HEAD`, or a link to `/dev/zero` where it keeps
//! `config`, and the monitor reads those on a timer. So every read of a file
//! shuck did not write goes through [`read_regular`], with a limit.

use std::{
    ffi::OsString,
    fmt, fs,
    io::{self, Read as _, Write as _},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

/// `O_NONBLOCK`, with which [`read_regular`] opens: an open that would wait
/// (a FIFO with no writer) returns at once, and a regular file reads as it
/// always does. Spelt per platform, there being no `libc` here. On a Unix not
/// listed it is 0, and the check before the open is the only guard.
#[cfg(any(target_os = "linux", target_os = "android"))]
const O_NONBLOCK: i32 = if cfg!(any(
    target_arch = "mips",
    target_arch = "mips32r6",
    target_arch = "mips64",
    target_arch = "mips64r6"
)) {
    0o200
} else if cfg!(any(target_arch = "sparc", target_arch = "sparc64")) {
    0x4000
} else {
    0o4000
};
#[cfg(any(
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(all(
    unix,
    not(any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))
))]
const O_NONBLOCK: i32 = 0;

/// Why [`read_regular`] did not hand a file over.
#[derive(Debug)]
pub enum Refused {
    /// A directory, a FIFO, a socket or a device.
    NotRegular,
    /// Longer than this many bytes.
    TooLarge(u64),
    /// What the operating system said.
    Io(io::Error),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRegular => f.write_str("not a regular file"),
            Self::TooLarge(limit) => write!(f, "larger than {limit} bytes"),
            Self::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Refused {}

/// The regular file at `path` and its length, or `None` when nothing is there.
/// For a caller that reads a line at a time; it sets its own limit.
///
/// The path is checked first, so a FIFO or a device found there is never
/// opened. Whoever can write the directory can still swap one in between the
/// check and the open, so the open does not wait (`O_NONBLOCK`) and what it
/// opened is checked again through the handle. A link is followed.
///
/// # Errors
/// [`Refused`]: the path is not a regular file, or could not be opened.
pub fn open_regular(path: &Path) -> Result<Option<(fs::File, u64)>, Refused> {
    let regular = |found: io::Result<fs::Metadata>| match found {
        Ok(meta) if meta.is_file() => Ok(Some(meta.len())),
        Ok(_) => Err(Refused::NotRegular),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Refused::Io(e)),
    };
    if regular(fs::metadata(path))?.is_none() {
        return Ok(None);
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Refused::Io(e)),
    };
    Ok(regular(file.metadata())?.map(|len| (file, len)))
}

/// The whole regular file at `path`, when it is at most `limit` bytes.
/// `Ok(None)` when nothing is there.
///
/// # Errors
/// [`Refused`]: the path is not a regular file, the file is longer than
/// `limit`, or it could not be read.
pub fn read_regular(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, Refused> {
    let Some((file, len)) = open_regular(path)? else { return Ok(None) };
    if len > limit {
        return Err(Refused::TooLarge(limit));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    // The length was true a moment ago. The file can still grow under the read.
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes).map_err(Refused::Io)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(Refused::TooLarge(limit));
    }
    Ok(Some(bytes))
}

/// [`read_regular`] as text. Bytes that are not UTF-8 become U+FFFD.
///
/// # Errors
/// As [`read_regular`].
pub fn read_text(path: &Path, limit: u64) -> Result<Option<String>, Refused> {
    Ok(read_regular(path, limit)?.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
}

/// Writes `data` to `path` so that a reader finds the old file or the new one
/// and never a part of either.
///
/// The bytes go to a new file beside `path`, readable by its owner only, which
/// is then renamed over `path`. A process killed half way, or a full disk,
/// leaves `path` as it was.
///
/// # Errors
/// When the temporary file cannot be created or written, or the rename fails.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path names no file"))?;
    let mut tmp_name = OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".tmp{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let tmp = path.with_file_name(tmp_name);

    // A name left behind by a dead process with this id is not ours to write
    // through: unlink it, then create the file anew, which follows no link.
    let _ = fs::remove_file(&tmp);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let written = options
        .open(&tmp)
        .and_then(|mut file| file.write_all(data))
        .and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_regular_file_is_read_up_to_its_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("f");
        assert!(read_regular(&path, 8).unwrap().is_none());
        fs::write(&path, b"12345678").unwrap();
        assert_eq!(read_regular(&path, 8).unwrap().unwrap(), b"12345678");
        assert_eq!(read_text(&path, 100).unwrap().unwrap(), "12345678");
        fs::write(&path, b"123456789").unwrap();
        assert!(matches!(read_regular(&path, 8), Err(Refused::TooLarge(8))));
        assert!(matches!(read_regular(tmp.path(), 8), Err(Refused::NotRegular)));
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_or_a_device_is_refused_without_waiting() {
        let tmp = tempfile::tempdir().unwrap();
        let fifo = tmp.path().join("fifo");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if made.is_ok_and(|s| s.success()) {
            // Reading a FIFO with no writer would never come back.
            assert!(matches!(read_regular(&fifo, 8), Err(Refused::NotRegular)));
            let link = tmp.path().join("to-fifo");
            std::os::unix::fs::symlink(&fifo, &link).unwrap();
            assert!(matches!(read_regular(&link, 8), Err(Refused::NotRegular)));
        }
        if Path::new("/dev/zero").exists() {
            let link = tmp.path().join("zero");
            std::os::unix::fs::symlink("/dev/zero", &link).unwrap();
            assert!(matches!(read_regular(&link, 8), Err(Refused::NotRegular)));
        }
    }

    #[test]
    fn a_write_replaces_the_file_whole_and_leaves_nothing_beside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.json");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two, longer").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two, longer");
        let names: Vec<_> =
            fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["state.json"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn a_write_that_cannot_land_leaves_the_old_file_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("log");
        write_atomic(&path, b"whole").unwrap();
        // The rename cannot replace a directory with a file.
        let dir = tmp.path().join("taken");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("inside"), b"x").unwrap();
        assert!(write_atomic(&dir, b"new").is_err());
        assert!(dir.join("inside").exists());
        assert_eq!(fs::read(&path).unwrap(), b"whole");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2, "no temporary file is left");
    }
}
