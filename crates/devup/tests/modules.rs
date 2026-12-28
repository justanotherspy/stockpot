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
    run_from(&Path::new(env!("CARGO_MANIFEST_DIR")).join("modules"), home, module)
}

/// A copy of the modules that take `/usr/local`, `/usr/bin` and `/opt` to be
/// folders of this home.
fn moved_modules(home: &Path) -> PathBuf {
    let dir = home.join("modules");
    fs::create_dir(&dir).unwrap();
    for file in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("modules")).unwrap() {
        let file = file.unwrap();
        let mut text = fs::read_to_string(file.path()).unwrap();
        for place in ["/usr/local/", "/usr/bin/", "/opt/"] {
            text = text.replace(&format!(" {place}"), &format!(" {}{place}", home.display()));
        }
        fs::write(dir.join(file.file_name()), text).unwrap();
    }
    dir
}

/// Runs a module that finds `tool` of this home where it keeps its own copy.
fn run_its_own(home: &Path, module: &str, tool: &str) -> (Option<i32>, String, String) {
    let dir = moved_modules(home);
    let text = fs::read_to_string(dir.join(module)).unwrap();
    let ours = text.lines().find_map(|line| line.trim().strip_prefix("ours ")).unwrap();
    let place = Path::new(ours.split(' ').nth(1).unwrap());
    fs::create_dir_all(place.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(home.join("bin").join(tool), place).unwrap();
    run_from(&dir, home, module)
}

/// As [`run`], with the modules in `dir`.
fn run_from(dir: &Path, home: &Path, module: &str) -> (Option<i32>, String, String) {
    let script = dir.join(module);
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

/// A tool from apt, from mise or from the home directory has its own way to
/// stay up to date: the module says where it is and asks nobody for anything.
#[test]
fn a_tool_somebody_else_keeps_is_left_alone() {
    let modules = [
        ("go.sh", "go"),
        ("nvim.sh", "nvim"),
        ("awscli.sh", "aws"),
        ("helm.sh", "helm"),
        ("kubectl.sh", "kubectl"),
        ("ollama.sh", "ollama"),
        ("shellcheck.sh", "shellcheck"),
        ("gocryptfs.sh", "gocryptfs"),
    ];
    for (module, tool) in modules {
        let home = home("");
        let bin = home.path().join("bin");
        for name in [tool, "curl", "gh", "sudo"] {
            write_script(&bin.join(name), "#!/bin/sh\necho asked >> \"$HOME/installs\"\nexit 1\n");
        }
        let (code, text, asked) = run(home.path(), module);
        assert_eq!((code, asked.as_str()), (Some(90), ""), "{module}: {text}");
        let at = format!("{tool} is at {}", bin.join(tool).canonicalize().unwrap().display());
        assert!(text.contains(&at), "{module}: {text}");
    }
}

/// The builds these modules fetch are made for Intel and AMD processors. On
/// another one each stops before it asks the network or sudo for anything, so
/// the tool that works is left as it is.
#[test]
fn a_build_for_another_cpu_is_not_fetched() {
    let noting = "#!/bin/sh\necho \"${0##*/} $*\" >> \"$HOME/installs\"\nexit 1\n";
    for (module, tool) in [
        ("awscli.sh", "aws"),
        ("go.sh", "go"),
        ("hadolint.sh", "hadolint"),
        ("helm.sh", "helm"),
        ("kubectl.sh", "kubectl"),
        ("kustomize.sh", "kustomize"),
        ("lazygit.sh", "lazygit"),
        ("nvim.sh", "nvim"),
        ("shellcheck.sh", "shellcheck"),
        ("starship.sh", "starship"),
    ] {
        let home = home("");
        let bin = home.path().join("bin");
        write_script(&bin.join("uname"), "#!/bin/sh\necho aarch64\n");
        write_script(&bin.join(tool), "#!/bin/sh\necho 1.0.0\n");
        for asks in ["curl", "gh", "sudo"] {
            write_script(&bin.join(asks), noting);
        }
        let (code, text, asked) = run_its_own(home.path(), module, tool);
        assert_eq!(code, Some(1), "{module}: {text}");
        assert!(text.contains("this machine is aarch64"), "{module}: {text}");
        assert_eq!(asked, "", "{module} went on: {text}");
    }
    // On the processor the builds are for, the same module goes on to ask.
    let home = home("");
    let bin = home.path().join("bin");
    write_script(&bin.join("uname"), "#!/bin/sh\necho x86_64\n");
    write_script(&bin.join("hadolint"), "#!/bin/sh\necho 1.0.0\n");
    for asks in ["curl", "gh", "sudo"] {
        write_script(&bin.join(asks), noting);
    }
    let (code, text, asked) = run_its_own(home.path(), "hadolint.sh", "hadolint");
    assert_eq!(code, Some(1), "{text}");
    assert!(asked.starts_with("curl "), "{asked}");
}

#[test]
fn features_and_other_program_names_survive() {
    let (home, origin, clone) = with_checkout();
    fs::write(
        home.path().join("list"),
        format!(
            "pie v1.0.0 ({}):\n    slice\npoker v5.1.0:\n    rsp\npoker-face v1.0.0:\n    face\n",
            clone.display()
        ),
    )
    .unwrap();
    write_script(&home.path().join(".cargo/bin/slice"), "");
    fs::write(
        home.path().join(".cargo/.crates2.json"),
        r#"{"installs": {
            "poker 5.1.0 (registry+x)": {"features": ["rsp", "fast"], "no_default_features": true},
            "poker-face 1.0.0 (registry+x)": {"features": [], "all_features": true}
        }}"#,
    )
    .unwrap();
    let (code, text, installs) = run(home.path(), "cargobins.sh");
    assert_eq!(code, Some(0), "{text}");
    // The program is newer than the checkout, whatever the crate is called.
    assert!(text.contains("pie already up to date"), "{text}");
    let asked: Vec<&str> =
        installs.lines().filter_map(|l| l.split_once(": ")).map(|l| l.1).collect();
    assert_eq!(
        asked,
        [
            "install --locked --quiet poker --no-default-features --features=rsp,fast",
            "install --locked --quiet poker-face --all-features",
        ]
    );
    git(&origin, &["commit", "-q", "--allow-empty", "-m", "two"]);
    assert!(run(home.path(), "cargobins.sh").2.contains("--path ."));
}

/// Runs lines of bash with the shared library loaded and `sudo` a stand-in.
fn with_lib(home: &Path, lines: &str) -> (bool, String) {
    write_script(&home.join("bin/sudo"), "#!/bin/sh\nexec \"$@\"\n");
    let lib = Path::new(env!("CARGO_MANIFEST_DIR")).join("modules/lib.sh");
    let path = std::env::var("PATH").unwrap();
    let output = Command::new("bash")
        .args(["-c", &format!(". '{}'; {lines}", lib.display())])
        .env("PATH", format!("{}:{path}", home.join("bin").display()))
        .env("GNUPGHOME", home)
        .current_dir(home)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    (output.status.success(), text.into_owned())
}

#[test]
fn a_tree_left_aside_comes_back() {
    let home = home("");
    fs::create_dir(home.path().join("go.devup-old")).unwrap();
    fs::write(home.path().join("go.devup-old/x"), "").unwrap();
    let (ok, text) = with_lib(home.path(), "restore_tree \"$PWD/go\"");
    assert!(ok && home.path().join("go/x").exists(), "{text}");
    // One that is in its place is left alone.
    fs::create_dir(home.path().join("go.devup-old")).unwrap();
    let (ok, text) = with_lib(home.path(), "restore_tree \"$PWD/go\"");
    assert!(ok && text.is_empty() && home.path().join("go/x").exists(), "{text}");
}

#[test]
fn only_the_makers_signature_counts() {
    let home = home("");
    fs::set_permissions(home.path(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let (ok, text) = with_lib(
        home.path(),
        "set -e
        for who in maker other; do
            gpg --batch --quiet --passphrase '' --quick-gen-key $who@example.com ed25519 sign never
            gpg --armor --export $who@example.com > $who.asc
        done
        echo real > file
        gpg --batch --quiet --local-user maker@example.com --detach-sign --output sig file
        gpgconf --kill all
        verify_signed maker.asc sig file && echo accepted
        ! verify_signed other.asc sig file && echo refused
        echo changed > file
        ! verify_signed maker.asc sig file && echo refused
        ! verify_signed missing.asc sig file && echo refused",
    );
    assert!(ok, "{text}");
    assert_eq!(
        (text.matches("accepted").count(), text.matches("refused").count()),
        (1, 3),
        "{text}"
    );
}

#[test]
fn the_keys_shipped_are_the_makers() {
    for (file, print) in [
        ("awscli.asc", "FB5DB77FD5C118B80511ADA8A6310ACC4672475C"),
        ("restic.asc", "CF8F18F2844575973F79D4E191A6868BD3F7A907"),
    ] {
        let home = home("");
        let key = Path::new(env!("CARGO_MANIFEST_DIR")).join("modules").join(file);
        let output = Command::new("gpg")
            .args(["--show-keys", "--with-colons"])
            .arg(key)
            .env("GNUPGHOME", home.path())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert_eq!(text.lines().filter(|line| line.starts_with("pub:")).count(), 1, "{file}");
        assert!(text.contains(&format!("fpr:::::::::{print}:")), "{file}: {text}");
    }
}

/// Notes what Homebrew is asked to do. `brew upgrade` fails where the home has
/// a file called `broken`.
const BREW: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/installs"
[ "$1" != upgrade ] || [ ! -e "$HOME/broken" ]
"#;

#[test]
fn homebrew_installs_the_list_and_then_upgrades() {
    let home = tempfile::tempdir().unwrap();
    let asked = |installs: String| {
        let _ = fs::remove_file(home.path().join("installs"));
        installs
    };
    write_script(&home.path().join("bin/brew"), BREW);
    let (code, text, installs) = run(home.path(), "brew.sh");
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(asked(installs), "update\nupgrade\n", "no list, nothing to install");

    let list = home.path().join(".Brewfile");
    fs::write(&list, "brew \"ripgrep\"\n").unwrap();
    let (code, text, installs) = run(home.path(), "brew.sh");
    assert_eq!(code, Some(0), "{text}");
    let bundle = format!("bundle install --no-upgrade --file={}", list.display());
    assert_eq!(asked(installs), format!("update\n{bundle}\nupgrade\n"));
    assert!(text.contains(&format!("+ brew {bundle}\n")), "it says what it does: {text}");

    fs::write(home.path().join("broken"), "").unwrap();
    assert_eq!(run(home.path(), "brew.sh").0, Some(1));
}

/// macOS has no `sha256sum`, and its `shasum` prints the same line.
#[test]
fn a_checksum_is_checked_with_what_the_system_has() {
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join("file"), "abc").unwrap();
    let right = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let hidden = "command() { [ \"$2\" != sha256sum ] && builtin command \"$@\"; }; \
                  sha256sum() { return 1; }; \
                  shasum() { shift 2; env sha256sum; }; ";
    for before in ["", hidden] {
        assert!(with_lib(home.path(), &format!("{before}verify_sha256 file {right}")).0);
        let (fine, text) = with_lib(home.path(), &format!("{before}verify_sha256 file {right}0"));
        assert!(!fine && text.contains("checksum verification failed: file"), "{text}");
        assert!(!with_lib(home.path(), &format!("{before}verify_sha256 file ''")).0);
        assert!(!with_lib(home.path(), &format!("{before}verify_sha256 gone {right}")).0);
    }
}
