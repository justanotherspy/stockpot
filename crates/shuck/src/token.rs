//! Finds the GitHub token to work with, in order of how deliberately it was
//! chosen: `--token`, the environment, then the login of the `gh` CLI.

use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use color_eyre::eyre::{Result, eyre};

/// How long the `gh` CLI may take to answer.
const GH_LIMIT: Duration = Duration::from_secs(2);

/// Asks the `gh` CLI for its github.com token. The host is named so that a
/// login on another GitHub never leaves its token here.
fn gh_auth_token() -> Option<String> {
    let mut child = Command::new("gh")
        .args(["auth", "token", "--hostname", "github.com"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if start.elapsed() > GH_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().ok()?;
    out.status.success().then_some(())?;
    token_from(&out.stdout)
}

/// The token in `gh`'s output; anything that is not one word is not a token.
fn token_from(out: &[u8]) -> Option<String> {
    let token = std::str::from_utf8(out).ok()?.trim();
    (!token.is_empty() && !token.contains(char::is_whitespace)).then(|| token.to_owned())
}

/// The token to use, `flag` first.
///
/// # Errors
/// When there is none to be found.
pub fn resolve(flag: &str) -> Result<String> {
    if !flag.is_empty() {
        return Ok(flag.to_owned());
    }
    ["GITHUB_TOKEN", "GH_TOKEN"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .or_else(gh_auth_token)
        .ok_or_else(|| {
            eyre!(
                "no GitHub token found: set GITHUB_TOKEN (or GH_TOKEN), run `gh auth login`, or pass --token"
            )
        })
}

/// [`resolve`] where a token is optional: an empty one when there is none.
#[must_use]
pub fn discover(flag: &str) -> String {
    resolve(flag).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::token_from;

    #[test]
    fn only_one_word_is_a_token() {
        assert_eq!(token_from(b"gho_abc\n").as_deref(), Some("gho_abc"));
        assert_eq!(token_from(b"you are not logged in\n"), None);
        assert_eq!(token_from(b"\n"), None);
    }
}
