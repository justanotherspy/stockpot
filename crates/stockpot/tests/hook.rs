//! `stockpot hook <event>` as Claude Code runs it: whatever goes wrong
//! inside, the session sees a hook that left with 0 and said nothing. Every
//! run has a home of its own, so nothing of this machine's is read.
#![allow(clippy::unwrap_used, reason = "a test may fail")]

use std::{
    path::Path,
    process::{Command, Output, Stdio},
};

/// One `stockpot hook <event>` in the home `home`, with no payload and with
/// `extra` in its environment. The environment is otherwise empty.
fn hook(home: &Path, event: &str, extra: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_stockpot"));
    cmd.args(["hook", event])
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("CLAUDE_CONFIG_DIR", home.join("claude"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("STOCKPOT_CACHE_DIR", home.join("stockpot-cache"))
        .env("GARLIC_DIR", home.join("garlic"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in extra {
        cmd.env(key, value);
    }
    cmd.output().unwrap()
}

/// A hook that leaves with anything but 0 is one Claude Code reports to the
/// session, and the release build aborts on a panic. So a panic leaves with
/// 0, puts its reason on stderr and prints nothing for the session.
#[test]
fn a_panic_leaves_with_0_and_tells_the_session_nothing() {
    // The switch that makes the hook panic is in debug builds only.
    if !cfg!(debug_assertions) {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    for event in ["prompt", "stop", "post-tool-use", "session-start"] {
        let out = hook(home.path(), event, &[("STOCKPOT_TEST_PANIC", "1")]);
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{event}: {said}");
        assert!(out.stdout.is_empty(), "{event} printed for the session");
        assert!(said.contains("STOCKPOT_TEST_PANIC"), "{event}: the reason is missing: {said}");
    }
}

/// The switch is off unless it is set to 1, so the guard's test proves the
/// guard and not a hook that always leaves early.
#[test]
fn the_panic_switch_is_off_unless_it_is_set() {
    let home = tempfile::tempdir().unwrap();
    for extra in [&[][..], &[("STOCKPOT_TEST_PANIC", "0")][..]] {
        let out = hook(home.path(), "stop", extra);
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{said}");
        assert!(!said.contains("STOCKPOT_TEST_PANIC"), "{said}");
    }
}
