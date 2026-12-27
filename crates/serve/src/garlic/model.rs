//! Serializable state and config types.
//!
//! `State` mirrors garlic's `state.toml` exactly (same field names) so the
//! CLI can map responses onto its existing model. `TimeConfig` carries the
//! subset of garlic's `config.toml` that governs time accounting; the client
//! sends it with each request so the backend stays purely about *state*.

use serde::{Deserialize, Serialize};

/// Number of past days of per-day totals retained in `history`.
pub const HISTORY_MAX: usize = 30;

/// A single archived day, mirroring garlic's history entries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// The tracking date, `YYYY-MM-DD`.
    pub date: String,
    /// Its total.
    pub minutes: f64,
}

/// Whether an interval is agent generation time or user thinking time.
/// Mirrors garlic's `intervals::Kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The agent generating.
    Agent,
    /// The person reading, thinking or typing.
    User,
}

/// A finished span of tracked time for one session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Interval {
    /// The session it belongs to.
    pub session_id: String,
    /// Whose time it is.
    pub kind: Kind,
    /// Start, Unix seconds.
    pub start: f64,
    /// End, Unix seconds.
    pub end: f64,
}

/// An in-flight interval for a session not yet closed by its next event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenCursor {
    /// The session it belongs to.
    pub session_id: String,
    /// Whose time it is.
    pub kind: Kind,
    /// Start, Unix seconds.
    pub start: f64,
}

/// Per-user daily tracking state. Field names match garlic's `state.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Today's tracking date, `YYYY-MM-DD`.
    pub date: String,
    /// Today's total.
    pub accumulated_minutes: f64,
    /// Kept for the CLI's `state.toml`; the engine only clears it.
    pub last_event_time: f64,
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
    /// In-flight cursors, one per session with an interval still open.
    #[serde(default)]
    pub open: Vec<OpenCursor>,
    /// When this day began, Unix seconds: the start of the day of the first
    /// machine to reach it. The server's own note, which garlic does not
    /// read; absent in state written before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_began: Option<f64>,
}

fn default_max_prompt_gap() -> f64 {
    40.0
}
fn default_max_generation() -> f64 {
    120.0
}
fn default_reset_hour() -> u32 {
    2
}
fn default_thresholds() -> Vec<i64> {
    vec![30, 60, 90, 120, 150, 180, 210, 240]
}

/// Time-accounting parameters supplied by the client. Every field defaults to
/// garlic's built-in default, so a request body of `{}` is valid and behaves
/// exactly like an unconfigured garlic install.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeConfig {
    /// Longest thinking gap that still counts.
    #[serde(default = "default_max_prompt_gap")]
    pub max_prompt_gap_minutes: f64,
    /// Longest generation counted per answer.
    #[serde(default = "default_max_generation")]
    pub max_generation_minutes: f64,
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
            max_prompt_gap_minutes: default_max_prompt_gap(),
            max_generation_minutes: default_max_generation(),
            reset_hour: default_reset_hour(),
            nudge_thresholds_minutes: default_thresholds(),
            utc_offset_seconds: None,
        }
    }
}
