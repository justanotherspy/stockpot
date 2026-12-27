//! Serializable state and config types.
//!
//! `State` is the shared part of garlic's `state.toml`, under the same field
//! names, so the CLI can map an answer onto its own model. What only one
//! machine knows is not here: the turns in flight (`open`), when it last
//! heard from a session (`last_event_time`). Both were in the answer while
//! the server took events, and garlic reads an answer without them.
//! `TimeConfig` carries the part of garlic's `config.toml` the server needs;
//! the client sends it with each request, so the server keeps only *state*.
//! A client sends more settings than the server reads (how long a gap or a
//! turn may be): those are the client's own accounting, and are passed by.

// What a client sends and what is kept of earlier days are garlic's own
// types, not copies of them: one definition, so the two cannot drift.
pub use garlic::{
    intervals::{Interval, Kind},
    state::{HISTORY_MAX, HistoryEntry},
};
use serde::{Deserialize, Serialize};

/// One token's day. Field names match garlic's `state.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Today's tracking date, `YYYY-MM-DD`.
    pub date: String,
    /// Today's total.
    pub accumulated_minutes: f64,
    /// Thresholds already nudged today.
    pub nudges_given: Vec<i64>,
    /// Whether nudges are paused for the day.
    pub ignored: bool,
    /// Whether tonight's bedtime nudge fired.
    pub bedtime_nudge_given: bool,
    /// Earlier days, oldest first.
    pub history: Vec<HistoryEntry>,
    /// Closed intervals tracked today; absent in pre-interval payloads.
    #[serde(default)]
    pub intervals: Vec<Interval>,
    /// When this day began, Unix seconds: the start of the day of the first
    /// machine to reach it. The server's own note, which garlic does not
    /// read; absent in state written before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_began: Option<f64>,
}

fn default_reset_hour() -> u32 {
    2
}
fn default_thresholds() -> Vec<i64> {
    vec![30, 60, 90, 120, 150, 180, 210, 240]
}

/// What the client says with each request. Every setting defaults to garlic's
/// built-in default, so a request body of `{}` is valid and behaves like an
/// unconfigured garlic install.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeConfig {
    /// Hour of the day the timer resets.
    #[serde(default = "default_reset_hour")]
    pub reset_hour: u32,
    /// Totals at which to nudge.
    #[serde(default = "default_thresholds")]
    pub nudge_thresholds_minutes: Vec<i64>,
    /// What the client's own clock reads, as seconds east of UTC. Not a
    /// setting: it says whose day and whose bedtime the request is about (see
    /// [`super::AppState::clock_for`]). A client that does not say leaves it
    /// out.
    #[serde(default)]
    pub utc_offset_seconds: Option<i32>,
}

impl Default for TimeConfig {
    fn default() -> Self {
        TimeConfig {
            reset_hour: default_reset_hour(),
            nudge_thresholds_minutes: default_thresholds(),
            utc_offset_seconds: None,
        }
    }
}
