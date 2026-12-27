//! The week and the month as data: the figures `garlic status --week` and
//! `garlic status --month` print, for a caller that draws them instead.
//!
//! Everything here is pure: it takes a state already loaded, the day it is,
//! and how many minutes today has so far (so a caller can pass a live total).

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, Duration, NaiveDate};

use crate::config::Config;
use crate::state::State;

/// The day's target when no thresholds are set, in minutes.
const DEFAULT_TARGET: i64 = 240;

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// One day of the week view.
#[derive(Debug, Clone, PartialEq)]
pub struct Day {
    /// The date, as `YYYY-MM-DD`.
    pub date: String,
    /// The weekday, three letters: `Mon`.
    pub weekday: String,
    /// The day of the month, two digits: `04/14`.
    pub month_day: String,
    /// Minutes tracked that day.
    pub minutes: f64,
    /// Whether this is today.
    pub today: bool,
}

/// The last seven days, oldest first, ending today.
#[derive(Debug, Clone, PartialEq)]
pub struct Week {
    /// The seven days, oldest first.
    pub days: Vec<Day>,
    /// The sum of the seven days, in minutes.
    pub total: f64,
    /// How many of the seven days stayed under the target.
    pub under_target: usize,
    /// The day's target in minutes: the last nudge threshold.
    pub target: i64,
}

/// The busiest day on record.
#[derive(Debug, Clone, PartialEq)]
pub struct Busiest {
    /// The date, as `YYYY-MM-DD`.
    pub date: String,
    /// The date for a person: `Tue Apr 14`.
    pub label: String,
    /// Minutes tracked that day.
    pub minutes: f64,
}

/// The month's totals, streaks and averages.
#[derive(Debug, Clone, PartialEq)]
pub struct Month {
    /// The month by name: `April 2026`.
    pub label: String,
    /// Minutes tracked this calendar month.
    pub total: f64,
    /// Days of this calendar month with any time.
    pub active_days: usize,
    /// The average over the active days of this month, in minutes.
    pub daily_avg: f64,
    /// The busiest day in the recorded history, if any day has time.
    pub busiest: Option<Busiest>,
    /// Days in a row with time, ending today (or yesterday when today is empty).
    pub current_streak: usize,
    /// The longest run of days in a row with time.
    pub longest_streak: usize,
    /// Minutes over the last thirty days, today included.
    pub rolling_total: f64,
    /// Days with any time over the last thirty days.
    pub rolling_active: usize,
}

/// The day's target in minutes: the highest nudge threshold, or four hours
/// when none is set.
pub fn target_minutes(config: &Config) -> i64 {
    config
        .nudge_thresholds_minutes
        .iter()
        .copied()
        .max()
        .unwrap_or(DEFAULT_TARGET)
}

/// The day a loaded state is on, if its date reads as one.
pub fn day(state: &State) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(&state.date, "%Y-%m-%d").ok()
}

fn key(date: NaiveDate) -> String {
    date.format("%Y-%m-%d").to_string()
}

/// The recorded days by date, with today's minutes laid over them.
fn by_date(state: &State) -> BTreeMap<String, f64> {
    state
        .history
        .iter()
        .map(|entry| (entry.date.clone(), entry.minutes))
        .collect()
}

/// The seven days ending `today`, with `today_minutes` for today itself.
pub fn week(state: &State, config: &Config, today: NaiveDate, today_minutes: f64) -> Week {
    let recorded = by_date(state);
    let target = target_minutes(config);
    let days: Vec<Day> = (0..7)
        .rev()
        .map(|back| {
            let date = today - Duration::days(back);
            let date_key = key(date);
            let minutes = if back == 0 {
                today_minutes
            } else {
                recorded.get(&date_key).copied().unwrap_or(0.0)
            };
            Day {
                date: date_key,
                weekday: date.format("%a").to_string(),
                month_day: date.format("%m/%d").to_string(),
                minutes,
                today: back == 0,
            }
        })
        .collect();
    let total = days.iter().map(|day| day.minutes).sum();
    let under_target = days
        .iter()
        .filter(|day| day.minutes < target as f64)
        .count();
    Week {
        days,
        total,
        under_target,
        target,
    }
}

/// The month `today` is in, the streaks and the last thirty days, with
/// `today_minutes` for today itself.
pub fn month(state: &State, today: NaiveDate, today_minutes: f64) -> Month {
    let mut recorded = by_date(state);
    if today_minutes > 0.0 {
        recorded.insert(key(today), today_minutes);
    }

    let prefix = today.format("%Y-%m").to_string();
    let this_month: Vec<f64> = recorded
        .iter()
        .filter(|(date, _)| date.starts_with(&prefix))
        .map(|(_, minutes)| *minutes)
        .collect();
    let total: f64 = this_month.iter().sum();
    let active: Vec<f64> = this_month.iter().copied().filter(|m| *m > 0.0).collect();
    let daily_avg = if active.is_empty() {
        0.0
    } else {
        active.iter().sum::<f64>() / active.len() as f64
    };

    let busiest = recorded
        .iter()
        .filter(|(_, minutes)| **minutes > 0.0)
        // The first of equals wins, as in the printed view.
        .fold(None::<(&String, f64)>, |best, (date, minutes)| match best {
            Some((_, most)) if *minutes <= most => best,
            _ => Some((date, *minutes)),
        })
        .and_then(|(date, minutes)| {
            let parsed = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
            Some(Busiest {
                date: date.clone(),
                label: parsed.format("%a %b %d").to_string(),
                minutes,
            })
        });

    let active_dates: BTreeSet<NaiveDate> = recorded
        .iter()
        .filter(|(_, minutes)| **minutes > 0.0)
        .filter_map(|(date, _)| NaiveDate::parse_from_str(date, "%Y-%m-%d").ok())
        .collect();

    let mut cursor = today;
    if !active_dates.contains(&cursor) {
        cursor -= Duration::days(1);
    }
    let mut current_streak = 0;
    while active_dates.contains(&cursor) {
        current_streak += 1;
        cursor -= Duration::days(1);
    }

    let mut longest_streak = 0;
    let mut run = 0;
    let mut before: Option<NaiveDate> = None;
    for date in &active_dates {
        run = match before {
            Some(last) if (*date - last).num_days() == 1 => run + 1,
            _ => 1,
        };
        longest_streak = longest_streak.max(run);
        before = Some(*date);
    }

    let first = today - Duration::days(29);
    let rolling: Vec<f64> = recorded
        .iter()
        .filter_map(|(date, minutes)| {
            let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
            (first <= date && date <= today).then_some(*minutes)
        })
        .collect();

    Month {
        label: format!(
            "{} {}",
            MONTH_NAMES
                .get(today.month0() as usize)
                .copied()
                .unwrap_or(""),
            today.year()
        ),
        total,
        active_days: active.len(),
        daily_avg,
        busiest,
        current_streak,
        longest_streak,
        rolling_total: rolling.iter().sum(),
        rolling_active: rolling.iter().filter(|m| **m > 0.0).count(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDateTime;
    use tempfile::TempDir;

    use super::*;
    use crate::commands::cmd_status;
    use crate::format::format_duration;
    use crate::paths::Paths;
    use crate::state::{save_state, HistoryEntry};

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn noon(day: NaiveDate) -> NaiveDateTime {
        day.and_hms_opt(12, 0, 0).unwrap()
    }

    fn state(today: &str, minutes: f64, history: &[(&str, f64)]) -> State {
        State {
            date: today.to_owned(),
            accumulated_minutes: minutes,
            history: history
                .iter()
                .map(|(date, minutes)| HistoryEntry {
                    date: (*date).to_owned(),
                    minutes: *minutes,
                })
                .collect(),
            ..State::default()
        }
    }

    #[test]
    fn the_week_is_seven_days_oldest_first_ending_today() {
        let state = state(
            "2026-04-14",
            90.0,
            &[
                ("2026-04-13", 300.0),
                ("2026-04-10", 45.0),
                ("2026-03-01", 500.0),
            ],
        );
        let week = week(&state, &Config::default(), date(2026, 4, 14), 90.0);
        assert_eq!(week.days.len(), 7);
        let dates: Vec<&str> = week.days.iter().map(|day| day.date.as_str()).collect();
        assert_eq!(dates.first(), Some(&"2026-04-08"));
        assert_eq!(dates.last(), Some(&"2026-04-14"));
        let minutes: Vec<f64> = week.days.iter().map(|day| day.minutes).collect();
        assert_eq!(minutes, [0.0, 0.0, 45.0, 0.0, 0.0, 300.0, 90.0]);
        assert_eq!(week.total, 435.0);
        assert_eq!(week.target, 240);
        // Monday the 13th went over; the other six stayed under.
        assert_eq!(week.under_target, 6);
        let today = week.days.last().unwrap();
        assert!(today.today);
        assert_eq!(
            (today.weekday.as_str(), today.month_day.as_str()),
            ("Tue", "04/14")
        );
        assert_eq!(week.days.iter().filter(|day| day.today).count(), 1);
    }

    #[test]
    fn today_takes_the_minutes_it_is_handed_not_the_stored_ones() {
        let state = state("2026-04-14", 10.0, &[("2026-04-14", 999.0)]);
        let week = week(&state, &Config::default(), date(2026, 4, 14), 25.5);
        assert_eq!(week.days.last().unwrap().minutes, 25.5);
        assert_eq!(week.total, 25.5);
    }

    #[test]
    fn the_target_is_the_last_threshold_or_four_hours() {
        let mut config = Config::default();
        assert_eq!(target_minutes(&config), 240);
        config.nudge_thresholds_minutes = vec![200, 50, 120];
        assert_eq!(target_minutes(&config), 200);
        config.nudge_thresholds_minutes.clear();
        assert_eq!(target_minutes(&config), 240);
    }

    #[test]
    fn an_empty_history_is_a_month_of_nothing() {
        let month = month(&state("2026-04-14", 0.0, &[]), date(2026, 4, 14), 0.0);
        assert_eq!(month.label, "April 2026");
        assert_eq!(month.total, 0.0);
        assert_eq!(month.active_days, 0);
        assert_eq!(month.daily_avg, 0.0);
        assert_eq!(month.busiest, None);
        assert_eq!((month.current_streak, month.longest_streak), (0, 0));
        assert_eq!((month.rolling_total, month.rolling_active), (0.0, 0));
    }

    #[test]
    fn the_month_adds_up_and_counts_its_streaks() {
        let state = state(
            "2026-04-14",
            60.0,
            &[
                ("2026-04-13", 120.0),
                ("2026-04-12", 30.0),
                ("2026-04-08", 240.0),
                ("2026-04-07", 10.0),
                ("2026-04-06", 10.0),
                ("2026-04-05", 10.0),
                ("2026-03-31", 400.0),
                ("2026-03-10", 50.0),
            ],
        );
        let month = month(&state, date(2026, 4, 14), 60.0);
        assert_eq!(month.total, 480.0);
        assert_eq!(month.active_days, 7);
        assert!((month.daily_avg - 480.0 / 7.0).abs() < 1e-9);
        let busiest = month.busiest.unwrap();
        assert_eq!(
            (busiest.date.as_str(), busiest.label.as_str()),
            ("2026-03-31", "Tue Mar 31")
        );
        assert_eq!(busiest.minutes, 400.0);
        // The 12th, 13th and 14th.
        assert_eq!(month.current_streak, 3);
        // The 5th to the 8th.
        assert_eq!(month.longest_streak, 4);
        // March 10th is 35 days back, so it is out of the thirty.
        assert_eq!(month.rolling_total, 880.0);
        assert_eq!(month.rolling_active, 8);
    }

    #[test]
    fn the_streak_holds_through_a_today_that_has_not_started() {
        let state = state(
            "2026-04-14",
            0.0,
            &[("2026-04-13", 20.0), ("2026-04-12", 20.0)],
        );
        assert_eq!(month(&state, date(2026, 4, 14), 0.0).current_streak, 2);
        let gap = state_with_gap();
        assert_eq!(month(&gap, date(2026, 4, 14), 0.0).current_streak, 0);
    }

    fn state_with_gap() -> State {
        state("2026-04-14", 0.0, &[("2026-04-12", 20.0)])
    }

    #[test]
    fn the_day_of_a_state_is_its_own_date() {
        assert_eq!(day(&state("2026-04-14", 0.0, &[])), Some(date(2026, 4, 14)));
        assert_eq!(day(&state("not a date", 0.0, &[])), None);
    }

    /// The printed views and this data are worked out in two places. This holds
    /// them to the same figures.
    #[test]
    fn the_data_agrees_with_what_status_prints() {
        let tmp = TempDir::new().unwrap();
        let paths = Paths::with_dir(tmp.path().join(".garlic"));
        let today = date(2026, 4, 14);
        let state = state(
            "2026-04-14",
            75.0,
            &[
                ("2026-04-13", 250.0),
                ("2026-04-12", 30.0),
                ("2026-04-09", 185.0),
                ("2026-03-30", 61.0),
            ],
        );
        save_state(&paths, &state).unwrap();
        let config = Config::default();

        let mut out = Vec::new();
        cmd_status(
            None,
            &paths,
            false,
            true,
            false,
            noon(today),
            &mut out,
            &mut Vec::new(),
        );
        let printed = String::from_utf8(out).unwrap();
        let week = week(&state, &config, today, state.accumulated_minutes);
        for day in &week.days {
            let line = format!(
                "{} {}   {:>7}",
                day.weekday,
                day.month_day,
                format_duration(day.minutes)
            );
            assert!(printed.contains(&line), "{line:?} is not in\n{printed}");
        }
        let total = format!("Total: {}", format_duration(week.total));
        assert!(printed.contains(&total), "{total:?} is not in\n{printed}");
        let under = format!(
            "{} of 7 days under {} target",
            week.under_target,
            format_duration(week.target as f64)
        );
        assert!(printed.contains(&under), "{under:?} is not in\n{printed}");

        let mut out = Vec::new();
        cmd_status(
            None,
            &paths,
            false,
            false,
            true,
            noon(today),
            &mut out,
            &mut Vec::new(),
        );
        let printed = String::from_utf8(out).unwrap();
        let month = month(&state, today, state.accumulated_minutes);
        let busiest = month.busiest.clone().unwrap();
        for wanted in [
            month.label.clone(),
            format!(
                "This month:      {:>8}   ({} active days)",
                format_duration(month.total),
                month.active_days
            ),
            format!("Daily avg:       {:>8}", format_duration(month.daily_avg)),
            format!(
                "Busiest day:     {:>8}   ({})",
                format_duration(busiest.minutes),
                busiest.label
            ),
            format!("Current streak:  {:>5} day", month.current_streak),
            format!("Longest streak:  {:>5} day", month.longest_streak),
            format_duration(month.rolling_total),
        ] {
            assert!(printed.contains(&wanted), "{wanted:?} is not in\n{printed}");
        }
    }
}
