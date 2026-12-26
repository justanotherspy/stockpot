//! The modules whose logic is more than one command, against stub tools and
//! throwaway checkouts. No real tool is updated here.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::panic, reason = "a test helper may fail the test")]

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use common::write_script;
use tempfile::TempDir;

/// Says what is installed, and notes every install it is asked for.
const CARGO: &str = r#"#!/bin/sh
if [ "$2" = --list ]; then cat "$HOME/list"; exit; fi
echo "$PWD: $*" >> "$HOME/installs"
case "$*" in *broken*) exit 101 ;; esac
"#;

/// A home with a stub cargo that lists `list`.
fn home(list: &str) -> TempDir {
    let home = tempfile::tempdir().unwrap();
    write_script(&home.path().join("bin/cargo"), CARGO);
    fs::write(home.path().join("list"), list).unwrap();
    home
}

/// Runs a module and returns its exit code, its output and the installs.
fn run(home: &Path, module: &str) -> (Option<i32>, String, String) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("modules").join(module);
    let path = std::env::var("PATH").unwrap();
    let output = Command::new("bash")
        .arg(script)
        .env_clear()
        .env("PATH", format!("{}:{path}", home.join("bin").display()))
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    let installs = fs::read_to_string(home.join("installs")).unwrap_or_default();
    (output.status.code(), text.into_owned(), installs)
}

fn git(dir: &Path, args: &[&str]) {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null");
    for who in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{who}_NAME"), "t").env(format!("GIT_{who}_EMAIL"), "t@t");
    }
    assert!(command.output().unwrap().status.success(), "git {args:?}");
}

/// A home whose crate `pie` was built from a clone, after its last commit.
fn with_checkout() -> (TempDir, PathBuf, PathBuf) {
    let home = home("");
    let (origin, clone) = (home.path().join("origin"), home.path().join("pie"));
    fs::create_dir(&origin).unwrap();
    git(&origin, &["init", "-q", "-b", "main"]);
    git(&origin, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(home.path(), &["clone", "-q", "origin", "pie"]);
    fs::write(home.path().join("list"), format!("pie v1.0.0 ({}):\n    pie\n", clone.display()))
        .unwrap();
    write_script(&home.path().join(".cargo/bin/pie"), "");
    (home, origin, clone)
}

#[test]
fn crates_are_refreshed_from_where_they_came_from() {
    let home = home(
        "one v1.0.0:\n    one\n\
         two v0.1.0 (https://example.com/two#abc123):\n    two\n\
         three v0.1.0 (https://example.com/three?branch=next#abc123):\n    three\n\
         four v0.1.0 (https://example.com/four?tag=v1#abc123):\n    four\n",
    );
    let (code, text, installs) = run(home.path(), "cargobins.sh");
    assert_eq!(code, Some(0), "{text}");
    let asked: Vec<&str> =
        installs.lines().filter_map(|l| l.split_once(": ")).map(|l| l.1).collect();
    assert_eq!(
        asked,
        [
            "install --locked --quiet one",
            "install --locked --quiet --git https://example.com/two two",
            "install --locked --quiet --git https://example.com/three --branch next three",
        ]
    );
    assert!(text.contains("skipping four (pinned: tag=v1)"), "{text}");
    assert!(text.contains("  two v0.1.0 (https://example.com/two#abc123)"), "{text}");
}

#[test]
fn one_failed_crate_does_not_stop_the_rest() {
    let home = home("broken v1.0.0 (https://example.com/b#a):\n    b\nfine v1.0.0:\n    fine\n");
    let (code, text, installs) = run(home.path(), "cargobins.sh");
    assert_eq!(code, Some(1));
    assert!(text.contains("FAILED: broken"), "{text}");
    assert!(installs.contains("--quiet fine"), "{installs}");
}

#[test]
fn a_checkout_is_pulled_and_built_only_when_it_moved() {
    let (home, origin, clone) = with_checkout();
    let (code, text, installs) = run(home.path(), "cargobins.sh");
    assert_eq!((code, installs.as_str()), (Some(0), ""), "{text}");
    assert!(text.contains("pie already up to date"), "{text}");

    git(&origin, &["commit", "-q", "--allow-empty", "-m", "two"]);
    let (code, text, installs) = run(home.path(), "cargobins.sh");
    assert_eq!(code, Some(0), "{text}");
    let clone = clone.canonicalize().unwrap();
    assert_eq!(installs, format!("{}: install --locked --quiet --path .\n", clone.display()));
}

#[test]
fn work_in_progress_is_not_installed() {
    let (home, origin, clone) = with_checkout();
    git(&origin, &["commit", "-q", "--allow-empty", "-m", "two"]);
    fs::write(clone.join("draft"), "").unwrap();
    let (code, text, installs) = run(home.path(), "cargobins.sh");
    assert_eq!((code, installs.as_str()), (Some(0), ""));
    assert!(text.contains("has uncommitted changes"), "{text}");

    fs::remove_file(clone.join("draft")).unwrap();
    git(&clone, &["switch", "-q", "-c", "idea"]);
    let (code, text, installs) = run(home.path(), "cargobins.sh");
    assert_eq!((code, installs.as_str()), (Some(0), ""));
    assert!(text.contains("is on idea"), "{text}");
}

#[test]
fn flatpak_offers_nothing_where_nobody_can_answer() {
    let home = home("");
    write_script(&home.path().join("bin/flatpak"), "#!/bin/sh\necho \"ran $*\"\n");
    let (code, text, _) = run(home.path(), "flatpak.sh");
    assert_eq!(code, Some(0));
    assert_eq!(text, "+ flatpak update\nran update\n");
}
