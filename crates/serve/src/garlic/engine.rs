//! garlic's shared day: when it begins and ends, how the intervals machines
//! send merge into it, and when to nudge.
//!
//! This began as garlic-backend's engine and has changed since: a day follows
//! a clock that a request can bring with it, a stored day ahead of the
//! sender's is kept, a day that ends is split where the new one began, and a
//! merge leaves out what is from before the day began. The event half is
//! gone. Every garlic since 0.3.2 accounts time itself and sends closed
//! intervals, so the server opens and closes none.
//!
//! The rules garlic itself goes by are not written out again here. The sweep
//! that unions intervals is [`garlic::intervals`], and when a stored day still
//! stands, how one is closed into the history, which thresholds a total
//! crosses and which hour is bedtime are [`garlic::day`]: the functions the
//! `garlic` command calls. What is the server's own is in this file: which
//! date a moment belongs to on a clock a request can bring ([`Clock`]), what a
//! rollover records ([`apply_rollover`]), and the merge of several machines'
//! days ([`merge_intervals`]).
//!
//! Every function is synchronous and side-effect free apart from mutating the
//! `State` it is handed, which lets the storage layer run them inside a locked
//! read-modify-write critical section. Time is read through the [`Clock`]
//! trait: the instant is always the server's, the zone is the sender's or the
//! server's (see [`super::AppState::clock_for`]).

use std::{collections::HashMap, sync::Arc};

use garlic::{
    day,
    intervals::{breakdown, push_interval},
};
use jiff::{
    Timestamp, ToSpan,
    civil::{Date, DateTime, Time},
    tz::{Offset, TimeZone},
};

use super::model::{Interval, State, TimeConfig};
use crate::num::{f64_to_i64, i64_to_f64};

/// Source of "now", and of the time zone it is read in.
///
/// The zone says when a day begins and which hour is bedtime. The server's
/// own is [`SystemClock`], a request can bring its sender's
/// ([`ClientClock`]), tests inject a fixed one.
pub trait Clock: Send + Sync {
    /// Seconds since the Unix epoch (server clock).
    fn now_unix(&self) -> f64;
    /// What a wall clock in this clock's zone reads now.
    fn local_now(&self) -> DateTime;

    /// The Unix time of the local time `at`, as if no clock change lay between
    /// it and now.
    fn unix_at(&self, at: DateTime) -> f64 {
        self.now_unix() - self.local_now().duration_since(at).as_secs_f64()
    }
}

/// The furthest a clock can be from UTC and still be believed. No zone is
/// more than 14 hours away today, and none was ever more than 16.
pub const MAX_UTC_OFFSET_SECONDS: i32 = 18 * 3600;

/// What a wall clock in `zone` reads at `unix`, to the second.
fn civil_at(unix: f64, zone: &TimeZone) -> DateTime {
    let at = Timestamp::from_second(f64_to_i64(unix.floor())).unwrap_or(Timestamp::UNIX_EPOCH);
    zone.to_datetime(at)
}

/// The Unix time at which a wall clock in `zone` reads `at`.
fn unix_of(at: DateTime, zone: &TimeZone) -> f64 {
    zone.to_timestamp(at).map_or(0.0, |at| at.as_duration().as_secs_f64())
}

/// The system's time, read in one time zone.
pub struct SystemClock {
    zone: TimeZone,
}

impl SystemClock {
    /// In the server's own zone: `TZ`, else the system's.
    #[must_use]
    pub fn local() -> Self {
        Self { zone: TimeZone::system() }
    }

    /// In `zone`, whatever the server's own is.
    #[must_use]
    pub const fn in_zone(zone: TimeZone) -> Self {
        Self { zone }
    }
}

impl Clock for SystemClock {
    fn now_unix(&self) -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    }

    fn local_now(&self) -> DateTime {
        civil_at(self.now_unix(), &self.zone)
    }

    fn unix_at(&self, at: DateTime) -> f64 {
        unix_of(at, &self.zone)
    }
}

/// The server's now as the clock of the machine that sent a request reads it.
///
/// That machine says how far its clock is from UTC, and its day and its
/// bedtime follow from there. Only the offset is the client's; the instant
/// stays the server's.
pub struct ClientClock {
    base: Arc<dyn Clock>,
    zone: TimeZone,
}

impl ClientClock {
    /// `base`'s now on a clock `offset_seconds` east of UTC. `None` for an
    /// offset no clock has.
    #[must_use]
    pub fn new(base: Arc<dyn Clock>, offset_seconds: i32) -> Option<Self> {
        if offset_seconds.unsigned_abs() > MAX_UTC_OFFSET_SECONDS.unsigned_abs() {
            return None;
        }
        let offset = Offset::from_seconds(offset_seconds).ok()?;
        Some(Self { base, zone: TimeZone::fixed(offset) })
    }
}

impl Clock for ClientClock {
    fn now_unix(&self) -> f64 {
        self.base.now_unix()
    }

    fn local_now(&self) -> DateTime {
        civil_at(self.now_unix(), &self.zone)
    }

    fn unix_at(&self, at: DateTime) -> f64 {
        unix_of(at, &self.zone)
    }
}

/// Today's tracking date as `YYYY-MM-DD`, shifted so the day rolls over at
/// `reset_hour` rather than midnight.
pub fn current_date(reset_hour: u32, clock: &dyn Clock) -> String {
    today(reset_hour, clock).to_string()
}

fn today(reset_hour: u32, clock: &dyn Clock) -> Date {
    let mut now = clock.local_now();
    if u32::try_from(now.hour()).unwrap_or(0) < reset_hour {
        now = now.saturating_sub(1.day());
    }
    now.date()
}

/// When the current tracking day began, in Unix seconds.
fn day_start(reset_hour: u32, clock: &dyn Clock) -> f64 {
    start_of(today(reset_hour, clock), reset_hour, clock)
}

/// When the tracking day `day` begins on this clock, in Unix seconds.
fn start_of(day: Date, reset_hour: u32, clock: &dyn Clock) -> f64 {
    let midnight = day.to_datetime(Time::midnight());
    clock.unix_at(midnight.saturating_add(i64::from(reset_hour.min(24)).hours()))
}

/// The earliest instant that counts toward the stored day, for this sender.
///
/// The stored day began when the first machine to reach it started it. A
/// sender still in its own yesterday (a later `reset_hour`, a clock further
/// west) has a day start a day too early, and what it sends from before the
/// stored day began was yesterday's. A sender whose own start of that date is
/// the earlier one said nothing in between, or it would have started the day,
/// so its work since then is in no other day and counts.
///
/// Where the state does not say when its day began, it is the sender's own
/// start of the stored date.
fn floor_of_the_day(state: &State, config: &TimeConfig, clock: &dyn Clock) -> f64 {
    let own = state.date.parse::<Date>().map_or_else(
        |_| day_start(config.reset_hour, clock),
        |day| start_of(day, config.reset_hour, clock),
    );
    state.day_began.filter(|began| began.is_finite()).map_or(own, |began| began.min(own))
}

/// How many days ahead of a sender's own today the stored day can be and
/// still stand. Two senders' days are never further apart: a clock is at most
/// [`MAX_UTC_OFFSET_SECONDS`] from UTC either way, and a `reset_hour` moves a
/// day by at most one more.
const DAYS_APART: u32 = 3;

/// Apply the daily rollover: if the stored day is over, archive it into
/// `history` (when it had recorded time) and reset the daily fields. Returns
/// `true` if the date changed (so callers can persist).
///
/// [`day::stands_within`] says when a day is not over: a date ahead of the
/// sender's today is kept, since clients may differ in `reset_hour` or in time
/// zone, and the one whose day begins later must not throw the day away. Such
/// a sender is behind by up to `DAYS_APART` days, and must never move the
/// date back: two that took turns at it would close the day at every request,
/// each time adding its total to the history again.
///
/// The new day begins when the sender's does, which can be hours before this
/// request. A machine whose own day ends later sent its work of those hours
/// while the old day still stood, and will send it again as part of the day
/// it is still in. So what is stored is split there: the time before goes
/// into the history, the time since is the new day's. A threshold that time
/// still reaches, and that was nudged for, stays given.
pub fn apply_rollover(state: &mut State, config: &TimeConfig, clock: &dyn Clock) -> bool {
    let today = today(config.reset_hour, clock);
    if day::stands_within(&state.date, &today.to_string(), DAYS_APART) {
        return false;
    }
    let began = start_of(today, config.reset_hour, clock);
    let stored = std::mem::take(&mut state.intervals);
    // A total with no intervals behind it is all there is to go by.
    let mut closed = state.accumulated_minutes;
    let mut since = Vec::new();
    if !stored.is_empty() {
        let mut before = Vec::new();
        for iv in stored {
            push_interval(&mut before, Interval { end: iv.end.min(began), ..iv.clone() });
            push_interval(&mut since, Interval { start: iv.start.max(began), ..iv });
        }
        closed = breakdown(&before).total;
    }
    let mut history = std::mem::take(&mut state.history);
    day::close(&mut history, &state.date, closed);
    let minutes = breakdown(&since).total;
    let mut nudges_given = std::mem::take(&mut state.nudges_given);
    nudges_given.retain(|&threshold| minutes > 0.0 && minutes >= i64_to_f64(threshold));
    *state = State {
        date: today.to_string(),
        accumulated_minutes: minutes,
        nudges_given,
        history,
        intervals: since,
        day_began: Some(began),
        ..State::default()
    };
    true
}

/// Whether we're in the bedtime window (the hour before `reset_hour`, on
/// this clock) and haven't nudged yet. Sets `bedtime_nudge_given` when it
/// fires.
pub fn check_bedtime(state: &mut State, config: &TimeConfig, clock: &dyn Clock) -> bool {
    if state.bedtime_nudge_given {
        return false;
    }
    let hour = u32::try_from(clock.local_now().hour()).unwrap_or(u32::MAX);
    if day::is_bedtime(i64::from(config.reset_hour), hour) {
        state.bedtime_nudge_given = true;
        return true;
    }
    false
}

/// Zero the daily timer. History is preserved, and so is when the day began.
pub fn reset_daily(state: &mut State) {
    state.accumulated_minutes = 0.0;
    state.nudges_given.clear();
    state.ignored = false;
    state.bedtime_nudge_given = false;
    state.intervals.clear();
}

/// Set or toggle the `ignored` flag; returns the new value.
pub fn set_ignored(state: &mut State, value: Option<bool>) -> bool {
    state.ignored = value.unwrap_or(!state.ignored);
    state.ignored
}

/// Merge a client's closed intervals into the stored set.
///
/// This is the heart of the local-first sync path: clients account time locally
/// (offline-tolerant) and push their day's closed intervals here. Intervals are
/// absolute Unix spans, so the merge is the same union the single-machine engine
/// already does: two machines are just more sessions to union.
///
/// To stay idempotent under re-pushes (a client always sends its *full* day),
/// what is stored of a session in the incoming set is replaced, from the first
/// moment that session's incoming intervals name; intervals from other
/// sessions (i.e. other machines) are kept. The daily total is always the
/// union across everything stored.
///
/// A client's own day need not be the stored one: another time zone, or a
/// later `reset_hour`. While it is still in yesterday, what it sends from
/// before the stored day began is left out (see `floor_of_the_day`): it is not
/// today's. Once its own day begins, its full day is what it has done since,
/// and a session that runs on sends nothing of the hours before. So what is
/// stored of a session from before the first moment it now names is kept:
/// those hours are the stored day's, and the sender no longer has them.
///
/// When `check_nudges` is set (a prompt event in synchronous mode) the highest
/// newly-crossed threshold and the bedtime window are evaluated against the
/// merged total; a plain sync leaves nudge bookkeeping untouched.
pub fn merge_intervals(
    state: &mut State,
    config: &TimeConfig,
    incoming: Vec<Interval>,
    check_nudges: bool,
    clock: &dyn Clock,
) -> (Option<i64>, bool) {
    if !incoming.is_empty() {
        // The first moment each session in the push names.
        let mut first: HashMap<&str, f64> = HashMap::new();
        for iv in &incoming {
            first
                .entry(iv.session_id.as_str())
                .and_modify(|at| *at = at.min(iv.start))
                .or_insert(iv.start);
        }
        state.intervals.retain_mut(|stored| {
            if let Some(&first) = first.get(stored.session_id.as_str()) {
                stored.end = stored.end.min(first);
            }
            stored.end > stored.start
        });
        let start = floor_of_the_day(state, config, clock);
        for iv in incoming {
            push_interval(&mut state.intervals, Interval { start: iv.start.max(start), ..iv });
        }
    }
    state.accumulated_minutes = breakdown(&state.intervals).total;

    if !check_nudges {
        return (None, false);
    }
    // Every threshold the merged total reaches is marked, and the highest is
    // the one to nudge with.
    let crossed = day::crossed(
        &config.nudge_thresholds_minutes,
        &mut state.nudges_given,
        state.accumulated_minutes,
    );
    // Only consider bedtime when no threshold fired and nudging isn't paused
    // (check_bedtime has a once-per-night side effect).
    let bedtime = crossed.is_none() && !state.ignored && check_bedtime(state, config, clock);
    (crossed, bedtime)
}

#[cfg(test)]
// The times here are compared exactly, and `mul_add` rounds a sum another way.
#[allow(clippy::suboptimal_flops)]
mod tests {
    use std::sync::Mutex;

    use super::{
        super::model::{HISTORY_MAX, HistoryEntry, Kind},
        *,
    };

    /// Test clock with a settable unix time and local datetime.
    struct FixedClock {
        unix: Mutex<f64>,
        local: Mutex<DateTime>,
    }

    impl FixedClock {
        fn new(unix: f64) -> Self {
            Self {
                unix: Mutex::new(unix),
                local: Mutex::new(jiff::civil::date(2026, 3, 16).at(12, 0, 0, 0)),
            }
        }
        fn set_unix(&self, v: f64) {
            *self.unix.lock().unwrap() = v;
        }
        fn set_local(&self, dt: DateTime) {
            *self.local.lock().unwrap() = dt;
        }
    }

    impl Clock for FixedClock {
        fn now_unix(&self) -> f64 {
            *self.unix.lock().unwrap()
        }
        fn local_now(&self) -> DateTime {
            *self.local.lock().unwrap()
        }
    }

    fn config() -> TimeConfig {
        TimeConfig {
            reset_hour: 2,
            nudge_thresholds_minutes: vec![60, 120, 180, 240],
            utc_offset_seconds: None,
        }
    }

    fn interval(session: &str, start: f64, end: f64) -> Interval {
        Interval { session_id: session.to_string(), kind: Kind::Agent, start, end }
    }

    #[test]
    fn the_total_is_the_union_of_what_is_stored() {
        let clock = FixedClock::new(1_710_567_900.0);
        let now = clock.now_unix();
        let mut state = State { date: "2026-03-16".to_string(), ..State::default() };
        let mut merge = |intervals| {
            merge_intervals(&mut state, &config(), intervals, false, &clock);
            (state.accumulated_minutes, breakdown(&state.intervals).overlap)
        };
        // Two machines over the same six minutes, one a minute late.
        assert_eq!(merge(vec![interval("a", now - 360.0, now)]), (6.0, 0.0));
        assert_eq!(merge(vec![interval("b", now - 300.0, now)]), (6.0, 5.0));
        // Sending nothing changes nothing, and a total with nothing behind it
        // does not stand.
        assert_eq!(merge(vec![]), (6.0, 5.0));
        let mut orphan = State { accumulated_minutes: 75.0, ..State::default() };
        merge_intervals(&mut orphan, &config(), vec![], false, &clock);
        assert_eq!(orphan.accumulated_minutes, 0.0);
    }

    #[test]
    fn rollover_archives_previous_day() {
        let clock = FixedClock::new(1_710_567_900.0);
        // local time noon on 2026-03-16 -> today is 2026-03-16
        let mut state = State {
            date: "2026-03-15".to_string(),
            accumulated_minutes: 123.0,
            nudges_given: vec![60],
            ignored: true,
            ..State::default()
        };
        let changed = apply_rollover(&mut state, &config(), &clock);
        assert!(changed);
        assert_eq!(state.date, "2026-03-16");
        assert_eq!(state.accumulated_minutes, 0.0);
        assert_eq!(state.nudges_given, Vec::<i64>::new());
        assert!(!state.ignored);
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history[0].date, "2026-03-15");
        assert_eq!(state.history[0].minutes, 123.0);
    }

    #[test]
    fn rollover_skips_archive_for_empty_day() {
        let clock = FixedClock::new(1_710_567_900.0);
        let mut state = State::default(); // date == ""
        let changed = apply_rollover(&mut state, &config(), &clock);
        assert!(changed);
        assert_eq!(state.date, "2026-03-16");
        assert_eq!(state.history, []);
    }

    #[test]
    fn rollover_noop_same_day() {
        let clock = FixedClock::new(1_710_567_900.0);
        let mut state =
            State { date: "2026-03-16".to_string(), accumulated_minutes: 30.0, ..State::default() };
        let changed = apply_rollover(&mut state, &config(), &clock);
        assert!(!changed);
        assert_eq!(state.accumulated_minutes, 30.0);
    }

    #[test]
    fn current_date_shifts_before_reset_hour() {
        let clock = FixedClock::new(0.0);
        // 01:30 local on 2026-03-16, reset_hour 2 -> still 2026-03-15
        clock.set_local(jiff::civil::date(2026, 3, 16).at(1, 30, 0, 0));
        assert_eq!(current_date(2, &clock), "2026-03-15");
    }

    #[test]
    fn history_capped_at_max() {
        let clock = FixedClock::new(1_710_567_900.0);
        let mut history: Vec<HistoryEntry> = (0..HISTORY_MAX)
            .map(|i| HistoryEntry { date: format!("2026-01-{:02}", i + 1), minutes: 10.0 })
            .collect();
        // prepend marker we expect to be evicted
        history.insert(0, HistoryEntry { date: "1999-01-01".to_string(), minutes: 1.0 });
        let mut state = State {
            date: "2026-03-15".to_string(),
            accumulated_minutes: 5.0,
            history,
            ..State::default()
        };
        apply_rollover(&mut state, &config(), &clock);
        assert_eq!(state.history.len(), HISTORY_MAX);
        assert!(state.history.iter().all(|e| e.date != "1999-01-01"));
    }

    #[test]
    fn bedtime_fires_once_in_window() {
        let clock = FixedClock::new(0.0);
        // reset_hour 2 -> bedtime hour 1
        clock.set_local(jiff::civil::date(2026, 3, 16).at(1, 15, 0, 0));
        let mut state = State::default();
        assert!(check_bedtime(&mut state, &config(), &clock));
        assert!(state.bedtime_nudge_given);
        // second call same window -> false
        assert!(!check_bedtime(&mut state, &config(), &clock));
    }

    #[test]
    fn bedtime_outside_window() {
        let clock = FixedClock::new(0.0);
        clock.set_local(jiff::civil::date(2026, 3, 16).at(12, 0, 0, 0));
        let mut state = State::default();
        assert!(!check_bedtime(&mut state, &config(), &clock));
    }

    #[test]
    fn reset_daily_clears_fields_keeps_history() {
        let mut state = State {
            accumulated_minutes: 99.0,
            nudges_given: vec![60, 120],
            ignored: true,
            bedtime_nudge_given: true,
            history: vec![HistoryEntry { date: "2026-03-15".to_string(), minutes: 10.0 }],
            intervals: vec![interval("a", 0.0, 5940.0)],
            day_began: Some(-60.0),
            ..State::default()
        };
        reset_daily(&mut state);
        assert_eq!(state.accumulated_minutes, 0.0);
        assert!(state.nudges_given.is_empty() && state.intervals.is_empty());
        assert!(!state.ignored);
        assert!(!state.bedtime_nudge_given);
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.day_began, Some(-60.0));
    }

    #[test]
    fn set_ignored_toggles_and_sets() {
        let mut state = State::default();
        assert!(set_ignored(&mut state, None)); // false -> true
        assert!(!set_ignored(&mut state, None)); // true -> false
        assert!(set_ignored(&mut state, Some(true)));
        assert!(set_ignored(&mut state, Some(true))); // idempotent set
    }

    /// 02:20 local time, 20 minutes into 2026-03-16.
    fn just_after_the_reset() -> FixedClock {
        let clock = FixedClock::new(1_710_567_900.0);
        clock.set_local(jiff::civil::date(2026, 3, 16).at(2, 20, 0, 0));
        clock
    }

    #[test]
    fn a_client_with_a_later_reset_hour_does_not_end_the_day() {
        let clock = just_after_the_reset();
        let mut state =
            State { date: "2026-03-16".to_string(), accumulated_minutes: 30.0, ..State::default() };
        let later = TimeConfig { reset_hour: 4, ..config() };
        assert!(!apply_rollover(&mut state, &later, &clock));
        assert_eq!(state.accumulated_minutes, 30.0);
    }

    #[test]
    fn a_date_is_in_the_history_once() {
        let clock = FixedClock::new(1_710_567_900.0);
        let mut state = State {
            date: "2026-03-15".to_string(),
            accumulated_minutes: 30.0,
            history: vec![HistoryEntry { date: "2026-03-15".to_string(), minutes: 12.0 }],
            ..State::default()
        };
        apply_rollover(&mut state, &config(), &clock);
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history[0].minutes, 42.0);
    }

    #[test]
    fn a_merge_leaves_out_what_is_from_another_day() {
        let clock = just_after_the_reset();
        let now = clock.now_unix();
        let start = now - 1200.0;
        let mut state = State { date: "2026-03-16".to_string(), ..State::default() };
        let mut merge = |intervals| {
            merge_intervals(&mut state, &config(), intervals, false, &clock);
            state.accumulated_minutes
        };
        let yesterday = || interval("a", start - 7200.0, start - 3600.0);
        assert_eq!(merge(vec![yesterday()]), 0.0);
        assert_eq!(merge(vec![yesterday(), interval("a", start - 600.0, now)]), 20.0);
        // Nothing of the session is left, so neither is its time.
        assert_eq!(merge(vec![yesterday()]), 0.0);
    }

    /// Move `clock` to `hour:minute` on 2026-03-16 and say what Unix time
    /// that is.
    fn on_the_16th(clock: &FixedClock, hour: i8, minute: i8) -> f64 {
        let reset = 1_710_567_900.0 - 1200.0;
        let hours = i32::from(hour).saturating_sub(2).saturating_mul(3600);
        let minutes = i32::from(minute).saturating_mul(60);
        let unix = reset + f64::from(hours.saturating_add(minutes));
        clock.set_unix(unix);
        clock.set_local(jiff::civil::date(2026, 3, 16).at(hour, minute, 0, 0));
        unix
    }

    /// Two machines share a token. One resets at two, the other at four.
    #[test]
    fn a_later_reset_hour_does_not_book_yesterday_into_today() {
        let clock = FixedClock::new(0.0);
        let (two, four) = (config(), TimeConfig { reset_hour: 4, ..config() });
        let hour = 3600.0;

        // Ten past two: the first machine starts the 16th.
        let now = on_the_16th(&clock, 2, 10);
        let reset = now - 600.0;
        let mut state = State {
            date: "2026-03-15".to_string(),
            intervals: vec![interval("a", reset - 6.0 * hour, reset - 4.5 * hour)],
            accumulated_minutes: 90.0,
            ..State::default()
        };
        assert!(apply_rollover(&mut state, &two, &clock));
        assert_eq!(state.day_began, Some(reset));

        // Three o'clock: the second is still in its 15th, and sends that day.
        on_the_16th(&clock, 3, 0);
        let yesterday = || interval("b", reset - 6.0 * hour, reset - 5.0 * hour);
        assert!(!apply_rollover(&mut state, &four, &clock));
        let (crossed, _) = merge_intervals(&mut state, &four, vec![yesterday()], true, &clock);
        assert_eq!((state.accumulated_minutes, crossed), (0.0, None));
        assert!(state.intervals.is_empty() && state.nudges_given.is_empty());

        // What it did after the 16th began is the 16th's, whatever its own
        // reset hour says: the 15th is closed.
        let across = interval("c", reset - 1200.0, reset + 1800.0);
        merge_intervals(&mut state, &four, vec![yesterday(), across], false, &clock);
        assert_eq!(state.accumulated_minutes, 30.0);

        // Noon, and ten more minutes of work on its own 16th.
        let now = on_the_16th(&clock, 12, 0);
        assert!(!apply_rollover(&mut state, &four, &clock));
        merge_intervals(&mut state, &four, vec![interval("d", now - 600.0, now)], false, &clock);
        assert_eq!(state.accumulated_minutes, 40.0);
        assert_eq!(state.date, "2026-03-16");
        assert_eq!(state.history, vec![HistoryEntry { date: "2026-03-15".into(), minutes: 90.0 }]);
    }

    /// The machine that resets at four works through the night in one session.
    #[test]
    fn a_session_that_runs_across_its_own_machines_reset_keeps_its_earlier_hours() {
        let (two, four) = (config(), TimeConfig { reset_hour: 4, ..config() });
        // How long before four the night's work was last sent, and the total
        // at half past four. A second apart or less, the two are stored as one.
        for (gap, minutes) in [(600.0, 140.0), (0.5, 150.0)] {
            let clock = FixedClock::new(0.0);
            // Ten past two: the other machine starts the 16th.
            let two_o_clock = on_the_16th(&clock, 2, 10) - 600.0;
            let four_o_clock = two_o_clock + 7200.0;
            let mut state = State { date: "2026-03-15".to_string(), ..State::default() };
            assert!(apply_rollover(&mut state, &two, &clock));

            // Just before four this one is in its 15th still, and sends what
            // it has done since one.
            on_the_16th(&clock, 3, 59);
            let night = interval("night", two_o_clock - 3600.0, four_o_clock - gap);
            merge_intervals(&mut state, &four, vec![night], false, &clock);
            assert_eq!(state.accumulated_minutes, 120.0 - gap / 60.0, "{gap}");

            // Half past four: its own 16th began at four, and its day is now
            // what it has done since. What it sent of the two hours before is
            // still the 16th's, however often it sends the rest.
            let now = on_the_16th(&clock, 4, 30);
            for _ in 0..2 {
                assert!(!apply_rollover(&mut state, &four, &clock));
                let morning = vec![interval("night", four_o_clock, now)];
                merge_intervals(&mut state, &four, morning, false, &clock);
                assert_eq!(state.accumulated_minutes, minutes, "{gap}");
            }
        }
    }

    /// The machine with the later hour can be the one that starts the day.
    #[test]
    fn a_day_started_late_still_counts_the_morning_of_an_earlier_riser() {
        let clock = FixedClock::new(0.0);
        let (two, four) = (config(), TimeConfig { reset_hour: 4, ..config() });
        let now = on_the_16th(&clock, 4, 10);
        let two_o_clock = now - 2.0 * 3600.0 - 600.0;
        let mut state = State { date: "2026-03-15".to_string(), ..State::default() };
        assert!(apply_rollover(&mut state, &four, &clock));
        assert_eq!(state.day_began, Some(two_o_clock + 7200.0));

        // The other machine said nothing since two. Its 16th began then.
        let now = on_the_16th(&clock, 4, 30);
        assert!(!apply_rollover(&mut state, &two, &clock));
        let sent = vec![
            interval("a", two_o_clock - 3600.0, two_o_clock - 1800.0),
            interval("b", two_o_clock + 900.0, now),
        ];
        merge_intervals(&mut state, &two, sent, false, &clock);
        assert_eq!(state.accumulated_minutes, 135.0);
    }

    #[test]
    fn state_that_does_not_say_when_its_day_began_goes_by_the_senders_start_of_it() {
        let clock = FixedClock::new(0.0);
        let now = on_the_16th(&clock, 3, 0);
        let sent = || vec![interval("a", now - 7.0 * 3600.0, now - 1800.0)];
        for (reset_hour, minutes) in [(2, 30.0), (4, 0.0)] {
            let config = TimeConfig { reset_hour, ..config() };
            for day_began in [None, Some(f64::NAN), Some(f64::INFINITY)] {
                let mut state =
                    State { date: "2026-03-16".to_string(), day_began, ..State::default() };
                merge_intervals(&mut state, &config, sent(), false, &clock);
                assert_eq!(state.accumulated_minutes, minutes, "{reset_hour} {day_began:?}");
            }
        }
        // A date that is no date: the sender's own day.
        let mut state = State { date: "soon".to_string(), ..State::default() };
        merge_intervals(&mut state, &config(), sent(), false, &clock);
        assert_eq!(state.accumulated_minutes, 30.0);
    }

    #[test]
    fn the_system_clock_agrees_with_itself() {
        let tokyo = TimeZone::fixed(Offset::constant(9));
        for clock in [SystemClock::local(), SystemClock::in_zone(tokyo)] {
            let (now, local) = (clock.now_unix(), clock.local_now());
            assert!((clock.unix_at(local) - now).abs() < 5.0);
            let start = day_start(2, &clock);
            assert!(start <= clock.now_unix() && now - start < 26.0 * 3600.0);
        }
    }

    #[test]
    fn a_clients_clock_says_which_day_it_is() {
        // Ten past two on the 16th where the server is, on UTC: ten past six
        // in the evening of the 15th for a client eight hours behind.
        let server_reads = jiff::civil::date(2026, 3, 16).at(2, 10, 0, 0);
        let server = Arc::new(FixedClock::new(unix_of(server_reads, &TimeZone::UTC)));
        server.set_local(server_reads);
        assert_eq!(current_date(2, server.as_ref()), "2026-03-16");

        let client = ClientClock::new(server.clone(), -8 * 3600).unwrap();
        assert_eq!(client.local_now(), jiff::civil::date(2026, 3, 15).at(18, 10, 0, 0));
        assert_eq!(current_date(2, &client), "2026-03-15");
        // Its day began at two in its own morning.
        assert_eq!(client.now_unix() - day_start(2, &client), 16.0 * 3600.0 + 600.0);

        // An hour earlier the server's clock read bedtime; the client's read five.
        let server_reads = jiff::civil::date(2026, 3, 16).at(1, 10, 0, 0);
        server.set_unix(unix_of(server_reads, &TimeZone::UTC));
        server.set_local(server_reads);
        assert!(check_bedtime(&mut State::default(), &config(), server.as_ref()));
        assert!(!check_bedtime(&mut State::default(), &config(), &client));
    }

    /// A server on UTC whose clock reads `at`.
    fn server_on_utc(at: DateTime) -> Arc<FixedClock> {
        let server = Arc::new(FixedClock::new(0.0));
        turn_to(&server, at);
        server
    }

    /// Move a server on UTC to `at`.
    fn turn_to(server: &FixedClock, at: DateTime) {
        server.set_unix(unix_of(at, &TimeZone::UTC));
        server.set_local(at);
    }

    /// Kiritimati is 14 hours ahead of UTC and Baker Island 12 behind: for two
    /// hours of every day their tracking dates are two apart.
    #[test]
    fn machines_more_than_a_day_apart_do_not_take_turns_at_ending_the_day() {
        let server = server_on_utc(jiff::civil::date(2026, 3, 16).at(12, 30, 0, 0));
        let east = ClientClock::new(server.clone(), 14 * 3600).unwrap();
        let west = ClientClock::new(server.clone(), -12 * 3600).unwrap();
        assert_eq!(current_date(2, &east), "2026-03-17");
        assert_eq!(current_date(2, &west), "2026-03-15");

        let config = TimeConfig { nudge_thresholds_minutes: vec![10, 20], ..config() };
        let now = server.now_unix();
        let mut state = State { date: "2026-03-16".to_string(), ..State::default() };
        let mut nudged = Vec::new();
        for _ in 0..3 {
            for (clock, session, start, end) in
                [(&east, "east", now - 1200.0, now), (&west, "west", now - 7200.0, now - 600.0)]
            {
                apply_rollover(&mut state, &config, clock);
                let sent = vec![interval(session, start, end)];
                nudged.push(merge_intervals(&mut state, &config, sent, true, clock).0);
            }
        }
        // The day the east began half an hour ago stands, and is closed by
        // nobody. The west's work since then is in it, and nothing is said
        // twice.
        assert_eq!(state.date, "2026-03-17");
        assert_eq!(state.accumulated_minutes, 30.0);
        assert!(state.history.is_empty(), "{:?}", state.history);
        assert_eq!(nudged, [Some(20), None, None, None, None, None]);
    }

    #[test]
    fn a_date_further_ahead_than_any_sender_could_be_is_over() {
        let clock = FixedClock::new(1_710_567_900.0);
        for (stored, stands) in [("2026-03-19", true), ("2026-03-20", false), ("2027-03-16", false)]
        {
            let mut state =
                State { date: stored.to_string(), accumulated_minutes: 5.0, ..State::default() };
            assert_eq!(!apply_rollover(&mut state, &config(), &clock), stands, "{stored}");
            assert_eq!(state.date == stored, stands, "{stored}");
        }
    }

    /// A laptop eight hours behind UTC and a machine on UTC, both with a reset
    /// hour of two: the laptop's 15th runs on for eight hours after the other
    /// machine's 16th began.
    #[test]
    fn a_day_another_machine_ends_keeps_what_was_already_sent_of_the_new_one() {
        let at = |hour, minute| jiff::civil::date(2026, 3, 16).at(hour, minute, 0, 0);
        let server = server_on_utc(at(3, 30));
        let laptop = ClientClock::new(server.clone(), -8 * 3600).unwrap();
        assert_eq!(current_date(2, &laptop), "2026-03-15");
        let midnight = unix_of(at(0, 0), &TimeZone::UTC);
        let whole_day = |until: f64| vec![interval("laptop", midnight, until)];
        let mut state = State { date: "2026-03-15".to_string(), ..State::default() };

        // Half past three: the laptop has worked since midnight, and says so.
        let sent = whole_day(server.now_unix());
        let nudge = merge_intervals(&mut state, &config(), sent, true, &laptop).0;
        assert_eq!((state.accumulated_minutes, nudge), (210.0, Some(180)));

        // A minute later the other machine begins the 16th, which is an hour
        // and a half old. The two hours before it are the 15th's.
        turn_to(&server, at(3, 31));
        assert!(apply_rollover(&mut state, &config(), server.as_ref()));
        assert_eq!(state.date, "2026-03-16");
        let closed = [HistoryEntry { date: "2026-03-15".to_string(), minutes: 120.0 }];
        assert_eq!(state.history, closed);
        assert_eq!(state.accumulated_minutes, 90.0);
        let since_two = interval("laptop", midnight + 7200.0, midnight + 12_600.0);
        assert_eq!(state.intervals, [since_two]);
        assert_eq!(state.day_began, Some(midnight + 7200.0));
        assert_eq!(state.nudges_given, [60]);

        // The laptop, still in its 15th, sends that whole day again. No
        // minute is in both days, and no nudge is given twice.
        turn_to(&server, at(3, 35));
        assert!(!apply_rollover(&mut state, &config(), &laptop));
        let sent = whole_day(server.now_unix());
        let nudge = merge_intervals(&mut state, &config(), sent, true, &laptop).0;
        assert_eq!((state.accumulated_minutes, nudge), (95.0, None));
        assert_eq!(state.history, closed);
    }

    #[test]
    fn an_offset_no_clock_has_is_refused() {
        let server: Arc<dyn Clock> = Arc::new(FixedClock::new(0.0));
        let clock = |offset| ClientClock::new(Arc::clone(&server), offset);
        for offset in [MAX_UTC_OFFSET_SECONDS + 1, -MAX_UTC_OFFSET_SECONDS - 1, i32::MAX, i32::MIN]
        {
            assert!(clock(offset).is_none(), "{offset}");
        }
        // Kiritimati, Baker Island, Nepal.
        for offset in [0, 14 * 3600, -12 * 3600, 5 * 3600 + 45 * 60] {
            assert!(clock(offset).is_some(), "{offset}");
        }
    }

    #[test]
    fn an_hour_no_clock_has_is_not_a_panic() {
        let clock = FixedClock::new(1_710_567_900.0);
        for reset_hour in [23, 24, 25, u32::MAX] {
            assert!(day_start(reset_hour, &clock) <= clock.now_unix(), "{reset_hour}");
        }
    }
}
