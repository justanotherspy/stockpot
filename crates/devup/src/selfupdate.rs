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
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::{engine::complain, interrupt::Interrupt};

/// How long a fetch may take.
const FETCH_LIMIT: Duration = Duration::from_secs(15);

/// How long a fetch that is told to stop may take to clean up after itself.
const STOP_LIMIT: Duration = Duration::from_secs(1);

/// Fast-forwards `dir` from origin/main, or says on stderr why not. Returns
/// the line to print when that changed anything.
pub(crate) fn pull(dir: &Path, interrupt: &Interrupt) -> Option<String> {
    match try_pull(dir, interrupt) {
        Ok(None) => None,
        Ok(Some((before, after))) => {
            Some(format!("{}: self-updated {before} -> {after}\n", crate::me()))
        }
        Err(why) => {
            // Ctrl-C ends the run, which says so itself.
            if !interrupt.seen() {
                complain(&format!("{}: self-update skipped ({why})", crate::me()));
            }
            None
        }
    }
}

/// The pull itself: the short commits before and after when they differ, or
/// the reason it was not done.
fn try_pull(dir: &Path, interrupt: &Interrupt) -> Result<Option<(String, String)>, String> {
    let branch = read(dir, &["rev-parse", "--abbrev-ref", "HEAD"]).ok_or("not a git checkout")?;
    if branch != "main" {
        return Err(format!("on branch {branch}"));
    }
    if read(dir, &["status", "--porcelain"]).is_none_or(|changes| !changes.is_empty()) {
        return Err("working tree not clean".into());
    }
    let head = || read(dir, &["rev-parse", "--short", "HEAD"]).unwrap_or_default();
    let before = head();
    if !fetch(dir, interrupt) {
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

/// Fetches origin/main within [`FETCH_LIMIT`], or until Ctrl-C.
///
/// Like `timeout` in the original, it runs in a process group of its own. That
/// keeps an ssh that wants a passphrase from reading the terminal, and lets
/// all of it be stopped: an ssh that outlives git would go on reading, and
/// swallow what is typed at the next module's sudo prompt.
fn fetch(dir: &Path, interrupt: &Interrupt) -> bool {
    let mut command = git(dir, &["fetch", "--quiet", "origin", "main"]);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let Ok(mut child) = command.stdout(Stdio::null()).spawn() else { return false };
    if let Some(status) = wait(&mut child, FETCH_LIMIT, || interrupt.seen()) {
        return status.success();
    }
    // Git removes its lock files when it is asked to stop. A process that the
    // terminal has stopped only hears about it once it continues.
    signal(&child, "-TERM");
    signal(&child, "-CONT");
    let _ = wait(&mut child, STOP_LIMIT, || false);
    signal(&child, "-KILL");
    // Already gone is as good as killed.
    let _ = child.kill();
    let _ = child.wait();
    false
}

/// Waits for `child` for at most `limit`, or until `stop`.
fn wait(child: &mut Child, limit: Duration, stop: impl Fn() -> bool) -> Option<ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if start.elapsed() < limit && !stop() => {
                thread::sleep(Duration::from_millis(20));
            }
            _ => return None,
        }
    }
}

/// Sends `signal` to the process group that `child` leads.
fn signal(child: &Child, signal: &str) {
    let group = format!("-{}", child.id());
    // Without a `kill` program there is still `Child::kill` for git itself.
    let _ = Command::new("kill")
        .args([signal, "--", &group])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
