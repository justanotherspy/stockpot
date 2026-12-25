//! What the state API answers when it cannot do what was asked.

use std::{fmt, io};

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

/// Errors surfaced to clients as `{"error": "..."}`.
#[derive(Debug)]
pub enum AppError {
    /// 401: no usable `Authorization` header.
    MissingToken,
    /// 401: a token that is not accepted.
    InvalidToken,
    /// 400: a body that could not be read.
    BadRequest(String),
    /// 500: the state could not be read or written.
    Storage,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingToken => "missing or malformed Authorization header",
            Self::InvalidToken => "invalid token",
            Self::BadRequest(message) => message,
            Self::Storage => "internal storage error",
        })
    }
}

impl From<io::Error> for AppError {
    fn from(error: io::Error) -> Self {
        crate::server::log(&format!("garlic state could not be stored: {error}"));
        Self::Storage
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::MissingToken | Self::InvalidToken => StatusCode::UNAUTHORIZED,
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Storage => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(json!({ "error": self.to_string() }))).into_response()
    }
}
