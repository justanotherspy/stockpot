//! What the port adds to the original, and what takes signals or git to see:
//! plans, JSON, the manifest order, Ctrl-C and the self-update.
#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "a test helper may fail the test"
)]

mod common;

use std::{
    fs,
    io::{BufRead, BufReader, Read},
    os::unix::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use common::{PORT, Ran, World, has, tree, write_script};
use serde_json::Value;

/// Runs a command and reads what it printed.
fn ran(world: &World, mut command: Command) -> Ran {
    let output = command.output().unwrap();
    world.read("home", &output)
}

/// Removes the colours.
fn plain(text: &str) -> String {
    let mut text = text.to_owned();
    for code in ["\u{1b}[0m", "\u{1b}[1m", "\u{1b}[2m", "\u{1b}[31m", "\u{1b}[32m", "\u{1b}[33m"] {
        text = text.replace(code, "");
    }
    text
}

const PLANNED: &str = r#"{
  "due": {"description": "a tool", "requires": "sh", "update": ["touch ran"]},
  "fresh": {"description": "another", "cadence": "1d", "requires": "sh", "update": ["touch ran"]},
  "stale": {"cadence": "1h", "requires": "sh", "update": ["touch ran"]},
  "no-such-tool-xyz": {"update": ["touch ran"]}
}"#;

#[test]
fn a_plan_says_what_would_run_and_runs_nothing() {
    let world = World::new(PLANNED, &[]);
    world.stamp("home", "fresh", Duration::from_secs(3 * 3600 + 30));
    world.stamp("home", "stale", Duration::from_secs(2 * 3600 + 30));
    let before = tree(&world.home("home"));
    let text = ran(&world, world.port("home", &["--plan"]));
    assert_eq!(text.code, Some(0));
    assert_eq!(text.stderr, "");
    assert_eq!(
        plain(&text.stdout),
        "\n== plan ==\n  \
         > due              run\n  \
         · fresh            fresh (ran 3h ago, cadence 1d)\n  \
         > stale            run (ran 2h ago)\n  \
         - no-such-tool-xyz skip (not installed)\n\n  \
         4 modules · 2 to run · 1 fresh · 1 to skip\n"
    );
    let json = ran(&world, world.port("home", &["--plan", "--json"]));
    let items: Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(items[0]["name"], "due");
    assert_eq!(items[0]["description"], "a tool");
    assert_eq!(items[0]["state"], "due");
    assert_eq!(items[0]["age_seconds"], Value::Null);
    assert_eq!(items[0]["cadence"], Value::Null);
    assert_eq!(items[1]["state"], "fresh");
    assert_eq!(items[1]["cadence"], "1d");
    assert!((10_830..10_900).contains(&items[1]["age_seconds"].as_u64().unwrap()));
    assert_eq!(items[3]["state"], "missing");
    // Named modules ignore cadence, as they do in a run.
    let named = ran(&world, world.port("home", &["--plan", "fresh"]));
    assert!(plain(&named.stdout).contains("> fresh run (ran 3h ago)"), "{}", named.stdout);
    assert_eq!(ran(&world, world.port("home", &["--plan", "nope"])).code, Some(2));
    assert_eq!(tree(&world.home("home")), before);
    assert!(!world.repo().parent().unwrap().join("ran").exists());
}

/// Plans the manifest that ships on a machine without any tool.
#[test]
fn the_built_in_plan_on_a_bare_machine() {
    let world = World::new("{}", &[]);
    let mut command = world.command(Path::new(PORT), "home", &["--plan", "--json"]);
    command.env("PATH", world.home("empty"));
    let items: Value = serde_json::from_str(&ran(&world, command).stdout).unwrap();
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 31);
    let due: Vec<&str> = items
        .iter()
        .filter(|item| item["state"] == "due")
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    // Only their scripts can tell whether these are installed.
    assert_eq!(due, ["restic", "node", "blesh", "nerd-fonts", "skills", "claude"]);
}

#[test]
fn a_list_as_json() {
    let world = World::new(PLANNED, &[]);
    for args in [["--list", "--json"], ["--json", "-l"]] {
        let list = ran(&world, world.port("home", &args));
        let items: Value = serde_json::from_str(&list.stdout).unwrap();
        assert_eq!(items.as_array().unwrap().len(), 4);
        assert_eq!(items[1]["name"], "fresh");
        assert_eq!(items[1]["cadence"], "1d");
    }
    let alone = ran(&world, world.port("home", &["--json"]));
    assert_eq!(alone.code, Some(2));
    assert!(alone.stderr.contains("--json needs --list or --plan"));
}

#[test]
fn a_manifest_that_is_not_there_or_not_one() {
    let world = World::new("[1]", &[]);
    let bad = ran(&world, world.port("home", &["--list"]));
    assert_eq!(bad.code, Some(1));
    assert!(bad.stderr.starts_with("devup: bad manifest "), "{}", bad.stderr);
    assert!(bad.stderr.contains("not a JSON object"), "{}", bad.stderr);
    fs::remove_file(world.repo().join("modules.json")).unwrap();
    let absent = ran(&world, world.port("home", &[]));
    assert_eq!(absent.code, Some(1));
    assert!(absent.stderr.starts_with("devup: manifest not found: "), "{}", absent.stderr);
    assert_eq!(ran(&world, world.port("home", &["--help"])).code, Some(0));
}

/// A manifest of the user's own may name a script that is built in. `lib.sh`
/// only defines functions, so it is safe to run.
#[test]
fn a_built_in_script_runs_from_a_private_directory_that_goes_away() {
    let world = World::new("{}", &[("mine.sh", "#!/bin/sh\necho mine\n")]);
    fs::write(
        world.repo().join("own.json"),
        r#"{"built-in": {"script": "modules/lib.sh"}, "mine": {"script": "mine.sh"}}"#,
    )
    .unwrap();
    let tmp = world.home("tmp");
    let mut command = world.command(Path::new(PORT), "home", &[]);
    // A relative path, seen from the parent of the checkout.
    command.env("DEVUP_MANIFEST", "repo/own.json").env("TMPDIR", &tmp);
    let run = ran(&world, command);
    assert_eq!(run.code, Some(0), "{run:?}");
    assert!(run.stdout.contains("\nmine\n"));
    assert!(plain(&run.stdout).contains("2 modules · 2 ok"));
    assert_eq!(fs::read_dir(tmp).unwrap().count(), 0);
}

#[test]
fn a_script_module_honours_requires() {
    let world = World::new(
        r#"{"a": {"requires": "no-such-tool-xyz", "script": "a.sh"}}"#,
        &[("a.sh", "#!/bin/sh\necho never\n")],
    );
    let run = ran(&world, world.port("home", &["a"]));
    assert_eq!(run.code, Some(0));
    assert!(!run.stdout.contains("never"));
    assert!(run.stdout.contains("skipped (not installed)"));
}

/// Sends SIGINT to the process group once the module says it is ready, as a
/// terminal does for Ctrl-C, and checks that nothing runs after it.
fn interrupt(manifest: &str, scripts: &[(&str, &str)]) {
    let world = World::new(manifest, scripts);
    let tmp = world.home("tmp");
    let mut command = world.port("home", &["--no-self-update"]);
    command.env("TMPDIR", &tmp).process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped());
    let start = Instant::now();
    let mut child = command.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut seen = String::new();
    while !seen.ends_with("\nready\n") {
        assert_ne!(stdout.read_line(&mut seen).unwrap(), 0, "never ready: {seen}");
    }
    let group = format!("-{}", child.id());
    assert!(Command::new("kill").args(["-INT", "--", &group]).status().unwrap().success());
    stdout.read_to_string(&mut seen).unwrap();
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(130), "{manifest}: {seen}{stderr}");
    assert!(stderr.ends_with("\ndevup: interrupted\n"), "{stderr}");
    assert!(!seen.contains("never") && !seen.contains("summary"), "{manifest}: {seen}");
    assert!(start.elapsed() < Duration::from_secs(20), "{manifest}");
    assert!(!world.home("home").join(".local/state/devup/a").exists(), "{manifest}");
    assert_eq!(fs::read_dir(tmp).unwrap().count(), 0);
}

#[test]
fn ctrl_c_stops_the_run_however_the_child_takes_it() {
    let next = r#""next": {"requires": [], "update": ["echo never"]}"#;
    for update in [
        // Dies of it.
        r#"["echo ready; sleep 30", "echo never"]"#,
        // Traps it and pretends all is well.
        r#"["bash -c 'trap \"exit 0\" INT; echo ready; while :; do sleep 0.1; done'"]"#,
        // Traps it and fails.
        r#"["bash -c 'trap \"exit 1\" INT; echo ready; while :; do sleep 0.1; done'", "echo never"]"#,
        // Ignores it.
        r#"["trap '' INT; echo ready; sleep 1"]"#,
    ] {
        interrupt(&format!(r#"{{"a": {{"requires": [], "update": {update}}}, {next}}}"#), &[]);
    }
    let script = "#!/bin/bash\ntrap 'exit 0' INT\necho ready\nwhile :; do sleep 0.1; done\n";
    let manifest = format!(
        r#"{{"built-in": {{"script": "modules/lib.sh"}}, "a": {{"script": "a.sh"}}, {next}}}"#
    );
    interrupt(&manifest, &[("a.sh", script)]);
}

#[test]
fn a_child_that_exits_130_was_interrupted() {
    let world = World::new(
        r#"{"a": {"requires": [], "update": ["exit 130"]},
            "b": {"requires": [], "update": ["echo never"]}}"#,
        &[],
    );
    let run = ran(&world, world.port("home", &["--no-self-update"]));
    assert_eq!(run.code, Some(130));
    assert_eq!(run.stderr, "\ndevup: interrupted\n");
    assert!(!run.stdout.contains("never"));
}

/// Runs git in `dir`, away from the caller's configuration.
fn git(world: &World, dir: &Path, args: &[&str]) {
    let mut command = world.command(Path::new("git"), "git-home", &["-C", dir.to_str().unwrap()]);
    for (key, value) in [("NAME", "Ada Lovelace"), ("EMAIL", "ada@example.com")] {
        command.env(format!("GIT_AUTHOR_{key}"), value).env(format!("GIT_COMMITTER_{key}"), value);
    }
    let output = command.args(args).output().unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// Commits a manifest with one module called `name`.
fn commit(world: &World, dir: &Path, name: &str) {
    let manifest = format!(r#"{{"{name}": {{"requires": [], "update": ["echo {name}"]}}}}"#);
    fs::write(dir.join("modules.json"), manifest).unwrap();
    git(world, dir, &["add", "-A"]);
    git(world, dir, &["commit", "-q", "-m", name]);
}

#[test]
fn the_checkout_is_pulled_only_when_that_is_safe() {
    if !has("git") {
        eprintln!("skipped: no git");
        return;
    }
    let world = World::new("{}", &[("keep.sh", "")]);
    let clone = world.repo();
    let origin = world.home("origin");
    let skipped = |why: &str| format!("devup: self-update skipped ({why})\n");
    let run = |args: &[&str]| ran(&world, world.port("home", args));

    assert_eq!(run(&[]).stderr, skipped("not a git checkout"));

    git(&world, &origin, &["init", "-q", "-b", "main"]);
    commit(&world, &origin, "one");
    fs::remove_dir_all(&clone).unwrap();
    let (from, to) = (origin.to_str().unwrap(), clone.to_str().unwrap());
    git(&world, &origin, &["clone", "-q", from, to]);

    // Nothing new: silent.
    let same = run(&[]);
    assert_eq!((same.code, same.stderr.as_str()), (Some(0), ""));
    assert!(same.stdout.starts_with("\n\u{1b}[1m== one =="), "{}", same.stdout);

    commit(&world, &origin, "two");
    for (args, vars) in [
        (&["--no-self-update"][..], None),
        (&["--list"], None),
        (&["--plan"], None),
        (&[], Some(("DEVUP_SELF_UPDATED", "1"))),
    ] {
        let mut command = world.port("home", args);
        command.envs(vars);
        let old = ran(&world, command);
        assert_eq!(old.stderr, "", "{args:?}");
        assert!(old.stdout.contains("one") && !old.stdout.contains("two"), "{args:?}");
    }

    fs::write(clone.join("scratch"), "").unwrap();
    let dirty = run(&[]);
    assert_eq!(dirty.stderr, skipped("working tree not clean"));
    assert!(dirty.stdout.contains("== one =="));
    fs::remove_file(clone.join("scratch")).unwrap();

    git(&world, &clone, &["checkout", "-q", "-b", "topic"]);
    assert_eq!(run(&[]).stderr, skipped("on branch topic"));
    git(&world, &clone, &["checkout", "-q", "main"]);

    // The module that only exists upstream resolves after the pull.
    let updated = run(&["two"]);
    assert_eq!((updated.code, updated.stderr.as_str()), (Some(0), ""));
    assert!(updated.stdout.starts_with("devup: self-updated "), "{}", updated.stdout);
    assert!(updated.stdout.contains("\n+ echo two\ntwo\n"), "{}", updated.stdout);

    commit(&world, &origin, "three");
    commit(&world, &clone, "local");
    let diverged = run(&[]);
    assert_eq!(diverged.stderr, skipped("main diverged from origin"));
    assert!(diverged.stdout.contains("== local =="));

    fs::remove_dir_all(&origin).unwrap();
    assert_eq!(run(&[]).stderr, skipped("fetch failed \u{2014} offline?"));

    // Another manifest is in use: the checkout is none of this run's business.
    let own = world.repo().parent().unwrap().join("own.json");
    fs::write(&own, "{}").unwrap();
    let mut command = world.port("home", &[]);
    command.env("DEVUP_MANIFEST", own);
    assert_eq!(ran(&world, command).stderr, "");
}

/// An ssh that outlives the fetch would read what is typed at the next sudo
/// prompt, so it must be out of the terminal's foreground group and must not
/// be left behind. Ctrl-C reaches only devup then, which ends the fetch.
#[test]
fn a_fetch_is_stopped_with_everything_it_started() {
    if !has("git") {
        eprintln!("skipped: no git");
        return;
    }
    let world = World::new("{}", &[]);
    let clone = world.repo();
    git(&world, &clone, &["init", "-q", "-b", "main"]);
    commit(&world, &clone, "never");
    git(&world, &clone, &["remote", "add", "origin", "git@example.com:ada/devup.git"]);
    let ssh = world.home("bin").join("ssh");
    let note = world.home("notes").join("ssh");
    // It takes no notice of a polite request, like one the terminal stopped.
    let text = "#!/bin/bash\ntrap '' TERM INT\necho $$ $(ps -o pgid= -p $$) >\"$NOTE.new\"\n\
                mv \"$NOTE.new\" \"$NOTE\"\nwhile :; do sleep 0.1; done\n";
    write_script(&ssh, text);
    let mut command = world.port("home", &[]);
    command.env("GIT_SSH_COMMAND", &ssh).env("NOTE", &note).process_group(0);
    let start = Instant::now();
    let child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    while !note.exists() {
        assert!(start.elapsed() < Duration::from_secs(10), "ssh was never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let noted = fs::read_to_string(&note).unwrap();
    let (pid, group) = noted.trim().split_once(' ').unwrap();
    let devup = child.id().to_string();
    assert_ne!(group.trim(), devup, "ssh can read the terminal");
    assert!(Command::new("kill").args(["-INT", &devup]).status().unwrap().success());
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(130), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "\ndevup: interrupted\n");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(start.elapsed() < Duration::from_secs(14), "waited for the time limit");
    let alive = || Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap().stdout;
    let gone = || matches!(alive().trim_ascii(), [] | [b'Z', ..]);
    while !gone() {
        assert!(start.elapsed() < Duration::from_secs(14), "ssh was left behind");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A command must be able to ask a question on the terminal.
#[test]
fn stdin_reaches_the_commands() {
    let world = World::new(
        r#"{"a": {"script": "a.sh"}, "b": {"requires": [], "update": ["head -n1"]}}"#,
        &[],
    );
    write_script(&world.repo().join("a.sh"), "#!/bin/bash\nread -r line; echo \"got $line\"\n");
    let answers = world.repo().join("answers");
    fs::write(&answers, "yes\nno\n").unwrap();
    let mut command = world.port("home", &["--no-self-update"]);
    command.stdin(fs::File::open(answers).unwrap());
    let run = ran(&world, command);
    assert!(run.stdout.contains("got yes\n"), "{}", run.stdout);
    assert!(run.stdout.contains("+ head -n1\nno\n"), "{}", run.stdout);
}

#[test]
fn it_goes_by_the_name_it_was_called_by() {
    let world = World::new("[]", &[]);
    let restock = world.home("bin").join("restock");
    std::os::unix::fs::symlink(PORT, &restock).unwrap();
    for (program, name) in [(Path::new(PORT), "devup"), (restock.as_path(), "restock")] {
        let help = world.command(program, "home", &["--help"]).output().unwrap();
        assert!(String::from_utf8_lossy(&help.stdout).starts_with(&format!("{name} \u{2014} ")));
        let bad = world.command(program, "home", &["--nope"]).output().unwrap();
        let want = format!("{name}: unknown flag '--nope' (see {name} --help)\n");
        assert_eq!(String::from_utf8_lossy(&bad.stderr), want);
    }
}
