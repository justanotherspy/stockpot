//! The outgoing HTTP client: the platform's root certificates, the proxy the
//! environment names, and statuses read as answers rather than errors.

use std::time::Duration;

use ureq::{
    Agent,
    http::Uri,
    tls::{RootCerts, TlsConfig},
};

/// How long one request may take from start to finish.
const TIMEOUT: Duration = Duration::from_secs(30);

/// A client for `url`. A loopback address is never sent through a proxy,
/// whatever `NO_PROXY` says: the proxy's loopback is another machine's.
#[must_use]
pub fn agent_for(url: &str) -> Agent {
    let config = Agent::config_builder()
        .http_status_as_error(false)
        // Followed, a 301 turns a POST into a GET and the message is lost.
        .max_redirects(0)
        .timeout_global(Some(TIMEOUT))
        .user_agent(concat!("stockpot/", env!("CARGO_PKG_VERSION")))
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build());
    let config = if is_loopback(url) { config.proxy(None) } else { config };
    config.build().into()
}

fn is_loopback(url: &str) -> bool {
    let Ok(uri) = url.parse::<Uri>() else { return false };
    let Some(host) = uri.host() else { return false };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_is_recognised_by_host() {
        for url in ["http://127.0.0.1:8787/drop", "http://localhost/", "http://[::1]:80/"] {
            assert!(is_loopback(url), "{url}");
        }
        for url in ["https://slack.com/api", "http://10.0.0.1/", "http://localhost.evil.example/"] {
            assert!(!is_loopback(url), "{url}");
        }
    }
}
