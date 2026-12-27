//! Asks another program one question and waits a bounded time for the answer.
//! The daemon asks on its round thread, so a program that never answers would
//! stop every poll on the machine.

use std::{
    io::Read as _,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

/// What `command` printed, when it ended well within `limit` and printed no
/// more than `most` bytes. Anything else is `None`, and a command still
/// running at its limit is killed. Its stdin is empty and its stderr is
/// dropped.
pub(crate) fn answer(command: &mut Command, limit: Duration, most: u64) -> Option<String> {
    let start = Instant::now();
    let mut child =
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let printed = child.stdout.take().map(|stdout| {
        // Read on a thread of its own: an answer longer than a pipe holds is
        // otherwise never taken, and the command never ends. One byte past
        // `most` is read to tell a longer answer from one that just fits; the
        // pipe closes there, which ends a command that is still writing.
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let read = stdout.take(most.saturating_add(1)).read_to_end(&mut out);
            let _ = tx.send(read.ok().map(|_| out));
        });
        rx
    });
    let out = printed.and_then(|rx| rx.recv_timeout(limit).ok().flatten());
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if start.elapsed() < limit => std::thread::sleep(Duration::from_millis(5)),
            _ => break None,
        }
    };
    if ended.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let out = out.filter(|out| u64::try_from(out.len()).is_ok_and(|len| len <= most))?;
    ended?.success().then(|| String::from_utf8_lossy(&out).into_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn an_answer_is_what_the_command_printed_when_it_ended_well() {
        assert_eq!(answer(&mut sh("echo one; echo two"), LONG, 64).as_deref(), Some("one\ntwo\n"));
        assert_eq!(answer(&mut sh("true"), LONG, 64).as_deref(), Some(""));
        assert_eq!(answer(&mut sh("echo no; exit 3"), LONG, 64), None);
        assert_eq!(answer(&mut Command::new("/nonexistent/program"), LONG, 64), None);
    }

    #[test]
    fn a_command_that_never_answers_is_killed_at_its_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let pid = tmp.path().join("pid");
        // `exec` so that the process that waits is the one that gets killed.
        let script = format!("echo $$ > '{}'; exec sleep 600", pid.display());
        let start = Instant::now();
        assert_eq!(answer(&mut sh(&script), Duration::from_secs(1), 64), None);
        assert!(start.elapsed() < Duration::from_secs(120), "{:?}", start.elapsed());
        // On a machine too busy to have started the shell in time there is no
        // pid to ask about, and the limit above is all that was shown.
        if let Ok(pid) = std::fs::read_to_string(&pid) {
            let mut alive = Command::new("kill");
            alive.args(["-0", pid.trim()]).stderr(Stdio::null());
            assert!(!alive.status().unwrap().success(), "sleep {pid} is still there");
        }
    }

    #[test]
    fn a_command_that_closes_its_output_and_stays_is_killed_too() {
        let start = Instant::now();
        let quiet = "exec >/dev/null; exec sleep 600";
        assert_eq!(answer(&mut sh(quiet), Duration::from_millis(300), 64), None);
        assert!(start.elapsed() < Duration::from_secs(120), "{:?}", start.elapsed());
    }

    #[test]
    fn an_answer_longer_than_asked_for_is_no_answer() {
        assert_eq!(answer(&mut sh("printf 12345678"), LONG, 8).as_deref(), Some("12345678"));
        assert_eq!(answer(&mut sh("printf 123456789"), LONG, 8), None);
        // One that never stops writing ends when the pipe closes on it.
        let start = Instant::now();
        assert_eq!(answer(&mut sh("exec yes"), LONG, 1024), None);
        assert!(start.elapsed() < LONG, "{:?}", start.elapsed());
    }
}
