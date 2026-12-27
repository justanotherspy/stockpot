//! The last check before a request leaves. Owner and repository are put into
//! the path as they are, so a path on the API must be one that real names
//! build: no segment that walks (`.`, `..`), and after `/repos/` an owner and
//! a repository in the letters GitHub gives a name.
//!
//! `crate::target` and `shuck_core::action` refuse such names when they parse
//! them. This holds for a caller that got its names another way, and for a
//! request of any method: one that sends should ask [`Client::checked`] first,
//! as `get` does.

use color_eyre::eyre::{Result, bail};
use shuck_core::names;

use super::Client;

impl Client {
    /// Refuses `url` when it is on the API and its path is not one built from
    /// an owner and a repository. A link to another host (the storage a log
    /// redirects to) is GitHub's to name, and gets no token.
    ///
    /// # Errors
    /// When the path walks, or names no repository where one belongs.
    pub(crate) fn checked(&self, url: &str) -> Result<()> {
        match url.strip_prefix(&self.base).filter(|path| path.starts_with('/')) {
            Some(path) if !sound(path) => bail!(
                "refusing to ask GitHub for {url}: the path is not one an owner and a repository name"
            ),
            _ => Ok(()),
        }
    }
}

/// Whether a segment is `.` or `..`, written out or percent-encoded.
fn walks(segment: &str) -> bool {
    matches!(segment.replace("%2e", ".").replace("%2E", ".").as_str(), "." | "..")
}

/// Whether an API path, from its leading slash and with any query, is one
/// that names can have built.
fn sound(path: &str) -> bool {
    let (path, cut) = path.split_once(['?', '#']).map_or((path, false), |(p, _)| (p, true));
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    let repo = match segments.as_slice() {
        // The repository itself takes no query: a path that stops here and
        // goes on after a `?` or a `#` had one of them inside a name.
        ["repos", owner, repo] => !cut && names::is_repo(owner, repo),
        ["repos", owner, repo, ..] => names::is_repo(owner, repo),
        ["repos", ..] => false,
        _ => true,
    };
    repo && !segments.iter().any(|s| walks(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_sound_when_names_built_it() {
        for good in [
            "/repos/o/r/pulls/7",
            "/repos/my_org/my.repo-1/tags?per_page=100",
            "/repos/o/r/commits/abc/check-runs?x=../..",
            "/repos/o/r/contents/src/a%20b.rs?ref=main",
            "/repos/o/.github/pulls",
            "/repos/o/r",
            "/repos/o/r/pulls?head=o%3Afix&per_page=10&state=open",
            "/repositories/12/tags?page=2",
            "/graphql",
            "/rate_limit",
        ] {
            assert!(sound(good), "{good}");
        }
        for bad in [
            "/repos/../../tags?per_page=100",
            "/repos/o/../pulls",
            "/repos/o/r/../../user",
            "/repos/o/r/contents/a/../../../../user",
            "/repos/o/r/contents/%2e%2e/x",
            "/repos/o/r/./pulls",
            "/repos//r/pulls",
            "/repos/o",
            "/repos/o/r x/pulls",
            "/repos/o/r%2Fx/pulls",
            "/repos/o/r?x=/pulls/1",
            "/repos/o/r#x/pulls/1",
            "/repos/o?x=/r/pulls/1",
            "/user/../repos",
        ] {
            assert!(!sound(bad), "{bad}");
        }
    }

    #[test]
    fn only_the_apis_own_paths_are_judged() {
        let c = Client::with_base("", "https://api.github.com/");
        assert!(c.checked("https://api.github.com/repos/o/r/pulls/1").is_ok());
        assert!(c.checked("https://api.github.com/repos/../../tags").is_err());
        // A log's storage and a look-alike host are not the API.
        assert!(c.checked("https://blob.example/x/../y").is_ok());
        assert!(c.checked("https://api.github.com.example/repos/../x").is_ok());
    }
}
