//! Works out which pull request or Actions run to inspect, from the command
//! line and, when needed, the local git checkout.

use std::{
    fs,
    path::{Path, PathBuf},
};

use color_eyre::eyre::{Result, WrapErr as _, bail, eyre};

/// What to inspect. For a pull request, `number` is set (or 0 when it must be
/// found from `branch`); for a run or job URL, `run_id` is set.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Target {
    /// Repository owner.
    pub owner: String,
    /// Repository name.
    pub repo: String,
    /// Pull request number; 0 when unknown.
    pub number: u64,
    /// The local branch, when nothing else names the pull request.
    pub branch: String,
    /// Actions run id; 0 for a pull request target.
    pub run_id: u64,
    /// One job of the run; 0 means the whole run.
    pub job_id: u64,
    /// A specific run attempt; 0 means the latest.
    pub attempt: u64,
    /// The check run of a "Checks" tab URL; 0 when absent.
    pub check_run_id: u64,
}

/// A parsed GitHub Actions run or job URL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActionsRef {
    /// Repository owner.
    pub owner: String,
    /// Repository name.
    pub repo: String,
    /// Run id.
    pub run_id: u64,
    /// Job id, or 0.
    pub job_id: u64,
    /// Attempt, or 0.
    pub attempt: u64,
}

/// Resolves the positional arguments against the current directory.
///
/// # Errors
/// When the arguments name no target, or the checkout cannot be read.
pub fn resolve(args: &[String]) -> Result<Target> {
    resolve_in(Path::new("."), args)
}

/// [`resolve`], reading the checkout that holds `dir`.
///
/// # Errors
/// When the arguments name no target, or the checkout cannot be read.
pub fn resolve_in(dir: &Path, args: &[String]) -> Result<Target> {
    match args {
        [slug, pr] => {
            let (owner, repo) = split_slug(slug)?;
            let number = atoi(pr).ok_or_else(|| eyre!("invalid PR number {pr:?}"))?;
            Ok(Target { owner, repo, number, ..Target::default() })
        }
        [one] => {
            if let Some((owner, repo, number, check_run_id)) = parse_checks_url(one) {
                return Ok(Target { owner, repo, number, check_run_id, ..Target::default() });
            }
            if let Some((owner, repo, number)) = parse_pr_url(one) {
                return Ok(Target { owner, repo, number, ..Target::default() });
            }
            if let Some(r) = parse_actions_url(one) {
                return Ok(Target {
                    owner: r.owner,
                    repo: r.repo,
                    run_id: r.run_id,
                    job_id: r.job_id,
                    attempt: r.attempt,
                    ..Target::default()
                });
            }
            let number = atoi(one).ok_or_else(|| {
                eyre!(
                    "invalid PR number {one:?} (expected: shuck <owner>/<repo> <pr> | shuck <pr-url> | shuck <run-url> | shuck <job-url> | shuck <pr> | shuck)"
                )
            })?;
            let (owner, repo, _) = local_repo(dir)?;
            Ok(Target { owner, repo, number, ..Target::default() })
        }
        [] => {
            let (owner, repo, branch) = local_repo(dir)?;
            Ok(Target { owner, repo, branch, ..Target::default() })
        }
        _ => bail!("too many arguments (expected: shuck <owner>/<repo> <pr> | shuck <pr> | shuck)"),
    }
}

/// Resolves just an owner and repository, for repo-wide commands.
///
/// # Errors
/// When the argument is not a repository, or the checkout cannot be read.
pub fn resolve_repo(args: &[String]) -> Result<(String, String)> {
    resolve_repo_in(Path::new("."), args)
}

/// [`resolve_repo`], reading the checkout that holds `dir`.
///
/// # Errors
/// When the argument is not a repository, or the checkout cannot be read.
pub fn resolve_repo_in(dir: &Path, args: &[String]) -> Result<(String, String)> {
    match args {
        [] => local_repo(dir).map(|(o, r, _)| (o, r)),
        [one] => {
            if let Some((o, r, _, _)) = parse_checks_url(one) {
                return Ok((o, r));
            }
            if let Some((o, r, _)) = parse_pr_url(one) {
                return Ok((o, r));
            }
            if let Some(a) = parse_actions_url(one) {
                return Ok((a.owner, a.repo));
            }
            if let Some(found) = parse_repo_url(one) {
                return Ok(found);
            }
            if !one.contains("://")
                && let Ok(found) = split_slug(one)
            {
                return Ok(found);
            }
            bail!("invalid repository {one:?} (expected owner/repo or a github.com URL)")
        }
        _ => bail!("too many arguments (expected: shuck security [owner/repo | url])"),
    }
}

/// A positive or zero decimal number, as Go's `Atoi` reads one.
fn atoi(s: &str) -> Option<u64> {
    s.parse::<i64>().ok().and_then(|n| u64::try_from(n).ok())
}

fn positive(s: &str) -> Option<u64> {
    atoi(s).filter(|n| *n > 0)
}

/// Drops the scheme and any query or fragment, and splits the path.
fn url_parts(s: &str) -> Vec<&str> {
    let s = s.trim();
    let s = s.split_once("://").map_or(s, |(_, rest)| rest);
    let s = s.split(['?', '#']).next().unwrap_or("");
    s.trim_matches('/').split('/').collect()
}

fn parse_repo_url(s: &str) -> Option<(String, String)> {
    match url_parts(s).as_slice() {
        [host, owner, repo, ..] if !host.is_empty() && !owner.is_empty() && !repo.is_empty() => {
            Some(((*owner).to_owned(), repo.strip_suffix(".git").unwrap_or(repo).to_owned()))
        }
        _ => None,
    }
}

fn split_slug(slug: &str) -> Result<(String, String)> {
    match slug.split_once('/') {
        Some((o, r)) if !o.is_empty() && !r.is_empty() => Ok((o.to_owned(), r.to_owned())),
        _ => bail!("invalid repo {slug:?} (expected owner/repo)"),
    }
}

/// Reads `.../<owner>/<repo>/pull/<number>`.
fn parse_pr_url(s: &str) -> Option<(String, String, u64)> {
    let parts = url_parts(s);
    let (owner, repo, n) = parts.windows(4).find_map(|w| match w {
        [o, r, "pull" | "pulls", n] => Some((*o, *r, *n)),
        _ => None,
    })?;
    let n = positive(n)?;
    (!owner.is_empty() && !repo.is_empty()).then(|| (owner.to_owned(), repo.to_owned(), n))
}

/// Parses a GitHub Actions run, job or attempt URL.
#[must_use]
pub fn parse_actions_url(s: &str) -> Option<ActionsRef> {
    let parts = url_parts(s);
    let at = parts.windows(5).position(|w| matches!(w, [_, _, "actions", "runs", _]))?;
    let seg = |i: usize| parts.get(at + i).copied();
    let (owner, repo) = (seg(0)?, seg(1)?);
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    let mut out = ActionsRef {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        run_id: positive(seg(4)?)?,
        ..ActionsRef::default()
    };
    if let (Some(kind), Some(id)) = (seg(5), seg(6)) {
        match kind {
            "job" | "jobs" => out.job_id = positive(id)?,
            "attempts" | "attempt" => out.attempt = positive(id)?,
            _ => {}
        }
    }
    Some(out)
}

/// Reads a "Checks" tab URL: a pull request path plus a `check_run_id`.
fn parse_checks_url(s: &str) -> Option<(String, String, u64, u64)> {
    let s = s.trim();
    let s = s.split_once("://").map_or(s, |(_, rest)| rest);
    let (path, query) = s.split_once(['?', '#'])?;
    let id = query.split('&').find_map(|kv| {
        let (key, val) = kv.split_once('=').unwrap_or((kv, ""));
        (key == "check_run_id").then_some(val)
    })?;
    let id = positive(id)?;
    let (o, r, n) = parse_pr_url(path)?;
    Some((o, r, n, id))
}

/// Extracts owner and repository from a remote URL in scp-like, HTTPS or
/// `ssh://` form.
///
/// # Errors
/// When the URL does not end in `owner/repo`, or a name holds a control
/// character.
pub fn parse_remote(raw: &str) -> Result<(String, String)> {
    let s = raw.trim();
    let mut s = s.strip_suffix(".git").unwrap_or(s);
    if let Some((_, rest)) = s.split_once("://") {
        if let Some((_, after)) = rest.split_once('/') {
            s = after;
        }
    } else if s.contains('@')
        && let Some((_, after)) = s.split_once(':')
    {
        s = after;
    }
    let parts: Vec<&str> = s.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        [.., owner, repo] if !owner.is_empty() && !repo.is_empty() => {
            if owner.chars().chain(repo.chars()).any(char::is_control) {
                bail!("cannot parse owner/repo from remote {raw:?}: control character in name");
            }
            Ok(((*owner).to_owned(), (*repo).to_owned()))
        }
        _ => bail!("cannot parse owner/repo from remote {raw:?}"),
    }
}

/// The git directory and the shared directory (they differ in a linked
/// worktree) of the checkout holding `dir`.
fn git_dirs(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let start = fs::canonicalize(dir).ok()?;
    let dot = start.ancestors().map(|a| a.join(".git")).find(|p| p.exists())?;
    let git = if dot.is_dir() {
        dot
    } else {
        let text = fs::read_to_string(&dot).ok()?;
        let to = text.trim().strip_prefix("gitdir:")?.trim();
        dot.parent()?.join(to)
    };
    let common = fs::read_to_string(git.join("commondir"))
        .map_or_else(|_| git.clone(), |c| git.join(c.trim()));
    Some((git, common))
}

/// Whether `name` (a full ref) exists loose or packed.
fn ref_exists(git: &Path, common: &Path, name: &str) -> bool {
    if name.split('/').any(|seg| seg == ".." || seg.is_empty()) {
        return false;
    }
    git.join(name).is_file()
        || common.join(name).is_file()
        || fs::read_to_string(common.join("packed-refs"))
            .is_ok_and(|t| t.lines().any(|l| l.split_once(' ').is_some_and(|(_, n)| n == name)))
        || common.join("reftable").is_dir()
}

/// Owner, repository and current branch of the checkout holding `dir`. A
/// detached HEAD answers `HEAD`, as go-git does.
///
/// # Errors
/// When `dir` is not in a git checkout, HEAD is unborn, or there is no
/// `origin` remote on a recognisable URL.
pub fn local_repo(dir: &Path) -> Result<(String, String, String)> {
    let (git, common) = git_dirs(dir)
        .ok_or_else(|| eyre!("not inside a git repository: repository does not exist"))?;
    let head = fs::read_to_string(git.join("HEAD")).wrap_err("read HEAD")?;
    let branch = match head.trim().strip_prefix("ref:") {
        Some(name) => {
            let name = name.trim();
            if !ref_exists(&git, &common, name) {
                bail!("read HEAD: reference not found");
            }
            name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
        }
        None => "HEAD".to_owned(),
    };
    let config = fs::read_to_string(common.join("config")).unwrap_or_default();
    let url = origin_url(&config).ok_or_else(|| eyre!("read 'origin' remote: remote not found"))?;
    if url.is_empty() {
        bail!("'origin' remote has no URL");
    }
    let (owner, repo) = parse_remote(&url)?;
    Ok((owner, repo, branch))
}

/// The first `url` of `[remote "origin"]`; empty when the section has none.
fn origin_url(config: &str) -> Option<String> {
    let mut inside = false;
    let mut seen = false;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            let name: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            inside = name.starts_with("[remote\"origin\"]");
            seen |= inside;
            continue;
        }
        if inside
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            return Some(value.trim().trim_matches('"').to_owned());
        }
    }
    seen.then(String::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn remotes_of_every_form_name_the_repository() {
        for url in [
            "git@github.com:justanotherspy/shuck.git",
            "git@github.com:justanotherspy/shuck",
            "https://github.com/justanotherspy/shuck.git",
            "https://github.com/justanotherspy/shuck",
            "ssh://git@github.com/justanotherspy/shuck.git",
            "ssh://git@github.com:22/justanotherspy/shuck.git",
            "https://github.com/justanotherspy/shuck/",
        ] {
            let (o, r) = parse_remote(url).unwrap();
            assert_eq!((o.as_str(), r.as_str()), ("justanotherspy", "shuck"), "{url}");
        }
        for bad in ["not-a-remote", "\0/0", "https://github.com/own\ner/repo"] {
            assert!(parse_remote(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_repository_can_be_named_by_any_of_its_urls() {
        for arg in [
            "justanotherspy/shuck",
            "https://github.com/justanotherspy/shuck",
            "https://github.com/justanotherspy/shuck.git",
            "github.com/justanotherspy/shuck",
            "https://github.com/justanotherspy/shuck/pull/42",
            "https://github.com/justanotherspy/shuck/actions/runs/123",
            "https://github.com/justanotherspy/shuck/tree/main",
        ] {
            let (o, r) = resolve_repo(&words(&[arg])).unwrap();
            assert_eq!((o.as_str(), r.as_str()), ("justanotherspy", "shuck"), "{arg}");
        }
        assert!(resolve_repo(&words(&["not-a-repo"])).is_err());
        assert!(resolve_repo(&words(&["a", "b"])).is_err());
    }

    #[test]
    fn pull_request_urls() {
        for (url, want) in [
            ("https://github.com/o/r/pull/12", Some(12)),
            ("github.com/o/r/pull/12/files", Some(12)),
            ("https://github.com/o/r/pull/12?w=1#discussion", Some(12)),
            ("https://github.example.com/o/r/pull/7", Some(7)),
            ("https://github.com/o/r/issues/12", None),
            ("https://github.com/o/r/pull/notanumber", None),
            ("https://github.com/o/r/pull/0", None),
            ("42", None),
        ] {
            assert_eq!(parse_pr_url(url), want.map(|n| ("o".into(), "r".into(), n)), "{url}");
        }
    }

    #[test]
    fn actions_urls() {
        for (url, want) in [
            ("https://github.com/o/r/actions/runs/123", Some((123, 0, 0))),
            ("github.com/o/r/actions/runs/123/job/456?pr=42", Some((123, 456, 0))),
            ("https://github.com/o/r/actions/runs/123/jobs/456", Some((123, 456, 0))),
            ("https://github.com/o/r/actions/runs/123/attempts/2", Some((123, 0, 2))),
            ("https://github.com/o/r/actions/runs/123/attempt/2", Some((123, 0, 2))),
            ("https://github.com/o/r/pull/12", None),
            ("https://github.com/o/r/actions/runs/notanumber", None),
            ("https://github.com/o/r/actions/runs/0", None),
            ("https://github.com/o/r/actions/runs/123/job/0", None),
            ("https://github.com/o/r/actions/runs/123/attempts/0", None),
            ("https://github.com/o/r/actions", None),
            ("42", None),
        ] {
            let got = parse_actions_url(url).map(|a| (a.run_id, a.job_id, a.attempt));
            assert_eq!(got, want, "{url}");
        }
    }

    #[test]
    fn arguments_resolve_to_targets() {
        let t = resolve(&words(&["o/r", "42"])).unwrap();
        assert_eq!((t.owner.as_str(), t.repo.as_str(), t.number), ("o", "r", 42));
        let t = resolve(&words(&["https://github.com/o/r/pull/42/checks?a=b&check_run_id=99"]))
            .unwrap();
        assert_eq!((t.number, t.check_run_id), (42, 99));
        let t = resolve(&words(&["https://github.com/o/r/pull/42/checks?check_run_id=x"])).unwrap();
        assert_eq!((t.number, t.check_run_id), (42, 0));
        for bad in [&["o/r", "x"][..], &["noslash"], &["a", "b", "c"]] {
            assert!(resolve(&words(bad)).is_err(), "{bad:?}");
        }
    }

    /// A checkout made of the files git would write.
    fn checkout(root: &Path) {
        fs::create_dir_all(root.join(".git/refs/heads/feat")).unwrap();
        fs::create_dir_all(root.join("sub/dir")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        fs::write(root.join(".git/refs/heads/feat/x"), "a".repeat(40)).unwrap();
        fs::write(
            root.join(".git/config"),
            "[core]\n\tbare = false\n[remote \"fork\"]\n\turl = https://github.com/me/r\n[remote \"origin\"]\n\turl = git@github.com:o/r.git\n",
        )
        .unwrap();
    }

    #[test]
    fn the_checkout_names_repository_and_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert!(local_repo(root).is_err());
        checkout(root);
        let want = ("o".to_owned(), "r".to_owned(), "feat/x".to_owned());
        assert_eq!(local_repo(&root.join("sub/dir")).unwrap(), want);
        assert_eq!(resolve_in(root, &[]).unwrap().branch, "feat/x");
        assert_eq!(resolve_in(root, &words(&["7"])).unwrap().number, 7);

        fs::write(root.join(".git/HEAD"), "b".repeat(40)).unwrap();
        assert_eq!(local_repo(root).unwrap().2, "HEAD");
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/unborn\n").unwrap();
        assert_eq!(
            format!("{:#}", local_repo(root).unwrap_err()),
            "read HEAD: reference not found"
        );
        fs::write(
            root.join(".git/packed-refs"),
            format!("# pack\n{} refs/heads/unborn\n", "c".repeat(40)),
        )
        .unwrap();
        assert_eq!(local_repo(root).unwrap().2, "unborn");
        fs::write(root.join(".git/config"), "[core]\n").unwrap();
        assert!(format!("{:#}", local_repo(root).unwrap_err()).contains("remote not found"));
    }

    #[test]
    fn a_linked_worktree_has_its_own_branch_and_the_shared_remote() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        checkout(&main);
        let git = main.join(".git/worktrees/wt");
        fs::create_dir_all(&git).unwrap();
        fs::write(git.join("HEAD"), "ref: refs/heads/wt\n").unwrap();
        fs::write(git.join("commondir"), "../..\n").unwrap();
        fs::write(main.join(".git/refs/heads/wt"), "d".repeat(40)).unwrap();
        let tree = tmp.path().join("tree");
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
        assert_eq!(local_repo(&tree).unwrap(), ("o".into(), "r".into(), "wt".into()));
    }
}
