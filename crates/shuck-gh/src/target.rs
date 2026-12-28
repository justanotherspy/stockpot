//! Works out which pull request or Actions run to inspect, from the command
//! line and, when needed, the local git checkout.

use std::{fs, path::Path};

use color_eyre::eyre::{Result, bail, eyre};
use shuck_core::names;

use crate::checkout;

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

/// An owner and a repository, when both are names GitHub could have given.
/// They become the path of every request and of the cache, so nothing else is
/// ever a target: not `..`, and nothing with a `/`, a `?` or a `#` in it.
fn named(owner: &str, repo: &str) -> Option<(String, String)> {
    names::is_repo(owner, repo).then(|| (owner.to_owned(), repo.to_owned()))
}

fn parse_repo_url(s: &str) -> Option<(String, String)> {
    match url_parts(s).as_slice() {
        [host, owner, repo, ..] if !host.is_empty() => {
            named(owner, repo.strip_suffix(".git").unwrap_or(repo))
        }
        _ => None,
    }
}

fn split_slug(slug: &str) -> Result<(String, String)> {
    slug.split_once('/').and_then(|(o, r)| named(o, r)).ok_or_else(|| {
        eyre!(
            "invalid repo {slug:?} (expected owner/repo, each of letters, digits, '.', '_' and '-')"
        )
    })
}

/// Reads `.../<owner>/<repo>/pull/<number>`.
fn parse_pr_url(s: &str) -> Option<(String, String, u64)> {
    let parts = url_parts(s);
    let (owner, repo, n) = parts.windows(4).find_map(|w| match w {
        [o, r, "pull" | "pulls", n] => Some((*o, *r, *n)),
        _ => None,
    })?;
    let n = positive(n)?;
    named(owner, repo).map(|(o, r)| (o, r, n))
}

/// Parses a GitHub Actions run, job or attempt URL.
#[must_use]
pub fn parse_actions_url(s: &str) -> Option<ActionsRef> {
    let parts = url_parts(s);
    let at = parts.windows(5).position(|w| matches!(w, [_, _, "actions", "runs", _]))?;
    let seg = |i: usize| parts.get(at.saturating_add(i)).copied();
    let (owner, repo) = named(seg(0)?, seg(1)?)?;
    let mut out = ActionsRef { owner, repo, run_id: positive(seg(4)?)?, ..ActionsRef::default() };
    if let (Some(kind), Some(id)) = (seg(5), seg(6)) {
        match kind {
            "job" | "jobs" => out.job_id = positive(id)?,
            "attempts" | "attempt" => out.attempt = positive(id)?,
            _ => {}
        }
    }
    Some(out)
}

/// Whether a check run is one of GitHub Actions' own jobs, which the jobs
/// listing already covers.
///
/// The app's name is not enough: a workflow can post check runs of its own (a
/// test reporter does), and those are no job and are listed nowhere else. A
/// job's check run carries the job's id and points at the job's page.
#[must_use]
pub fn is_actions_job(app: &str, details_url: &str, check_run_id: u64) -> bool {
    app == "github-actions"
        && check_run_id != 0
        && parse_actions_url(details_url).is_some_and(|at| at.job_id == check_run_id)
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
/// When the URL does not end in `owner/repo`, or either is not a name GitHub
/// could have given: the URL is whatever a checkout's `.git/config` says.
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
        [.., owner, repo] if !owner.is_empty() && !repo.is_empty() => named(owner, repo)
            .ok_or_else(|| {
                eyre!("cannot parse owner/repo from remote {raw:?}: not a name GitHub gives")
            }),
        _ => bail!("cannot parse owner/repo from remote {raw:?}"),
    }
}

/// Owner, repository and current branch of the checkout holding `dir`, read
/// by [`crate::checkout`]. A detached HEAD answers `HEAD`, as go-git does, and
/// a branch with no commit yet is still the branch.
///
/// # Errors
/// When `dir` is not in a git checkout, the checkout belongs to another user,
/// its git files are not what git writes, or there is no `origin` remote on a
/// recognisable URL.
pub fn local_repo(dir: &Path) -> Result<(String, String, String)> {
    // git starts from the physical directory, not from the name it was given.
    let start = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let dirs = checkout::find(&start)?;
    let head = dirs.head()?;
    let (owner, repo) = dirs.origin()?;
    let branch = if head.branch.is_empty() { "HEAD".to_owned() } else { head.branch };
    Ok((owner, repo, branch))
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
    fn only_a_jobs_own_check_run_is_an_actions_job() {
        let job = "https://github.com/o/r/actions/runs/9/job/5";
        assert!(is_actions_job("github-actions", job, 5));
        // Posted by a workflow through the API: no job, whatever it points at.
        assert!(!is_actions_job("github-actions", "https://github.com/o/r/runs/6", 6));
        assert!(!is_actions_job("github-actions", job, 6));
        assert!(!is_actions_job("github-actions", "https://github.com/o/r/actions/runs/9", 9));
        assert!(!is_actions_job("github-actions", "", 5));
        assert!(!is_actions_job("github-actions", job, 0));
        // Another app's check is never a job.
        assert!(!is_actions_job("codecov", job, 5));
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

    #[test]
    fn a_name_that_could_choose_another_path_is_no_target() {
        // Owner and repository go into the path of every request.
        for bad in [
            &["../..", "1"][..],
            &["o/..", "1"],
            &["./r", "1"],
            &["o/r/extra", "1"],
            &["o/r?state=all", "1"],
            &["o/r#frag", "1"],
            &["o /r", "1"],
            &["o/r%2Fx", "1"],
            &["https://github.com/../../pull/1"],
            &["https://github.com/o/%2e%2e/pull/1"],
            &["https://github.com/o/r r/pull/1"],
            &["https://github.com/../r/actions/runs/5"],
            &["https://github.com/o/../pull/1/checks?check_run_id=9"],
        ] {
            assert!(resolve(&words(bad)).is_err(), "{bad:?}");
        }
        for bad in ["../..", "o/..", "o/r?x", "o/r#x", "https://github.com/../..", "a/b c"] {
            assert!(resolve_repo(&words(&[bad])).is_err(), "{bad:?}");
        }
        for bad in [
            "https://github.com/../..",
            "https://github.com/o/..",
            "git@github.com:o/r?x=1",
            "git@github.com:o/r#x",
            "https://github.com/o/r r",
            "https://github.com/o/r%2Fx.git",
            "/home/me/my repo",
        ] {
            assert!(parse_remote(bad).is_err(), "{bad:?}");
        }
        // The names GitHub gives are all still names.
        let t = resolve(&words(&["my_org/my.repo-1", "3"])).unwrap();
        assert_eq!((t.owner.as_str(), t.repo.as_str()), ("my_org", "my.repo-1"));
        let (o, r) = parse_remote("git@github.com:my_org/.github.git").unwrap();
        assert_eq!((o.as_str(), r.as_str()), ("my_org", ".github"));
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
        // A branch nobody has committed to yet is still the branch: the
        // monitor reads it that way, and the two have to agree.
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/unborn\n").unwrap();
        assert_eq!(local_repo(root).unwrap().2, "unborn");
        fs::write(
            root.join(".git/config"),
            "[remote \"origin\"]\n\turl = \"git@github.com:o/r.git\"\n",
        )
        .unwrap();
        assert_eq!(local_repo(root).unwrap(), ("o".into(), "r".into(), "unborn".into()));
        fs::write(root.join(".git/config"), "[remote \"origin\"]\n\tfetch = x\n").unwrap();
        assert_eq!(format!("{:#}", local_repo(root).unwrap_err()), "'origin' remote has no URL");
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
