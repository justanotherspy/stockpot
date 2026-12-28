//! The on-disk cache: a pull request's last report, whole raw job logs, action
//! tag lists and security reports. Advisory: callers re-validate the cheap
//! metadata before trusting it.
//!
//! It lives in `$XDG_CACHE_HOME/stockpot/shuck` (or `~/.cache/stockpot/shuck`),
//! apart from the Go tool's `~/.cache/shuck`; `STOCKPOT_CACHE_DIR` replaces
//! the whole path.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use color_eyre::eyre::{Result, WrapErr as _, bail, eyre};
use jiff::Timestamp;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use shuck_core::{
    files,
    model::{ActionTag, Report},
};

const FILE_NAME: &str = "cache.json";
const LOG_DIR: &str = "logs";
const ACTIONS_FILE: &str = "tags.json";
const SECURITY_FILE: &str = "alerts.json";
/// The most of one entry that is read back. A whole job log is the largest
/// thing kept, and the client reads at most half of this of one.
const MAX_ENTRY: u64 = 1 << 30;

/// Refuses an owner or repository that would step outside the cache.
fn safe_segment(s: &str) -> Result<()> {
    if s.is_empty() {
        bail!("empty path segment");
    }
    if s == "." || s.contains("..") || s.contains(['/', '\\', '\0']) {
        bail!("invalid path segment {s:?}");
    }
    Ok(())
}

/// The base directory of everything shuck keeps on disk.
///
/// # Errors
/// When neither `XDG_CACHE_HOME` nor `HOME` is usable.
pub fn base() -> Result<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("STOCKPOT_CACHE_DIR") {
        return Ok(dir);
    }
    if let Some(dir) = var("XDG_CACHE_HOME").filter(|d| d.is_absolute()) {
        return Ok(dir.join("stockpot").join("shuck"));
    }
    var("HOME").map(|h| h.join(".cache").join("stockpot").join("shuck")).ok_or_else(|| {
        eyre!("locate cache directory: neither $XDG_CACHE_HOME nor $HOME are defined")
    })
}

fn entry(root: &str, owner: &str, repo: &str) -> Result<PathBuf> {
    let base = base()?;
    safe_segment(owner)?;
    safe_segment(repo)?;
    Ok(base.join(root).join(owner).join(repo))
}

/// The cache directory of a pull request.
///
/// # Errors
/// When the owner or repository is not a plain name.
pub fn dir(owner: &str, repo: &str, pr: u64) -> Result<PathBuf> {
    Ok(entry("cache", owner, repo)?.join(pr.to_string()))
}

/// Creates `path`'s directory and writes it, both owner-only: the cache can
/// hold CI logs and security alerts.
///
/// The entry is replaced whole or not at all. A log written in place and cut
/// short (a full disk, a daemon stopped in the middle) would be served later
/// as the whole log, and its failure would be missing from it.
fn write_private(path: &Path, data: &[u8], what: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        let mut b = fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(parent).wrap_err_with(|| format!("create {what} dir"))?;
    }
    files::write_atomic(path, data).wrap_err_with(|| format!("write {what} {}", path.display()))
}

fn read(path: &Path, what: &str) -> Result<Option<Vec<u8>>> {
    files::read_regular(path, MAX_ENTRY).wrap_err_with(|| format!("read {what} {}", path.display()))
}

/// Reads JSON; a missing or corrupt file is a miss, not an error.
fn read_json<T: DeserializeOwned>(path: &Path, what: &str) -> Result<Option<T>> {
    Ok(read(path, what)?.and_then(|d| serde_json::from_slice(&d).ok()))
}

/// The cached report of a pull request, if there is one.
///
/// # Errors
/// When the entry exists and cannot be read.
pub fn load(owner: &str, repo: &str, pr: u64) -> Result<Option<Report>> {
    read_json(&dir(owner, repo, pr)?.join(FILE_NAME), "cache")
}

/// Writes the report of its pull request.
///
/// # Errors
/// When the entry cannot be written.
pub fn save(r: &Report) -> Result<()> {
    let path = dir(&r.pr.owner, &r.pr.repo, r.pr.number)?.join(FILE_NAME);
    write_private(&path, &serde_json::to_vec_pretty(r)?, "cache")
}

/// Where a job attempt's raw log is cached, written yet or not.
///
/// # Errors
/// When the owner or repository is not a plain name.
pub fn job_log_path(
    owner: &str,
    repo: &str,
    pr: u64,
    job_id: u64,
    attempt: u64,
) -> Result<PathBuf> {
    Ok(dir(owner, repo, pr)?.join(LOG_DIR).join(format!("{job_id}-{attempt}.log")))
}

/// Keeps a job attempt's whole raw log.
///
/// # Errors
/// When it cannot be written.
pub fn save_job_log(
    owner: &str,
    repo: &str,
    pr: u64,
    job_id: u64,
    attempt: u64,
    raw: &str,
) -> Result<()> {
    write_private(&job_log_path(owner, repo, pr, job_id, attempt)?, raw.as_bytes(), "log cache")
}

/// A job attempt's cached raw log, if there is one.
///
/// # Errors
/// When it exists and cannot be read.
pub fn load_job_log(
    owner: &str,
    repo: &str,
    pr: u64,
    job_id: u64,
    attempt: u64,
) -> Result<Option<String>> {
    let data = read(&job_log_path(owner, repo, pr, job_id, attempt)?, "log cache")?;
    Ok(data.map(|d| String::from_utf8_lossy(&d).into_owned()))
}

/// A cached list of an action's tags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedTags {
    /// The tags, in the API's order.
    pub tags: Vec<ActionTag>,
    /// The default branch commit the list was fetched at.
    pub default_sha: String,
    /// When it was fetched.
    pub fetched_at: Timestamp,
}

#[derive(Serialize, Deserialize)]
struct TagsRecord {
    owner: String,
    repo: String,
    fetched_at: Timestamp,
    default_sha: String,
    tags: Vec<ActionTag>,
}

/// The cache directory of an action repository's tags.
///
/// # Errors
/// When the owner or repository is not a plain name.
pub fn action_dir(owner: &str, repo: &str) -> Result<PathBuf> {
    entry("actions", owner, repo)
}

/// The cached tags of an action repository, if there are any.
///
/// # Errors
/// When the entry exists and cannot be read.
pub fn load_action_tags(owner: &str, repo: &str) -> Result<Option<CachedTags>> {
    let rec: Option<TagsRecord> =
        read_json(&action_dir(owner, repo)?.join(ACTIONS_FILE), "action cache")?;
    Ok(rec.map(|r| CachedTags {
        tags: r.tags,
        default_sha: r.default_sha,
        fetched_at: r.fetched_at,
    }))
}

/// Writes an action repository's tags, stamped now.
///
/// # Errors
/// When the entry cannot be written.
pub fn save_action_tags(
    owner: &str,
    repo: &str,
    default_sha: &str,
    tags: &[ActionTag],
) -> Result<()> {
    let rec = TagsRecord {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        fetched_at: Timestamp::now(),
        default_sha: default_sha.to_owned(),
        tags: tags.to_vec(),
    };
    let path = action_dir(owner, repo)?.join(ACTIONS_FILE);
    write_private(&path, &serde_json::to_vec_pretty(&rec)?, "action cache")
}

/// The cache directory of a repository's security alerts.
///
/// # Errors
/// When the owner or repository is not a plain name.
pub fn security_dir(owner: &str, repo: &str) -> Result<PathBuf> {
    entry("security", owner, repo)
}

#[derive(Serialize, Deserialize)]
struct SecurityRecord<R> {
    owner: String,
    repo: String,
    state: String,
    fetched_at: Timestamp,
    default_sha: String,
    report: R,
}

/// A cached security report for exactly this state filter, with the default
/// branch commit it was fetched at and when.
///
/// # Errors
/// When the entry exists and cannot be read.
pub fn load_security_report<R: DeserializeOwned>(
    owner: &str,
    repo: &str,
    state: &str,
) -> Result<Option<(R, String, Timestamp)>> {
    let path = security_dir(owner, repo)?.join(SECURITY_FILE);
    let rec: Option<SecurityRecord<R>> = read_json(&path, "security cache")?;
    Ok(rec.filter(|r| r.state == state).map(|r| (r.report, r.default_sha, r.fetched_at)))
}

/// Writes a security report, stamped now.
///
/// # Errors
/// When the entry cannot be written.
pub fn save_security_report<R: Serialize>(
    owner: &str,
    repo: &str,
    state: &str,
    report: &R,
    default_sha: &str,
) -> Result<()> {
    let rec = SecurityRecord {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        state: state.to_owned(),
        fetched_at: Timestamp::now(),
        default_sha: default_sha.to_owned(),
        report,
    };
    let path = security_dir(owner, repo)?.join(SECURITY_FILE);
    write_private(&path, &serde_json::to_vec_pretty(&rec)?, "security cache")
}

/// How long a pull request's logs stay at least.
const KEEP_LOGS: Duration = Duration::from_hours(24);

/// Removes entries not refreshed within `ttl`, except the directory `keep`
/// (the current target; an empty path keeps nothing).
///
/// A pull request entry is as old as the newest of its report and its cached
/// logs, and is kept for a day whatever `ttl` says: the monitor's events name
/// its logs.
///
/// # Errors
/// When there is no cache directory to work in.
pub fn purge(ttl: Duration, keep: impl AsRef<Path>) -> Result<()> {
    let base = base()?;
    let keep = keep.as_ref();
    let now = SystemTime::now();
    let sweep = |dir: &Path, newest: Option<SystemTime>, ttl: Duration| {
        let old = |n| now.checked_sub(ttl).is_some_and(|cutoff| n <= cutoff);
        if dir != keep && newest.is_some_and(old) {
            let _ = fs::remove_dir_all(dir);
        }
    };
    for repo in subdirs(&base.join("cache")).iter().flat_map(|o| subdirs(o)) {
        for pr in subdirs(&repo) {
            sweep(&pr, newest_entry_mod(&pr), ttl.max(KEEP_LOGS));
        }
    }
    for (root, record) in [("actions", ACTIONS_FILE), ("security", SECURITY_FILE)] {
        for repo in subdirs(&base.join(root)).iter().flat_map(|o| subdirs(o)) {
            sweep(&repo, modified(&repo.join(record)), ttl);
        }
    }
    Ok(())
}

/// The real directories directly under `dir`; a link is never followed.
fn subdirs(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .collect()
        },
    )
}

fn modified(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().filter(|m| !m.is_dir()).and_then(|m| m.modified().ok())
}

fn newest_entry_mod(entry: &Path) -> Option<SystemTime> {
    let logs = fs::read_dir(entry.join(LOG_DIR))
        .map_or_else(|_| Vec::new(), |rd| rd.flatten().map(|e| e.path()).collect::<Vec<_>>());
    logs.iter()
        .map(PathBuf::as_path)
        .chain([entry.join(FILE_NAME).as_path()])
        .filter_map(modified)
        .max()
}
