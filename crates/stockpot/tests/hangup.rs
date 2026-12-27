//! What `stockpot ui` does when its terminal goes away.
#![cfg(unix)]
#![allow(clippy::unwrap_used, reason = "a test may fail")]

use std::{
    io::Read as _,
    time::{Duration, Instant},
};

#[test]
fn a_closed_terminal_ends_the_screen() {
    let home = tempfile::tempdir().unwrap();
    let (mut pty, pts) = pty_process::blocking::open().unwrap();
    pty.resize(pty_process::Size::new(30, 100)).unwrap();
    let mut screen = pty_process::blocking::Command::new(env!("CARGO_BIN_EXE_stockpot"))
        .args(["ui", "--offline"])
        .env("HOME", home.path())
        .env("XDG_STATE_HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path())
        .env("TERM", "xterm-256color")
        .current_dir(home.path())
        .spawn(pts)
        .unwrap();
    // It has drawn, so it is past setting up and waits for keys.
    let mut seen = Vec::new();
    let mut some = [0; 4096];
    while !String::from_utf8_lossy(&seen).contains("stockpot") {
        let n = pty.read(&mut some).unwrap();
        seen.extend(some.iter().take(n));
    }
    // Drawing notices the end by itself; waiting for a key is what did not.
    std::thread::sleep(Duration::from_millis(700));
    assert!(screen.try_wait().unwrap().is_none(), "{}", String::from_utf8_lossy(&seen));
    drop(pty);

    let patience = Instant::now();
    while patience.elapsed() < Duration::from_secs(15) {
        if screen.try_wait().unwrap().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    screen.kill().unwrap();
    screen.wait().unwrap();
    panic!("the screen outlived its terminal");
}
