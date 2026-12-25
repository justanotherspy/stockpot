//! Where the monitor keeps its state, how it writes it, and the cadence constants.

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use color_eyre::{
    Result,
    eyre::{WrapErr as _, eyre},
};
use jiff::{SignedDuration, Timestamp};
use serde::{Serialize, de::DeserializeOwned};

/// Paces polling while a run is still in flight.
pub const ACTIVE_INTERVAL: SignedDuration = SignedDuration::from_secs(12);
/// Paces polling for an open PR whose checks are all terminal.
pub const IDLE_INTERVAL: SignedDuration = SignedDuration::from_secs(90);
/// Paces polling for a merged or closed PR.
pub const DORMANT_INTERVAL: SignedDuration = SignedDuration::from_secs(5 * 60);
/// Caps the exponential backoff applied after poll errors.
pub const MAX_BACKOFF: SignedDuration = SignedDuration::from_secs(15 * 60);
/// The remaining REST quota below which every interval doubles.
pub const LOW_RATE_THRESHOLD: u64 = 500;
/// How often a tree watch that has not found a pull request asks again.
pub const RESOLVE_INTERVAL: SignedDuration = SignedDuration::from_secs(60);
/// Caps how long one blocking events read may hold a connection and a thread.
pub const MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// How long a target's poll state survives after the last watch leaves it. It
/// exists so one failed PR lookup does not forget what was already reported.
pub const TARGET_GRACE: SignedDuration = SignedDuration::from_secs(5 * 60);
/// How long a watch survives with no client asking how things stand.
pub const DEFAULT_WATCH_TTL: SignedDuration = SignedDuration::from_secs(12 * 60 * 60);

/// The monitor's state directory, created `0700` if needed. It sits under the
/// same overridable base as the inspection cache.
pub fn dir() -> Result<PathBuf> {
    let dir = shuck_gh::cache::base()?.join("monitor");
    ensure_dir(&dir).wrap_err("create monitor directory")?;
    Ok(dir)
}

/// Creates `dir` and its parents, readable only by its owner: the journal holds
/// CI logs and review comments from private repositories, and the directory's
/// mode is the only thing guarding the socket.
pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        builder.mode(0o700);
        builder.create(dir)?;
        let mode = fs::metadata(dir)?.permissions().mode();
        if mode & 0o077 != 0 {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

/// The files the daemon owns inside its directory.
#[derive(Debug, Clone)]
pub struct Paths {
    /// The state directory itself.
    pub dir: PathBuf,
    /// How clients dial. A hint, never a promise.
    pub endpoint: PathBuf,
    /// The append-only event log.
    pub journal: PathBuf,
    /// The per-consumer delivery cursors.
    pub cursors: PathBuf,
    /// The persisted watch set.
    pub watches: PathBuf,
    /// The per-target poll state.
    pub targets: PathBuf,
    /// The per-tree pin scan state.
    pub pins: PathBuf,
    /// The per-repository pin findings already reported.
    pub pin_repos: PathBuf,
    /// The daemon's own diagnostic log.
    pub log: PathBuf,
    /// The unix socket. Binding it is the lock.
    pub socket: PathBuf,
    /// One state file per watched checkout, for status lines.
    pub standings: PathBuf,
    /// One marker per running stream.
    pub streams: PathBuf,
}

impl Paths {
    /// Names every file inside `dir`.
    #[must_use]
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            endpoint: dir.join("endpoint.json"),
            journal: dir.join("events.jsonl"),
            cursors: dir.join("cursors.json"),
            watches: dir.join("watches.json"),
            targets: dir.join("targets.json"),
            pins: dir.join("pins.json"),
            pin_repos: dir.join("pinrepos.json"),
            log: dir.join("daemon.log"),
            socket: dir.join("daemon.sock"),
            standings: dir.join("standings"),
            streams: dir.join("streams"),
        }
    }
}

/// Opens a file for appending or creating, owner-readable only.
pub fn open_append(path: &Path) -> std::io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Writes `data` through a temporary file in the same directory and a rename,
/// so a reader sees the previous contents or the new ones and never a half.
pub fn write_file_atomic(path: &Path, data: &[u8]) -> Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().ok_or_else(|| eyre!("{} has no parent", path.display()))?;
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let tmp = parent.join(format!(
        ".{name}.tmp{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let written = opts.open(&tmp).and_then(|mut f| f.write_all(data));
    if let Err(err) = written.and_then(|()| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(err).wrap_err_with(|| format!("write {}", path.display()));
    }
    Ok(())
}

/// Decodes a JSON file. A missing file is an error like any other.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let raw = fs::read(path).wrap_err_with(|| format!("read {}", path.display()))?;
    serde_json::from_slice(&raw).wrap_err_with(|| format!("parse {}", path.display()))
}

/// Writes a value as indented JSON, atomically.
pub fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    let mut raw =
        serde_json::to_vec_pretty(value).wrap_err_with(|| format!("encode {}", path.display()))?;
    raw.push(b'\n');
    write_file_atomic(path, &raw)
}

/// `at + d`, or `at` when that is out of range.
#[must_use]
pub fn after(at: Timestamp, d: SignedDuration) -> Timestamp {
    at.checked_add(d).unwrap_or(at)
}

/// How long after `earlier` `later` is.
#[must_use]
pub fn since(later: Timestamp, earlier: Timestamp) -> SignedDuration {
    later.duration_since(earlier)
}

/// "1 change" / "4 changes" for a regular noun.
#[must_use]
pub fn count(n: usize, noun: &str) -> String {
    if n == 1 { format!("1 {noun}") } else { format!("{n} {noun}s") }
}

/// The first 16 hex digits of a string's SHA-256: a file name for something
/// that cannot be one.
#[must_use]
pub fn short_hash(s: &str) -> String {
    use std::fmt::Write as _;

    use sha2::{Digest as _, Sha256};
    let mut out = String::with_capacity(16);
    for b in Sha256::digest(s.as_bytes()).iter().take(8) {
        let _ = write!(out, "{b:02x}");
    }
    out
}
