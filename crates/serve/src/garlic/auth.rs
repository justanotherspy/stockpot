//! Bearer-token authentication and namespace derivation.
//!
//! A token is accepted only if it is in the server's allowlist. Its SHA-256
//! names the state file, so raw tokens never reach the disk and each token
//! has its own state; the allowlist itself is kept hashed too, so comparing
//! takes no longer for a nearly right token.

use std::{collections::HashSet, fmt::Write};

use axum::http::{HeaderMap, header::AUTHORIZATION};
use sha2::{Digest, Sha256};

use super::error::AppError;

/// The accepted tokens, as namespaces.
#[derive(Debug, Clone, Default)]
pub struct Tokens(HashSet<String>);

impl Tokens {
    /// Read the comma-separated list in `GARLIC_AUTH_TOKENS`.
    #[must_use]
    pub fn parse(list: &str) -> Self {
        Self(list.split(',').map(str::trim).filter(|t| !t.is_empty()).map(namespace_for).collect())
    }

    /// Whether no token is accepted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Check the `Authorization: Bearer <token>` header against `tokens` and
/// return the caller's namespace.
///
/// # Errors
/// When the header is missing or malformed, or the token is not accepted.
pub fn authenticate(headers: &HeaderMap, tokens: &Tokens) -> Result<String, AppError> {
    let header = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or(AppError::MissingToken)?;
    let token = header
        .strip_prefix("Bearer ")
        .or_else(|| header.strip_prefix("bearer "))
        .ok_or(AppError::MissingToken)?
        .trim();
    let namespace = namespace_for(token);
    if token.is_empty() || !tokens.0.contains(&namespace) {
        return Err(AppError::InvalidToken);
    }
    Ok(namespace)
}

/// SHA-256 of the token in hex: the name of its state.
#[must_use]
pub fn namespace_for(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().fold(String::with_capacity(64), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, value.parse().unwrap());
        headers
    }

    #[test]
    fn accepts_a_valid_bearer_token() {
        let tokens = Tokens::parse(" secret , other,");
        let namespace = authenticate(&headers("Bearer secret"), &tokens).unwrap();
        assert_eq!(namespace, namespace_for("secret"));
        assert_eq!(namespace.len(), 64);
    }

    #[test]
    fn rejects_an_unknown_or_empty_token() {
        let tokens = Tokens::parse("secret");
        for value in ["Bearer nope", "Bearer  "] {
            let refused = authenticate(&headers(value), &tokens);
            assert!(matches!(refused, Err(AppError::InvalidToken)), "{value}");
        }
    }

    #[test]
    fn rejects_a_missing_or_malformed_header() {
        let tokens = Tokens::parse("secret");
        for headers in [HeaderMap::new(), headers("Basic secret")] {
            assert!(matches!(authenticate(&headers, &tokens), Err(AppError::MissingToken)));
        }
    }

    #[test]
    fn namespaces_are_sha256_and_distinct() {
        assert_eq!(
            namespace_for("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_ne!(namespace_for("a"), namespace_for("b"));
    }
}
