//! Axum HTTP handlers.
//!
//! Mutating endpoints take an optional JSON body carrying the client's
//! [`TimeConfig`]; an empty body means "use garlic's defaults". Every state
//! operation applies the daily rollover first (mirroring `load_state`) and
//! runs inside the storage lock.

use axum::{
    Json,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{
    AppState,
    auth::authenticate,
    engine,
    error::AppError,
    model::{Interval, State as GarlicState, TimeConfig},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Uniform response for every state endpoint. `crossed_threshold` and
/// `bedtime` are only meaningful for the prompt event (null/false otherwise).
#[derive(Debug, Serialize)]
pub struct StateResponse {
    /// The state after the request.
    pub state: GarlicState,
    /// The highest threshold this request crossed.
    pub crossed_threshold: Option<i64>,
    /// Whether to send the bedtime nudge.
    pub bedtime: bool,
}

impl StateResponse {
    fn plain(state: GarlicState) -> Self {
        StateResponse { state, crossed_threshold: None, bedtime: false }
    }
}

/// The query of `GET /v1/state`.
#[derive(Debug, Deserialize)]
pub struct StateQuery {
    /// Hour of the day the timer resets (default 2).
    pub reset_hour: Option<u32>,
    /// What the client's clock reads, as seconds east of UTC.
    pub utc_offset_seconds: Option<i32>,
}

/// Body for `POST /v1/ignore`.
#[derive(Debug, Default, Deserialize)]
pub struct IgnoreRequest {
    /// The client's time-accounting settings.
    #[serde(flatten)]
    pub config: TimeConfig,
    /// Explicit value; when omitted the flag is toggled.
    pub set: Option<bool>,
}

/// Event body: the client's [`TimeConfig`] plus the `session_id` the interval
/// is attributed to. Both are optional, so an empty body still behaves like an
/// unconfigured, single-session client.
#[derive(Debug, Default, Deserialize)]
pub struct EventRequest {
    /// The client's time-accounting settings.
    #[serde(flatten)]
    pub config: TimeConfig,
    /// The session the event belongs to.
    pub session_id: Option<String>,
}

/// Body for `POST /v1/intervals`: the client's [`TimeConfig`] plus the closed
/// intervals it has accounted locally. `check_nudges` asks the backend to
/// evaluate nudge thresholds / bedtime against the merged total (set by a
/// prompt event in synchronous mode); a plain sync leaves it `false`.
#[derive(Debug, Default, Deserialize)]
pub struct IntervalsRequest {
    /// The client's time-accounting settings.
    #[serde(flatten)]
    pub config: TimeConfig,
    /// The client's closed intervals, its whole day.
    #[serde(default)]
    pub intervals: Vec<Interval>,
    /// Whether to evaluate nudges against the merged total.
    #[serde(default)]
    pub check_nudges: bool,
}

/// An empty body means the defaults.
fn parse<T: Default + serde::de::DeserializeOwned>(body: &Bytes) -> Result<T, AppError> {
    if body.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(body)
        .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))
}

/// The last second an interval may name: the year 5138. Past the range of real
/// times a total overflows to infinity, which JSON cannot store: the state
/// would be unreadable, and the day lost.
const MAX_UNIX_SECONDS: f64 = 1e11;

fn is_plausible(interval: &Interval) -> bool {
    [interval.start, interval.end].iter().all(|at| at.abs() <= MAX_UNIX_SECONDS)
}

/// Session attribution for an event, defaulting to a single shared session.
fn session_of(req: &EventRequest) -> String {
    req.session_id.as_deref().filter(|s| !s.is_empty()).unwrap_or("default").to_string()
}

/// `GET /health`: liveness plus whether the state directory can be read.
/// The key stays `redis`, as clients of the original know it.
///
/// # Errors
/// Without a valid token, for a body that is not JSON, or when storage fails.
pub async fn health(State(app): State<AppState>) -> Response {
    let store_ok = app.store.ping().await.is_ok();
    let status = if store_ok { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    let body = Json(json!({
        "status": if store_ok { "ok" } else { "degraded" },
        "redis": if store_ok { "ok" } else { "down" },
        "version": VERSION,
    }));
    (status, body).into_response()
}

/// `GET /version`: backend name and version.
pub async fn version() -> Json<serde_json::Value> {
    Json(json!({ "name": "garlic-backend", "version": VERSION }))
}

/// `GET /v1/state?reset_hour=N`: current state, applying any daily rollover.
pub async fn get_state(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<StateQuery>,
) -> Result<Json<StateResponse>, AppError> {
    let ns = authenticate(&headers, &app.tokens)?;
    let defaults = TimeConfig::default();
    let reset_hour = q.reset_hour.unwrap_or(defaults.reset_hour);
    let config = TimeConfig { reset_hour, utc_offset_seconds: q.utc_offset_seconds, ..defaults };
    let clock = app.clock_for(&config)?;
    let (state, _) = app
        .store
        .mutate(&ns, move |s| {
            engine::apply_rollover(s, &config, clock.as_ref());
        })
        .await?;
    Ok(Json(StateResponse::plain(state)))
}

/// `POST /v1/events/session-start`: record a session-start timestamp.
///
/// # Errors
/// Without a valid token, for a body that is not JSON, or when storage fails.
pub async fn post_session_start(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<StateResponse>, AppError> {
    let ns = authenticate(&headers, &app.tokens)?;
    let req: EventRequest = parse(&body)?;
    let session = session_of(&req);
    let config = req.config;
    let clock = app.clock_for(&config)?;
    let (state, _) = app
        .store
        .mutate(&ns, move |s| {
            engine::apply_rollover(s, &config, clock.as_ref());
            engine::apply_session_start(s, &session, clock.as_ref());
        })
        .await?;
    Ok(Json(StateResponse::plain(state)))
}

/// `POST /v1/events/prompt`: accumulate thinking time and report nudges.
///
/// # Errors
/// Without a valid token, for a body that is not JSON, or when storage fails.
pub async fn post_prompt(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<StateResponse>, AppError> {
    let ns = authenticate(&headers, &app.tokens)?;
    let req: EventRequest = parse(&body)?;
    let session = session_of(&req);
    let config = req.config;
    let clock = app.clock_for(&config)?;
    let (state, (crossed, bedtime)) = app
        .store
        .mutate(&ns, move |s| {
            engine::apply_rollover(s, &config, clock.as_ref());
            let crossed = engine::apply_prompt(s, &config, &session, clock.as_ref());
            // Mirror hook_prompt: only consider bedtime when no threshold was
            // crossed and nudging isn't paused (check_bedtime has a side effect).
            let bedtime = if crossed.is_none() && !s.ignored {
                engine::check_bedtime(s, &config, clock.as_ref())
            } else {
                false
            };
            (crossed, bedtime)
        })
        .await?;
    Ok(Json(StateResponse { state, crossed_threshold: crossed, bedtime }))
}

/// `POST /v1/events/stop`: accumulate generation time.
///
/// # Errors
/// Without a valid token, for a body that is not JSON, or when storage fails.
pub async fn post_stop(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<StateResponse>, AppError> {
    let ns = authenticate(&headers, &app.tokens)?;
    let req: EventRequest = parse(&body)?;
    let session = session_of(&req);
    let config = req.config;
    let clock = app.clock_for(&config)?;
    let (state, _) = app
        .store
        .mutate(&ns, move |s| {
            engine::apply_rollover(s, &config, clock.as_ref());
            engine::apply_stop(s, &config, &session, clock.as_ref());
        })
        .await?;
    Ok(Json(StateResponse::plain(state)))
}

/// `POST /v1/events/session-end`: finalize in-flight time, clear timestamp.
///
/// # Errors
/// Without a valid token, for a body that is not JSON, or when storage fails.
pub async fn post_session_end(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<StateResponse>, AppError> {
    let ns = authenticate(&headers, &app.tokens)?;
    let req: EventRequest = parse(&body)?;
    let session = session_of(&req);
    let config = req.config;
    let clock = app.clock_for(&config)?;
    let (state, _) = app
        .store
        .mutate(&ns, move |s| {
            engine::apply_rollover(s, &config, clock.as_ref());
            engine::apply_session_end(s, &config, &session, clock.as_ref());
        })
        .await?;
    Ok(Json(StateResponse::plain(state)))
}

/// `POST /v1/intervals`: merge a client's locally-accounted intervals into the
/// shared total. This is the local-first sync path: offline-tolerant clients
/// push their day's closed intervals here and the backend unions them across
/// machines. `check_nudges` (a prompt in synchronous mode) reports the crossed
/// threshold + bedtime against the merged total.
///
/// # Errors
/// Without a valid token, for a body that is not JSON, or when storage fails.
pub async fn post_intervals(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<StateResponse>, AppError> {
    let ns = authenticate(&headers, &app.tokens)?;
    let req: IntervalsRequest = parse(&body)?;
    let config = req.config;
    let intervals = req.intervals;
    if !intervals.iter().all(is_plausible) {
        return Err(AppError::BadRequest("an interval is not in Unix seconds".to_owned()));
    }
    let check_nudges = req.check_nudges;
    let clock = app.clock_for(&config)?;
    let (state, (crossed, bedtime)) = app
        .store
        .mutate(&ns, move |s| {
            engine::apply_rollover(s, &config, clock.as_ref());
            engine::merge_intervals(s, &config, intervals, check_nudges, clock.as_ref())
        })
        .await?;
    Ok(Json(StateResponse { state, crossed_threshold: crossed, bedtime }))
}

/// `POST /v1/ignore`: toggle (or set) the daily nudge-pause flag.
///
/// # Errors
/// Without a valid token, for a body that is not JSON, or when storage fails.
pub async fn post_ignore(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<StateResponse>, AppError> {
    let ns = authenticate(&headers, &app.tokens)?;
    let IgnoreRequest { config, set } = parse(&body)?;
    let clock = app.clock_for(&config)?;
    let (state, _) = app
        .store
        .mutate(&ns, move |s| {
            engine::apply_rollover(s, &config, clock.as_ref());
            engine::set_ignored(s, set);
        })
        .await?;
    Ok(Json(StateResponse::plain(state)))
}

/// `POST /v1/reset`: zero today's timer (history is preserved).
///
/// # Errors
/// Without a valid token, for a body that is not JSON, or when storage fails.
pub async fn post_reset(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<StateResponse>, AppError> {
    let ns = authenticate(&headers, &app.tokens)?;
    let config: TimeConfig = parse(&body)?;
    let clock = app.clock_for(&config)?;
    let (state, _) = app
        .store
        .mutate(&ns, move |s| {
            engine::apply_rollover(s, &config, clock.as_ref());
            engine::reset_daily(s);
        })
        .await?;
    Ok(Json(StateResponse::plain(state)))
}
