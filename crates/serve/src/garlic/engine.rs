//! Pure time-accounting logic, garlic-backend's engine unchanged.
//!
//! Every function is synchronous and side-effect free apart from mutating the
//! `State` it is handed, which lets the storage layer run them inside a locked
//! read-modify-write critical section. Time is read through the `Clock` trait
//! so the server clock is the single source of truth across all clients.

use std::{collections::HashSet, sync::Arc};

use jiff::{
    Timestamp, ToSpan,
    civil::{Date, DateTime, Time},
    tz::{Offset, TimeZone},
};

use super::model::{HISTORY_MAX, HistoryEntry, Interval, Kind, OpenCursor, State, TimeConfig};

/// Intervals closer than this (seconds) are treated as abutting for coalescing.
const COALESCE_EPSILON_SECS: f64 = 1.0;

/// Per-day derived totals (minutes): union total, per-kind unions, and the
/// concurrent (2+ sessions) wall-clock time tracked as a neutral fact.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DayBreakdown {
    /// Time with at least one session active.
    pub total: f64,
    /// Time with some agent generating.
    pub agent: f64,
    /// Time spent reading, thinking or typing in some session.
    pub user: f64,
    /// Time with two or more sessions active.
    pub overlap: f64,
}

/// Sweep-line over closed intervals; unions overlapping time so two parallel
/// agents over the same wall-clock hour count once, and reports concurrency.
pub fn breakdown(intervals: &[Interval]) -> DayBreakdown {
    let mut events: Vec<(f64, i32, Kind)> = Vec::with_capacity(intervals.len() * 2);
    for iv in intervals {
        if iv.end <= iv.start {
            continue;
        }
        events.push((iv.start, 1, iv.kind));
        events.push((iv.end, -1, iv.kind));
    }
    if events.is_empty() {
        return DayBreakdown::default();
    }
    events.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let (mut total, mut agent, mut user, mut overlap) = (0.0, 0.0, 0.0, 0.0);
    let (mut active, mut active_agent, mut active_user) = (0i32, 0i32, 0i32);
    let mut last: Option<f64> = None;
    for (t, delta, kind) in events {
        if let Some(prev) = last {
            let dt = t - prev;
            if dt > 0.0 {
                if active >= 1 {
                    total += dt;
                }
                if active >= 2 {
                    overlap += dt;
                }
                if active_agent >= 1 {
                    agent += dt;
                }
                if active_user >= 1 {
                    user += dt;
                }
            }
        }
        active += delta;
        match kind {
            Kind::Agent => active_agent += delta,
            Kind::User => active_user += delta,
        }
        last = Some(t);
    }
    DayBreakdown {
        total: total / 60.0,
        agent: agent / 60.0,
        user: user / 60.0,
        overlap: overlap / 60.0,
    }
}

/// Append a closed interval, coalescing into the same session's most recent
/// interval when they share a kind and abut.
fn push_interval(intervals: &mut Vec<Interval>, iv: Interval) {
    if iv.end <= iv.start {
        return;
    }
    if let Some(prev) = intervals.iter_mut().rev().find(|p| p.session_id == iv.session_id)
        && prev.kind == iv.kind
        && (iv.start - prev.end).abs() <= COALESCE_EPSILON_SECS
    {
        prev.end = iv.end.max(prev.end);
        return;
    }
    intervals.push(iv);
}

fn take_cursor(state: &mut State, session_id: &str) -> Option<OpenCursor> {
    state.open.iter().position(|c| c.session_id == session_id).map(|pos| state.open.remove(pos))
}

fn open_cursor(state: &mut State, session_id: &str, kind: Kind, now: f64) {
    state.open.retain(|c| c.session_id != session_id);
    state.open.push(OpenCursor { session_id: session_id.to_string(), kind, start: now });
}

/// Close `session_id`'s open cursor into an interval, applying the rule for its
/// stored kind (user gaps over the cap dropped; agent time clamped).
fn close_cursor(state: &mut State, config: &TimeConfig, session_id: &str, now: f64) {
    let Some(cursor) = take_cursor(state, session_id) else {
        return;
    };
    let end = match cursor.kind {
        Kind::User => {
            let raw_gap = (now - cursor.start) / 60.0;
            if raw_gap > config.max_prompt_gap_minutes {
                return;
            }
            now
        }
        Kind::Agent => {
            let cap_secs = config.max_generation_minutes * 60.0;
            cursor.start + (now - cursor.start).min(cap_secs)
        }
    };
    seed_baseline(state, cursor.start);
    push_interval(
        &mut state.intervals,
        Interval { session_id: cursor.session_id, kind: cursor.kind, start: cursor.start, end },
    );
}

/// Preserve a pre-interval `accumulated_minutes` as one synthetic agent
/// interval on the first interval recorded after the backend upgrade.
fn seed_baseline(state: &mut State, anchor: f64) {
    if state.intervals.is_empty() && state.accumulated_minutes > 0.0 {
        let start = anchor - state.accumulated_minutes * 60.0;
        state.intervals.push(Interval {
            session_id: "migrated".to_string(),
            kind: Kind::Agent,
            start,
            end: anchor,
        });
    }
}

fn recompute_total(state: &mut State) {
    // With no intervals yet, leave `accumulated_minutes` untouched: an event
    // that closed no cursor (or a plain sync with no incoming intervals)
    // records nothing, and a migrated pre-interval baseline must not be zeroed
    //: it's seeded into a synthetic interval once a real interval is recorded.
    if state.intervals.is_empty() {
        return;
    }
    state.accumulated_minutes = breakdown(&state.intervals).total;
}

/// Source of "now", and of the time zone it is read in: the zone says when a
/// day begins and which hour is bedtime. The server's own is [`SystemClock`],
/// a request can bring its sender's ([`ClientClock`]), tests inject a fixed
/// one.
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
    let at = Timestamp::from_second(unix.floor() as i64).unwrap_or(Timestamp::UNIX_EPOCH);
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
    pub fn in_zone(zone: TimeZone) -> Self {
        Self { zone }
    }
}

impl Clock for SystemClock {
    fn now_unix(&self) -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn local_now(&self) -> DateTime {
        civil_at(self.now_unix(), &self.zone)
    }

    fn unix_at(&self, at: DateTime) -> f64 {
        unix_of(at, &self.zone)
    }
}

/// The server's now as the clock of the machine that sent a request reads it:
/// that machine says how far its clock is from UTC, and its day and its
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
/// `reset_hour` rather than midnight (mirrors `state.py::_current_date`).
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

/// Whether `cursor` is still inside the limit for its kind at `now`. Past it,
/// the client most likely crashed or the user stepped away.
fn is_live(cursor: &OpenCursor, config: &TimeConfig, now: f64) -> bool {
    let limit = match cursor.kind {
        Kind::Agent => config.max_generation_minutes,
        Kind::User => config.max_prompt_gap_minutes,
    };
    now - cursor.start <= limit * 60.0
}

/// Apply the daily rollover: if the stored date is not today, archive the
/// previous day into `history` (when it had recorded time) and reset the daily
/// fields. Returns `true` if the date changed (so callers can persist).
///
/// A date one day ahead of today is kept: clients may differ in `reset_hour`,
/// and the one with the later hour must not throw the day away.
///
/// A turn or gap that runs across the start of the day is split there. One
/// past its limit is dropped, as nothing says when it ended.
pub fn apply_rollover(state: &mut State, config: &TimeConfig, clock: &dyn Clock) -> bool {
    let today = today(config.reset_hour, clock);
    let stored = state.date.parse::<Date>().ok();
    if stored.is_some_and(|day| day == today || today.tomorrow().is_ok_and(|next| day == next)) {
        return false;
    }
    let (now, start) = (clock.now_unix(), day_start(config.reset_hour, clock));
    let mut open = std::mem::take(&mut state.open);
    open.retain(|c| c.start <= now && is_live(c, config, now));
    for cursor in open.iter_mut().filter(|c| c.start < start) {
        seed_baseline(state, cursor.start);
        push_interval(
            &mut state.intervals,
            Interval {
                session_id: cursor.session_id.clone(),
                kind: cursor.kind,
                start: cursor.start,
                end: start,
            },
        );
        cursor.start = start;
    }
    recompute_total(state);

    let mut history = std::mem::take(&mut state.history);
    if !state.date.is_empty() && state.accumulated_minutes > 0.0 {
        // A date can end twice, after the clock went back by more than a day.
        match history.iter_mut().find(|entry| entry.date == state.date) {
            Some(entry) => entry.minutes += state.accumulated_minutes,
            None => history.push(HistoryEntry {
                date: std::mem::take(&mut state.date),
                minutes: state.accumulated_minutes,
            }),
        }
        let excess = history.len().saturating_sub(HISTORY_MAX);
        history.drain(..excess);
    }
    *state = State {
        date: today.to_string(),
        history,
        open,
        day_began: Some(start),
        ..State::default()
    };
    true
}

/// Open a user-thinking cursor for `session_id` (mirrors `handle_session_start`).
pub fn apply_session_start(state: &mut State, session_id: &str, clock: &dyn Clock) {
    open_cursor(state, session_id, Kind::User, clock.now_unix());
}

/// Close the session's user-thinking interval, open an agent interval, and
/// return the highest newly-crossed nudge threshold (mirrors `handle_prompt`).
pub fn apply_prompt(
    state: &mut State,
    config: &TimeConfig,
    session_id: &str,
    clock: &dyn Clock,
) -> Option<i64> {
    let now = clock.now_unix();
    close_cursor(state, config, session_id, now);
    open_cursor(state, session_id, Kind::Agent, now);
    recompute_total(state);
    check_thresholds(state, config)
}

/// Close the session's agent interval (clamped) and open a user-thinking
/// interval (mirrors `handle_stop`).
pub fn apply_stop(state: &mut State, config: &TimeConfig, session_id: &str, clock: &dyn Clock) {
    let now = clock.now_unix();
    close_cursor(state, config, session_id, now);
    open_cursor(state, session_id, Kind::User, now);
    recompute_total(state);
}

/// Finalize the session's in-flight interval and drop its cursor so a killed
/// session can't leak time into the next one (mirrors `handle_session_end`).
pub fn apply_session_end(
    state: &mut State,
    config: &TimeConfig,
    session_id: &str,
    clock: &dyn Clock,
) {
    let now = clock.now_unix();
    close_cursor(state, config, session_id, now);
    state.open.retain(|c| c.session_id != session_id);
    recompute_total(state);
}

/// Return the highest threshold newly crossed this call, marking every
/// newly-crossed threshold as given.
///
/// When a merge jumps the total past several thresholds at once, marking only
/// the highest would let the lower ones re-fire one at a time on later prompts
///: nagging on every prompt and emitting a less severe message after the final
/// one. We mark them all and return the highest for the nudge.
fn check_thresholds(state: &mut State, config: &TimeConfig) -> Option<i64> {
    let mut thresholds = config.nudge_thresholds_minutes.clone();
    thresholds.sort_unstable();
    let mut highest = None;
    for &threshold in thresholds.iter() {
        if state.accumulated_minutes >= threshold as f64 && !state.nudges_given.contains(&threshold)
        {
            state.nudges_given.push(threshold);
            highest = Some(threshold);
        }
    }
    highest
}

/// Whether we're in the bedtime window (the hour before `reset_hour`) and
/// haven't nudged yet. Sets `bedtime_nudge_given` when it fires.
/// Mirrors `engine.py::check_bedtime`.
pub fn check_bedtime(state: &mut State, config: &TimeConfig, clock: &dyn Clock) -> bool {
    if state.bedtime_nudge_given {
        return false;
    }
    let bedtime_hour = (config.reset_hour % 24 + 23) % 24;
    if u32::try_from(clock.local_now().hour()).ok() == Some(bedtime_hour) {
        state.bedtime_nudge_given = true;
        return true;
    }
    false
}

/// Zero the daily timer (mirrors `cli.py::cmd_reset`). History is preserved.
pub fn reset_daily(state: &mut State) {
    state.accumulated_minutes = 0.0;
    state.nudges_given.clear();
    state.ignored = false;
    state.last_event_time = 0.0;
    state.bedtime_nudge_given = false;
    state.intervals.clear();
    state.open.clear();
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
/// any stored interval whose `session_id` appears in the incoming set is
/// replaced; intervals from other sessions (i.e. other machines) are kept. The
/// daily total is then recomputed as the union across everything stored.
///
/// A client can still be in yesterday: another time zone, or a later
/// `reset_hour`. What it sends from before the stored day began is left out
/// (see [`floor_of_the_day`]): it is not today's.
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
        let sessions: HashSet<&str> = incoming.iter().map(|i| i.session_id.as_str()).collect();
        let had_some = !state.intervals.is_empty();
        state.intervals.retain(|i| !sessions.contains(i.session_id.as_str()));
        let start = floor_of_the_day(state, config, clock);
        for iv in incoming {
            push_interval(&mut state.intervals, Interval { start: iv.start.max(start), ..iv });
        }
        if had_some && state.intervals.is_empty() {
            state.accumulated_minutes = 0.0;
        }
    }
    recompute_total(state);

    if !check_nudges {
        return (None, false);
    }
    let crossed = check_thresholds(state, config);
    // Mirror apply_prompt: only consider bedtime when no threshold fired and
    // nudging isn't paused (check_bedtime has a once-per-night side effect).
    let bedtime = if crossed.is_none() && !state.ignored {
        check_bedtime(state, config, clock)
    } else {
        false
    };
    (crossed, bedtime)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// Test clock with a settable unix time and local datetime.
    struct FixedClock {
        unix: Mutex<f64>,
        local: Mutex<DateTime>,
    }

    impl FixedClock {
        fn new(unix: f64) -> Self {
            FixedClock {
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
            max_prompt_gap_minutes: 10.0,
            max_generation_minutes: 120.0,
            reset_hour: 2,
            nudge_thresholds_minutes: vec![60, 120, 180, 240],
            utc_offset_seconds: None,
        }
    }

    #[test]
    fn prompt_then_stop_splits_user_and_agent() {
        let base = 1_710_567_900.0;
        let clock = FixedClock::new(base);
        let mut state = State::default();
        apply_session_start(&mut state, "a", &clock);
        clock.set_unix(base + 180.0); // 3m thinking
        apply_prompt(&mut state, &config(), "a", &clock);
        clock.set_unix(base + 300.0); // 2m generation
        apply_stop(&mut state, &config(), "a", &clock);
        let b = breakdown(&state.intervals);
        assert!((b.user - 3.0).abs() < 0.01);
        assert!((b.agent - 2.0).abs() < 0.01);
        assert!((state.accumulated_minutes - 5.0).abs() < 0.01);
    }

    #[test]
    fn prompt_drops_gap_over_cap() {
        let base = 1_710_567_900.0;
        let clock = FixedClock::new(base);
        let mut state = State::default();
        apply_session_start(&mut state, "a", &clock);
        clock.set_unix(base + 1800.0); // 30m > cap 10
        apply_prompt(&mut state, &config(), "a", &clock);
        assert_eq!(state.accumulated_minutes, 0.0);
    }

    #[test]
    fn first_prompt_without_start_only_opens_agent() {
        let now = 1_710_567_900.0;
        let clock = FixedClock::new(now);
        let mut state = State::default();
        apply_prompt(&mut state, &config(), "a", &clock);
        assert_eq!(state.accumulated_minutes, 0.0);
        assert_eq!(state.open.len(), 1);
        assert_eq!(state.open[0].kind, Kind::Agent);
    }

    #[test]
    fn threshold_crosses_on_union_total() {
        let mut state = State { accumulated_minutes: 61.0, ..State::default() };
        assert_eq!(check_thresholds(&mut state, &config()), Some(60));
        assert!(state.nudges_given.contains(&60));
    }

    #[test]
    fn threshold_fires_once() {
        let mut state =
            State { accumulated_minutes: 66.0, nudges_given: vec![60], ..State::default() };
        assert_eq!(check_thresholds(&mut state, &config()), None);
    }

    #[test]
    fn multi_cross_marks_all_lower_thresholds_no_renag() {
        // A merge jumps the total past two thresholds at once: both must be
        // marked so the lower one doesn't re-fire on the next prompt.
        let mut state = State {
            accumulated_minutes: 130.0, // past 60 and 120 (config [60,120,180,240])
            ..State::default()
        };
        assert_eq!(check_thresholds(&mut state, &config()), Some(120));
        assert!(state.nudges_given.contains(&60));
        assert!(state.nudges_given.contains(&120));
        assert_eq!(check_thresholds(&mut state, &config()), None);
    }

    #[test]
    fn upgrade_baseline_survives_event_without_open_cursor() {
        // Migrated state (accumulated > 0, no intervals, no cursor). An event
        // that closes no cursor records no interval and must not zero the
        // migrated baseline via recompute.
        let base = 1_710_567_900.0;
        let clock = FixedClock::new(base);
        let mut state = State { accumulated_minutes: 90.0, ..State::default() };
        apply_stop(&mut state, &config(), "a", &clock);
        assert!((state.accumulated_minutes - 90.0).abs() < 0.01);
    }

    #[test]
    fn empty_sync_preserves_migrated_baseline() {
        // A plain sync (no incoming intervals) against a migrated backend state
        // must not zero the total.
        let clock = FixedClock::new(1_710_567_900.0);
        let mut state = State { accumulated_minutes: 75.0, ..State::default() };
        let (crossed, bedtime) = merge_intervals(&mut state, &config(), vec![], false, &clock);
        assert_eq!(crossed, None);
        assert!(!bedtime);
        assert!((state.accumulated_minutes - 75.0).abs() < 0.01);
    }

    #[test]
    fn stop_clamps_generation_time() {
        let base = 1_710_567_900.0;
        let clock = FixedClock::new(base);
        let mut state = State::default();
        apply_session_start(&mut state, "a", &clock);
        clock.set_unix(base + 60.0); // 1m thinking
        apply_prompt(&mut state, &config(), "a", &clock); // open agent
        clock.set_unix(base + 60.0 + 9000.0); // 150m generation, clamps to 120
        apply_stop(&mut state, &config(), "a", &clock);
        let b = breakdown(&state.intervals);
        assert!((b.agent - 120.0).abs() < 0.01);
    }

    #[test]
    fn session_end_finalizes_and_drops_cursor() {
        let base = 1_710_567_900.0;
        let clock = FixedClock::new(base);
        let mut state = State::default();
        apply_session_start(&mut state, "a", &clock);
        clock.set_unix(base + 60.0);
        apply_prompt(&mut state, &config(), "a", &clock); // open agent
        clock.set_unix(base + 60.0 + 600.0); // 10m generation
        apply_session_end(&mut state, &config(), "a", &clock);
        assert!(state.open.iter().all(|c| c.session_id != "a"));
        assert!((breakdown(&state.intervals).agent - 10.0).abs() < 0.01);
    }

    #[test]
    fn parallel_sessions_union_and_overlap() {
        let base = 1_710_567_900.0;
        let clock = FixedClock::new(base);
        let mut state = State::default();
        apply_session_start(&mut state, "a", &clock);
        apply_session_start(&mut state, "b", &clock);
        clock.set_unix(base + 60.0);
        apply_prompt(&mut state, &config(), "a", &clock); // user a [0,1]
        apply_prompt(&mut state, &config(), "b", &clock); // user b [0,1]
        clock.set_unix(base + 300.0);
        apply_stop(&mut state, &config(), "a", &clock); // agent a [1,5]
        clock.set_unix(base + 360.0);
        apply_stop(&mut state, &config(), "b", &clock); // agent b [1,6]
        let b = breakdown(&state.intervals);
        assert!((b.total - 6.0).abs() < 0.01);
        assert!((b.overlap - 5.0).abs() < 0.01);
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
        assert!(state.nudges_given.is_empty());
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
        assert!(state.history.is_empty());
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
            last_event_time: 123.0,
            bedtime_nudge_given: true,
            history: vec![HistoryEntry { date: "2026-03-15".to_string(), minutes: 10.0 }],
            ..State::default()
        };
        reset_daily(&mut state);
        assert_eq!(state.accumulated_minutes, 0.0);
        assert!(state.nudges_given.is_empty());
        assert!(!state.ignored);
        assert_eq!(state.last_event_time, 0.0);
        assert!(!state.bedtime_nudge_given);
        assert_eq!(state.history.len(), 1);
    }

    #[test]
    fn set_ignored_toggles_and_sets() {
        let mut state = State::default();
        assert!(set_ignored(&mut state, None)); // false -> true
        assert!(!set_ignored(&mut state, None)); // true -> false
        assert!(set_ignored(&mut state, Some(true)));
        assert!(set_ignored(&mut state, Some(true))); // idempotent set
    }

    #[test]
    fn set_unix_helper_is_usable() {
        // guard against dead-code warnings while documenting clock mutability
        let clock = FixedClock::new(1.0);
        clock.set_unix(2.0);
        assert_eq!(clock.now_unix(), 2.0);
    }

    /// 02:20 local time, 20 minutes into 2026-03-16.
    fn just_after_the_reset() -> FixedClock {
        let clock = FixedClock::new(1_710_567_900.0);
        clock.set_local(jiff::civil::date(2026, 3, 16).at(2, 20, 0, 0));
        clock
    }

    fn interval(session: &str, start: f64, end: f64) -> Interval {
        Interval { session_id: session.to_string(), kind: Kind::Agent, start, end }
    }

    #[test]
    fn a_turn_across_the_reset_is_split_between_the_days() {
        let clock = just_after_the_reset();
        let now = clock.now_unix();
        let open = |kind, start| OpenCursor { session_id: "a".to_string(), kind, start };
        let mut state = State {
            date: "2026-03-15".to_string(),
            accumulated_minutes: 100.0,
            open: vec![open(Kind::Agent, now - 3000.0)],
            ..State::default()
        };
        assert!(apply_rollover(&mut state, &config(), &clock));
        assert_eq!(state.history[0].minutes, 130.0);
        assert_eq!(state.open, vec![open(Kind::Agent, now - 1200.0)]);

        // Past its limit it says nothing about either day.
        let mut state = State {
            date: "2026-03-15".to_string(),
            open: vec![open(Kind::User, now - 3000.0)],
            ..State::default()
        };
        assert!(apply_rollover(&mut state, &config(), &clock));
        assert!(state.open.is_empty() && state.history.is_empty());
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
        let unix = reset + f64::from(i32::from(hour - 2) * 3600 + i32::from(minute) * 60);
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
