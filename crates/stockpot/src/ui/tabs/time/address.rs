//! The part of an address that may be shown: who it leads to, and nothing a
//! secret could ride in on. And a file's path, short enough to show.

use std::path::Path;

use crate::ui::kit::text::{cells, plain};

/// The host (and port) of `url`, without the scheme, the path, the query or
/// any `user:password@` in front. What comes back is safe to draw.
pub fn host(url: &str) -> String {
    let rest = url.trim().split_once("://").map_or(url.trim(), |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    plain(host)
}

/// A file's path in at most `width` cells: `~` for the home folder, and when
/// that is still too long, its end with `…` in front, since the end is what
/// tells one file from another. What comes back is safe to draw.
pub fn short_path(path: &Path, home: Option<&Path>, width: usize) -> String {
    let whole = home
        .filter(|home| home.parent().is_some())
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(|| path.display().to_string(), |rest| format!("~/{}", rest.display()));
    let whole = plain(&whole);
    if cells(&whole) <= width {
        return whole;
    }
    let mut kept: Vec<char> = Vec::new();
    let mut taken = 1;
    for letter in whole.chars().rev() {
        taken += cells(letter.encode_utf8(&mut [0; 4]));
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
pub fn short(path: &Path, width: usize) -> String {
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
    fn a_host_cannot_carry_an_escape_code() {
        let host = host("https://exa\u{1b}[31mmple.com/\u{7}");
        assert_eq!(host, "exa[31mmple.com");
        assert!(!host.chars().any(char::is_control));
    }
}
