//! State file (`state.toml`) read/write with file locking.

use std::fs::{File, OpenOptions};
use std::io;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};

use crate::config::read_config;
use crate::engine::roll_over;
use crate::files::{create_private_dir, set_aside, write_atomic};
use crate::intervals::{Interval, OpenCursor};
use crate::paths::Paths;

pub const HISTORY_MAX: usize = 30;

/// How dates are written.
const DATE: &str = "%Y-%m-%d";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub date: String,
    pub minutes: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct State {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub accumulated_minutes: f64,
    #[serde(default)]
    pub last_event_time: f64,
    #[serde(default)]
    pub nudges_given: Vec<i64>,
    #[serde(default)]
    pub ignored: bool,
    #[serde(default)]
    pub bedtime_nudge_given: bool,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    /// Closed intervals tracked today (agent/user spans, tagged by session).
    #[serde(default)]
    pub intervals: Vec<Interval>,
    /// In-flight cursors, one per session with an interval still open.
    #[serde(default)]
    pub open: Vec<OpenCursor>,
    /// Set when a `reset` happened while the backend was unreachable. The next
    /// sync zeroes the backend before pushing, so the shared total reflects the
    /// reset rather than resurrecting the pre-reset intervals.
    #[serde(default)]
    pub reset_pending: bool,
    /// Set by the prompt hook when a nudge was just emitted, cleared by the next
    /// `statusline` render. Drives the one-shot garlic "flash" in the status bar
    /// so the icon flips from vampire (working) to garlic (fresh nudge) and back.
    #[serde(default)]
    pub nudge_pending: bool,
}

impl State {
    /// Serialize to TOML. The `toml` crate emits whole-number `f64`s with a
    /// trailing `.0`, so the float fields round-trip without the hand-rolled
    /// formatting garlic used before nested interval tables existed.
    pub fn to_toml(&self) -> String {
        toml::to_string(self).unwrap_or_default()
    }
}

/// Today's date string, shifted by `reset_hour`.
///
/// If it's before `reset_hour` (e.g. 2 AM) we still consider it the previous
/// day for tracking purposes.
pub fn current_date(reset_hour: i64) -> String {
    current_date_at(reset_hour, Local::now().naive_local())
}

/// `current_date` with an injected clock, for deterministic tests.
pub fn current_date_at(reset_hour: i64, now: NaiveDateTime) -> String {
    tracking_day(reset_hour, now).format(DATE).to_string()
}

fn tracking_day(reset_hour: i64, now: NaiveDateTime) -> NaiveDate {
    let shifted = if (now.hour() as i64) < reset_hour {
        now - chrono::Duration::days(1)
    } else {
        now
    };
    shifted.date()
}

/// When the tracking day `day` began, in Unix seconds.
fn day_start(day: NaiveDate, reset_hour: i64, now: DateTime<Local>) -> f64 {
    let start = day.and_time(NaiveTime::MIN) + chrono::Duration::hours(reset_hour.clamp(0, 24));
    match start.and_local_timezone(Local).earliest() {
        Some(start) => start.timestamp() as f64,
        // The clocks went forward over that hour, so it never was.
        None => unix(now) - (now.naive_local() - start).num_seconds() as f64,
    }
}

fn unix(at: DateTime<Local>) -> f64 {
    at.timestamp_micros() as f64 / 1e6
}

/// Move `state` on to today when its day is over.
///
/// A date one day ahead of today is kept: a flight west or a later
/// `reset_hour` moves today back, and that must not throw the day away.
fn start_day(paths: &Paths, state: &mut State, reset_hour: i64, now: DateTime<Local>) {
    let today = tracking_day(reset_hour, now.naive_local());
    let stored = NaiveDate::parse_from_str(&state.date, DATE).ok();
    if stored.is_some_and(|day| day == today || Some(day) == today.succ_opt()) {
        return;
    }
    roll_over(
        state,
        &read_config(paths),
        &today.format(DATE).to_string(),
        day_start(today, reset_hour, now),
        unix(now),
    );
}

/// Load state from disk, on today's date. Writes nothing. A missing or damaged
/// file reads as an empty day, so hooks don't break.
pub fn load_state(paths: &Paths, reset_hour: i64) -> State {
    load_state_at(paths, reset_hour, Local::now())
}

/// `load_state` with an injected clock.
pub(crate) fn load_state_at(paths: &Paths, reset_hour: i64, now: DateTime<Local>) -> State {
    let mut state = read_state(paths).ok().flatten().unwrap_or_default();
    start_day(paths, &mut state, reset_hour, now);
    state
}

/// Change the state: load it, run `change` on it and write the result, all
/// under one lock, so sessions that do this at the same time never lose one
/// another's work. Returns the new state and what `change` returned.
///
/// Never do anything slow in `change`: every other session waits for it.
pub fn update_state<T>(
    paths: &Paths,
    reset_hour: i64,
    change: impl FnOnce(&mut State) -> T,
) -> io::Result<(State, T)> {
    let _held = lock(paths)?;
    let stored = match read_state(paths) {
        // Start over, but keep the file: the history is in it.
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            set_aside(&paths.state())?;
            None
        }
        stored => stored?,
    };
    let mut state = stored.clone().unwrap_or_default();
    start_day(paths, &mut state, reset_hour, Local::now());
    let out = change(&mut state);
    if stored.as_ref() != Some(&state) {
        write_state(paths, &state)?;
    }
    Ok((state, out))
}

/// Take the lock every change is made under; it goes with the returned file.
fn lock(paths: &Paths) -> io::Result<File> {
    create_private_dir(paths.dir())?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(paths.state_lock())?;
    file.lock()?;
    Ok(file)
}

/// The state file as it is, `None` when there is none. One that does not parse
/// is `InvalidData`.
fn read_state(paths: &Paths) -> io::Result<Option<State>> {
    let file = match File::open(paths.state()) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    // A garlic from before `state.lock` writes in place, under this lock.
    let _ = file.lock_shared();
    let text = io::read_to_string(&file)?;
    toml::from_str(&text)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn write_state(paths: &Paths, state: &State) -> io::Result<()> {
    let text = toml::to_string(state).map_err(io::Error::other)?;
    write_atomic(&paths.state(), text.as_bytes())
}

/// Replace the state on disk, whatever it was. To change it, use
/// [`update_state`].
pub fn save_state(paths: &Paths, state: &State) -> io::Result<()> {
    let _held = lock(paths)?;
    write_state(paths, state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intervals::Kind;
    use tempfile::TempDir;

    fn paths() -> (TempDir, Paths) {
        let tmp = TempDir::new().unwrap();
        let paths = Paths::with_dir(tmp.path().join(".garlic"));
        std::fs::create_dir_all(paths.dir()).unwrap();
        (tmp, paths)
    }

    fn dt(y: i32, m: u32, d: u32, h: u32, min: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, 0)
            .unwrap()
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        dt(y, m, d, h, min)
            .and_local_timezone(Local)
            .earliest()
            .unwrap()
    }

    /// The state as it is read at noon on `date`.
    fn load_on(paths: &Paths, date: &str) -> State {
        let day = NaiveDate::parse_from_str(date, DATE).unwrap();
        let noon = day.and_hms_opt(12, 0, 0).unwrap();
        load_state_at(paths, 2, noon.and_local_timezone(Local).earliest().unwrap())
    }

    #[test]
    fn current_date_after_reset_hour() {
        assert_eq!(current_date_at(2, dt(2026, 3, 16, 10, 0)), "2026-03-16");
    }

    #[test]
    fn current_date_before_reset_hour() {
        assert_eq!(current_date_at(2, dt(2026, 3, 16, 1, 0)), "2026-03-15");
    }

    #[test]
    fn load_creates_fresh() {
        let (_tmp, paths) = paths();
        let state = load_on(&paths, "2026-03-16");
        assert_eq!(state.date, "2026-03-16");
        assert_eq!(state.accumulated_minutes, 0.0);
        assert!(state.nudges_given.is_empty());
        assert!(!state.ignored);
    }

    #[test]
    fn load_reads_existing() {
        let (_tmp, paths) = paths();
        std::fs::write(
            paths.state(),
            "date = \"2026-03-16\"\n\
             accumulated_minutes = 45.5\n\
             last_event_time = 1710567890.123\n\
             nudges_given = [60]\n\
             ignored = false\n",
        )
        .unwrap();
        let state = load_on(&paths, "2026-03-16");
        assert_eq!(state.accumulated_minutes, 45.5);
        assert_eq!(state.nudges_given, vec![60]);
    }

    #[test]
    fn resets_on_new_day_and_archives() {
        let (_tmp, paths) = paths();
        std::fs::write(
            paths.state(),
            "date = \"2026-03-15\"\n\
             accumulated_minutes = 120.0\n\
             last_event_time = 1710567890.123\n\
             nudges_given = [60, 120]\n\
             ignored = true\n",
        )
        .unwrap();
        let state = load_on(&paths, "2026-03-16");
        assert_eq!(state.date, "2026-03-16");
        assert_eq!(state.accumulated_minutes, 0.0);
        assert!(state.nudges_given.is_empty());
        assert!(!state.ignored);
        // Previous day archived to history.
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history[0].date, "2026-03-15");
        assert_eq!(state.history[0].minutes, 120.0);
    }

    #[test]
    fn new_day_with_zero_minutes_not_archived() {
        let (_tmp, paths) = paths();
        std::fs::write(
            paths.state(),
            "date = \"2026-03-15\"\n\
             accumulated_minutes = 0.0\n\
             last_event_time = 0.0\n\
             nudges_given = []\n\
             ignored = false\n",
        )
        .unwrap();
        let state = load_on(&paths, "2026-03-16");
        assert!(state.history.is_empty());
    }

    #[test]
    fn history_trimmed_to_max() {
        let (_tmp, paths) = paths();
        let mut entries = String::new();
        for i in 0..HISTORY_MAX {
            if i > 0 {
                entries.push_str(", ");
            }
            entries.push_str(&format!(
                "{{date = \"2026-01-{:02}\", minutes = 10.0}}",
                i + 1
            ));
        }
        std::fs::write(
            paths.state(),
            format!(
                "date = \"2026-03-15\"\n\
                 accumulated_minutes = 50.0\n\
                 last_event_time = 0.0\n\
                 nudges_given = []\n\
                 ignored = false\n\
                 bedtime_nudge_given = false\n\
                 history = [{entries}]\n"
            ),
        )
        .unwrap();
        let state = load_on(&paths, "2026-03-16");
        // 30 existing + 1 archived, trimmed back to 30 (oldest dropped).
        assert_eq!(state.history.len(), HISTORY_MAX);
        assert_eq!(state.history.last().unwrap().date, "2026-03-15");
    }

    #[test]
    fn handles_corrupted_file() {
        let (_tmp, paths) = paths();
        std::fs::write(
            paths.state(),
            "date = \"2026-03-16\"\n\
             accumulated_minutes = 45.5\n\
             bad_line_no_equals\n\
             ignored = false\n",
        )
        .unwrap();
        let state = load_on(&paths, "2026-03-16");
        assert_eq!(state.date, "2026-03-16");
        assert_eq!(state.accumulated_minutes, 0.0);
        assert!(state.nudges_given.is_empty());
    }

    #[test]
    fn save_roundtrip() {
        let (_tmp, paths) = paths();
        let state = State {
            date: "2026-03-16".to_string(),
            accumulated_minutes: 95.3,
            last_event_time: 1710567890.123,
            nudges_given: vec![60],
            ignored: true,
            bedtime_nudge_given: false,
            history: vec![HistoryEntry {
                date: "2026-03-15".to_string(),
                minutes: 120.0,
            }],
            intervals: vec![
                Interval {
                    session_id: "s1".to_string(),
                    kind: Kind::User,
                    start: 1710567000.0,
                    end: 1710567180.0,
                },
                Interval {
                    session_id: "s1".to_string(),
                    kind: Kind::Agent,
                    start: 1710567180.0,
                    end: 1710567890.0,
                },
            ],
            open: vec![OpenCursor {
                session_id: "s1".to_string(),
                kind: Kind::User,
                start: 1710567890.123,
            }],
            reset_pending: true,
            nudge_pending: false,
        };
        save_state(&paths, &state).unwrap();
        let loaded = load_on(&paths, "2026-03-16");
        assert_eq!(loaded, state);
    }

    #[test]
    fn to_toml_keeps_whole_floats() {
        // Whole-number floats must round-trip as floats, not integers.
        let state = State {
            date: "2026-03-16".to_string(),
            accumulated_minutes: 180.0,
            history: vec![HistoryEntry {
                date: "2026-03-15".to_string(),
                minutes: 120.0,
            }],
            ..State::default()
        };
        let parsed: State = toml::from_str(&state.to_toml()).unwrap();
        assert_eq!(parsed, state);
    }

    #[test]
    fn loads_legacy_state_without_intervals() {
        // Pre-upgrade state.toml has no intervals/open fields.
        let (_tmp, paths) = paths();
        std::fs::write(
            paths.state(),
            "date = \"2026-03-16\"\n\
             accumulated_minutes = 45.5\n\
             last_event_time = 1710567890.123\n\
             nudges_given = [30]\n\
             ignored = false\n\
             bedtime_nudge_given = false\n\
             history = []\n",
        )
        .unwrap();
        let state = load_on(&paths, "2026-03-16");
        assert_eq!(state.accumulated_minutes, 45.5);
        assert!(state.intervals.is_empty());
        assert!(state.open.is_empty());
    }

    #[test]
    fn concurrent_saves_dont_corrupt() {
        let (_tmp, paths) = paths();
        let mut handles = Vec::new();
        for i in 0..20 {
            let paths = paths.clone();
            handles.push(std::thread::spawn(move || {
                let state = State {
                    date: "2026-03-16".to_string(),
                    accumulated_minutes: i as f64,
                    ..State::default()
                };
                save_state(&paths, &state).unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        // File must be valid TOML after all writes.
        let contents = std::fs::read_to_string(paths.state()).unwrap();
        let parsed: State = toml::from_str(&contents).unwrap();
        assert_eq!(parsed.date, "2026-03-16");
    }

    fn open_cursor(kind: Kind, start: f64) -> OpenCursor {
        OpenCursor {
            session_id: "s1".to_string(),
            kind,
            start,
        }
    }

    /// A state for `date` with 180 minutes on it.
    fn three_hours(date: &str) -> State {
        State {
            date: date.to_string(),
            accumulated_minutes: 180.0,
            ..State::default()
        }
    }

    #[test]
    fn changes_from_many_sessions_all_count() {
        let (_tmp, paths) = paths();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..10 {
                        update_state(&paths, 2, |s| s.last_event_time += 1.0).unwrap();
                    }
                });
            }
        });
        assert_eq!(load_state(&paths, 2).last_event_time, 80.0);
    }

    #[test]
    fn a_damaged_file_is_kept_and_a_reader_leaves_it() {
        let (_tmp, paths) = paths();
        let damaged = "date = \"2026-03-16\"\naccumulated_minutes = 4";
        let damaged = format!("{damaged}\nhistory = [{{");
        std::fs::write(paths.state(), &damaged).unwrap();
        load_state(&paths, 2);
        assert_eq!(std::fs::read_to_string(paths.state()).unwrap(), damaged);

        update_state(&paths, 2, |s| s.ignored = true).unwrap();
        assert!(load_state(&paths, 2).ignored);
        let aside = paths.dir().join("state.toml.damaged-1");
        assert_eq!(std::fs::read_to_string(aside).unwrap(), damaged);
    }

    #[test]
    fn a_state_that_cannot_be_read_is_not_replaced() {
        let (_tmp, paths) = paths();
        std::fs::create_dir(paths.state()).unwrap();
        assert!(update_state(&paths, 2, |_| ()).is_err());
        assert!(paths.state().is_dir());
    }

    #[test]
    fn nothing_is_written_when_nothing_changed() {
        let (_tmp, paths) = paths();
        update_state(&paths, 2, |s| s.ignored = true).unwrap();
        let text = std::fs::read_to_string(paths.state()).unwrap();
        // A comment only survives when the file is not written again.
        std::fs::write(paths.state(), format!("# mine\n{text}")).unwrap();
        update_state(&paths, 2, |s| s.ignored = true).unwrap();
        assert!(std::fs::read_to_string(paths.state())
            .unwrap()
            .starts_with("# mine"));
    }

    #[cfg(unix)]
    #[test]
    fn the_folder_and_its_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().unwrap();
        let paths = Paths::with_dir(tmp.path().join("new"));
        crate::config::load_config(&paths);
        update_state(&paths, 2, |s| s.ignored = true).unwrap();
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(paths.dir()), 0o700);
        for file in [paths.state(), paths.state_lock(), paths.config()] {
            assert_eq!(mode(&file), 0o600, "{}", file.display());
        }
    }

    #[test]
    fn a_turn_across_the_reset_is_split_between_the_days() {
        let (_tmp, paths) = paths();
        let state = State {
            open: vec![open_cursor(Kind::Agent, unix(at(2026, 3, 16, 1, 30)))],
            ..three_hours("2026-03-15")
        };
        save_state(&paths, &state).unwrap();
        let state = load_state_at(&paths, 2, at(2026, 3, 16, 2, 20));
        assert_eq!(state.date, "2026-03-16");
        assert_eq!(state.history[0].minutes, 210.0);
        let boundary = unix(at(2026, 3, 16, 2, 0));
        assert_eq!(state.open, vec![open_cursor(Kind::Agent, boundary)]);
    }

    #[test]
    fn a_turn_past_its_limit_does_not_reach_the_new_day() {
        let (_tmp, paths) = paths();
        let state = State {
            open: vec![open_cursor(Kind::User, unix(at(2026, 3, 15, 22, 0)))],
            ..three_hours("2026-03-15")
        };
        save_state(&paths, &state).unwrap();
        let state = load_state_at(&paths, 2, at(2026, 3, 16, 9, 0));
        assert_eq!(state.history[0].minutes, 180.0);
        assert!(state.open.is_empty());
    }

    #[test]
    fn one_day_back_keeps_the_day() {
        let (_tmp, paths) = paths();
        save_state(&paths, &three_hours("2026-03-16")).unwrap();
        let state = load_on(&paths, "2026-03-15");
        assert_eq!(state.date, "2026-03-16");
        assert_eq!(state.accumulated_minutes, 180.0);
        // Further back is a clock that was wrong.
        assert_eq!(load_on(&paths, "2026-03-10").date, "2026-03-10");
    }

    #[test]
    fn a_date_is_in_the_history_once() {
        let (_tmp, paths) = paths();
        let state = State {
            history: vec![HistoryEntry {
                date: "2026-03-15".to_string(),
                minutes: 20.0,
            }],
            ..three_hours("2026-03-15")
        };
        save_state(&paths, &state).unwrap();
        let state = load_on(&paths, "2026-03-16");
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history[0].minutes, 200.0);
    }
}
