//! Brings the checkout named by `DEVUP_DIR` up to date before a run.
//!
//! Only when it is safe: on main with a clean tree. Anything else (a feature
//! branch, a dirty tree, no network, a diverged main) is a one-line warning
//! and the local version runs. Never stashes, resets or switches branches.
//!
//! Only the manifest and its scripts come from the checkout, so there is no
//! new program to re-execute: the manifest is simply read after the pull.

use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// How long a fetch may take.
const FETCH_LIMIT: Duration = Duration::from_secs(15);

/// Fast-forwards `dir` from origin/main, or says on stderr why not. Returns
/// the line to print when that changed anything.
pub fn pull(dir: &Path) -> Option<String> {
    match try_pull(dir) {
        Ok(None) => None,
        Ok(Some((before, after))) => Some(format!("devup: self-updated {before} -> {after}\n")),
        Err(why) => {
            eprintln!("devup: self-update skipped ({why})");
            None
        }
    }
}

/// The pull itself: the short commits before and after when they differ, or
/// the reason it was not done.
fn try_pull(dir: &Path) -> Result<Option<(String, String)>, String> {
    let branch = read(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).ok_or("not a git checkout")?;
    if branch != "main" {
        return Err(format!("on branch {branch}"));
    }
    if read(dir, &["status", "--porcelain"]).is_none_or(|changes| !changes.is_empty()) {
        return Err("working tree not clean".into());
    }
    let head = || read(dir, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    let before = head();
    if !fetch(dir) {
        return Err("fetch failed \u{2014} offline?".into());
    }
    if read(dir, &["merge", "--ff-only", "--quiet", "origin/main"]).is_none() {
        return Err("main diverged from origin".into());
    }
    let after = head();
    Ok((before != after).then_some((before, after)))
}

/// `git -C dir args`, quiet and unable to ask for anything.
fn git(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// What git printed, when it succeeded.
fn read(dir: &Path, args: &[&str]) -> Option<String> {
    let output = git(dir, args).output().ok().filter(|output| output.status.success())?;
    Some(String::from_utf8_lossy(&output.stdout).trim_end().to_owned())
}

/// Fetches origin/main within [`FETCH_LIMIT`].
fn fetch(dir: &Path) -> bool {
    let spawned = git(dir, &["fetch", "--quiet", "origin", "main"]).stdout(Stdio::null()).spawn();
    let Ok(mut child) = spawned else { return false };
    let deadline = Instant::now() + FETCH_LIMIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
            _ => {
                // Already gone is as good as killed.
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}
