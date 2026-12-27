//! garlic's shared state: one daily total for every machine that sends the
//! same token.
//!
//! The server owns garlic's shared *state*; the *config* stays with the
//! client, and what the server needs of it comes with each request.
//!
//! The REST contract began as garlic-backend's and is the one every garlic
//! since 0.3.2 speaks: closed intervals to `/v1/intervals`, `/v1/reset`,
//! `/v1/ignore`, and `/v1/state` to read. It differs in three ways: a request
//! may say what its sender's clock reads (`utc_offset_seconds`), the state
//! notes when its day began (`day_began`), and the `/v1/events/...` endpoints
//! are gone with the last client that called them (garlic 0.3.1).

pub mod auth;
pub mod engine;
pub mod error;
pub mod model;
pub mod routes;
pub mod store;

use std::sync::Arc;

use axum::{
    Router,
    extract::{Request, State},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{get, post},
};

use self::{
    auth::{Tokens, authenticate},
    engine::{ClientClock, Clock},
    error::AppError,
    model::TimeConfig,
    store::Store,
};

/// What every handler needs.
#[derive(Clone)]
pub struct AppState {
    /// Where state is kept.
    pub store: Arc<Store>,
    /// The accepted tokens, hashed.
    pub tokens: Arc<Tokens>,
    /// The source of now, read in the server's zone.
    pub clock: Arc<dyn Clock>,
    /// Whether the server's zone is every client's, whatever its own clock
    /// reads (`GARLIC_TZ`): machines in different zones then share one day.
    pub one_zone: bool,
}

impl AppState {
    /// The clock a request's day and bedtime go by.
    ///
    /// A day needs a time zone, and so does "the hour before the reset". The
    /// server's own is rarely the user's, so the zone is the sender's when it
    /// says what its clock reads, unless the server holds every client to one
    /// zone. A client too old to say goes by the server's.
    ///
    /// # Errors
    /// For an offset no clock has.
    pub fn clock_for(&self, config: &TimeConfig) -> Result<Arc<dyn Clock>, AppError> {
        let Some(offset) = config.utc_offset_seconds else {
            return Ok(Arc::clone(&self.clock));
        };
        let client = ClientClock::new(Arc::clone(&self.clock), offset).ok_or_else(|| {
            AppError::BadRequest("utc_offset_seconds is not a UTC offset".to_owned())
        })?;
        Ok(if self.one_zone { Arc::clone(&self.clock) } else { Arc::new(client) })
    }
}

/// The `/health`, `/version` and `/v1/...` routes.
pub fn build_router(state: AppState) -> Router {
    let open =
        Router::new().route("/health", get(routes::health)).route("/version", get(routes::version));
    Router::new()
        .route("/v1/state", get(routes::get_state))
        .route("/v1/intervals", post(routes::post_intervals))
        .route("/v1/ignore", post(routes::post_ignore))
        .route("/v1/reset", post(routes::post_reset))
        .route_layer(from_fn_with_state(state.clone(), token_first))
        .merge(open)
        .with_state(state)
}

/// Answer 401 before the body is read. The handlers take the body as an
/// argument, so on their own they would hold up to 2 MB for anyone who asks.
async fn token_first(State(app): State<AppState>, request: Request, next: Next) -> Response {
    match authenticate(request.headers(), &app.tokens) {
        Ok(_) => next.run(request).await,
        Err(refused) => refused.into_response(),
    }
}
