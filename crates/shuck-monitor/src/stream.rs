//! The marker a running `shuck monitor stream` leaves behind, which gives a
//! second stream on one tree an identity of its own and tells a hook when the
//! session's feed began.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use color_eyre::Result;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::{
    git::{resolve_git_dir, resolve_tree},
    store::{Paths, ensure_dir, read_json, short_hash, since, write_json},
    watch::Watch,
};

/// How old a heartbeat may be. A stream beats at least every 30 seconds.
const STALE_AFTER: SignedDuration = SignedDuration::from_secs(3 * 60);

/// One stream's claim on a working tree.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Marker {
    watch: String,
    path: String,
    consumer: String,
    pid: u32,
    heartbeat: Option<Timestamp>,
    /// Where the stream's cursor started, plus one; zero is "not known".
    origin: u64,
}

impl Marker {
    fn live(&self) -> bool {
        self.heartbeat.is_some_and(|at| since(Timestamp::now(), at) < STALE_AFTER)
            && process_alive(self.pid)
    }
}

/// Whether a process exists.
fn process_alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        return Path::new(&format!("/proc/{pid}")).exists();
    }
    let probe = std::process::Command::new("ps").args(["-p", &pid.to_string()]).output();
    // Without an answer the heartbeat alone decides.
    probe.map_or(true, |out| out.status.success())
}

/// The consumer id a stream over this watch reads with: derived from the tree,
/// so a restarted stream resumes, and prefixed so it is never a session's own.
#[must_use]
pub fn stream_consumer(watch_id: &str) -> String {
    format!("stream:{watch_id}")
}

/// [`stream_consumer`], or an identity for this process alone when another live
/// stream already serves the tree: two on one cursor would split the feed.
#[must_use]
pub fn stream_identity(state_dir: &Path, watch: &Watch) -> String {
    let base = stream_consumer(&watch.id);
    let taken = markers(state_dir).into_iter().any(|(_, m)| m.watch == watch.id && m.live());
    if taken { format!("{base}#{}", std::process::id()) } else { base }
}

fn markers(state_dir: &Path) -> Vec<(PathBuf, Marker)> {
    let dir = Paths::new(state_dir).streams;
    let files = fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path());
    files.filter_map(|p| read_json(&p).ok().map(|m| (p, m))).collect()
}

/// A running stream's hold on its marker, released on drop.
#[derive(Debug)]
pub struct Stream {
    file: PathBuf,
    marker: Mutex<Marker>,
}

impl Stream {
    /// Claims the tree for this process, clearing the claims of dead ones.
    ///
    /// # Errors
    /// When the markers' directory cannot be made or the marker cannot be
    /// written.
    pub fn begin(state_dir: &Path, watch: &Watch, consumer: &str) -> Result<Self> {
        for (file, _) in markers(state_dir).into_iter().filter(|(_, m)| !m.live()) {
            let _ = fs::remove_file(file);
        }
        let dir = Paths::new(state_dir).streams;
        ensure_dir(&dir)?;
        let pid = std::process::id();
        let file = dir.join(format!("{}-{pid}.json", short_hash(&watch.id)));
        let marker = Marker {
            watch: watch.id.clone(),
            path: watch.path.clone(),
            consumer: consumer.to_owned(),
            pid,
            heartbeat: Some(Timestamp::now()),
            origin: 0,
        };
        write_json(&file, &marker)?;
        Ok(Self { file, marker: Mutex::new(marker) })
    }

    fn update(&self, change: impl FnOnce(&mut Marker)) {
        let mut marker = self.marker.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut marker);
        marker.heartbeat = Some(Timestamp::now());
        let _ = write_json(&self.file, &*marker);
    }

    /// Records where the stream's cursor started: the only durable trace of when
    /// this session began, for a hook that first fires an hour in.
    pub fn set_origin(&self, cursor: u64) {
        self.update(|m| m.origin = cursor.saturating_add(1));
    }

    /// Says the stream is still reading.
    pub fn beat(&self) {
        self.update(|_| ());
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
    }
}

/// Where the earliest live stream over `dir`'s tree started reading.
#[must_use]
pub fn stream_origin(state_dir: &Path, dir: &Path) -> Option<u64> {
    let serving = markers(state_dir).into_iter().map(|(_, m)| m);
    serving
        .filter(|m| m.origin > 0 && m.live() && same_tree(&m.path, dir))
        .map(|m| m.origin.saturating_sub(1))
        .min()
}

/// Whether a live stream is delivering for the tree `dir` is in.
#[must_use]
pub fn stream_serves(state_dir: &Path, dir: &Path) -> bool {
    markers(state_dir).into_iter().any(|(_, m)| m.live() && same_tree(&m.path, dir))
}

/// Whether two directories are one checkout. Containment alone would call every
/// worktree kept inside the main checkout its parent, so the git directory has
/// to agree too.
fn same_tree(streamed: &str, dir: &Path) -> bool {
    let a = PathBuf::from(resolve_tree(streamed));
    let b = PathBuf::from(resolve_tree(&dir.to_string_lossy()));
    if a == b {
        return true;
    }
    if !a.starts_with(&b) && !b.starts_with(&a) {
        return false;
    }
    match (resolve_git_dir(&a), resolve_git_dir(&b)) {
        (Ok(one), Ok(other)) => one == other,
        (Err(_), Err(_)) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        testing::{checkout, write},
        watch::parse_watch_spec,
    };

    #[test]
    fn a_second_stream_on_one_tree_reads_with_its_own_cursor() {
        let (state, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        checkout(repo.path(), "o", "r", "main");
        let watch = parse_watch_spec(&[], repo.path()).unwrap();
        let base = stream_consumer(&watch.id);
        assert_eq!(stream_identity(state.path(), &watch), base);

        let first = Stream::begin(state.path(), &watch, &base).unwrap();
        let own = format!("{base}#{}", std::process::id());
        assert_eq!(stream_identity(state.path(), &watch), own);
        assert!(stream_serves(state.path(), repo.path()));
        assert_eq!(stream_origin(state.path(), repo.path()), None);
        first.set_origin(0);
        assert_eq!(stream_origin(state.path(), repo.path()), Some(0));
        drop(first);
        assert!(!stream_serves(state.path(), repo.path()));
        assert_eq!(stream_identity(state.path(), &watch), base);
    }

    #[test]
    fn a_stream_in_the_main_checkout_does_not_serve_a_worktree_inside_it() {
        let (state, repo) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        checkout(repo.path(), "o", "r", "main");
        let tree = repo.path().join(".claude/worktrees/w");
        write(&repo.path().join(".git/worktrees/w/HEAD"), "ref: refs/heads/w\n");
        write(&repo.path().join(".git/worktrees/w/commondir"), "../..\n");
        let gitdir = repo.path().join(".git/worktrees/w");
        write(&tree.join(".git"), &format!("gitdir: {}\n", gitdir.display()));
        fs::create_dir_all(repo.path().join("src")).unwrap();

        let watch = parse_watch_spec(&[], repo.path()).unwrap();
        let _stream = Stream::begin(state.path(), &watch, "c").unwrap();
        assert!(!stream_serves(state.path(), &tree));
        assert!(stream_serves(state.path(), &repo.path().join("src")));
    }

    #[test]
    fn a_dead_process_or_an_old_heartbeat_claims_nothing() {
        let now = Timestamp::now();
        let old = now.checked_sub(SignedDuration::from_mins(4)).unwrap();
        let marker = |pid, at| Marker { pid, heartbeat: Some(at), ..Marker::default() };
        assert!(marker(std::process::id(), now).live());
        assert!(!marker(std::process::id(), old).live());
        assert!(!marker(4_000_000_000, now).live());
    }
}
