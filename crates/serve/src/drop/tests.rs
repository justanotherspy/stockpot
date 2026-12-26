//! The original's ingest tests, driven through the router.

use axum::{
    body::{Body, to_bytes},
    http::Method,
};
use tower::ServiceExt;

use super::*;

const IP: &str = "1.2.3.4";

struct Harness {
    app: Router,
    queue: Arc<Queue>,
    _dir: tempfile::TempDir,
}

impl Harness {
    fn new(trust_proxy: Option<&'static str>) -> Self {
        Self::with_ceiling(trust_proxy, 400)
    }

    fn with_ceiling(trust_proxy: Option<&'static str>, ceiling: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let queue = Arc::new(Queue::open(dir.path()).unwrap());
        let app = router(Arc::new(Ingest {
            queue: Arc::clone(&queue),
            wake: Arc::default(),
            limiter: RateLimiter::new(ceiling),
            allowed_origin: HeaderValue::from_static(DEFAULT_ALLOWED_ORIGIN),
            trust_proxy: trust_proxy.map(HeaderName::from_static),
        }));
        Self { app, queue, _dir: dir }
    }

    async fn send(&self, request: Request) -> (StatusCode, HeaderMap, String) {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = to_bytes(body, usize::MAX).await.unwrap();
        (parts.status, parts.headers, String::from_utf8(body.to_vec()).unwrap())
    }

    async fn post(&self, body: impl Into<Body>) -> (StatusCode, HeaderMap, String) {
        self.send(request(Method::POST, "/", body)).await
    }

    fn queued(&self) -> Vec<Payload> {
        self.queue.waiting().into_iter().map(|e| e.payload).collect()
    }
}

fn request(method: Method, uri: &str, body: impl Into<Body>) -> Request {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("Content-Type", "application/json")
        .body(body.into())
        .unwrap();
    let peer: SocketAddr = format!("{IP}:4000").parse().unwrap();
    request.extensions_mut().insert(ConnectInfo(peer));
    request
}

const OK: &str = r#"{"ok":true}"#;
const INVALID: &str = r#"{"ok":false,"error":"invalid_request"}"#;
const TOO_LARGE: &str = r#"{"ok":false,"error":"too_large"}"#;
const LIMITED: &str = r#"{"ok":false,"error":"rate_limited"}"#;

#[tokio::test]
async fn accepts_a_valid_message_and_queues_it_sanitized() {
    let h = Harness::new(None);
    let (status, headers, body) = h.post(r#"{"message":"  hello world  "}"#).await;
    assert_eq!((status.as_u16(), body.as_str()), (202, OK));
    assert_eq!(headers["content-type"], "application/json");
    let queued = h.queued();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].message, "hello world");
    assert!(queued[0].anonymous && queued[0].alias.is_none());
    assert_eq!(queued[0].id.len(), 36);
    // new Date().toISOString(): 2026-05-25T14:02:00.000Z
    assert_eq!(queued[0].ts.len(), 24);
    assert!(queued[0].ts.ends_with('Z') && queued[0].ts.chars().nth(19) == Some('.'));
    let stored = serde_json::to_value(&queued[0]).unwrap();
    assert!(stored.get("alias").is_none());
}

#[tokio::test]
async fn the_same_at_slash_drop() {
    let h = Harness::new(None);
    let (status, _, _) = h.send(request(Method::POST, "/drop", r#"{"message":"hi"}"#)).await;
    assert_eq!(status, 202);
    assert_eq!(h.queued().len(), 1);
}

#[tokio::test]
async fn queues_a_sanitized_alias_when_not_anonymous() {
    let h = Harness::new(None);
    let (status, _, _) =
        h.post(r#"{"message":"hi","anonymous":false,"alias":"  Agent X  "}"#).await;
    assert_eq!(status, 202);
    assert!(!h.queued()[0].anonymous);
    assert_eq!(h.queued()[0].alias.as_deref(), Some("Agent X"));
}

#[tokio::test]
async fn answers_the_preflight_with_locked_cors_headers() {
    let h = Harness::new(None);
    for uri in ["/", "/drop"] {
        let (status, headers, body) = h.send(request(Method::OPTIONS, uri, "")).await;
        assert_eq!((status.as_u16(), body.as_str()), (204, ""));
        assert_eq!(headers["access-control-allow-origin"], "https://justanotherspy.com");
        assert_eq!(headers["access-control-allow-methods"], "POST, OPTIONS");
        assert_eq!(headers["access-control-allow-headers"], "Content-Type");
        assert_eq!(headers["vary"], "Origin");
    }
}

#[tokio::test]
async fn cors_headers_are_on_every_post_answer() {
    let h = Harness::new(None);
    for body in [r#"{"message":"hi"}"#, "{", r#"{"message":""}"#, "one more is limited"] {
        let (_, headers, _) = h.post(body).await;
        assert_eq!(headers["access-control-allow-origin"], "https://justanotherspy.com");
    }
}

#[tokio::test]
async fn other_methods_are_not_found_as_in_the_original() {
    let h = Harness::new(None);
    let (status, _, body) = h.send(request(Method::GET, "/", "")).await;
    assert_eq!((status.as_u16(), body.as_str()), (404, "404 Not Found"));
}

#[tokio::test]
async fn a_honeypot_hit_is_dropped_silently() {
    let h = Harness::new(None);
    let (status, _, body) = h.post(r#"{"message":"hi","company":"Acme Corp"}"#).await;
    assert_eq!((status.as_u16(), body.as_str()), (202, OK));
    assert!(h.queued().is_empty());
}

#[tokio::test]
async fn rejects_an_empty_message() {
    let h = Harness::new(None);
    let (status, _, body) = h.post(r#"{"message":"   "}"#).await;
    assert_eq!((status.as_u16(), body.as_str()), (400, INVALID));
    assert!(h.queued().is_empty());
}

#[tokio::test]
async fn rejects_a_message_of_control_characters() {
    let h = Harness::new(None);
    let (status, _, body) = h.post(r#"{"message":"\u0001\u0002\u007f"}"#).await;
    assert_eq!((status.as_u16(), body.as_str()), (400, INVALID));
    assert!(h.queued().is_empty());
}

#[tokio::test]
async fn rejects_malformed_json() {
    let h = Harness::new(None);
    let (status, _, body) = h.post("{not json").await;
    assert_eq!((status.as_u16(), body.as_str()), (400, INVALID));
}

#[tokio::test]
async fn rejects_an_over_cap_message() {
    let h = Harness::new(None);
    let (status, _, body) = h.post(json!({ "message": "a".repeat(2001) }).to_string()).await;
    assert_eq!((status.as_u16(), body.as_str()), (413, TOO_LARGE));
}

#[tokio::test]
async fn rejects_an_over_cap_body() {
    let h = Harness::new(None);
    for size in [MAX_BODY_BYTES + 1, DRAIN_BYTES + 1] {
        let (status, _, body) = h.post("x".repeat(size)).await;
        assert_eq!((status.as_u16(), body.as_str()), (413, TOO_LARGE));
    }
    // At the cap the JSON is what is judged.
    let mut at_cap = r#"{"message":"hi"}"#.to_owned();
    at_cap.push_str(&" ".repeat(MAX_BODY_BYTES - at_cap.len()));
    assert_eq!(h.post(at_cap).await.0, 202);
}

#[tokio::test]
async fn reads_a_body_as_the_worker_does() {
    let h = Harness::new(None);
    assert_eq!(h.post("\u{FEFF}{\"message\":\"bom\"}").await.0, 202);
    assert_eq!(h.post(b"{\"message\":\"\xff\"}".to_vec()).await.0, 202);
    assert_eq!(h.post(r#"{"message":"cut \ud83d"}"#).await.0, 202);
    let mut messages: Vec<String> = h.queued().into_iter().map(|p| p.message).collect();
    messages.sort();
    assert_eq!(messages, ["bom", "cut \u{FFFD}", "\u{FFFD}"]);
}

#[tokio::test]
async fn the_fourth_in_a_minute_is_429() {
    let h = Harness::new(None);
    for _ in 0..3 {
        assert_eq!(h.post(r#"{"message":"hi"}"#).await.0, 202);
    }
    let (status, headers, body) = h.post(r#"{"message":"hi"}"#).await;
    assert_eq!((status.as_u16(), body.as_str()), (429, LIMITED));
    assert_eq!(headers["retry-after"], "60");
    assert_eq!(h.queued().len(), 3);
}

#[tokio::test]
async fn only_accepted_drops_use_up_the_hour_for_everybody() {
    let h = Harness::with_ceiling(Some("cf-connecting-ip"), 1);
    let mut statuses = Vec::new();
    let honeypot = r#"{"message":"hi","company":"Acme"}"#;
    for (i, body) in
        ["{", r#"{"message":""}"#, honeypot, r#"{"message":"hi"}"#, r#"{"message":"hi"}"#]
            .into_iter()
            .enumerate()
    {
        let mut r = request(Method::POST, "/", body);
        r.headers_mut().insert("cf-connecting-ip", format!("9.9.9.{i}").parse().unwrap());
        statuses.push(h.send(r).await.0.as_u16());
    }
    assert_eq!(statuses, [400, 400, 202, 202, 429]);
    assert_eq!(h.queued().len(), 1);
}

#[tokio::test]
async fn a_forged_address_header_does_not_help_by_default() {
    let h = Harness::new(None);
    let mut statuses = Vec::new();
    for i in 0..4 {
        let mut r = request(Method::POST, "/", r#"{"message":"hi"}"#);
        r.headers_mut().insert("cf-connecting-ip", format!("9.9.9.{i}").parse().unwrap());
        statuses.push(h.send(r).await.0.as_u16());
    }
    assert_eq!(statuses, [202, 202, 202, 429]);
}

#[tokio::test]
async fn one_ipv6_network_is_one_client() {
    let h = Harness::new(Some("cf-connecting-ip"));
    let mut statuses = Vec::new();
    for i in 1..5 {
        let mut r = request(Method::POST, "/", r#"{"message":"hi"}"#);
        r.headers_mut().insert("cf-connecting-ip", format!("2001:db8:1:2::{i}").parse().unwrap());
        statuses.push(h.send(r).await.0.as_u16());
    }
    assert_eq!(statuses, [202, 202, 202, 429]);
}

#[test]
fn a_trusted_header_names_the_client() {
    let peer: Option<SocketAddr> = Some("10.0.0.1:80".parse().unwrap());
    let name = HeaderName::from_static("x-forwarded-for");
    let mut headers = HeaderMap::new();
    assert_eq!(client_ip(&headers, Some(&name), peer), "10.0.0.1");
    headers.append(&name, "6.6.6.6, 1.2.3.4".parse().unwrap());
    assert_eq!(client_ip(&headers, Some(&name), peer), "1.2.3.4");
    headers.append(&name, "5.6.7.8".parse().unwrap());
    assert_eq!(client_ip(&headers, Some(&name), peer), "5.6.7.8");
    assert_eq!(client_ip(&headers, None, peer), "10.0.0.1");
    for (written, read) in [
        ("5.6.7.8:4711", "5.6.7.8"),
        ("[2001:db8::1]:443", "2001:db8::/64"),
        ("2001:DB8:0::1", "2001:db8::/64"),
        ("2001:db8::ffff:1", "2001:db8::/64"),
        ("2001:db8:0:1::1", "2001:db8:0:1::/64"),
        ("nonsense", "10.0.0.1"),
    ] {
        headers.insert(&name, written.parse().unwrap());
        assert_eq!(client_ip(&headers, Some(&name), peer), read);
    }
    // A client's own part of the list need not be text.
    let list = axum::http::HeaderValue::from_bytes(b"\xff, 5.6.7.8").unwrap();
    headers.insert(&name, list);
    assert_eq!(client_ip(&headers, Some(&name), peer), "5.6.7.8");
    let mapped: Option<SocketAddr> = Some("[::ffff:10.0.0.1]:80".parse().unwrap());
    assert_eq!(client_ip(&headers, None, mapped), "10.0.0.1");
}

#[tokio::test]
async fn never_reflects_the_message() {
    let h = Harness::new(None);
    let secret = "TOP-SECRET-NEEDLE-9f3a";
    let (_, _, body) = h.post(json!({ "message": secret }).to_string()).await;
    assert!(!body.contains(secret));
}
