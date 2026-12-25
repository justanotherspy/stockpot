//! garlic's shared state: one daily total for every machine that sends the
//! same token.
//!
//! The server owns garlic's *state*; the *config* that governs time
//! accounting stays with the client and comes with each request. The REST
//! contract is garlic-backend's, unchanged.

pub mod auth;
pub mod engine;
pub mod error;
pub mod model;
pub mod routes;
pub mod store;

use std::sync::Arc;

use axum::{
    Router,
    routing::{get, post},
};

use self::{auth::Tokens, engine::Clock, store::Store};

/// What every handler needs.
#[derive(Clone)]
pub struct AppState {
    /// Where state is kept.
    pub store: Arc<Store>,
    /// The accepted tokens, hashed.
    pub tokens: Arc<Tokens>,
    /// The source of now.
    pub clock: Arc<dyn Clock>,
}

/// The `/health`, `/version` and `/v1/...` routes.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(routes::health))
        .route("/version", get(routes::version))
        .route("/v1/state", get(routes::get_state))
        .route("/v1/events/session-start", post(routes::post_session_start))
        .route("/v1/events/prompt", post(routes::post_prompt))
        .route("/v1/events/stop", post(routes::post_stop))
        .route("/v1/events/session-end", post(routes::post_session_end))
        .route("/v1/intervals", post(routes::post_intervals))
        .route("/v1/ignore", post(routes::post_ignore))
        .route("/v1/reset", post(routes::post_reset))
        .with_state(state)
}
