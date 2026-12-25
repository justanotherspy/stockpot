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
    extract::{Request, State},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{get, post},
};

use self::{
    auth::{Tokens, authenticate},
    engine::Clock,
    store::Store,
};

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
    let open =
        Router::new().route("/health", get(routes::health)).route("/version", get(routes::version));
    Router::new()
        .route("/v1/state", get(routes::get_state))
        .route("/v1/events/session-start", post(routes::post_session_start))
        .route("/v1/events/prompt", post(routes::post_prompt))
        .route("/v1/events/stop", post(routes::post_stop))
        .route("/v1/events/session-end", post(routes::post_session_end))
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
