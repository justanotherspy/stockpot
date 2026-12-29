//! The part of an address that may be shown: who it leads to, and nothing a
//! secret could ride in on. And a file's path, short enough to show.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
};

use crate::ui::kit::text::{cells, plain};

/// The host (and port) of `url`, without the scheme, the path, the query or
/// any `user:password@` in front. What comes back is safe to draw.
pub(crate) fn host(url: &str) -> String {
    let rest = url.trim().split_once("://").map_or_else(|| url.trim(), |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    plain(host)
}

/// Whether `url` carries something that must stay off a screen and off a
/// command line: a `user:password@` in front of the host, or a query.
pub(crate) fn carries_secret(url: &str) -> bool {
    let rest = url.trim().split_once("://").map_or_else(|| url.trim(), |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    authority.contains('@') || rest.contains('?')
}

/// Whether `url` is sent in the clear: anything but `https`.
pub(crate) fn in_the_clear(url: &str) -> bool {
    !url.trim().get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"))
}

/// The addresses on this machine that `url` leads to: none when it leads to
/// another one. A name is never looked up, so nothing leaves the machine to
/// find this out. The port is the one in `url`, else the scheme's.
pub(crate) fn loopback_addrs(url: &str) -> Vec<SocketAddr> {
    let host = host(url);
    let (name, port) = host.strip_prefix('[').and_then(|rest| rest.split_once(']')).map_or_else(
        || host.rsplit_once(':').map_or((host.as_str(), ""), |(name, port)| (name, port)),
        |(v6, rest)| (v6, rest.strip_prefix(':').unwrap_or_default()),
    );
    let port = match port {
        "" if in_the_clear(url) => Some(80),
        "" => Some(443),
        port => port.parse().ok(),
    };
    let ips: Vec<IpAddr> = if name.eq_ignore_ascii_case("localhost") {
        vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()]
    } else {
        name.parse().ok().filter(IpAddr::is_loopback).into_iter().collect()
    };
    port.map_or_default(|port| ips.into_iter().map(|ip| SocketAddr::new(ip, port)).collect())
}

/// A file's path in at most `width` cells: `~` for the home folder, and when
/// that is still too long, its end with `…` in front, since the end is what
/// tells one file from another. What comes back is safe to draw.
pub(crate) fn short_path(path: &Path, home: Option<&Path>, width: usize) -> String {
    let whole = home
        .filter(|home| home.parent().is_some())
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(|| path.display().to_string(), |rest| format!("~/{}", rest.display()));
    let whole = plain(&whole);
    if cells(&whole) <= width {
        return whole;
    }
    let mut kept: Vec<char> = Vec::new();
    let mut taken = 1_usize;
    for letter in whole.chars().rev() {
        taken = taken.saturating_add(cells(letter.encode_utf8(&mut [0; 4])));
        if taken > width {
            break;
        }
        kept.push(letter);
    }
    if width == 0 {
        String::new()
    } else {
        std::iter::once('…').chain(kept.into_iter().rev()).collect()
    }
}

/// [`short_path`] with this person's home folder.
pub(crate) fn short(path: &Path, width: usize) -> String {
    short_path(path, std::env::home_dir().as_deref(), width)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_shortened_from_the_front() {
        let home = Path::new("/home/ada");
        let file = Path::new("/home/ada/.garlic/config.toml");
        assert_eq!(short_path(file, Some(home), 40), "~/.garlic/config.toml");
        assert_eq!(short_path(file, None, 40), "/home/ada/.garlic/config.toml");
        assert_eq!(short_path(file, Some(home), 12), "…config.toml");
        assert_eq!(short_path(file, Some(home), 1), "…");
        assert_eq!(short_path(file, Some(home), 0), "");
        // Somebody else's folder is not this home, and a home of `/` is no home.
        assert_eq!(short_path(Path::new("/home/adam/x"), Some(home), 40), "/home/adam/x");
        assert_eq!(short_path(Path::new("/etc/x"), Some(Path::new("/")), 40), "/etc/x");
        let odd = short_path(Path::new("/tmp/a\u{1b}[2Jb/c"), None, 40);
        assert!(!odd.chars().any(char::is_control), "{odd:?}");
    }

    #[test]
    fn only_the_host_is_left_of_an_address() {
        for (url, want) in [
            ("https://garlic.example.com", "garlic.example.com"),
            ("https://garlic.example.com/", "garlic.example.com"),
            ("http://127.0.0.1:8787/drop", "127.0.0.1:8787"),
            (
                "https://ada:hunter2@garlic.example.com:8443/v1?token=abc#x",
                "garlic.example.com:8443",
            ),
            ("garlic.example.com/path", "garlic.example.com"),
            ("https://example.com?key=secret", "example.com"),
            ("  https://example.com/a  ", "example.com"),
            ("", ""),
        ] {
            assert_eq!(host(url), want, "{url}");
        }
    }

    #[test]
    fn this_machine_is_told_from_the_rest_without_asking_anyone() {
        let at = |url: &str| -> Vec<String> {
            loopback_addrs(url).iter().map(ToString::to_string).collect()
        };
        assert_eq!(at("http://127.0.0.1:8787/drop"), ["127.0.0.1:8787"]);
        assert_eq!(at("http://localhost:8787/drop"), ["127.0.0.1:8787", "[::1]:8787"]);
        assert_eq!(at("http://LOCALHOST/drop"), ["127.0.0.1:80", "[::1]:80"]);
        assert_eq!(at("https://localhost/drop"), ["127.0.0.1:443", "[::1]:443"]);
        assert_eq!(at("http://[::1]:8787/drop"), ["[::1]:8787"]);
        assert_eq!(at("http://[::1]/drop"), ["[::1]:80"]);
        assert_eq!(at("http://127.9.9.9/"), ["127.9.9.9:80"]);
        for url in [
            "https://drops.example.com/drop",
            "http://192.168.1.4:8787/drop",
            "http://localhost.example.com/",
            "http://user@example.com@127.0.0.1.example.com/",
            "http://127.0.0.1:99999/",
            "http://127.0.0.1:x/",
            "",
        ] {
            assert!(loopback_addrs(url).is_empty(), "{url}");
        }
    }

    #[test]
    fn a_secret_in_an_address_is_noticed_and_so_is_plain_http() {
        for url in [
            "https://ada:hunter2@drops.example.com/drop",
            "https://token@drops.example.com/drop",
            "https://drops.example.com/drop?key=abc",
            "drops.example.com/drop?key=abc",
        ] {
            assert!(carries_secret(url), "{url}");
        }
        for url in ["https://drops.example.com/drop", "http://127.0.0.1:8787/drop#a@b", ""] {
            assert!(!carries_secret(url), "{url}");
        }
        assert!(!in_the_clear("https://drops.example.com/drop"));
        assert!(!in_the_clear("  HTTPS://drops.example.com/drop"));
        for url in ["http://drops.example.com/drop", "drops.example.com", "https:/x", "é"] {
            assert!(in_the_clear(url), "{url}");
        }
    }

    #[test]
    fn a_host_cannot_carry_an_escape_code() {
        let host = host("https://exa\u{1b}[31mmple.com/\u{7}");
        assert_eq!(host, "exa[31mmple.com");
        assert!(!host.chars().any(char::is_control));
    }
}
