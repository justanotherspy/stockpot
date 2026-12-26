//! Dead Drop: an anonymous message box whose messages end up in Slack.
//!
//! `POST /` (and `/drop`) counts the request against its sender's limits,
//! reads, validates and sanitizes it, checks the global limit, writes it to the queue and answers 202. The
//! [`consumer`] posts it later. No answer ever repeats the message, and no
//! log line carries a message or an address.

pub mod consumer;
pub mod queue;
pub mod ratelimit;
pub mod sanitize;
pub mod schema;
pub mod slack;

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use jiff::Timestamp;
use serde_json::{Value, json};
use tokio::sync::Notify;

use self::{
    queue::{Entry, Queue},
    ratelimit::RateLimiter,
    sanitize::{repair_lone_surrogates, sanitize_text},
    schema::{MAX_BODY_BYTES, Payload, Refusal, Validation, validate},
};

/// The site the form is on, unless `ALLOWED_ORIGIN` says otherwise.
pub const DEFAULT_ALLOWED_ORIGIN: &str = "https://justanotherspy.com";
/// Read this much of an oversized body before answering 413, so that the
/// client reads the answer instead of a reset connection.
const DRAIN_BYTES: usize = 1024 * 1024;
/// A client gets this long to send its body.
const BODY_TIMEOUT: Duration = Duration::from_secs(15);

/// What the ingest handler needs.
#[derive(Debug)]
pub struct Ingest {
    /// Where accepted drops go.
    pub queue: Arc<Queue>,
    /// Wakes the consumer.
    pub wake: Arc<Notify>,
    /// The limits.
    pub limiter: RateLimiter,
    /// The one origin a browser may post from.
    pub allowed_origin: HeaderValue,
    /// The header a trusted proxy puts the client's address in.
    pub trust_proxy: Option<HeaderName>,
}

/// The ingest routes: `/drop`, and `/` for clients of the original.
pub fn router(ingest: Arc<Ingest>) -> Router {
    let route = || post(ingest_drop).options(preflight).fallback(not_found);
    Router::new().route("/", route()).route("/drop", route()).with_state(ingest)
}

async fn not_found() -> (StatusCode, &'static str) {
    (StatusCode::NOT_FOUND, "404 Not Found")
}

async fn preflight(State(ingest): State<Arc<Ingest>>) -> Response {
    (StatusCode::NO_CONTENT, cors(&ingest)).into_response()
}

fn cors(ingest: &Ingest) -> [(HeaderName, HeaderValue); 4] {
    [
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, ingest.allowed_origin.clone()),
        (header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("POST, OPTIONS")),
        (header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("Content-Type")),
        (header::VARY, HeaderValue::from_static("Origin")),
    ]
}

async fn ingest_drop(State(ingest): State<Arc<Ingest>>, request: Request) -> Response {
    let mut response = match accept(&ingest, request).await {
        Outcome::Accepted => (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response(),
        Outcome::Refused(Refusal::Invalid) => refuse(StatusCode::BAD_REQUEST, "invalid_request"),
        Outcome::Refused(Refusal::TooLarge) => refuse(StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
        Outcome::TimedOut => refuse(StatusCode::REQUEST_TIMEOUT, "timeout"),
        Outcome::RateLimited(wait) => {
            let mut response = refuse(StatusCode::TOO_MANY_REQUESTS, "rate_limited");
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(wait));
            response
        }
        Outcome::Failed => {
            return (StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error").into_response();
        }
    };
    response.headers_mut().extend(cors(&ingest));
    response
}

fn refuse(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({ "ok": false, "error": error }))).into_response()
}

enum Outcome {
    /// Queued, or silently dropped: a bot is not told which.
    Accepted,
    Refused(Refusal),
    /// The body did not arrive in time.
    TimedOut,
    RateLimited(u64),
    /// The queue could not store it.
    Failed,
}

async fn accept(ingest: &Ingest, request: Request) -> Outcome {
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let ip = client_ip(request.headers(), ingest.trust_proxy.as_ref(), peer);
    let now = Timestamp::now();
    let seconds = u64::try_from(now.as_second()).unwrap_or(0);
    // Before the body is read, so that a flood costs little.
    if let Err(wait) = ingest.limiter.check(&ip, seconds) {
        return Outcome::RateLimited(wait);
    }
    let raw = match read_text(request).await {
        Ok(raw) => raw,
        Err(outcome) => return outcome,
    };
    let Ok(body) = serde_json::from_str::<Value>(&repair_lone_surrogates(&raw)) else {
        return Outcome::Refused(Refusal::Invalid);
    };
    let submission = match validate(&body) {
        Validation::Ok(submission) => submission,
        Validation::Honeypot => return Outcome::Accepted,
        Validation::Error(refusal) => return Outcome::Refused(refusal),
    };
    let message = sanitize_text(&submission.message);
    // A message of nothing but control characters is empty by now.
    if message.is_empty() {
        return Outcome::Refused(Refusal::Invalid);
    }
    if let Err(wait) = ingest.limiter.check_global(seconds) {
        return Outcome::RateLimited(wait);
    }
    let entry = Entry::new(Payload {
        id: uuid::Uuid::new_v4().to_string(),
        ts: format!("{now:.3}"),
        message,
        anonymous: submission.anonymous,
        alias: submission.alias.as_deref().map(sanitize_text),
    });
    let queue = Arc::clone(&ingest.queue);
    match tokio::task::spawn_blocking(move || queue.put(&entry)).await {
        Ok(Ok(())) => {
            ingest.wake.notify_one();
            Outcome::Accepted
        }
        Ok(Err(error)) => {
            crate::server::log(&format!("a drop could not be queued: {error}"));
            Outcome::Failed
        }
        Err(_) => Outcome::Failed,
    }
}

/// The body as the Worker's `Request.text()` gives it: lossy UTF-8 without a
/// byte order mark, capped at [`MAX_BODY_BYTES`].
async fn read_text(mut request: Request) -> Result<String, Outcome> {
    DefaultBodyLimit::max(DRAIN_BYTES).apply(&mut request);
    let read = Bytes::from_request(request, &());
    let bytes = match tokio::time::timeout(BODY_TIMEOUT, read).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return Err(Outcome::Refused(Refusal::TooLarge));
        }
        // Broken off, or badly encoded.
        Ok(Err(_)) => return Err(Outcome::Refused(Refusal::Invalid)),
        Err(_) => return Err(Outcome::TimedOut),
    };
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    if text.len() > MAX_BODY_BYTES {
        return Err(Outcome::Refused(Refusal::TooLarge));
    }
    Ok(text.to_owned())
}

/// An address, or an address with a port, which some proxies write: the port
/// changes with every connection and must not split the count.
fn parse_ip(text: &str) -> Option<IpAddr> {
    text.parse().ok().or_else(|| text.parse::<SocketAddr>().ok().map(|a| a.ip()))
}

/// The address to count against: the socket's peer, or what a trusted proxy
/// wrote. Of a list, the last one: a proxy appends the address it saw, and
/// anything before that came from the client. Without a usable one, the peer.
fn client_ip(
    headers: &HeaderMap,
    trusted: Option<&HeaderName>,
    peer: Option<SocketAddr>,
) -> String {
    trusted
        .and_then(|name| headers.get_all(name).iter().next_back())
        // Bytes, not text: what a client put before its address may be neither.
        .and_then(|value| value.as_bytes().rsplit(|byte| *byte == b',').next())
        .and_then(|value| std::str::from_utf8(value).ok())
        .and_then(|value| parse_ip(value.trim()))
        .or_else(|| peer.map(|p| p.ip()))
        .map_or_else(|| "unknown".to_owned(), ratelimit::key)
}

#[cfg(test)]
mod tests;
