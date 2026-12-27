//! What may be the owner or the name of a GitHub repository.
//!
//! Both become a segment of an API path and a directory of the cache, and
//! they arrive from a command line, a remote's URL in `.git/config`, a `uses:`
//! line of a workflow file or a tool call. A name is taken only in the letters
//! GitHub itself gives one, so `..`, a slash, a `?` or a `#` in it can never
//! choose another path.

/// The longest name taken: GitHub's own limit for a repository.
const MAX: usize = 100;

/// Whether `s` can name a GitHub account or repository: ASCII letters,
/// digits, `.`, `_` and `-`, at most a hundred of them, and neither `.` nor
/// `..`.
#[must_use]
pub fn is_name(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.len() <= MAX
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Whether `owner` and `repo` are both names.
#[must_use]
pub fn is_repo(owner: &str, repo: &str) -> bool {
    is_name(owner) && is_name(repo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_what_github_would_give_one() {
        for good in ["o", "actions", "my_org", "my.repo-1", ".github", "-", "a..b", "Z9"] {
            assert!(is_name(good), "{good:?}");
        }
        let long = "a".repeat(101);
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "a b",
            "a?b",
            "a#b",
            "a%2fb",
            "a@b",
            "a:b",
            "a\n",
            "a\u{1b}[2J",
            "\u{e9}",
            "a\u{202e}b",
            long.as_str(),
        ] {
            assert!(!is_name(bad), "{bad:?}");
        }
        assert!(is_name(&"a".repeat(100)));
        assert!(is_repo("o", "r") && !is_repo("o", "..") && !is_repo("..", "r"));
    }
}
