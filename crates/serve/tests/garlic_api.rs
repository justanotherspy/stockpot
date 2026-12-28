//! The API of garlic's shared state: the real router over the in-memory store
//! and an injected clock.
// Helpers here are not `#[test]` functions, which is all clippy.toml excuses.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use jiff::civil::{DateTime, date};
use serde_json::{Value, json};
use serve::state::{
    AppState,
    auth::Tokens,
    build_router,
    engine::Clock,
    store::{MemoryStore, Store},
};
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const OTHER_TOKEN: &str = "other-token";

struct TestClock {
    unix: Mutex<f64>,
    local: Mutex<DateTime>,
}

impl TestClock {
    const fn new(unix: f64, local: DateTime) -> Self {
        Self { unix: Mutex::new(unix), local: Mutex::new(local) }
    }
    fn set_unix(&self, v: f64) {
        *self.unix.lock().unwrap() = v;
    }
    fn advance_secs(&self, secs: f64) {
        *self.unix.lock().unwrap() += secs;
    }
    fn set_local(&self, dt: DateTime) {
        *self.local.lock().unwrap() = dt;
    }
}

impl Clock for TestClock {
    fn now_unix(&self) -> f64 {
        *self.unix.lock().unwrap()
    }
    fn local_now(&self) -> DateTime {
        *self.local.lock().unwrap()
    }
}

const fn local_at(y: i16, m: i8, d: i8, h: i8, min: i8) -> DateTime {
    date(y, m, d).at(h, min, 0, 0)
}

struct Harness {
    app: Router,
    clock: Arc<TestClock>,
}

fn harness() -> Harness {
    harness_with(TestClock::new(1_000.0, local_at(2026, 3, 16, 12, 0)), false)
}

fn harness_with(clock: TestClock, one_zone: bool) -> Harness {
    let clock = Arc::new(clock);
    let dyn_clock: Arc<dyn Clock> = clock.clone();
    let state = AppState {
        store: Arc::new(Store::Memory(MemoryStore::new())),
        tokens: Arc::new(Tokens::parse(&format!("{TOKEN},{OTHER_TOKEN}"))),
        clock: dyn_clock,
        one_zone,
    };
    Harness { app: build_router(state), clock }
}

/// A server on UTC whose clock reads `at`.
fn server_on_utc(at: DateTime, one_zone: bool) -> Harness {
    let h = harness_with(TestClock::new(0.0, at), one_zone);
    h.set_utc(at);
    h
}

impl Harness {
    /// Move the server's clock, which is on UTC, to `at`.
    fn set_utc(&self, at: DateTime) {
        let unix = at.to_zoned(jiff::tz::TimeZone::UTC).unwrap().timestamp().as_duration();
        self.clock.set_unix(unix.as_secs_f64());
        self.clock.set_local(at);
    }
}

/// A push of one agent session that worked for the `minutes` up to now, from
/// a machine whose clock is `offset_hours` ahead of UTC (none: it does not
/// say), asking for nudges as a prompt does.
fn day_of(h: &Harness, minutes: f64, offset_hours: Option<i32>) -> Value {
    let now = h.clock.now_unix();
    let seconds = minutes * 60.0;
    let mut body = json!({
        "check_nudges": true,
        "intervals": [
            { "session_id": "a", "kind": "agent", "start": now - seconds, "end": now }
        ],
    });
    if let Some(hours) = offset_hours {
        let offset = hours.checked_mul(3600).unwrap();
        body.as_object_mut().unwrap().insert("utc_offset_seconds".into(), json!(offset));
    }
    body
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(t) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let value: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

async fn post(app: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    call(app, Method::POST, uri, Some(TOKEN), Some(body)).await
}

/// One machine's whole day: a session of `kind` from `start` to `end`.
fn span(session: &str, kind: &str, start: f64, end: f64) -> Value {
    json!({
        "intervals": [{ "session_id": session, "kind": kind, "start": start, "end": end }]
    })
}

#[tokio::test]
async fn health_reports_ok() {
    let h = harness();
    let (status, body) = call(&h.app, Method::GET, "/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["redis"], "ok");
}

#[tokio::test]
async fn version_endpoint() {
    let h = harness();
    let (status, body) = call(&h.app, Method::GET, "/version", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "garlic-backend");
    assert!(body["version"].is_string());
}

#[tokio::test]
async fn requires_auth() {
    let h = harness();
    let (status, _) = call(&h.app, Method::GET, "/v1/state", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    for uri in ["/v1/intervals", "/v1/reset", "/v1/ignore"] {
        for token in [None, Some("wrong")] {
            let (status, _) = call(&h.app, Method::POST, uri, token, Some(json!({}))).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri} {token:?}");
        }
    }
}

#[tokio::test]
async fn a_persons_time_counts_as_an_agents_does() {
    let h = harness();
    // Five minutes of reading, then four of the agent, one of them shared.
    let day = json!({
        "intervals": [
            { "session_id": "a", "kind": "user", "start": 1000.0, "end": 1300.0 },
            { "session_id": "b", "kind": "agent", "start": 1240.0, "end": 1480.0 }
        ]
    });
    let (status, body) = post(&h.app, "/v1/intervals", day).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"]["accumulated_minutes"], 8.0);
    assert!(body["crossed_threshold"].is_null());
    assert_eq!(body["bedtime"], false);
    // What only one machine knows is not in the answer.
    let state = body["state"].as_object().unwrap();
    assert!(!state.contains_key("open") && !state.contains_key("last_event_time"), "{body}");
}

#[tokio::test]
async fn a_prompt_in_the_hour_before_the_reset_is_told_it_is_bedtime_once() {
    let h = harness();
    // reset_hour 2 -> bedtime hour is 1
    h.clock.set_local(local_at(2026, 3, 16, 1, 30));
    // A sync that is no prompt does not ask, and is not told.
    let (_, body) = post(&h.app, "/v1/intervals", json!({})).await;
    assert_eq!(body["bedtime"], false);

    let prompt = || post(&h.app, "/v1/intervals", json!({ "check_nudges": true }));
    let (status, body) = prompt().await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["bedtime"], true);
    assert_eq!(body["state"]["bedtime_nudge_given"], true);
    assert_eq!(prompt().await.1["bedtime"], false);
}

#[tokio::test]
async fn nobody_is_told_it_is_bedtime_while_nudges_are_paused() {
    let h = harness();
    h.clock.set_local(local_at(2026, 3, 16, 1, 30));
    post(&h.app, "/v1/ignore", json!({ "set": true })).await;
    let (_, body) = post(&h.app, "/v1/intervals", json!({ "check_nudges": true })).await;
    assert_eq!(body["bedtime"], false);
    assert_eq!(body["state"]["bedtime_nudge_given"], false);
}

/// garlic 0.3.1 sent the server its hook events. No garlic since does.
#[tokio::test]
async fn the_event_endpoints_are_gone() {
    let h = harness();
    for event in ["session-start", "prompt", "stop", "session-end"] {
        let uri = format!("/v1/events/{event}");
        let (status, _) = post(&h.app, &uri, json!({ "session_id": "a" })).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{event}");
    }
    h.clock.advance_secs(600.0);
    let (_, body) = call(&h.app, Method::GET, "/v1/state", Some(TOKEN), None).await;
    assert_eq!(body["state"]["accumulated_minutes"], 0.0);
    assert_eq!(body["state"]["intervals"], json!([]));
}

#[tokio::test]
async fn intervals_merge_unions_across_clients() {
    let h = harness();
    // Client A pushes one 5-minute agent span for session "a".
    let (status, body) = post(
        &h.app,
        "/v1/intervals",
        json!({
            "intervals": [
                { "session_id": "a", "kind": "agent", "start": 1000.0, "end": 1300.0 }
            ]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!((body["state"]["accumulated_minutes"].as_f64().unwrap() - 5.0).abs() < 0.01);
    assert!(body["crossed_threshold"].is_null());

    // Client B (a different machine, different session) pushes an overlapping
    // span. The union is what matters, not the sum.
    let (_, body) = post(
        &h.app,
        "/v1/intervals",
        json!({
            "intervals": [
                { "session_id": "b", "kind": "agent", "start": 1180.0, "end": 1480.0 }
            ]
        }),
    )
    .await;
    // Union [1000,1480] = 480s = 8m (a sum would be 10m).
    let mins = body["state"]["accumulated_minutes"].as_f64().unwrap();
    assert!((mins - 8.0).abs() < 0.01, "expected union ~8m, got {mins}");

    // A re-push from client A (its full, unchanged set) is idempotent: B's
    // contribution is preserved, the total is unchanged.
    let (_, body) = post(
        &h.app,
        "/v1/intervals",
        json!({
            "intervals": [
                { "session_id": "a", "kind": "agent", "start": 1000.0, "end": 1300.0 }
            ]
        }),
    )
    .await;
    let mins = body["state"]["accumulated_minutes"].as_f64().unwrap();
    assert!((mins - 8.0).abs() < 0.01, "re-push should be idempotent, got {mins}");
    let sessions: Vec<&str> = body["state"]["intervals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["session_id"].as_str().unwrap())
        .collect();
    assert!(sessions.contains(&"a") && sessions.contains(&"b"));
}

#[tokio::test]
async fn an_interval_too_large_to_total_is_refused_and_nothing_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let files = serve::state::store::FileStore::open(dir.path()).unwrap();
    let app = build_router(AppState {
        store: Arc::new(Store::Files(files)),
        tokens: Arc::new(Tokens::parse(TOKEN)),
        clock: Arc::new(TestClock::new(5_000.0, local_at(2026, 3, 16, 12, 0))),
        one_zone: false,
    });
    let push = |body: &'static str| {
        let request = Request::post("/v1/intervals")
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(Body::from(body))
            .unwrap();
        app.clone().oneshot(request)
    };
    let hour = r#"{"intervals":[{"session_id":"a","kind":"agent","start":1000,"end":4600}]}"#;
    assert_eq!(push(hour).await.unwrap().status(), StatusCode::OK);
    let endless =
        r#"{"intervals":[{"session_id":"b","kind":"agent","start":-1.7e308,"end":1.7e308}]}"#;
    assert_eq!(push(endless).await.unwrap().status(), StatusCode::BAD_REQUEST);
    let answer = push("{}").await.unwrap();
    let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["state"]["accumulated_minutes"], 60.0);
}

#[tokio::test]
async fn intervals_check_nudges_reports_threshold() {
    let h = harness();
    // A single 2-minute span crosses both the 1- and 2-minute thresholds at
    // once. The response reports the highest (2), and *both* are marked given
    // so the lower one can't re-fire on a later prompt.
    let (status, body) = post(
        &h.app,
        "/v1/intervals",
        json!({
            "nudge_thresholds_minutes": [1, 2],
            "intervals": [
                { "session_id": "a", "kind": "agent", "start": 1000.0, "end": 1120.0 }
            ],
            "check_nudges": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["crossed_threshold"], 2);
    assert_eq!(body["state"]["nudges_given"], json!([1, 2]));
}

#[tokio::test]
async fn intervals_plain_sync_leaves_nudges_untouched() {
    let h = harness();
    // Same crossing, but without check_nudges: total updates, no nudge fires.
    let (_, body) = post(
        &h.app,
        "/v1/intervals",
        json!({
            "nudge_thresholds_minutes": [1, 2],
            "intervals": [
                { "session_id": "a", "kind": "agent", "start": 1000.0, "end": 1120.0 }
            ]
        }),
    )
    .await;
    assert!((body["state"]["accumulated_minutes"].as_f64().unwrap() - 2.0).abs() < 0.01);
    assert!(body["crossed_threshold"].is_null());
    assert_eq!(body["state"]["nudges_given"], json!([]));
}

#[tokio::test]
async fn ignore_toggles_then_sets() {
    let h = harness();
    let (_, body) = post(&h.app, "/v1/ignore", json!({})).await;
    assert_eq!(body["state"]["ignored"], true);
    let (_, body) = post(&h.app, "/v1/ignore", json!({})).await;
    assert_eq!(body["state"]["ignored"], false);
    let (_, body) = post(&h.app, "/v1/ignore", json!({ "set": true })).await;
    assert_eq!(body["state"]["ignored"], true);
}

#[tokio::test]
async fn reset_zeroes_today() {
    let h = harness();
    let day = json!({
        "nudge_thresholds_minutes": [5],
        "check_nudges": true,
        "intervals": [{ "session_id": "a", "kind": "agent", "start": 1000.0, "end": 1600.0 }]
    });
    let (_, body) = post(&h.app, "/v1/intervals", day).await;
    assert_eq!(body["state"]["accumulated_minutes"], 10.0);
    assert_eq!(body["state"]["nudges_given"], json!([5]));
    post(&h.app, "/v1/ignore", json!({ "set": true })).await;

    let (_, body) = post(&h.app, "/v1/reset", json!({})).await;
    assert_eq!(body["state"]["accumulated_minutes"], 0.0);
    assert_eq!(body["state"]["nudges_given"], json!([]));
    assert_eq!(body["state"]["intervals"], json!([]));
    assert_eq!(body["state"]["ignored"], false);
    // Nothing is left to bring the total back.
    let (_, body) = post(&h.app, "/v1/intervals", json!({})).await;
    assert_eq!(body["state"]["accumulated_minutes"], 0.0);
}

#[tokio::test]
async fn daily_rollover_archives_previous_day() {
    let h = harness();
    // Day 1: ten minutes.
    post(&h.app, "/v1/intervals", span("a", "agent", 1000.0, 1600.0)).await;

    // Cross into the next day and read state back. The wall clock and the
    // Unix time move by the same day: what is stored is from before the new
    // day began only if both say so.
    h.clock.set_local(local_at(2026, 3, 17, 12, 0));
    h.clock.advance_secs(86_400.0);
    let (status, body) =
        call(&h.app, Method::GET, "/v1/state?reset_hour=2", Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"]["date"], "2026-03-17");
    assert_eq!(body["state"]["accumulated_minutes"], 0.0);
    assert_eq!(body["state"]["intervals"], json!([]));
    assert_eq!(body["state"]["history"], json!([{ "date": "2026-03-16", "minutes": 10.0 }]));
}

#[tokio::test]
async fn a_machine_with_a_later_reset_hour_does_not_bring_yesterday_into_today() {
    // Two machines on one token and in one zone: one resets at two, the other
    // at four.
    let h = server_on_utc(local_at(2026, 3, 15, 22, 0), false);
    let evening = h.clock.now_unix();
    let work = |session: &str, start: f64, end: f64| json!({ "session_id": session, "kind": "agent", "start": start, "end": end });
    let push = |reset_hour: u32, intervals: Vec<Value>| json!({ "reset_hour": reset_hour, "check_nudges": true, "intervals": intervals });
    let early = work("early", evening - 5400.0, evening);
    let (_, body) = post(&h.app, "/v1/intervals", push(2, vec![early])).await;
    assert_eq!(body["state"]["accumulated_minutes"], 90.0);

    // Ten past two: the first machine starts the 16th.
    h.set_utc(local_at(2026, 3, 16, 2, 10));
    let (_, body) = post(&h.app, "/v1/intervals", push(2, vec![])).await;
    assert_eq!(body["state"]["date"], "2026-03-16");
    assert_eq!(body["state"]["accumulated_minutes"], 0.0);

    // Three: the second is still in its 15th and sends that whole day.
    h.set_utc(local_at(2026, 3, 16, 3, 0));
    let late = || work("late", evening - 3600.0, evening);
    let (_, body) = post(&h.app, "/v1/intervals", push(4, vec![late()])).await;
    assert_eq!(body["state"]["date"], "2026-03-16");
    assert_eq!(body["state"]["accumulated_minutes"], 0.0);
    assert!(body["crossed_threshold"].is_null(), "{body}");
    assert_eq!(body["state"]["nudges_given"], json!([]));

    // Noon, ten minutes into its own 16th.
    h.set_utc(local_at(2026, 3, 16, 12, 0));
    let now = h.clock.now_unix();
    let today = work("today", now - 600.0, now);
    let (_, body) = post(&h.app, "/v1/intervals", push(4, vec![today])).await;
    assert_eq!(body["state"]["accumulated_minutes"], 10.0);
    assert_eq!(body["state"]["history"], json!([{ "date": "2026-03-15", "minutes": 90.0 }]));
}

#[tokio::test]
async fn the_day_is_the_senders_not_the_servers() {
    // Ten to two at night on the server, ten to six in the evening for a
    // client eight hours behind: nearly six hours into its day's work.
    let h = server_on_utc(local_at(2026, 3, 16, 1, 50), false);
    let (status, body) = post(&h.app, "/v1/intervals", day_of(&h, 350.0, Some(-8))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"]["date"], "2026-03-15");
    assert_eq!(body["state"]["accumulated_minutes"], 350.0);
    assert_eq!(body["crossed_threshold"], 240);
    // The server's clock reads the hour before the reset. The client's does not.
    let (_, body) = post(&h.app, "/v1/intervals", day_of(&h, 350.0, Some(-8))).await;
    assert_eq!(body["bedtime"], false);

    // Two o'clock passes on the server. The client's day goes on.
    h.set_utc(local_at(2026, 3, 16, 2, 10));
    let (_, body) = post(&h.app, "/v1/intervals", day_of(&h, 370.0, Some(-8))).await;
    assert_eq!(body["state"]["date"], "2026-03-15");
    assert_eq!(body["state"]["accumulated_minutes"], 370.0);
    assert!(body["crossed_threshold"].is_null(), "{body}");
    assert_eq!(body["state"]["nudges_given"].as_array().unwrap().len(), 8);
    assert_eq!(body["state"]["history"], json!([]));
}

/// New Zealand in its summer is 13 hours ahead of UTC and Hawaii 10 behind.
/// With reset hours of midnight and four, their tracking dates are two apart
/// for an hour of every day.
#[tokio::test]
async fn machines_more_than_a_day_apart_share_a_day_and_do_not_end_one_anothers() {
    let h = server_on_utc(local_at(2026, 1, 16, 12, 30), false);
    let now = h.clock.now_unix();
    let push = |reset_hour: u32, offset_hours: i32, session: &str, start: f64, end: f64| {
        let mut body = span(session, "agent", start, end);
        let more = json!({
            "reset_hour": reset_hour,
            "utc_offset_seconds": offset_hours * 3600,
            "check_nudges": true,
        });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        post(&h.app, "/v1/intervals", body)
    };
    // Half past one on the 17th in Auckland: the day is ninety minutes old.
    let auckland = || push(0, 13, "auckland", now - 1200.0, now);
    // Half past two at night on the 16th in Honolulu: still the 15th there.
    let honolulu = || push(4, -10, "honolulu", now - 7200.0, now - 3600.0);

    let (_, body) = auckland().await;
    assert_eq!(body["state"]["date"], "2026-01-17");
    assert_eq!(body["crossed_threshold"], Value::Null);
    for round in 0..3 {
        let (_, body) = honolulu().await;
        // Half an hour of Honolulu's hour is from after the day began.
        assert_eq!(body["state"]["date"], "2026-01-17", "{round}");
        assert_eq!(body["state"]["accumulated_minutes"], 50.0, "{round}");
        let crossed = if round == 0 { json!(30) } else { Value::Null };
        assert_eq!(body["crossed_threshold"], crossed, "{round}");
        let (_, body) = auckland().await;
        assert_eq!(body["state"]["date"], "2026-01-17", "{round}");
        assert_eq!(body["state"]["accumulated_minutes"], 50.0, "{round}");
        assert_eq!(body["state"]["history"], json!([]), "{round}");
        assert_eq!(body["crossed_threshold"], Value::Null, "{round}");
    }
}

/// A laptop eight hours behind UTC and a cloud session on UTC, both with the
/// default reset hour of two. The laptop's 15th runs on for eight hours after
/// the cloud's 16th began.
#[tokio::test]
async fn a_day_another_machine_ends_is_not_counted_again_in_the_new_one() {
    let h = server_on_utc(local_at(2026, 3, 16, 3, 30), false);
    let midnight = h.clock.now_unix() - 12_600.0;
    let push = |offset_hours: i32, intervals: Value| {
        let body = json!({
            "utc_offset_seconds": offset_hours * 3600,
            "check_nudges": true,
            "intervals": intervals,
        });
        post(&h.app, "/v1/intervals", body)
    };
    // The laptop has worked since midnight, UTC, and sends its whole day.
    let laptop = || {
        let now = h.clock.now_unix();
        push(
            -8,
            json!([{ "session_id": "laptop", "kind": "agent", "start": midnight, "end": now }]),
        )
    };
    let (_, body) = laptop().await;
    assert_eq!(body["state"]["date"], "2026-03-15");
    assert_eq!(body["state"]["accumulated_minutes"], 210.0);
    assert_eq!(body["crossed_threshold"], 210);

    // The cloud's first prompt of its 16th, which began at two. The hour and
    // a half the laptop has worked since then is the new day's, and nobody is
    // nudged for it again.
    let yesterday = json!([{ "date": "2026-03-15", "minutes": 120.0 }]);
    h.set_utc(local_at(2026, 3, 16, 3, 31));
    let (_, body) = push(0, json!([])).await;
    assert_eq!(body["state"]["date"], "2026-03-16");
    assert_eq!(body["state"]["history"], yesterday);
    assert_eq!(body["state"]["accumulated_minutes"], 90.0);
    assert_eq!(body["state"]["nudges_given"], json!([30, 60, 90]));
    assert_eq!(body["crossed_threshold"], Value::Null);

    // The laptop is still in its 15th and sends that whole day again.
    h.set_utc(local_at(2026, 3, 16, 3, 35));
    let (_, body) = laptop().await;
    assert_eq!(body["state"]["date"], "2026-03-16");
    assert_eq!(body["state"]["history"], yesterday);
    assert_eq!(body["state"]["accumulated_minutes"], 95.0);
    assert_eq!(body["crossed_threshold"], Value::Null);
}

/// The same two machines later in the day. The laptop works through its own
/// reset hour, two at night there and ten in the morning on UTC, in one
/// session.
#[tokio::test]
async fn a_session_that_runs_across_its_own_machines_reset_keeps_its_hours_of_the_shared_day() {
    let h = server_on_utc(local_at(2026, 3, 16, 3, 0), false);
    let four = h.clock.now_unix() + 3600.0;
    let push = |offset_hours: i32, intervals: Value| {
        let body = json!({ "utc_offset_seconds": offset_hours * 3600, "intervals": intervals });
        post(&h.app, "/v1/intervals", body)
    };
    let night = |start: f64, end: f64| json!([{ "session_id": "night", "kind": "agent", "start": start, "end": end }]);
    // The cloud begins the 16th.
    let (_, body) = push(0, json!([])).await;
    assert_eq!(body["state"]["date"], "2026-03-16");

    // Ten to ten: the laptop is in its 15th still, and has worked since four.
    h.set_utc(local_at(2026, 3, 16, 9, 50));
    let (_, body) = push(-8, night(four, h.clock.now_unix())).await;
    assert_eq!(body["state"]["date"], "2026-03-16");
    assert_eq!(body["state"]["accumulated_minutes"], 350.0);

    // Half past ten: the laptop's own 16th began at ten, and its day is what
    // it has done since. The hours before are still in the shared day.
    h.set_utc(local_at(2026, 3, 16, 10, 30));
    let six_hours = 6.0 * 3600.0;
    for _ in 0..2 {
        let (_, body) = push(-8, night(four + six_hours, h.clock.now_unix())).await;
        assert_eq!(body["state"]["date"], "2026-03-16");
        assert_eq!(body["state"]["accumulated_minutes"], 380.0);
    }
}

#[tokio::test]
async fn a_client_that_does_not_say_goes_by_the_servers_clock() {
    let h = server_on_utc(local_at(2026, 3, 16, 1, 50), false);
    let (_, body) = post(&h.app, "/v1/intervals", day_of(&h, 350.0, None)).await;
    assert_eq!(body["state"]["date"], "2026-03-15");
    let (_, body) = post(&h.app, "/v1/intervals", day_of(&h, 350.0, None)).await;
    assert_eq!(body["bedtime"], true);

    h.set_utc(local_at(2026, 3, 16, 2, 10));
    let (_, body) = post(&h.app, "/v1/intervals", day_of(&h, 370.0, None)).await;
    assert_eq!(body["state"]["date"], "2026-03-16");
    assert_eq!(body["state"]["accumulated_minutes"], 10.0);
    assert_eq!(body["state"]["history"], json!([{ "date": "2026-03-15", "minutes": 350.0 }]));
}

#[tokio::test]
async fn a_server_that_holds_one_zone_holds_every_client_to_it() {
    let h = server_on_utc(local_at(2026, 3, 16, 2, 10), true);
    // Evening for this client, but the server's day is everyone's.
    let (status, body) = post(&h.app, "/v1/intervals", day_of(&h, 370.0, Some(-8))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"]["date"], "2026-03-16");
    assert_eq!(body["state"]["accumulated_minutes"], 10.0);
    let state = "/v1/state?utc_offset_seconds=-28800";
    let (_, body) = call(&h.app, Method::GET, state, Some(TOKEN), None).await;
    assert_eq!(body["state"]["date"], "2026-03-16");
}

#[tokio::test]
async fn the_state_can_be_read_on_the_senders_clock() {
    let h = server_on_utc(local_at(2026, 3, 16, 2, 10), false);
    let state = "/v1/state?utc_offset_seconds=-28800";
    let (_, body) = call(&h.app, Method::GET, state, Some(TOKEN), None).await;
    assert_eq!(body["state"]["date"], "2026-03-15");
    let (_, body) = call(&h.app, Method::GET, "/v1/state", Some(OTHER_TOKEN), None).await;
    assert_eq!(body["state"]["date"], "2026-03-16");
}

#[tokio::test]
async fn an_offset_no_clock_has_is_a_bad_request() {
    for one_zone in [false, true] {
        let h = server_on_utc(local_at(2026, 3, 16, 12, 0), one_zone);
        for offset in [json!(18 * 3600 + 1), json!(-90_000), json!(i32::MIN)] {
            let body = json!({ "utc_offset_seconds": offset });
            let (status, answer) = post(&h.app, "/v1/intervals", body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{offset}");
            assert_eq!(answer["error"], "utc_offset_seconds is not a UTC offset");
            assert_eq!(post(&h.app, "/v1/reset", body.clone()).await.0, StatusCode::BAD_REQUEST);
            assert_eq!(post(&h.app, "/v1/ignore", body).await.0, StatusCode::BAD_REQUEST);
        }
        for offset in ["90000", "1e9", "noon"] {
            let uri = format!("/v1/state?utc_offset_seconds={offset}");
            let (status, _) = call(&h.app, Method::GET, &uri, Some(TOKEN), None).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{offset}");
        }
        // Not a whole number of seconds: not what any garlic sends.
        let (status, _) = post(&h.app, "/v1/intervals", json!({ "utc_offset_seconds": 1.5 })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // Nothing was stored for any of them.
        let (_, body) = call(&h.app, Method::GET, "/v1/state", Some(TOKEN), None).await;
        assert_eq!(body["state"]["ignored"], false);
    }
}

#[tokio::test]
async fn namespaces_are_isolated() {
    let h = harness();
    // Five minutes under TOKEN.
    let (_, body) = post(&h.app, "/v1/intervals", span("a", "agent", 1000.0, 1300.0)).await;
    assert_eq!(body["state"]["accumulated_minutes"], 5.0);

    // OTHER_TOKEN sees a fresh state.
    let (status, body) =
        call(&h.app, Method::GET, "/v1/state?reset_hour=2", Some(OTHER_TOKEN), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"]["accumulated_minutes"], 0.0);
    assert_eq!(body["state"]["intervals"], json!([]));
}

#[tokio::test]
async fn malformed_body_is_rejected() {
    let h = harness();
    for uri in ["/v1/intervals", "/v1/reset", "/v1/ignore"] {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{ this is not json"))
            .unwrap();
        let resp = h.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri}");
    }
}

/// Nothing here raises the limit axum puts on a body it is asked to hold, and
/// the README names it. The token is looked at first.
#[tokio::test]
async fn a_body_over_two_megabytes_is_refused() {
    const LIMIT: usize = 2 * 1024 * 1024;
    let h = harness();
    // JSON of exactly `len` bytes: a setting the server does not read.
    let body_of = |len: usize| {
        let frame = r#"{"pad":""}"#.len();
        format!(r#"{{"pad":"{}"}}"#, "a".repeat(len.saturating_sub(frame)))
    };
    let send = |uri: &'static str, token: &'static str, len: usize| {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body_of(len)))
            .unwrap();
        h.app.clone().oneshot(req)
    };
    for uri in ["/v1/intervals", "/v1/reset", "/v1/ignore"] {
        let at_the_limit = send(uri, TOKEN, LIMIT).await.unwrap();
        assert_eq!(at_the_limit.status(), StatusCode::OK, "{uri}");
        let over = send(uri, TOKEN, LIMIT.saturating_add(1)).await.unwrap();
        assert_eq!(over.status(), StatusCode::PAYLOAD_TOO_LARGE, "{uri}");
        let no_token = send(uri, "wrong", LIMIT.saturating_add(1)).await.unwrap();
        assert_eq!(no_token.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }
}

#[tokio::test]
async fn empty_body_uses_defaults() {
    let h = harness();
    // The default reset hour is two: half past one is still the 15th.
    h.clock.set_local(local_at(2026, 3, 16, 1, 30));
    // No Content-Type, no body at all.
    for uri in ["/v1/intervals", "/v1/reset", "/v1/ignore"] {
        let req = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .unwrap();
        let resp = h.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{uri}");
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["state"]["date"], "2026-03-15", "{uri}");
    }
    // An empty body to `ignore` says no value: it toggles.
    let (_, body) = call(&h.app, Method::GET, "/v1/state", Some(TOKEN), None).await;
    assert_eq!(body["state"]["ignored"], true);
}

/// A client sends more settings than the server reads, and a newer one may
/// send more still.
#[tokio::test]
async fn settings_the_server_does_not_read_are_passed_by() {
    let h = harness();
    let mut body = span("a", "agent", 1000.0, 1300.0);
    let more = json!({
        "max_prompt_gap_minutes": 40.0,
        "max_generation_minutes": 120.0,
        "reset_hour": 2,
        "nudge_thresholds_minutes": [30, 60],
        "something_newer": { "a": 1 },
    });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let (status, answer) = post(&h.app, "/v1/intervals", body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["state"]["accumulated_minutes"], 5.0);
}
