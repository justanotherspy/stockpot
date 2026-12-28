//! The daemon's durable event log: append-only JSONL plus per-consumer cursors.
//!
//! The daemon outlives the sessions reading from it and can be restarted
//! underneath them, so events and cursors both survive on disk. A drain moves
//! the cursor as it hands events over, which makes delivery at-most-once per
//! consumer: repeating a CI failure into a session that already acted on it is
//! worse than missing the tail of a batch nobody read.

use std::{
    collections::BTreeMap,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use color_eyre::{Result, eyre::WrapErr as _};

use crate::{
    event::Event,
    store::{Paths, open_append, write_file_atomic, write_json},
};

/// Bounds the journal. Rotation rewrites the whole file, so it trims well below
/// the bound rather than on every append past it.
const MAX_JOURNAL_EVENTS: usize = 2000;
/// What a rotation trims back to.
const ROTATE_TO: usize = 1500;

/// The event log and its cursors.
#[derive(Debug)]
pub struct Journal {
    path: PathBuf,
    cursors: PathBuf,
    next: u64,
    events: Vec<Event>,
    marks: BTreeMap<String, u64>,
}

impl Journal {
    /// Loads whatever survived a previous run. A corrupt line is skipped, and so
    /// is one whose id does not ascend: ids are cursors, and keeping it would
    /// make one consumer's position skip another's events.
    ///
    /// # Errors
    /// When the journal or the cursors are there and cannot be read. A missing
    /// file is an empty one.
    pub fn open(paths: &Paths) -> Result<Self> {
        let mut events: Vec<Event> = Vec::new();
        let stored = read_or_empty(&paths.journal).wrap_err("open event journal")?;
        for line in stored.split(|b| *b == b'\n') {
            let Ok(event) = serde_json::from_slice::<Event>(line) else { continue };
            if event.id > events.last().map_or(0, |e| e.id) {
                events.push(event);
            }
        }
        if stored.last().is_some_and(|b| *b != b'\n') {
            // A line cut short would swallow the next one appended to it.
            let _ = write_file_atomic(&paths.journal, &lines(&events));
        }
        let raw = read_or_empty(&paths.cursors).wrap_err("read consumer cursors")?;
        let marks: BTreeMap<String, u64> = serde_json::from_slice(&raw).unwrap_or_default();
        // Past every cursor too: an id used twice is an event nobody is shown.
        let last =
            events.last().map_or(0, |e| e.id).max(marks.values().copied().max().unwrap_or(0));
        Ok(Self {
            path: paths.journal.clone(),
            cursors: paths.cursors.clone(),
            next: last.saturating_add(1),
            events,
            marks,
        })
    }

    /// Records an event, assigns its id, and returns the stored copy. A write
    /// failure is not fatal: the event is in memory and will be served.
    pub fn append(&mut self, mut event: Event) -> Event {
        event.id = self.next;
        self.next = self.next.saturating_add(1);
        self.events.push(event.clone());
        if self.events.len() > MAX_JOURNAL_EVENTS {
            let drop = self.events.len().saturating_sub(ROTATE_TO);
            self.events.drain(..drop);
            let _ = write_file_atomic(&self.path, &lines(&self.events));
        } else {
            let line = lines(std::slice::from_ref(&event));
            let _ = open_append(&self.path).and_then(|mut f| f.write_all(&line));
        }
        event
    }

    /// Every retained event newer than `after`, oldest first. `limit` (0 for
    /// none) keeps the newest: a reader that has fallen behind wants the current
    /// state of the world.
    #[must_use]
    pub fn since(&self, after: u64, limit: usize) -> Vec<Event> {
        let from = self.events.partition_point(|e| e.id <= after);
        let mut out: Vec<Event> = self.events.iter().skip(from).cloned().collect();
        if limit > 0 {
            out.drain(..out.len().saturating_sub(limit));
        }
        out
    }

    /// The events a consumer has not seen, with its cursor moved past them. The
    /// empty consumer is not tracked, so an anonymous caller only peeks.
    pub fn drain(&mut self, consumer: &str, limit: usize) -> Vec<Event> {
        let events = self.since(self.cursor(consumer), limit);
        if let Some(last) = events.last()
            && !consumer.is_empty()
        {
            self.marks.insert(consumer.to_owned(), last.id);
            self.save_cursors();
        }
        events
    }

    /// The highest id assigned so far.
    #[must_use]
    pub const fn latest(&self) -> u64 {
        self.next.saturating_sub(1)
    }

    /// Moves a consumer's cursor without delivering anything.
    pub fn seek(&mut self, consumer: &str, to: u64) {
        if !consumer.is_empty() {
            self.marks.insert(consumer.to_owned(), to);
            self.save_cursors();
        }
    }

    /// Moves a consumer's cursor only if that consumer has never been seen, and
    /// reports where it ended up. Absence is the test, not a zero cursor: a
    /// consumer explicitly moved to 0 asked for the whole journal.
    pub fn seek_new(&mut self, consumer: &str, to: u64) -> u64 {
        if consumer.is_empty() {
            return 0;
        }
        if let Some(at) = self.marks.get(consumer) {
            return *at;
        }
        self.seek(consumer, to);
        to
    }

    /// Where a consumer's cursor sits.
    #[must_use]
    pub fn cursor(&self, consumer: &str) -> u64 {
        self.marks.get(consumer).copied().unwrap_or(0)
    }

    /// How many events a consumer has waiting.
    #[must_use]
    pub fn pending(&self, consumer: &str) -> usize {
        let from = self.events.partition_point(|e| e.id <= self.cursor(consumer));
        self.events.len().saturating_sub(from)
    }

    /// Persists the cursors, forgetting any that point far before the retained
    /// window: those consumers are gone.
    fn save_cursors(&mut self) {
        if let Some(oldest) = self.events.first().map(|e| e.id) {
            let window = u64::try_from(MAX_JOURNAL_EVENTS).unwrap_or(u64::MAX);
            self.marks.retain(|_, at| at.saturating_add(window) >= oldest);
        }
        let _ = write_json(&self.cursors, &self.marks);
    }
}

fn read_or_empty(path: &Path) -> std::io::Result<Vec<u8>> {
    match fs::read(path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        other => other,
    }
}

fn lines(events: &[Event]) -> Vec<u8> {
    let mut buf = Vec::new();
    for event in events {
        if let Ok(line) = serde_json::to_vec(event) {
            buf.extend_from_slice(&line);
            buf.push(b'\n');
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::*;
    use crate::event::Kind;

    fn event(title: &str) -> Event {
        Event::new(Timestamp::now(), Kind::CiFailed, "o/r#1", title.to_owned())
    }

    fn open(dir: &Path) -> Journal {
        Journal::open(&Paths::new(dir)).unwrap()
    }

    #[test]
    fn a_line_cut_short_costs_one_event_and_no_id() {
        let state = tempfile::tempdir().unwrap();
        let paths = Paths::new(state.path());
        let event = |t: &str| Event::new(Timestamp::now(), Kind::CiFailed, "o/r#7", t.into());
        let mut journal = open(state.path());
        journal.append(event("one"));
        journal.append(event("two"));
        assert_eq!(journal.drain("c", 0).len(), 2);
        let whole = std::fs::read(&paths.journal).unwrap();
        std::fs::write(&paths.journal, whole.get(..whole.len() - 9).unwrap()).unwrap();

        let mut journal = open(state.path());
        journal.append(event("three"));
        let mut journal = open(state.path());
        let titles: Vec<String> = journal.drain("c", 0).into_iter().map(|e| e.title).collect();
        assert_eq!(titles, ["three"]);
    }

    #[test]
    fn a_drain_is_at_most_once_per_consumer_and_survives_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let mut j = open(tmp.path());
        j.append(event("one"));
        j.append(event("two"));
        assert_eq!(j.drain("a", 0).len(), 2);
        assert_eq!(j.drain("a", 0).len(), 0, "nothing is delivered twice");
        assert_eq!(j.drain("b", 0).len(), 2, "consumers do not share a cursor");
        assert_eq!(j.drain("", 0).len(), 2);
        assert_eq!(j.drain("", 0).len(), 2, "an anonymous read consumes nothing");

        let mut j = open(tmp.path());
        assert_eq!(j.append(event("three")).id, 3, "ids keep ascending");
        assert_eq!(j.pending("a"), 1);
        assert_eq!(j.drain("a", 0)[0].title, "three");
    }

    #[test]
    fn seek_new_starts_a_stranger_at_the_present_and_leaves_a_known_reader_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let mut j = open(tmp.path());
        j.append(event("old"));
        assert_eq!(j.seek_new("s", j.latest()), 1);
        assert!(j.drain("s", 0).is_empty(), "history is not news");
        j.append(event("new"));
        assert_eq!(j.seek_new("s", j.latest()), 1, "a second seed is a no-op");
        assert_eq!(j.drain("s", 0).len(), 1);
        j.seek("zero", 0);
        assert_eq!(j.seek_new("zero", 2), 0, "an explicit zero is a position");
        assert_eq!(j.seek_new("", 2), 0);
    }

    #[test]
    fn a_limit_keeps_the_newest_and_still_moves_the_cursor_past_the_rest() {
        let tmp = tempfile::tempdir().unwrap();
        let mut j = open(tmp.path());
        for i in 0..5 {
            j.append(event(&i.to_string()));
        }
        let got: Vec<String> = j.drain("a", 2).into_iter().map(|e| e.title).collect();
        assert_eq!(got, ["3", "4"]);
        assert_eq!(j.pending("a"), 0);
    }

    #[test]
    fn a_damaged_line_costs_one_event_and_an_id_that_goes_back_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let mut j = open(tmp.path());
        j.append(event("one"));
        let one = fs::read(&Paths::new(tmp.path()).journal).unwrap();
        j.append(event("two"));
        let mut raw = fs::read(&Paths::new(tmp.path()).journal).unwrap();
        raw.extend_from_slice(b"{\"id\": 3, \"tim\n");
        raw.extend_from_slice(&one);
        fs::write(&Paths::new(tmp.path()).journal, raw).unwrap();
        let j = open(tmp.path());
        assert_eq!((j.since(0, 0).len(), j.latest()), (2, 2));
    }

    #[test]
    fn rotation_bounds_the_file_and_keeps_the_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let mut j = open(tmp.path());
        for i in 0..=MAX_JOURNAL_EVENTS {
            j.append(event(&i.to_string()));
        }
        assert_eq!(j.since(0, 0).len(), ROTATE_TO);
        let j = open(tmp.path());
        assert_eq!(j.since(0, 0).len(), ROTATE_TO);
        assert_eq!(j.latest(), 2001);
    }
}
