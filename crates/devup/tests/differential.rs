//! Runs the original bash devup and the port over the same fake checkout and
//! compares what they print, how they exit and what they leave behind.
//!
//! The one difference by design: the original runs when it is called, the
//! port shows a plan unless it is given `--apply`. So the port gets `--apply`
//! wherever the original would run. It also prints colours to a terminal only.
//!
//! The original is `tests/fixtures/devup-original.sh`, a verbatim copy. It
//! runs on Linux only (bash 4 and GNU stat; macOS ships bash 3.2), and needs jq:
//! without it these tests pass without checking anything.
#![cfg(target_os = "linux")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "a test helper may fail the test"
)]

mod common;

use std::{io::Write, path::Path, process::Stdio, time::Duration};

use common::{Ran, World, has, tree, write_script};

/// Modules of every kind, none of which touches the system.
const MANIFEST: &str = r#"{
  "ok": {"description": "succeeds", "requires": "sh", "update": ["echo one", "echo 'two  $HOME'"]},
  "zz-first": {"requires": [], "update": ["true"]},
  "state": {"requires": "bash", "update": ["cd /; X=\"it's\"", "echo \"$X $PWD\"", "echo a\necho b"]},
  "sub-failing": {"requires": ["sh"], "update": ["echo before", "(exit 7)", "echo never"]},
  "exits": {"requires": ["sh"], "update": ["exit 3", "echo never"]},
  "exits-90": {"requires": ["sh"], "update": ["echo hm; exit 90"]},
  "no-such-tool-xyz": {"update": ["echo never"]},
  "second-missing": {"requires": ["sh", "no-such-tool-xyz"], "update": ["echo never"]},
  "fresh": {"cadence": "1d", "requires": "sh", "update": ["echo ran fresh"]},
  "fresh-future": {"cadence": "2w", "requires": "sh", "update": ["echo ran future"]},
  "stale": {"cadence": "1h", "requires": "sh", "update": ["echo ran stale"]},
  "never-ran": {"cadence": "12h", "requires": "sh", "update": ["echo ran never-ran"]},
  "bad-cadence": {"cadence": "soon", "requires": "sh", "update": ["echo ran bad-cadence"]},
  "stdin": {"requires": "sh", "update": ["read -r x; echo \"read: $x\""]},
  "unset": {"requires": "sh", "update": ["echo \"$NO_SUCH_VARIABLE\"", "echo never"]},
  "syntax": {"requires": "sh", "update": ["if", "echo never"]},
  "script": {"script": "modules/script.sh"},
  "script-skips": {"script": "modules/skips.sh"},
  "script-fails": {"script": "modules/fails.sh"},
  "script-plain": {"script": "modules/plain.sh"},
  "script-absent": {"script": "modules/absent.sh"},
  "script-not-executable": {"script": "modules/data.sh"},
  "comp": {"requires": "sh", "update": ["V=1"], "completions": {"generate": "echo \"complete $V\""}},
  "comp-empty": {"requires": "sh", "update": ["true"], "completions": {"generate": "true"}},
  "comp-fails": {"requires": "sh", "update": ["true"], "completions": {"generate": "echo x; false"}},
  "comp-there": {"requires": "sh", "update": ["true"], "completions": {"generate": "echo new"}}
}"#;

/// The scripts of [`MANIFEST`]. `script.sh` sources `lib.sh` like the real
/// ones do.
const SCRIPTS: &[(&str, &str)] = &[
    ("modules/lib.sh", "greet() { echo \"hello $1\"; }\n"),
    (
        "modules/script.sh",
        "#!/usr/bin/env bash\nset -u\n. \"$(dirname \"$(readlink -f \"$0\")\")/lib.sh\"\ngreet lib\n",
    ),
    ("modules/skips.sh", "#!/usr/bin/env bash\necho looking\nexit 90\n"),
    ("modules/fails.sh", "#!/usr/bin/env bash\necho oh >&2\nexit 5\n"),
    ("modules/plain.sh", "echo no shebang\n"),
];

/// The checkout with the original in it, or `None` where it cannot run.
fn world() -> Option<World> {
    if !has("bash") || !has("jq") {
        eprintln!("skipped: the original needs bash and jq");
        return None;
    }
    let original = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/devup-original.sh");
    let Ok(text) = std::fs::read_to_string(original) else {
        eprintln!("skipped: no copy of the original");
        return None;
    };
    let world = World::new(MANIFEST, SCRIPTS);
    write_script(&world.repo().join("devup"), &text);
    std::fs::write(world.repo().join("modules/data.sh"), "echo never\n").unwrap();
    for home in ["bash", "rust"] {
        world.stamp(home, "fresh", Duration::from_secs(3 * 3600 + 30));
        world.stamp(home, "stale", Duration::from_secs(2 * 3600));
        world.stamp(home, "bad-cadence", Duration::from_secs(5));
        let completions = world.home(home).join(".local/share/bash-completion/completions");
        std::fs::create_dir_all(&completions).unwrap();
        std::fs::write(completions.join("comp-there"), "old").unwrap();
        let dir = world.home(home).join(".local/state/devup");
        let file = std::fs::File::create(dir.join("fresh-future")).unwrap();
        let later = std::time::SystemTime::now() + Duration::from_secs(2 * 86_400 + 60);
        file.set_modified(later).unwrap();
    }
    Some(world)
}

/// Runs both with `args`, feeding `input`, and returns the original's result
/// and the port's. The port is told to run, unless a plan is asked for.
fn both(world: &World, args: &[&str], input: &str) -> (Ran, Ran) {
    let apply = if args.contains(&"--plan") { None } else { Some("--apply") };
    let ported: Vec<&str> = args.iter().copied().chain(apply).collect();
    let run = |mut command: std::process::Command, home: &str| {
        let mut child = command
            .env("DEVUP_SELF_UPDATED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A run that reads nothing may be gone before this is written.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        world.read(home, &child.wait_with_output().unwrap())
    };
    let bash = run(world.command(&world.repo().join("devup"), "bash", args), "bash");
    let rust = run(world.port("rust", &ported), "rust");
    (bash, rust)
}

/// What the original printed, the way the port says it into a pipe: without
/// colours, and with the reason a module was skipped.
fn as_ported(text: &str) -> String {
    let plain = ["0m", "1m", "2m", "31m", "32m", "33m"]
        .iter()
        .fold(text.to_owned(), |text, code| text.replace(&format!("\u{1b}[{code}"), ""));
    let line = |line: &str| {
        let why = if line.contains(" no-such-tool-xyz ") || line.contains(" second-missing ") {
            "skipped (no-such-tool-xyz not installed)"
        } else {
            "skipped (nothing to update)"
        };
        line.replace("skipped (not installed)", why)
    };
    plain.split_inclusive('\n').map(line).collect()
}

/// Compares everything but stderr, whose shell messages name the program.
fn same(world: &World, args: &[&str]) -> Ran {
    let (bash, rust) = both(world, args, "typed\nmore\n");
    assert_eq!(rust.stdout, as_ported(&bash.stdout), "stdout of {args:?}");
    assert_eq!(rust.code, bash.code, "exit code of {args:?}");
    assert_eq!(tree(&world.home("rust")), tree(&world.home("bash")), "files after {args:?}");
    rust
}

#[test]
fn a_bare_run() {
    let Some(world) = world() else { return };
    let first = same(&world, &[]);
    assert_eq!(first.code, Some(1));
    for expected in [
        "== stdin ==\n+ read -r x; echo \"read: $x\"\nread: typed\n",
        "+ echo \"$X $PWD\"\nit's /\n+ echo a\na\n+ echo b\nb\n",
        "ran future\n",
        "hello lib\n",
        "no shebang\n",
        "bash completions installed -> $HOME/.local/share/bash-completion/completions/comp\n",
        "fresh (ran 3h ago, cadence 1d)",
        "FAILED after Ns \u{2014} see output above",
    ] {
        assert!(first.stdout.contains(expected), "{expected:?} is not in\n{}", first.stdout);
    }
    for unexpected in ["ran fresh\n", "never\n", "+ echo never"] {
        assert!(!first.stdout.contains(unexpected), "{unexpected:?} is in\n{}", first.stdout);
    }
    // The second run finds the stamps and completions of the first.
    let second = same(&world, &[]);
    assert!(second.stdout.contains("fresh (ran Ns ago, cadence 12h)"), "{}", second.stdout);
    assert!(!second.stdout.contains("completions installed"));
}

#[test]
fn named_modules() {
    let Some(world) = world() else { return };
    let forced = same(&world, &["fresh", "ok"]);
    assert_eq!(forced.code, Some(0));
    assert!(forced.stdout.contains("ran fresh\n"));
    same(&world, &["ok", "no-such-tool-xyz", "ok"]);
    same(&world, &["--no-self-update", "script-fails"]);
    same(&world, &["script", "--no-self-update", "script-skips"]);
    same(&world, &["comp", "comp", "comp-there"]);
}

#[test]
fn usage() {
    let Some(world) = world() else { return };
    for (args, code) in [
        (&["--list"][..], 0),
        (&["-l"], 0),
        (&["ok", "--list", "--bogus"], 0),
        (&["--bogus", "--list"], 2),
        (&["-x"], 2),
        (&["-"], 2),
        (&["ok", "nope"], 2),
        (&[""], 2),
    ] {
        let (bash, rust) = both(&world, args, "");
        assert_eq!(rust, bash, "{args:?}");
        assert_eq!(rust.code, Some(code), "{args:?}");
    }
    for flag in ["--help", "-h"] {
        let (bash, rust) = both(&world, &[flag], "");
        assert_eq!((rust.code, bash.code), (Some(0), Some(0)));
        // The port plans first, so its usage reads differently, but every
        // flag the original takes is still there. `--doctor` checks the laptop
        // devup was written for and is not part of the port.
        let usage = bash.stdout.split("Usage:\n").nth(1).unwrap().split("\n\n").next().unwrap();
        assert_eq!(usage.lines().count(), 7);
        let flags: Vec<&str> = usage
            .split_whitespace()
            .filter(|word| word.starts_with("--") && *word != "--doctor")
            .collect();
        assert_eq!(flags, ["--list", "--plan", "--no-self-update"]);
        for flag in flags {
            assert!(rust.stdout.contains(&format!(" {flag} ")), "{flag}");
        }
        assert!(rust.stdout.contains("\nUsage:\n  devup "), "{}", rust.stdout);
    }
}

/// One run at a time, whichever of the two is running.
#[test]
fn a_second_run_is_refused() {
    let Some(world) = world() else { return };
    let mut locks = Vec::new();
    for home in ["bash", "rust"] {
        let path = world.home(home).join(".local/state/devup/.lock");
        let file = std::fs::File::create(path).unwrap();
        file.lock().unwrap();
        locks.push(file);
    }
    let (bash, rust) = both(&world, &["ok"], "");
    assert_eq!(rust, bash);
    assert_eq!(rust.code, Some(1));
    assert_eq!(rust.stderr, "devup: another devup is already running\n");
    // A plan runs nothing, so it does not wait for anyone.
    assert_eq!(both(&world, &["--plan"], "").1.code, Some(0));
}

/// The manifest that ships: the names, in order.
#[test]
fn the_real_list() {
    let Some(world) = world() else { return };
    let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("modules.json");
    // The original knows no module for a Mac.
    let mut real: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(real).unwrap()).unwrap();
    real.as_object_mut().unwrap().retain(|_, entry| entry["on"] != "macos");
    std::fs::write(world.repo().join("modules.json"), real.to_string()).unwrap();
    let (bash, _) = both(&world, &["--list"], "");
    let embedded = world.command(Path::new(common::PORT), "rust", &["--list"]).output().unwrap();
    assert_eq!(world.read("rust", &embedded), bash);
    assert_eq!(bash.stdout.lines().count(), 30);
}
