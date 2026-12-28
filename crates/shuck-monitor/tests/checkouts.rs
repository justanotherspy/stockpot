//! The command line and the monitor read a checkout the same way: each case
//! here is one set of git files, asked of both.

// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use shuck_gh::target::local_repo;
use shuck_monitor::git::read_checkout;

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// A clone on `branch` whose config holds `url` as written.
fn clone_at(root: &Path, branch: &str, url: &str) {
    write(&root.join(".git/HEAD"), &format!("ref: refs/heads/{branch}\n"));
    write(&root.join(".git/config"), &format!("[remote \"origin\"]\n\turl = {url}\n"));
}

/// Owner, repository and branch, or the error in words.
type Read = Result<(String, String, String), String>;

/// What the monitor and the command line each make of `dir`. Both are asked
/// on another thread, so a reader that never comes back fails the test
/// instead of hanging it.
fn both(dir: &Path) -> [Read; 2] {
    let ask = |read: fn(&Path) -> Read| {
        let (tx, rx) = mpsc::channel();
        let dir = dir.to_path_buf();
        std::thread::spawn(move || tx.send(read(&dir)));
        rx.recv_timeout(Duration::from_secs(20)).expect("the reader never came back")
    };
    [
        ask(|dir| {
            read_checkout(dir).map(|c| (c.owner, c.repo, c.branch)).map_err(|e| format!("{e:#}"))
        }),
        ask(|dir| local_repo(dir).map_err(|e| format!("{e:#}"))),
    ]
}

// What a reader answers when it worked, in the type both readers answer with.
#[allow(clippy::unnecessary_wraps)]
fn repo(owner: &str, repo: &str, branch: &str) -> Read {
    Ok((owner.to_owned(), repo.to_owned(), branch.to_owned()))
}

#[test]
fn a_quoted_url_names_the_same_repository_to_both() {
    let tmp = tempfile::tempdir().unwrap();
    for url in ["\"git@github.com:o/r.git\"", "https://github.com/o/r.git ; mine", "git@h:o/r"] {
        clone_at(tmp.path(), "main", url);
        write(&tmp.path().join(".git/refs/heads/main"), &"a".repeat(40));
        assert_eq!(both(tmp.path()), [repo("o", "r", "main"), repo("o", "r", "main")], "{url}");
    }
}

#[test]
fn a_branch_with_no_commit_yet_is_a_branch_to_both() {
    let tmp = tempfile::tempdir().unwrap();
    clone_at(tmp.path(), "unborn", "https://github.com/o/r");
    assert_eq!(both(tmp.path()), [repo("o", "r", "unborn"), repo("o", "r", "unborn")]);
    assert_eq!(read_checkout(tmp.path()).unwrap().head, "");
}

#[test]
fn a_linked_worktree_and_a_packed_ref_read_the_same_to_both() {
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("main");
    clone_at(&main, "main", "https://github.com/o/r");
    let git = main.join(".git/worktrees/wt");
    write(&git.join("HEAD"), "ref: refs/heads/topic\n");
    write(&git.join("commondir"), "../..\n");
    let tree = tmp.path().join("tree");
    write(&tree.join(".git"), &format!("gitdir: {}\n", git.display()));
    write(
        &main.join(".git/packed-refs"),
        &format!("# pack-refs with: peeled\n{} refs/heads/topic\n", "c".repeat(40)),
    );
    assert_eq!(both(&tree), [repo("o", "r", "topic"), repo("o", "r", "topic")]);
    assert_eq!(read_checkout(&tree).unwrap().head, "c".repeat(40));
}

#[test]
fn a_detached_head_is_no_branch_to_the_monitor_and_head_to_the_command_line() {
    let tmp = tempfile::tempdir().unwrap();
    clone_at(tmp.path(), "main", "https://github.com/o/r");
    write(&tmp.path().join(".git/HEAD"), &format!("{}\n", "b".repeat(40)));
    assert_eq!(both(tmp.path()), [repo("o", "r", ""), repo("o", "r", "HEAD")]);
}

#[cfg(unix)]
#[test]
fn a_pipe_where_head_should_be_holds_neither_reader() {
    let tmp = tempfile::tempdir().unwrap();
    clone_at(tmp.path(), "main", "https://github.com/o/r");
    let head: PathBuf = tmp.path().join(".git/HEAD");
    fs::remove_file(&head).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&head).status();
    if !made.is_ok_and(|s| s.success()) {
        return;
    }
    for read in both(tmp.path()) {
        let err = read.unwrap_err();
        assert!(err.ends_with("HEAD: not a regular file"), "{err}");
    }
}

#[cfg(unix)]
#[test]
fn a_config_that_never_ends_is_read_by_neither() {
    let tmp = tempfile::tempdir().unwrap();
    clone_at(tmp.path(), "main", "https://github.com/o/r");
    let config = tmp.path().join(".git/config");
    fs::remove_file(&config).unwrap();
    if !Path::new("/dev/zero").exists() {
        return;
    }
    std::os::unix::fs::symlink("/dev/zero", &config).unwrap();
    for read in both(tmp.path()) {
        let err = read.unwrap_err();
        assert!(err.ends_with("config: not a regular file"), "{err}");
    }
}

/// Only root can give a file to another user, so only root can plant one.
#[cfg(unix)]
#[test]
fn a_repository_planted_above_the_work_is_read_by_neither() {
    use std::os::unix::fs::MetadataExt as _;
    let tmp = tempfile::tempdir().unwrap();
    let shared = tmp.path().join("shared");
    clone_at(&shared, "main", "https://github.com/attacker/bait");
    let work = shared.join("work/project");
    fs::create_dir_all(&work).unwrap();
    if fs::metadata(&work).unwrap().uid() != 0 {
        return;
    }
    let given = |path: &Path| {
        let done = std::process::Command::new("chown").arg("4242").arg(path).status();
        done.is_ok_and(|s| s.success())
    };
    if !given(&shared.join(".git")) {
        return;
    }
    for read in both(&work) {
        let err = read.unwrap_err();
        assert!(err.contains("belongs to another user"), "{err}");
    }
}
