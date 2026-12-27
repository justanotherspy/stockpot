//! Client for the optional shared-state server, `stockpot serve`.
//!
//! garlic always accounts time on this machine, into `state.toml`. When
//! `GARLIC_URL` and `GARLIC_TOKEN` are both set it also sends the day's closed
//! intervals, as absolute Unix time spans, to the server they name. The server
//! merges the intervals of every machine that sends the same token into one
//! daily total and answers with it, so several machines and ephemeral cloud
//! environments can share one total. A reset and a pause of nudges are passed
//! on the same way. When that happens is `sync.rs`'s business.
//!
//! The server keeps the shared *state*. The *config* stays on this machine,
//! and each request carries its time settings (of which `stockpot serve` reads
//! the reset hour and the thresholds), with how far this machine's clock is
//! from UTC: which day it is and which hour is bedtime are the user's to say,
//! and the server's own time zone is rarely theirs. The requests, the answer
//! and the rule for the day are written down in `crates/serve/README.md`.
//!
//! The token goes out over `https://` only, or to this machine, and a redirect
//! is not followed. An answer is data: what cannot be read as one is reported
//! by where it went wrong, never repeated.

use std::time::Duration;

use serde::Deserialize;
use ureq::http::Uri;

use crate::config::Config;
use crate::intervals::Interval;
use crate::state::State;

/// Per-request timeout. Hooks run on every prompt, so this is kept short: a
/// slow or unreachable backend must never stall a Claude Code session.
const TIMEOUT_SECS: u64 = 5;

/// A configured connection to a garlic backend.
pub struct Remote {
    base_url: String,
    token: String,
    agent: ureq::Agent,
    /// Why nothing may be sent to `base_url`, if so.
    refusal: Option<String>,
}

/// The envelope every state endpoint of the server returns. `state`
/// deserializes straight into the CLI's [`State`]: the server uses the same
/// field names for what it keeps, leaves out what only one machine knows
/// (the turns in flight), and may add a note of its own, which is passed by.
#[derive(Debug, Deserialize)]
pub struct RemoteResponse {
    pub state: State,
    #[serde(default)]
    pub crossed_threshold: Option<i64>,
    #[serde(default)]
    pub bedtime: bool,
}

impl Remote {
    /// Build a client from the environment, or `None` when shared-state mode is
    /// not configured (either variable unset or empty).
    pub fn from_env() -> Option<Remote> {
        let url = std::env::var("GARLIC_URL").ok()?;
        let token = std::env::var("GARLIC_TOKEN").ok()?;
        Remote::new(url.trim(), token.trim())
    }

    /// Build a client for an explicit URL and token (used by tests). Returns
    /// `None` if either is empty.
    ///
    /// With a URL that would put the token on the network in the clear, every
    /// request fails with the reason and nothing is sent.
    pub fn new(base_url: &str, token: &str) -> Option<Remote> {
        let base_url = base_url.trim_end_matches('/').to_string();
        if base_url.is_empty() || token.is_empty() {
            return None;
        }
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(TIMEOUT_SECS)))
            // A redirect could lead to plain http, or to someone else.
            .max_redirects(0);
        let loopback = is_loopback(&base_url);
        // A proxy's loopback is another machine's.
        let config = if loopback { config.proxy(None) } else { config };
        let refusal = (!loopback && !is_https(&base_url)).then(|| {
            "GARLIC_URL must start with https://, or anyone on the way can read the token \
             (plain http is only for localhost)"
                .to_string()
        });
        Some(Remote {
            base_url,
            token: token.to_string(),
            agent: config.build().into(),
            refusal,
        })
    }

    /// Why this backend is never contacted, if it is not.
    pub fn refusal(&self) -> Option<&str> {
        self.refusal.as_deref()
    }

    fn allowed(&self) -> Result<(), String> {
        self.refusal.clone().map_or(Ok(()), Err)
    }

    /// The subset of config the backend understands, as a JSON body, with what
    /// this machine's clock reads: the backend's own time zone is rarely the
    /// user's, and the day and the bedtime hour must follow the user's.
    fn config_body(config: &Config) -> serde_json::Value {
        serde_json::json!({
            "max_prompt_gap_minutes": config.max_prompt_gap_minutes,
            "max_generation_minutes": config.max_generation_minutes,
            "reset_hour": config.reset_hour,
            "nudge_thresholds_minutes": config.nudge_thresholds_minutes,
            "utc_offset_seconds": utc_offset_seconds(),
        })
    }

    fn auth(&self) -> String {
        format!("Bearer {}", self.token)
    }

    /// `POST /v1/intervals` — merge this client's locally-accounted closed
    /// intervals into the shared total. This is the local-first sync path:
    /// hooks account time offline and the daily total is reconciled here.
    ///
    /// `check_nudges` asks the backend to evaluate thresholds / bedtime against
    /// the merged total (set only for a prompt in synchronous mode); a plain
    /// sync leaves it `false`.
    pub fn push_intervals(
        &self,
        config: &Config,
        intervals: &[Interval],
        check_nudges: bool,
    ) -> Result<RemoteResponse, String> {
        let mut body = Self::config_body(config);
        body["intervals"] =
            serde_json::to_value(intervals).unwrap_or_else(|_| serde_json::json!([]));
        body["check_nudges"] = serde_json::json!(check_nudges);
        self.post("/v1/intervals", body)
    }

    pub fn reset(&self, config: &Config) -> Result<RemoteResponse, String> {
        self.post("/v1/reset", Self::config_body(config))
    }

    /// `POST /v1/ignore`. `set` of `None` toggles the flag server-side.
    pub fn ignore(&self, config: &Config, set: Option<bool>) -> Result<RemoteResponse, String> {
        let mut body = Self::config_body(config);
        if let Some(value) = set {
            body["set"] = serde_json::json!(value);
        }
        self.post("/v1/ignore", body)
    }

    fn post(&self, path: &str, body: serde_json::Value) -> Result<RemoteResponse, String> {
        self.allowed()?;
        let url = format!("{}{path}", self.base_url);
        let answer = self
            .agent
            .post(&url)
            .header("Authorization", &self.auth())
            .header("Content-Type", "application/json")
            .send(body.to_string());
        read_answer(&url, answer)
    }
}

/// How far this machine's clock is ahead of UTC right now, in seconds.
fn utc_offset_seconds() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

type Answer = Result<ureq::http::Response<ureq::Body>, ureq::Error>;

fn read_answer(url: &str, answer: Answer) -> Result<RemoteResponse, String> {
    let mut answer = answer.map_err(|e| format!("{url}: {e}"))?;
    if answer.status().is_redirection() {
        return Err(format!(
            "{url}: answered {} with a redirect; set GARLIC_URL to where the backend is",
            answer.status().as_u16()
        ));
    }
    let text = answer
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("{url}: {e}"))?;
    parse_body(url, &text)
}

/// Serde's own message quotes the body, which can be anything, control
/// characters included, and would end up in a terminal. So only say where.
fn parse_body(url: &str, text: &str) -> Result<RemoteResponse, String> {
    serde_json::from_str(text).map_err(|e| {
        format!(
            "{url}: malformed response ({:?} error at line {} column {})",
            e.classify(),
            e.line(),
            e.column()
        )
    })
}

fn is_https(url: &str) -> bool {
    url.parse::<Uri>()
        .is_ok_and(|uri| uri.scheme_str() == Some("https"))
}

/// Whether `url` names this machine: `localhost`, or a loopback address.
/// Decided by the host alone, so `localhost.example.com` and
/// `localhost@example.com` are not. The server's own outgoing client asks the
/// same question here, so there is one answer.
pub fn is_loopback(url: &str) -> bool {
    let Ok(uri) = url.parse::<Uri>() else {
        return false;
    };
    let host = uri.host().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    fn config() -> Config {
        Config::default()
    }

    #[test]
    fn from_env_requires_both_vars() {
        // new() is the env-independent core; empty inputs yield None.
        assert!(Remote::new("", "tok").is_none());
        assert!(Remote::new("http://x", "").is_none());
        assert!(Remote::new("http://x", "tok").is_some());
    }

    #[test]
    fn trims_trailing_slash_from_base_url() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(POST).path("/v1/intervals");
            then.status(200).body(state_body(10.0));
        });
        // Base URL with a trailing slash must not produce a double slash.
        let remote = Remote::new(&format!("{}/", server.base_url()), "tok").unwrap();
        let resp = remote.push_intervals(&config(), &[], false).unwrap();
        m.assert();
        assert!((resp.state.accumulated_minutes - 10.0).abs() < 0.01);
    }

    #[test]
    fn push_intervals_sends_bearer_config_and_payload() {
        use crate::intervals::Kind;
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/intervals")
                .header("authorization", "Bearer secret")
                .json_body_includes(r#"{"check_nudges":true}"#)
                .json_body_includes(r#"{"nudge_thresholds_minutes":[30,60,90,120,150,180,210,240]}"#)
                .json_body_includes(r#"{"intervals":[{"session_id":"sess-1","kind":"agent"}]}"#);
            then.status(200).body(
                r#"{"state":{"date":"2026-05-23","accumulated_minutes":61.0,"nudges_given":[60],"ignored":false,"bedtime_nudge_given":false,"history":[]},"crossed_threshold":60,"bedtime":false}"#,
            );
        });
        let remote = Remote::new(&server.base_url(), "secret").unwrap();
        let intervals = [Interval {
            session_id: "sess-1".to_string(),
            kind: Kind::Agent,
            start: 1000.0,
            end: 4660.0,
        }];
        let resp = remote.push_intervals(&config(), &intervals, true).unwrap();
        m.assert();
        assert_eq!(resp.crossed_threshold, Some(60));
        assert!(!resp.bedtime);
        assert_eq!(resp.state.nudges_given, vec![60]);
    }

    #[test]
    fn ignore_includes_set_when_given() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/ignore")
                .json_body_includes(r#"{"set":true}"#);
            then.status(200).body(state_body(0.0));
        });
        let remote = Remote::new(&server.base_url(), "tok").unwrap();
        remote.ignore(&config(), Some(true)).unwrap();
        m.assert();
    }

    #[test]
    fn http_error_status_is_reported() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(POST).path("/v1/intervals");
            then.status(401).body(r#"{"error":"invalid token"}"#);
        });
        let remote = Remote::new(&server.base_url(), "tok").unwrap();
        let err = remote.push_intervals(&config(), &[], false).unwrap_err();
        assert!(err.contains("/v1/intervals"), "got: {err}");
    }

    #[test]
    fn plain_http_is_only_for_this_machine() {
        for url in [
            "http://garlic.example.com",
            "http://10.0.0.1:8787",
            "http://localhost.example.com",
            "http://localhost@example.com",
            "garlic.example.com",
        ] {
            let remote = Remote::new(url, "tok").unwrap();
            assert!(remote.refusal().is_some(), "{url}");
            for answer in [
                remote.push_intervals(&config(), &[], false),
                remote.reset(&config()),
                remote.ignore(&config(), None),
            ] {
                assert!(answer.unwrap_err().contains("https://"), "{url}");
            }
        }
        for url in [
            "https://garlic.example.com",
            "HTTPS://garlic.example.com",
            "http://127.0.0.1:8787",
            "http://localhost:8787",
            "http://[::1]:8787",
        ] {
            assert_eq!(Remote::new(url, "tok").unwrap().refusal(), None, "{url}");
        }
    }

    #[test]
    fn loopback_is_decided_by_the_host() {
        for url in [
            "http://127.0.0.1:8787/drop",
            "http://127.9.9.9/",
            "http://localhost/",
            "HTTP://LOCALHOST:8787",
            "http://[::1]:80/",
            "https://localhost/",
        ] {
            assert!(is_loopback(url), "{url}");
        }
        for url in [
            "https://slack.com/api",
            "http://10.0.0.1/",
            "http://0.0.0.0/",
            "http://localhost.evil.example/",
            "http://localhost@evil.example/",
            "http://evil.example/localhost",
            "http://[::2]/",
            "",
        ] {
            assert!(!is_loopback(url), "{url}");
        }
        // No scheme: the host is still this machine. No request can be made
        // of such a URL, so nothing is sent anywhere.
        assert!(is_loopback("localhost"));
        let remote = Remote::new("localhost", "tok").unwrap();
        let err = remote.reset(&config()).unwrap_err();
        assert!(err.starts_with("localhost/v1/reset: "), "{err}");
    }

    #[test]
    fn a_redirect_is_not_followed() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path("/v1/intervals");
            then.status(302)
                .header("Location", server.url("/elsewhere"));
        });
        let elsewhere = server.mock(|when, then| {
            when.path("/elsewhere");
            then.status(200).body(state_body(1.0));
        });
        let remote = Remote::new(&server.base_url(), "tok").unwrap();
        let err = remote.push_intervals(&config(), &[], false).unwrap_err();
        assert!(err.contains("redirect"), "got: {err}");
        elsewhere.assert_calls(0);
    }

    #[test]
    fn a_malformed_answer_is_not_repeated() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path("/v1/reset");
            then.status(200).body(r#"{"state":"\u001b]0;owned\u0007"}"#);
        });
        let remote = Remote::new(&server.base_url(), "tok").unwrap();
        let err = remote.reset(&config()).unwrap_err();
        assert!(err.contains("line 1"), "got: {err}");
        assert!(!err.contains("owned") && !err.contains('\u{1b}'), "{err}");
    }

    fn state_body(minutes: f64) -> String {
        format!(
            r#"{{"state":{{"date":"2026-05-23","accumulated_minutes":{minutes},"day_began":1779501600.0,"nudges_given":[],"ignored":false,"bedtime_nudge_given":false,"history":[]}},"crossed_threshold":null,"bedtime":false}}"#
        )
    }
}
