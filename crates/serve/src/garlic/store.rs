//! Storage: one JSON file per namespace.
//!
//! Every change goes through [`Store::mutate`], which holds the namespace's
//! lock while it reads the state, runs the engine and writes the result, so
//! concurrent events from many agents never lose one another's work.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use super::model::State;
use crate::paths::{create_private_dir, sweep_temp_files, write_atomic};

/// Where state is kept.
#[derive(Debug, Clone)]
pub enum Store {
    /// Files, for the server.
    Files(FileStore),
    /// Memory, for tests.
    Memory(MemoryStore),
}

impl Store {
    /// Whether the store can be reached (the health endpoint, which anyone may
    /// call, so nothing is written).
    ///
    /// # Errors
    /// When the state directory cannot be read.
    pub async fn ping(&self) -> io::Result<()> {
        match self {
            Self::Files(files) => {
                let dir = files.dir.clone();
                blocking(move || fs::read_dir(dir).map(drop)).await
            }
            Self::Memory(_) => Ok(()),
        }
    }

    /// Run `f` on the namespace's state under its lock and store the result
    /// when it changed. Runs to the end even when the client goes away.
    ///
    /// # Errors
    /// When the state could not be read or written.
    pub async fn mutate<F, T>(&self, namespace: &str, f: F) -> io::Result<(State, T)>
    where
        F: FnOnce(&mut State) -> T + Send + 'static,
        T: Send + 'static,
    {
        let (store, namespace) = (self.clone(), namespace.to_owned());
        blocking(move || match store {
            Self::Files(files) => files.mutate(&namespace, f),
            Self::Memory(memory) => Ok(memory.mutate(&namespace, f)),
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|e| Err(io::Error::other(e)))
}

/// A directory of `<namespace>.json` files. A namespace is a SHA-256 in hex,
/// so it is always a safe file name.
#[derive(Debug, Clone)]
pub struct FileStore {
    dir: PathBuf,
    locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

impl FileStore {
    /// A store in `dir`, created when missing.
    ///
    /// # Errors
    /// When the directory cannot be created.
    pub fn open(dir: &Path) -> io::Result<Self> {
        create_private_dir(dir)?;
        sweep_temp_files(dir);
        Ok(Self { dir: dir.to_path_buf(), locks: Arc::default() })
    }

    fn lock(&self, namespace: &str) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(locks.entry(namespace.to_owned()).or_default())
    }

    fn mutate<T>(
        &self,
        namespace: &str,
        f: impl FnOnce(&mut State) -> T,
    ) -> io::Result<(State, T)> {
        let lock = self.lock(namespace);
        let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let mut state = self.read(namespace)?;
        let before = state.clone();
        let out = f(&mut state);
        // A read whose rollover did nothing writes nothing.
        if state != before {
            write_atomic(&self.dir, &format!("{namespace}.json"), &serde_json::to_vec(&state)?)?;
        }
        Ok((state, out))
    }

    fn read(&self, namespace: &str) -> io::Result<State> {
        let path = self.dir.join(format!("{namespace}.json"));
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
            Err(e) => return Err(e),
        };
        // Damaged state starts over rather than wedging the client's hooks;
        // the damaged file is kept beside it.
        Ok(serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            crate::server::log(&format!("damaged garlic state set aside, starting over: {e}"));
            let _ = fs::rename(&path, path.with_extension("damaged"));
            State::default()
        }))
    }
}

/// State in memory, for tests.
#[derive(Debug, Clone, Default)]
pub struct MemoryStore {
    data: Arc<Mutex<HashMap<String, State>>>,
}

impl MemoryStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    // The lock is held across `f`: reading, changing and storing are one step.
    #[allow(clippy::significant_drop_tightening)]
    fn mutate<T>(&self, namespace: &str, f: impl FnOnce(&mut State) -> T) -> (State, T) {
        let mut data = self.data.lock().unwrap_or_else(PoisonError::into_inner);
        let mut state = data.get(namespace).cloned().unwrap_or_default();
        let before = state.clone();
        let out = f(&mut state);
        if state != before {
            data.insert(namespace.to_owned(), state.clone());
        }
        (state, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::Files(FileStore::open(dir.path()).unwrap());
        (dir, store)
    }

    #[tokio::test]
    async fn an_unchanged_state_is_not_written() {
        let (dir, store) = files();
        let (state, ()) = store.mutate("ns", |_| ()).await.unwrap();
        assert_eq!(state, State::default());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let memory = MemoryStore::new();
        memory.mutate("ns", |_| ());
        assert!(memory.data.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_change_survives_a_reopen() {
        let (dir, store) = files();
        store.mutate("ns", |s| s.accumulated_minutes = 5.0).await.unwrap();
        let again = Store::Files(FileStore::open(dir.path()).unwrap());
        let (state, ()) = again.mutate("ns", |_| ()).await.unwrap();
        assert!((state.accumulated_minutes - 5.0).abs() < f64::EPSILON);
        let (other, ()) = again.mutate("other", |_| ()).await.unwrap();
        assert_eq!(other, State::default());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_changes_are_all_kept() {
        let (_dir, store) = files();
        let tasks: Vec<_> = (0..50)
            .map(|i| {
                let store = store.clone();
                tokio::spawn(
                    async move { store.mutate("ns", move |s| s.nudges_given.push(i)).await },
                )
            })
            .collect();
        for task in tasks {
            task.await.unwrap().unwrap();
        }
        let (state, ()) = store.mutate("ns", |_| ()).await.unwrap();
        assert_eq!(state.nudges_given.len(), 50);
    }

    #[tokio::test]
    async fn damaged_state_starts_over_and_is_kept() {
        let (dir, store) = files();
        fs::write(dir.path().join("ns.json"), "{half").unwrap();
        let (state, ()) = store.mutate("ns", |s| s.ignored = true).await.unwrap();
        assert!(state.ignored);
        assert_eq!(fs::read(dir.path().join("ns.damaged")).unwrap(), b"{half");
    }

    /// A server that took events also kept `last_event_time` and `open`. The
    /// day in such a file is not damaged state.
    #[tokio::test]
    async fn state_an_earlier_server_wrote_is_still_read() {
        let (dir, store) = files();
        let earlier = r#"{"date":"2026-03-16","accumulated_minutes":5.0,"last_event_time":1300.0,
            "nudges_given":[30],"ignored":true,"bedtime_nudge_given":false,
            "history":[{"date":"2026-03-15","minutes":90.0}],
            "intervals":[{"session_id":"a","kind":"agent","start":1000.0,"end":1300.0}],
            "open":[{"session_id":"b","kind":"user","start":1300.0}]}"#;
        fs::write(dir.path().join("ns.json"), earlier).unwrap();
        let (state, ()) = store.mutate("ns", |_| ()).await.unwrap();
        assert_eq!((state.date.as_str(), state.accumulated_minutes), ("2026-03-16", 5.0));
        assert_eq!((state.nudges_given.as_slice(), state.ignored), ([30].as_slice(), true));
        assert_eq!((state.intervals.len(), state.history.len()), (1, 1));
        assert_eq!(state.day_began, None);
        assert!(!dir.path().join("ns.damaged").exists());
    }

    #[tokio::test]
    async fn health_follows_the_directory() {
        let (dir, store) = files();
        assert!(store.ping().await.is_ok());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        fs::remove_dir_all(dir.path()).unwrap();
        assert!(store.ping().await.is_err());
    }
}
