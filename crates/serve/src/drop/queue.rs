//! The durable queue: one JSON file per payload.
//!
//! `queue/<id>.json` waits, `dead/<id>.json` failed too often, and an empty
//! `posted/<id>` says that a payload reached Slack, so that a duplicate is
//! never posted again. Files are written with [`write_atomic`], so a restart
//! loses nothing.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde::{Deserialize, Serialize};

use super::schema::Payload;
use crate::paths::{create_private_dir, older_than, sweep_temp_files, write_atomic};

/// How long a posted marker is kept, in seconds.
pub const POSTED_TTL: u64 = 24 * 3600;

/// A queued payload and its delivery history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// What to post.
    #[serde(flatten)]
    pub payload: Payload,
    /// Failed deliveries so far.
    #[serde(default)]
    pub attempts: u32,
    /// Not to be tried before this time, Unix seconds.
    #[serde(default)]
    pub not_before: u64,
}

impl Entry {
    /// An untried entry for `payload`.
    #[must_use]
    pub const fn new(payload: Payload) -> Self {
        Self { payload, attempts: 0, not_before: 0 }
    }
}

/// The queue's directories under one data directory.
#[derive(Debug)]
pub struct Queue {
    // Each of the three is named for the directory it is.
    #[allow(clippy::struct_field_names)]
    queue: PathBuf,
    dead: PathBuf,
    posted: PathBuf,
    /// Locked while an entry moves between `queue` and `dead`.
    lock: PathBuf,
    /// Ids posted by this process, in case a marker cannot be written.
    seen: Mutex<HashSet<String>>,
    /// Ids whose next try could not be recorded, and when it is due.
    held: Mutex<HashMap<String, u64>>,
    /// Ids whose file could not be read, so that each is logged once.
    unreadable: Mutex<HashSet<String>>,
}

impl Queue {
    /// The queue in `data_dir`, touching nothing.
    #[must_use]
    pub fn at(data_dir: &Path) -> Self {
        Self {
            queue: data_dir.join("queue"),
            dead: data_dir.join("dead"),
            posted: data_dir.join("posted"),
            lock: data_dir.join("queue.lock"),
            seen: Mutex::default(),
            held: Mutex::default(),
            unreadable: Mutex::default(),
        }
    }

    /// The queue in `data_dir`, its directories created and leftovers of a
    /// crash swept.
    ///
    /// # Errors
    /// When a directory cannot be created.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let queue = Self::at(data_dir);
        for dir in [&queue.queue, &queue.dead, &queue.posted] {
            create_private_dir(dir)?;
            sweep_temp_files(dir);
        }
        Ok(queue)
    }

    /// Store `entry`, replacing an earlier version of it.
    ///
    /// # Errors
    /// When it could not be made durable.
    pub fn put(&self, entry: &Entry) -> io::Result<()> {
        store(&self.queue, entry)?;
        self.release(&entry.payload.id);
        Ok(())
    }

    /// Keep `id` back until `until` (Unix seconds) in this process only, for
    /// when its file cannot be changed: a full disk must not turn the backoff
    /// into a request to Slack many times a second.
    pub fn hold(&self, id: &str, until: u64) {
        self.held.lock().unwrap_or_else(PoisonError::into_inner).insert(id.to_owned(), until);
    }

    fn release(&self, id: &str) {
        self.held.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
    }

    /// Wait for the lock, which goes with the returned file. A move is a write
    /// and a removal: between the two, `stockpot drop retry` and the server
    /// could each remove the copy the other one keeps.
    fn locked(&self) -> io::Result<fs::File> {
        let mut options = fs::File::options();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&self.lock)?;
        match file.lock() {
            Err(e) if e.kind() != io::ErrorKind::Unsupported => Err(e),
            _ => Ok(file),
        }
    }

    /// What is in the file of the waiting entry `id`. One that cannot be read
    /// stays where it is, and the log says so.
    fn read_waiting(&self, id: &str) -> Option<Vec<u8>> {
        match fs::read(file(&self.queue, id)) {
            Ok(bytes) => Some(bytes),
            // Posted or removed since the listing.
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                let unknown = self
                    .unreadable
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id.to_owned());
                if unknown {
                    crate::server::log(&format!("drop {id} waits but cannot be read: {e}"));
                }
                None
            }
        }
    }

    /// Every waiting entry, oldest first. A file that is not an entry moves
    /// to `dead/`, where a person can look at it.
    #[must_use]
    pub fn waiting(&self) -> Vec<Entry> {
        let mut entries: Vec<Entry> = names(&self.queue)
            .into_iter()
            .filter_map(|id| {
                let bytes = self.read_waiting(&id)?;
                match serde_json::from_slice::<Entry>(&bytes) {
                    Ok(entry) if entry.payload.id == id => Some(entry),
                    _ => {
                        let _ = fs::rename(file(&self.queue, &id), file(&self.dead, &id));
                        None
                    }
                }
            })
            .collect();
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        for entry in &mut entries {
            if let Some(until) = held.get(&entry.payload.id) {
                entry.not_before = entry.not_before.max(*until);
            }
        }
        drop(held);
        entries.sort_by(|a, b| (&a.payload.ts, &a.payload.id).cmp(&(&b.payload.ts, &b.payload.id)));
        entries
    }

    /// Whether `id` was already posted.
    #[must_use]
    pub fn already_posted(&self, id: &str) -> bool {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).contains(id)
            || self.posted.join(id).exists()
    }

    /// Record that `id` was posted, then forget it everywhere else.
    ///
    /// # Errors
    /// When the marker could not be written. The entry is removed even then:
    /// posting twice is worse than a missing marker.
    pub fn mark_posted(&self, id: &str) -> io::Result<()> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).insert(id.to_owned());
        let marked = write_atomic(&self.posted, id, b"");
        self.remove(id);
        marked
    }

    /// Drop `id` from the queue and from the dead letters.
    pub fn remove(&self, id: &str) {
        self.release(id);
        let _ = fs::remove_file(file(&self.queue, id));
        let _ = fs::remove_file(file(&self.dead, id));
    }

    /// Move `entry` to the dead letters.
    ///
    /// # Errors
    /// When it could not be written there; it stays queued then.
    pub fn bury(&self, entry: &Entry) -> io::Result<()> {
        let _held = self.locked()?;
        store(&self.dead, entry)?;
        fs::remove_file(file(&self.queue, &entry.payload.id))?;
        self.release(&entry.payload.id);
        Ok(())
    }

    /// Move every dead letter back into the queue as untried. Returns how
    /// many moved and how many could not be read or written.
    #[must_use]
    pub fn revive(&self) -> (usize, usize) {
        let (mut moved, mut failed) = (0_usize, 0_usize);
        for id in names(&self.dead) {
            // For each one, so that the server never waits long.
            let Ok(_held) = self.locked() else {
                failed = failed.saturating_add(1);
                continue;
            };
            let entry = fs::read(file(&self.dead, &id))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Entry>(&bytes).ok())
                .filter(|entry| entry.payload.id == id);
            let revived = entry.is_some_and(|entry| {
                store(&self.queue, &Entry::new(entry.payload)).is_ok()
                    && fs::remove_file(file(&self.dead, &id)).is_ok()
            });
            if revived {
                moved = moved.saturating_add(1);
            } else {
                failed = failed.saturating_add(1);
            }
        }
        (moved, failed)
    }

    /// Forget posted markers older than [`POSTED_TTL`].
    pub fn prune_posted(&self) {
        let Ok(entries) = fs::read_dir(&self.posted) else { return };
        for entry in entries.flatten().filter(|e| older_than(e, POSTED_TTL)) {
            let _ = fs::remove_file(entry.path());
            if let Some(id) = entry.file_name().to_str() {
                self.seen.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
            }
        }
    }

    /// Ids waiting and ids dead-lettered, sorted.
    #[must_use]
    pub fn ids(&self) -> (Vec<String>, Vec<String>) {
        (names(&self.queue), names(&self.dead))
    }

    /// How many are waiting and how many are dead-lettered.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        let (queued, dead) = self.ids();
        (queued.len(), dead.len())
    }

    /// Everything that waits and everything given up on, for a person to
    /// read. Unlike [`Queue::waiting`] this only reads: a file that is not an
    /// entry stays where it is and is counted, and nothing is created, moved
    /// or locked.
    #[must_use]
    pub fn look(&self) -> Listing {
        let mut unreadable = 0_usize;
        let mut read = |dir: &Path| {
            let mut entries: Vec<Entry> = names(dir)
                .into_iter()
                .filter_map(|id| match read_entry(dir, &id) {
                    Found::Entry(entry) => Some(*entry),
                    Found::Gone => None,
                    Found::Other => {
                        unreadable = unreadable.saturating_add(1);
                        None
                    }
                })
                .collect();
            entries.sort_by(|a, b| {
                (&a.payload.ts, &a.payload.id).cmp(&(&b.payload.ts, &b.payload.id))
            });
            entries
        };
        let waiting = read(&self.queue);
        let dead = read(&self.dead);
        Listing { waiting, dead, unreadable }
    }
}

/// What [`Queue::look`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// The entries that wait, oldest first.
    pub waiting: Vec<Entry>,
    /// The entries that were given up on, oldest first.
    pub dead: Vec<Entry>,
    /// Files in either place that are not an entry.
    pub unreadable: usize,
}

/// The largest file [`Queue::look`] reads: far past any entry the server
/// writes (a request body is capped at 16 KiB).
const MAX_ENTRY_BYTES: u64 = 256 * 1024;

/// What is in the place of one entry.
enum Found {
    /// The entry.
    Entry(Box<Entry>),
    /// Nothing any more: posted or moved since the listing.
    Gone,
    /// Something that is not that entry.
    Other,
}

/// Reads the entry `id` in `dir`, changing nothing.
fn read_entry(dir: &Path, id: &str) -> Found {
    let path = file(dir, id);
    match fs::metadata(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Found::Gone,
        Ok(meta) if meta.is_file() && meta.len() <= MAX_ENTRY_BYTES => {}
        _ => return Found::Other,
    }
    match fs::read(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Found::Gone,
        Err(_) => Found::Other,
        Ok(bytes) => serde_json::from_slice::<Entry>(&bytes)
            .ok()
            .filter(|entry| entry.payload.id == id)
            .map_or(Found::Other, |entry| Found::Entry(Box::new(entry))),
    }
}

fn file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

fn store(dir: &Path, entry: &Entry) -> io::Result<()> {
    write_atomic(dir, &format!("{}.json", entry.payload.id), &serde_json::to_vec(entry)?)
}

/// The ids of the entries in `dir`, sorted; temp files are not entries.
fn names(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut ids: Vec<String> = entries
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".json")?.to_owned()))
        .filter(|id| !id.is_empty() && !id.starts_with('.'))
        .collect();
    ids.sort_unstable();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> Entry {
        Entry::new(Payload {
            id: id.to_owned(),
            ts: "2026-05-25T14:02:00.000Z".to_owned(),
            message: "hello".to_owned(),
            anonymous: true,
            alias: None,
        })
    }

    #[test]
    fn an_entry_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        Queue::open(dir.path()).unwrap().put(&entry("a")).unwrap();
        let queue = Queue::open(dir.path()).unwrap();
        assert_eq!(queue.waiting(), [entry("a")]);
        assert_eq!(queue.counts(), (1, 0));
    }

    #[test]
    fn a_posted_id_is_remembered_and_gone_from_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::open(dir.path()).unwrap();
        queue.put(&entry("a")).unwrap();
        queue.mark_posted("a").unwrap();
        assert_eq!(queue.counts(), (0, 0));
        assert!(Queue::open(dir.path()).unwrap().already_posted("a"));
        assert!(!queue.already_posted("b"));
        queue.prune_posted();
        assert!(queue.already_posted("a"), "a fresh marker is kept");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(POSTED_TTL + 60);
        fs::File::open(dir.path().join("posted/a")).unwrap().set_modified(old).unwrap();
        queue.prune_posted();
        assert!(!queue.already_posted("a"), "an old one is not");
    }

    #[test]
    fn buried_entries_come_back_untried() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::open(dir.path()).unwrap();
        let tried = Entry { attempts: 6, not_before: 99, ..entry("a") };
        queue.put(&tried).unwrap();
        queue.bury(&tried).unwrap();
        assert_eq!(queue.counts(), (0, 1));
        assert_eq!(queue.revive(), (1, 0));
        assert_eq!(queue.waiting(), [entry("a")]);
        assert_eq!(queue.counts(), (1, 0));
    }

    #[test]
    fn an_unreadable_file_is_dead_lettered_and_stays_there() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::open(dir.path()).unwrap();
        fs::write(dir.path().join("queue/x.json"), "{half").unwrap();
        fs::write(dir.path().join("queue/.y.json.1.tmp"), "{half").unwrap();
        assert_eq!(queue.waiting(), []);
        assert_eq!(queue.counts(), (0, 1));
        assert_eq!(queue.revive(), (0, 1));
        assert_eq!(queue.counts(), (0, 1));
    }

    #[test]
    fn one_that_cannot_be_read_stays_and_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::open(dir.path()).unwrap();
        // A directory cannot be read as a file, whoever runs the tests.
        fs::create_dir(dir.path().join("queue/x.json")).unwrap();
        queue.put(&entry("a")).unwrap();
        assert_eq!(queue.waiting(), [entry("a")]);
        assert_eq!(queue.waiting(), [entry("a")]);
        assert_eq!(queue.counts(), (2, 0));
        assert!(queue.unreadable.lock().unwrap().contains("x"));
    }

    #[test]
    fn a_look_reads_everything_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let none = Queue::at(&dir.path().join("never"));
        assert_eq!(none.look(), Listing::default());
        assert!(!dir.path().join("never").exists(), "a look makes no directory");

        let queue = Queue::open(dir.path()).unwrap();
        let later = Entry {
            payload: Payload { ts: "2026-05-26T08:00:00.000Z".to_owned(), ..entry("a").payload },
            attempts: 2,
            not_before: 77,
        };
        queue.put(&later).unwrap();
        queue.put(&entry("b")).unwrap();
        let tried = Entry { attempts: 6, ..entry("c") };
        queue.put(&tried).unwrap();
        queue.bury(&tried).unwrap();
        // Not entries: half a file, a directory, an entry under another name.
        fs::write(dir.path().join("queue/x.json"), "{half").unwrap();
        fs::create_dir(dir.path().join("dead/y.json")).unwrap();
        fs::write(dir.path().join("dead/z.json"), serde_json::to_vec(&entry("q")).unwrap())
            .unwrap();
        fs::write(dir.path().join("queue/.t.json.1.tmp"), "{half").unwrap();
        fs::remove_file(dir.path().join("queue.lock")).unwrap();
        let before = queue.ids();

        let listing = queue.look();
        // Oldest first, with what the server knows of each.
        assert_eq!(listing.waiting, [entry("b"), later]);
        assert_eq!(listing.dead, [tried]);
        assert_eq!(listing.unreadable, 3);
        // Unlike `waiting`, nothing moved, and no lock was taken.
        assert_eq!(queue.ids(), before);
        assert!(dir.path().join("queue/x.json").is_file());
        assert!(!dir.path().join("queue.lock").exists());
    }

    #[test]
    fn a_move_waits_for_another_one() {
        let dir = tempfile::tempdir().unwrap();
        // As two processes: the server, and `stockpot drop retry`.
        let (server, by_hand) = (Queue::open(dir.path()).unwrap(), Queue::at(dir.path()));
        server.put(&entry("a")).unwrap();
        std::thread::scope(|scope| {
            let held = by_hand.locked().unwrap();
            let bury = scope.spawn(|| server.bury(&entry("a")));
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert_eq!(server.counts(), (1, 0));
            drop(held);
            bury.join().unwrap().unwrap();

            let held = server.locked().unwrap();
            let revive = scope.spawn(|| by_hand.revive());
            std::thread::sleep(std::time::Duration::from_millis(200));
            assert_eq!(server.counts(), (0, 1));
            drop(held);
            assert_eq!(revive.join().unwrap(), (1, 0));
        });
    }
}
