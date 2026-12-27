//! The rules of a tracking day that hold wherever the day is kept.
//!
//! garlic keeps a day in `state.toml`. The server that shares one day between
//! machines (`stockpot serve`) keeps its own, and calls these same functions,
//! so a rule is written once. They take plain data and return plain data: no
//! state file, no config, no clock. With [`crate::intervals`] they are all the
//! two sides share.
//!
//! What is not here, because the two sides differ in it: which date a moment
//! belongs to and when that day began (this machine's own clock here, a clock
//! a request can bring with it on the server), what a rollover does with a
//! turn still running (only garlic knows of one), and the merge of several
//! machines' intervals (only the server does that).

use chrono::NaiveDate;

use crate::state::{HistoryEntry, DATE, HISTORY_MAX};

/// Whether the day stored under `stored` is still the one to add to, when the
/// reader's own tracking date is `today`. Both are `YYYY-MM-DD`.
///
/// It is when the two are the same date, and also when the stored one is the
/// day after: a flight west or a later `reset_hour` moves today back, and that
/// must not throw the day away. Anything else (an older date, one further
/// ahead, one that is no date) is a day that is over.
pub fn stands(stored: &str, today: &str) -> bool {
    stands_within(stored, today, 1)
}

/// [`stands`], for readers whose own days can be up to `apart` days apart:
/// the stored day stands while it is `today` or no more than `apart` days
/// ahead of it.
///
/// One machine is never more than a day from where it was. Machines that share
/// a day can be: each has its own time zone and its own `reset_hour`, and the
/// one furthest behind must not end the day the one furthest ahead began.
pub fn stands_within(stored: &str, today: &str, apart: u32) -> bool {
    let date = |text: &str| NaiveDate::parse_from_str(text, DATE).ok();
    match (date(stored), date(today)) {
        (Some(stored), Some(today)) => {
            (0..=i64::from(apart)).contains(&stored.signed_duration_since(today).num_days())
        }
        _ => false,
    }
}

/// Close the day `date` into `history` with its total of `minutes`.
///
/// A day with no time, or with no date, leaves no entry. A date already in
/// the history is added to: a date can end twice, after the clock went back
/// by more than a day. The history keeps its last [`HISTORY_MAX`] days.
pub fn close(history: &mut Vec<HistoryEntry>, date: &str, minutes: f64) {
    // A total that is not a number is no total either.
    if date.is_empty() || minutes.is_nan() || minutes <= 0.0 {
        return;
    }
    match history.iter_mut().find(|entry| entry.date == date) {
        Some(entry) => entry.minutes += minutes,
        None => history.push(HistoryEntry {
            date: date.to_string(),
            minutes,
        }),
    }
    let excess = history.len().saturating_sub(HISTORY_MAX);
    history.drain(..excess);
}

/// The highest of `thresholds` (minutes) that a total of `minutes` reaches
/// and `given` does not yet hold. Every threshold reached is added to `given`.
///
/// When the total passes several thresholds at once (a long turn is only
/// counted when it ends, a merge can bring hours), all of them are marked,
/// not just the highest. Marking only the highest would leave the lower ones
/// to fire one at a time on later prompts, each a milder message than the
/// one before it.
pub fn crossed(thresholds: &[i64], given: &mut Vec<i64>, minutes: f64) -> Option<i64> {
    let mut thresholds = thresholds.to_vec();
    thresholds.sort_unstable();
    let mut highest = None;
    for threshold in thresholds {
        if minutes >= threshold as f64 && !given.contains(&threshold) {
            given.push(threshold);
            highest = Some(threshold);
        }
    }
    highest
}

/// Whether `hour` (0 to 23, on the clock of whoever is asked) is the hour of
/// the bedtime nudge: the one before the day resets at `reset_hour`.
pub fn is_bedtime(reset_hour: i64, hour: u32) -> bool {
    i64::from(hour) == (reset_hour.rem_euclid(24) + 23) % 24
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_stands_while_it_is_today_or_one_day_ahead() {
        for (stored, today, stands_) in [
            ("2026-03-16", "2026-03-16", true),
            // The reader is a day behind: further west, or a later reset hour.
            ("2026-03-16", "2026-03-15", true),
            ("2026-03-01", "2026-02-28", true),
            ("2024-03-01", "2024-02-29", true),
            ("2027-01-01", "2026-12-31", true),
            // Over.
            ("2026-03-15", "2026-03-16", false),
            ("2026-03-17", "2026-03-15", false),
            ("2024-03-01", "2024-02-28", false),
            ("2025-03-16", "2026-03-16", false),
            // No date at all.
            ("", "2026-03-16", false),
            ("soon", "2026-03-16", false),
            ("2026-03-16", "", false),
            ("2026-02-30", "2026-02-30", false),
            ("", "", false),
        ] {
            assert_eq!(stands(stored, today), stands_, "{stored:?} {today:?}");
        }
    }

    #[test]
    fn readers_further_apart_keep_a_day_that_is_further_ahead() {
        for (stored, today, apart, stands_) in [
            ("2026-03-17", "2026-03-15", 1, false),
            ("2026-03-17", "2026-03-15", 3, true),
            ("2026-03-18", "2026-03-15", 3, true),
            ("2026-03-01", "2026-02-26", 3, true),
            ("2026-03-19", "2026-03-15", 3, false),
            // Never a day that is behind, however far apart readers may be.
            ("2026-03-14", "2026-03-15", 3, false),
            ("2026-03-15", "2026-03-15", 0, true),
            ("2026-03-16", "2026-03-15", 0, false),
            ("soon", "2026-03-15", 3, false),
            ("2026-03-15", "", u32::MAX, false),
        ] {
            assert_eq!(
                stands_within(stored, today, apart),
                stands_,
                "{stored:?} {today:?} {apart}"
            );
        }
    }

    fn entry(date: &str, minutes: f64) -> HistoryEntry {
        HistoryEntry {
            date: date.to_string(),
            minutes,
        }
    }

    #[test]
    fn a_closed_day_is_in_the_history_once() {
        let mut history = vec![entry("2026-03-14", 12.0)];
        close(&mut history, "2026-03-15", 90.0);
        assert_eq!(
            history,
            [entry("2026-03-14", 12.0), entry("2026-03-15", 90.0)]
        );
        // The clock went back and the 15th ends again.
        close(&mut history, "2026-03-15", 30.0);
        assert_eq!(
            history,
            [entry("2026-03-14", 12.0), entry("2026-03-15", 120.0)]
        );
    }

    #[test]
    fn a_day_with_nothing_in_it_leaves_no_entry() {
        let mut history = vec![entry("2026-03-14", 12.0)];
        for (date, minutes) in [
            ("2026-03-15", 0.0),
            ("2026-03-15", -5.0),
            ("2026-03-15", f64::NAN),
            ("", 90.0),
        ] {
            close(&mut history, date, minutes);
            assert_eq!(history, [entry("2026-03-14", 12.0)], "{date:?} {minutes}");
        }
    }

    #[test]
    fn the_history_keeps_its_last_days() {
        let mut history: Vec<HistoryEntry> = (0..HISTORY_MAX)
            .map(|day| entry(&format!("day {day}"), 10.0))
            .collect();
        close(&mut history, "2026-03-15", 5.0);
        assert_eq!(history.len(), HISTORY_MAX);
        assert_eq!(history.first(), Some(&entry("day 1", 10.0)));
        assert_eq!(history.last(), Some(&entry("2026-03-15", 5.0)));
        // Adding to a day that is there drops nothing.
        close(&mut history, "day 1", 5.0);
        assert_eq!(history.first(), Some(&entry("day 1", 15.0)));
        assert_eq!(history.len(), HISTORY_MAX);
    }

    #[test]
    fn every_threshold_reached_is_given_and_the_highest_is_named() {
        let thresholds = [120, 60, 240, 180];
        let mut given = Vec::new();
        assert_eq!(crossed(&thresholds, &mut given, 59.9), None);
        assert_eq!(crossed(&thresholds, &mut given, 60.0), Some(60));
        assert_eq!(crossed(&thresholds, &mut given, 66.0), None);
        // Two at once: both are marked, so the lower does not fire later.
        assert_eq!(crossed(&thresholds, &mut given, 200.0), Some(180));
        assert_eq!(given, [60, 120, 180]);
        assert_eq!(crossed(&thresholds, &mut given, 200.0), None);
        // A total that went down gives nothing back and takes nothing away.
        assert_eq!(crossed(&thresholds, &mut given, 10.0), None);
        assert_eq!(given, [60, 120, 180]);
        assert_eq!(crossed(&[], &mut given, 1e9), None);
        assert_eq!(crossed(&thresholds, &mut given, f64::NAN), None);
    }

    #[test]
    fn bedtime_is_the_hour_before_the_reset() {
        for (reset_hour, bedtime) in [(2, 1), (1, 0), (0, 23), (23, 22), (24, 23), (26, 1)] {
            for hour in 0..24 {
                assert_eq!(
                    is_bedtime(reset_hour, hour),
                    hour == bedtime,
                    "{reset_hour} {hour}"
                );
            }
        }
        // An hour no config holds is not a panic.
        for reset_hour in [i64::MIN, -1, i64::MAX] {
            assert_eq!(
                (0..24).filter(|&hour| is_bedtime(reset_hour, hour)).count(),
                1
            );
        }
        assert!(!is_bedtime(2, 25));
    }
}
