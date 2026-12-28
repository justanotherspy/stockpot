//! What the port adds to the original, and what takes signals or git to see:
//! plans first and `--apply` to run, JSON, `--clean`, the manifest order,
//! Ctrl-C and the self-update.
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

use common::{PORT, Ran, World, has, skip, tree, write_script};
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
    // A plan is what a bare command line gives. `--plan` only names it.
    for args in [&[][..], &["--plan"]] {
        let text = ran(&world, world.port("home", args));
        assert_eq!(text.code, Some(0));
        assert_eq!(text.stderr, "");
        assert_eq!(
            plain(&text.stdout),
            "\n== plan ==\n  \
             > due              run\n  \
             · fresh            fresh (ran 3h ago, cadence 1d)\n  \
             > stale            run (ran 2h ago)\n  \
             - no-such-tool-xyz skip (no-such-tool-xyz not installed)\n\n  \
             4 modules · 2 to run · 1 fresh · 1 to skip\n  \
             A run looks for a newer version of each and installs what it finds.\n\n\
             Nothing was changed. To run this plan: devup --apply\n",
            "{args:?}"
        );
    }
    for args in [&["--json"][..], &["--plan", "--json"]] {
        let json = ran(&world, world.port("home", args));
        let items: Value = serde_json::from_str(&json.stdout).unwrap();
        assert_eq!(items[0]["name"], "due");
        assert_eq!(items[0]["description"], "a tool");
        assert_eq!(items[0]["state"], "due");
        assert_eq!(items[0]["age_seconds"], Value::Null);
        assert_eq!(items[0]["cadence"], Value::Null);
        assert_eq!(items[0]["sudo"], false);
        assert_eq!(items[0]["commands"], serde_json::json!(["touch ran"]));
        assert_eq!(items[0]["script"], Value::Null);
        assert_eq!(items[1]["state"], "fresh");
        assert_eq!(items[1]["cadence"], "1d");
        assert!((10_830..10_900).contains(&items[1]["age_seconds"].as_u64().unwrap()));
        assert!((75_500..75_571).contains(&items[1]["due_in_seconds"].as_u64().unwrap()));
        assert_eq!(items[3]["state"], "missing");
        assert_eq!(items[3]["needs"], serde_json::json!(["no-such-tool-xyz"]));
    }
    // Named modules ignore cadence, as they do in a run.
    let named = ran(&world, world.port("home", &["fresh", "due"]));
    assert!(plain(&named.stdout).contains("> fresh run (ran 3h ago)"), "{}", named.stdout);
    assert!(
        named
            .stdout
            .ends_with("\nNothing was changed. To run this plan: devup --apply fresh due\n"),
        "{}",
        named.stdout
    );
    assert_eq!(ran(&world, world.port("home", &["--plan", "nope"])).code, Some(2));
    assert_eq!(ran(&world, world.port("home", &["nope"])).code, Some(2));
    assert_eq!(tree(&world.home("home")), before);
    assert!(!world.repo().parent().unwrap().join("ran").exists());
}

/// Only `--apply` runs a module, and it does not go with the flags that show.
#[test]
fn only_apply_changes_anything() {
    let manifest = r#"{"daily": {"cadence": "1d", "requires": "sh", "update": ["touch ran"]}}"#;
    let world = World::new(manifest, &[]);
    // A module's commands run in the home directory.
    let made = world.home("home").join("ran");
    let stamp = world.home("home").join(".local/state/devup/daily");
    for args in
        [&["--plan", "--apply"][..], &["--apply", "--json"], &["daily", "--apply", "--plan"]]
    {
        let refused = ran(&world, world.port("home", args));
        assert_eq!(refused.code, Some(2), "{args:?}");
        assert_eq!(refused.stdout, "", "{args:?}");
        assert!(refused.stderr.ends_with("(see devup --help)\n"), "{}", refused.stderr);
    }
    let plan = ran(&world, world.port("home", &[]));
    assert!(plan.stdout.ends_with("To run this plan: devup --apply\n"), "{}", plan.stdout);
    assert!(!made.exists() && !stamp.exists());

    let run = ran(&world, world.port("home", &["--apply", "--no-self-update"]));
    assert_eq!(run.code, Some(0), "{run:?}");
    assert!(made.exists() && stamp.exists());
    assert!(plain(&run.stdout).contains("1 modules · 1 ok"), "{}", run.stdout);
    assert!(!run.stdout.contains("To run this plan"), "a run is not a plan: {}", run.stdout);

    // It ran, so the next plan has nothing left, and says what to do then.
    let idle = ran(&world, world.port("home", &[]));
    assert!(
        idle.stdout.ends_with(
            "\nNothing is due and nothing was changed. To run a module anyway, name it: devup \
             --apply NAME\n"
        ),
        "{}",
        idle.stdout
    );
}

/// What was run is not offered again at once: not one that had no newer
/// version to install, and not one whose script found nothing to do, which no
/// plan can foresee.
#[test]
fn a_run_leaves_nothing_due() {
    let manifest = r#"{"same": {"cadence": "1d", "requires": "sh", "update": ["echo up to date"]},
                       "none": {"cadence": "1d", "script": "none.sh"},
                       "bad": {"cadence": "1d", "requires": "sh", "update": ["false"]}}"#;
    let world = World::new(manifest, &[("none.sh", "#!/bin/sh\nexit 90\n")]);
    let states = || -> Vec<String> {
        let plan = ran(&world, world.port("home", &["--json"])).stdout;
        let items: Value = serde_json::from_str(&plan).unwrap();
        let items = items.as_array().unwrap().iter();
        items.map(|item| item["state"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(states(), ["due", "due", "due"]);
    let run = ran(&world, world.port("home", &["--apply", "same", "none", "bad"]));
    assert_eq!(run.code, Some(1), "{run:?}");
    // The one that failed is still to do.
    assert_eq!(states(), ["fresh", "fresh", "due"]);
}

/// Plans the manifest that ships on a machine without any tool.
#[test]
fn the_built_in_plan_on_a_bare_machine() {
    let world = World::new("{}", &[]);
    let mut command = world.command(Path::new(PORT), "home", &["--json"]);
    command.env("PATH", world.home("empty"));
    let items: Value = serde_json::from_str(&ran(&world, command).stdout).unwrap();
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 30);
    let due: Vec<&str> = items
        .iter()
        .filter(|item| item["state"] == "due")
        .map(|item| item["name"].as_str().unwrap())
        // The one place outside the home that is looked at whatever PATH says.
        .filter(|name| *name != "go" || !Path::new("/usr/local/go/bin/go").exists())
        .collect();
    assert!(due.is_empty(), "{due:?}");
    let by = |name: &str| items.iter().find(|item| item["name"] == name).unwrap();
    // A built-in script goes by the name the manifest gives it.
    assert_eq!(by("restic")["script"], "modules/restic.sh");
    assert_eq!(by("restic")["sudo"], false, "restic goes into the home directory");
    assert_eq!(by("apt")["sudo"], true, "apt runs sudo");
    assert_eq!(by("apt")["needs"], serde_json::json!(["apt"]));
    assert_eq!(by("apt")["commands"][0], "sudo apt update -qq");
}

/// A home with a Homebrew that has installed `uv` and `bun`, the way it lays
/// them out: links into its cellar.
fn mac(world: &World) -> std::path::PathBuf {
    let prefix = world.home("home").join("brew");
    common::write_script(&prefix.join("bin/brew"), "#!/bin/sh\necho \"brew $*\"\n");
    for tool in ["uv", "bun"] {
        let kept = prefix.join(format!("Cellar/{tool}/1.0/bin/{tool}"));
        common::write_script(&kept, &format!("#!/bin/sh\necho \"asked {tool} $*\"\n"));
        std::os::unix::fs::symlink(kept, prefix.join("bin").join(tool)).unwrap();
    }
    prefix.join("bin")
}

fn on_mac(world: &World, args: &[&str], path: &Path) -> Ran {
    let mut command = world.command(Path::new(PORT), "home", args);
    let system = std::env::var("PATH").unwrap();
    command.env("STOCKPOT_MAC", "1").env_remove("RESTOCK_ANY_OS");
    command.env("PATH", format!("{}:{system}", path.display()));
    ran(world, command)
}

#[test]
fn on_a_mac_homebrew_leads_and_keeps_what_it_installed() {
    let world = World::new("{}", &[]);
    let bin = mac(&world);
    let items: Value = serde_json::from_str(&on_mac(&world, &["--json"], &bin).stdout).unwrap();
    let items = items.as_array().unwrap();
    assert_eq!(items[0]["name"], "brew");
    assert_eq!(items[0]["state"], "due");
    assert!(!items.iter().any(|item| item["name"] == "apt" || item["name"] == "nvim"));
    let bun = items.iter().find(|item| item["name"] == "bun").unwrap();
    assert_eq!(bun["state"], "missing");
    assert_eq!(bun["skip"], "bun is Homebrew's to update");

    let run = on_mac(&world, &["--apply", "brew", "bun", "uv"], &bin);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("brew update\n") && run.stdout.contains("brew upgrade\n"));
    assert!(!run.stdout.contains("asked bun"), "{}", run.stdout);
    assert!(run.stdout.contains("skipped (bun is Homebrew's to update)"), "{}", run.stdout);
    assert!(!run.stdout.contains("asked uv self"), "{}", run.stdout);
    assert!(run.stdout.contains("asked uv tool upgrade --all"), "{}", run.stdout);

    let refused = on_mac(&world, &["--apply", "apt"], &bin);
    assert_eq!(refused.code, Some(2), "{}", refused.stderr);
}

#[test]
fn a_mac_without_homebrew_is_told_where_it_comes_from() {
    let world = World::new("{}", &[]);
    let mut command = world.command(Path::new(PORT), "home", &[]);
    command.env("STOCKPOT_MAC", "1").env("PATH", world.home("empty"));
    let plan = ran(&world, command).stdout;
    assert!(plan.contains("skip (brew not installed)"), "{plan}");
    assert!(plan.contains("https://brew.sh"), "{plan}");
}

/// A `sudo` that only runs what it is given, and an `apt-get` that puts the
/// packages it installs beside itself.
const SUDO: &str = "#!/bin/sh\nexec \"$@\"\n";
const APT_GET: &str = "#!/bin/sh\necho \"apt-get $*\"\n[ \"$1\" = install ] || exit 0\nshift 2\n\
                       for name; do ln -s /bin/sh \"${0%/*}/$name\"; done\n";

/// A script for the tool `name` that puts it in `~/.local/bin`.
fn installs(name: &str) -> String {
    format!(
        "#!/bin/sh\ncommand -v {name} >/dev/null || installing || return 90\n\
         echo \"making {name}\"\nmkdir -p ~/.local/bin && ln -s /bin/sh ~/.local/bin/{name}\n"
    )
    // A script on disk has no library here, so it asks the variable itself.
    .replace("installing || return", "[ \"$DEVUP_INSTALL\" = 1 ] || exit")
}

/// Everything a tool needs is there before it, a plan changes nothing, and
/// a plain run never installs.
#[test]
fn a_missing_tool_is_installed_with_what_it_needs() {
    let manifest = r#"{
      "xx-top": {"script": "top.sh", "needs": "~/.local/bin/xx-top",
                 "install": {"how": "by hand", "wants": ["xx-base", "xx-lib", "sh"]}},
      "xx-base": {"script": "base.sh", "needs": "~/.local/bin/xx-base", "install": {"how": "too"}},
      "xx-only": {"update": ["true"]},
      "sh": {"update": ["true"], "install": {"how": "never"}}
    }"#;
    let world =
        World::new(manifest, &[("top.sh", &installs("xx-top")), ("base.sh", &installs("xx-base"))]);
    let bin = world.home("home").join("bin");
    write_script(&bin.join("sudo"), SUDO);
    write_script(&bin.join("apt-get"), APT_GET);
    let go = |args: &[&str]| {
        let mut command = world.port("home", args);
        let system = std::env::var("PATH").unwrap();
        // Set in the terminal, it must not turn a plain run into this.
        command.env("PATH", format!("{}:{system}", bin.display())).env("DEVUP_INSTALL", "1");
        ran(&world, command)
    };

    let before = tree(&world.home("home"));
    let bare = plain(&go(&[]).stdout);
    assert!(
        bare.contains(
            "\n2 tools that are not here can be installed. To see how: devup --install\n"
        ),
        "{bare}"
    );
    let plan = go(&["--install", "xx-top"]);
    assert_eq!(plan.code, Some(0));
    assert_eq!(
        plain(&plan.stdout),
        "\n== install ==\n  + xx-top by hand\n           installs xx-base first; adds the packages \
         xx-lib; asks for your password\n\nNothing was changed. To install: devup --install --apply \
         xx-top\n"
    );
    let items: Value = serde_json::from_str(&go(&["--install", "--json"]).stdout).unwrap();
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(items[0]["also"], serde_json::json!(["xx-base"]));
    assert_eq!(items[0]["packages"], serde_json::json!(["xx-lib"]));
    assert_eq!(tree(&world.home("home")), before);

    // A plain run skips it, also when it is named.
    let run = go(&["--apply", "xx-top"]);
    assert!(run.stdout.contains("skipped (no ~/.local/bin/xx-top)"), "{}", run.stdout);
    assert!(!world.home("home").join(".local/bin").exists());

    let run = go(&["--install", "--apply", "xx-top"]);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    let text = plain(&run.stdout);
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("no {what} in {text}"));
    assert!(at("making xx-base") < at("apt-get update"), "{text}");
    assert!(at("apt-get update") < at("apt-get install -y xx-lib"), "{text}");
    assert!(at("apt-get install -y xx-lib") < at("making xx-top"), "{text}");
    assert!(at("2 modules · 2 ok") > 0);
    assert!(world.home("home").join(".local/state/devup/xx-top").exists(), "counts as a run");
    let again = go(&["--install", "--apply", "xx-top"]);
    assert_eq!(again.code, Some(0));
    assert!(again.stdout.contains("xx-top: already here"), "{}", again.stdout);
    assert!(!again.stdout.contains("making"), "{}", again.stdout);
}

/// A name that cannot be installed stops the others too, before anything ran.
#[test]
fn what_cannot_be_installed_is_said_first() {
    let manifest = r#"{
      "xx-tool": {"script": "tool.sh", "needs": "~/.local/bin/xx-tool", "install": {"how": "h"}},
      "xx-liar": {"script": "liar.sh", "needs": "~/liar", "install": {"how": "h"}},
      "xx-bad": {"script": "bad.sh", "needs": "~/bad", "install": {"how": "h"}},
      "xx-only": {"update": ["true"]}
    }"#;
    let scripts: [(&str, &str); 3] = [
        ("tool.sh", &installs("xx-tool")),
        ("liar.sh", "#!/bin/sh\necho all good\n"),
        ("bad.sh", "#!/bin/sh\nexit 3\n"),
    ];
    let world = World::new(manifest, &scripts);
    let go = |args: &[&str]| ran(&world, world.port("home", args));
    let refused = go(&["--install", "--apply", "xx-tool", "xx-only"]);
    assert_eq!(refused.code, Some(1));
    assert!(refused.stdout.contains("xx-only: restock keeps this up to date but does not install"));
    assert!(!refused.stdout.contains("making"), "{}", refused.stdout);
    assert_eq!(go(&["--install", "--apply"]).code, Some(2));
    assert_eq!(go(&["--install", "nope"]).code, Some(2));

    // One that fails does not stop the next, and a tool that did not come is
    // not a success, whatever its installer says.
    let run = go(&["--install", "--apply", "xx-liar", "xx-bad", "xx-tool"]);
    assert_eq!(run.code, Some(1));
    let text = plain(&run.stdout);
    assert!(text.contains("1 ok · 2 failed"), "{text}");
    assert!(run.stderr.contains("the tool is not here"), "{}", run.stderr);
    assert!(!world.home("home").join(".local/state/devup/xx-liar").exists());
}

/// On a Mac a tool comes from Homebrew where Homebrew has it, also one that
/// only a Linux module updates.
#[test]
fn a_mac_installs_with_homebrew() {
    let world = World::new("{}", &[]);
    let prefix = world.home("home").join("brew/bin");
    write_script(
        &prefix.join("brew"),
        "#!/bin/sh\necho \"brew $*\"\nmkdir -p ~/Library/Fonts\n\
         touch ~/Library/Fonts/JetBrainsMonoNerdFont-Regular.ttf\n",
    );
    let list = on_mac(&world, &["--install", "nerd-fonts", "apt"], &prefix);
    assert_eq!(list.code, Some(1), "{}", list.stdout);
    assert!(list.stdout.contains("apt: restock keeps this up to date but"), "{}", list.stdout);
    let run = on_mac(&world, &["--install", "--apply", "nerd-fonts"], &prefix);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    let ran = "\nbrew install font-jetbrains-mono-nerd-font\n";
    assert!(run.stdout.contains(ran), "{}", run.stdout);
    assert!(!run.stdout.contains("apt-get"), "{}", run.stdout);
}

/// A maker's own installer is fetched whole and then run, and where it puts
/// the tool is said when the terminal would not look there.
#[test]
fn a_makers_installer_is_run_and_its_folder_named() {
    let world = World::new("{}", &[]);
    let bin = world.home("home").join("bin");
    let installer = "mkdir -p ~/.local/bin && ln -s /bin/sh ~/.local/bin/claude";
    let curl = format!(
        "#!/bin/bash\necho \"curl $*\"\nwhile [ $# -gt 0 ]; do\n\
         [ \"$1\" != -o ] || echo '{installer}' >\"$2\"\nshift\ndone\n"
    );
    write_script(&bin.join("curl"), &curl);
    for tool in ["bash", "dirname", "readlink", "mktemp", "rm", "mkdir", "ln", "uname"] {
        std::os::unix::fs::symlink(Path::new("/bin").join(tool), bin.join(tool)).unwrap();
    }
    let mut command = world.command(Path::new(PORT), "home", &["--install", "--apply", "claude"]);
    command.env("PATH", &bin);
    let run = ran(&world, command);
    assert_eq!(run.code, Some(0), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("https://claude.ai/install.sh -o"), "{}", run.stdout);
    let hint = "\n    export PATH=\"$HOME/.local/bin:$PATH\"\n";
    assert!(run.stdout.contains(hint), "{}", run.stdout);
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
    let run = ran(&world, world.port("home", &["--json", "--apply"]));
    assert_eq!(run.code, Some(2));
    assert!(run.stderr.contains("--json prints a plan"), "{}", run.stderr);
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
    let mut command = world.command(Path::new(PORT), "home", &["--apply"]);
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
    let run = ran(&world, world.port("home", &["--apply", "a"]));
    assert_eq!(run.code, Some(0));
    assert!(!run.stdout.contains("never"));
    assert!(run.stdout.contains("skipped (no-such-tool-xyz not installed)"));
}

/// What a plan says it will skip, the run skips, and for the same reasons.
/// Nothing is installed here but bash and what a script needs to look around.
#[test]
fn a_run_skips_what_its_plan_said_and_says_why() {
    let world = World::new("{}", &[]);
    let bin = world.home("tools");
    for tool in ["bash", "sh", "dirname", "readlink"] {
        std::os::unix::fs::symlink(Path::new("/usr/bin").join(tool), bin.join(tool)).unwrap();
    }
    // A Go somebody else keeps, with nothing installed by it.
    let go = "#!/bin/sh\n[ \"$*\" = 'env GOPATH' ] && echo \"$HOME/go\"\n";
    write_script(&bin.join("go"), go);
    let reasons = |args: &[&str], word: &str| -> Vec<String> {
        let mut command = world.command(Path::new(PORT), "home", args);
        command.env("PATH", &bin);
        let said = ran(&world, command);
        assert_eq!(said.code, Some(0), "{said:?}");
        let skips = said.stdout.lines().filter(|line| line.starts_with("  - "));
        skips.map(|line| line.replacen(word, "", 1)).collect()
    };
    let planned = reasons(&[], " skip (");
    assert_eq!(planned.len(), 30);
    assert_eq!(reasons(&["--apply"], " skipped ("), planned);
    assert!(planned.iter().any(|line| line.contains("gobin") && line.ends_with("no ~/go/bin)")));
}

/// Sends SIGINT to the process group once the module says it is ready, as a
/// terminal does for Ctrl-C, and checks that nothing runs after it.
fn interrupt(manifest: &str, scripts: &[(&str, &str)]) {
    let world = World::new(manifest, scripts);
    let tmp = world.home("tmp");
    let mut command = world.port("home", &["--apply", "--no-self-update"]);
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
    let run = ran(&world, world.port("home", &["--apply", "--no-self-update"]));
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
        skip("no git");
        return;
    }
    let world = World::new("{}", &[("keep.sh", "")]);
    let clone = world.repo();
    let origin = world.home("origin");
    let skipped = |why: &str| format!("devup: self-update skipped ({why})\n");
    let run = |args: &[&str]| {
        let args: Vec<&str> = std::iter::once("--apply").chain(args.iter().copied()).collect();
        ran(&world, world.port("home", &args))
    };

    assert_eq!(run(&[]).stderr, skipped("not a git checkout"));

    git(&world, &origin, &["init", "-q", "-b", "main"]);
    commit(&world, &origin, "one");
    fs::remove_dir_all(&clone).unwrap();
    let (from, to) = (origin.to_str().unwrap(), clone.to_str().unwrap());
    git(&world, &origin, &["clone", "-q", from, to]);

    // Nothing new: silent.
    let same = run(&[]);
    assert_eq!((same.code, same.stderr.as_str()), (Some(0), ""));
    assert!(same.stdout.starts_with("\n== one =="), "{}", same.stdout);

    commit(&world, &origin, "two");
    for (args, vars) in [
        (&["--apply", "--no-self-update"][..], None),
        (&["--list"], None),
        // A plan leaves the checkout alone, however it is asked for.
        (&["--plan"], None),
        (&[], None),
        (&["--apply"], Some(("DEVUP_SELF_UPDATED", "1"))),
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
    let mut command = world.port("home", &["--apply"]);
    command.env("DEVUP_MANIFEST", own);
    assert_eq!(ran(&world, command).stderr, "");
}

/// An ssh that outlives the fetch would read what is typed at the next sudo
/// prompt, so it must be out of the terminal's foreground group and must not
/// be left behind. Ctrl-C reaches only devup then, which ends the fetch.
#[test]
fn a_fetch_is_stopped_with_everything_it_started() {
    if !has("git") {
        skip("no git");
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
    let mut command = world.port("home", &["--apply"]);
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

/// A home with two things worth cleaning, and no tool but a pretend uv. The
/// commands get that folder as their whole `PATH`, so no real package manager
/// is ever asked anything.
fn cluttered() -> (World, std::path::PathBuf) {
    let world = World::new("{}", &[]);
    let home = world.home("home");
    let big = |path: &Path, bytes: usize| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![1; bytes]).unwrap();
    };
    big(&home.join(".cache/thumbnails/large/one.png"), 11_000_000);
    let cache = home.join("uv-cache");
    big(&cache.join("wheels"), 12_000_000);
    fs::write(cache.join(".lock"), "").unwrap();
    let uv = format!(
        "#!/bin/sh\ncase \"$2\" in dir) echo '{0}' ;; clean) /bin/rm -r '{0}' ;; esac\n",
        cache.display()
    );
    write_script(&home.join("bin/uv"), &uv);
    (world, cache)
}

/// `--clean` with `args` in the home of [`cluttered`].
fn clean(world: &World, args: &[&str]) -> Ran {
    let args: Vec<&str> = std::iter::once("--clean").chain(args.iter().copied()).collect();
    let mut command = world.command(Path::new(PORT), "home", &args);
    command.env("PATH", world.home("home").join("bin"));
    ran(world, command)
}

#[test]
fn a_clean_plan_shows_what_could_go_and_removes_nothing() {
    let (world, cache) = cluttered();
    let thumbnails = world.home("home").join(".cache/thumbnails");
    for args in [&[][..], &["--plan"]] {
        let plan = clean(&world, args);
        assert_eq!((plan.code, plan.stderr.as_str()), (Some(0), ""), "{args:?}");
        let lines: Vec<&str> = plan.stdout.lines().collect();
        assert_eq!(lines.len(), 5, "{}", plan.stdout);
        assert_eq!(lines[0], "  uv              12 MB  uv's download cache");
        assert_eq!(lines[1], "  thumbnails      11 MB  file thumbnails");
        assert_eq!(lines[2], "  total           23 MB");
        assert_eq!(
            lines[4],
            "Nothing was removed. To be asked about each: devup --clean --apply (add names to \
             remove just those, unasked)"
        );
    }
    let named = clean(&world, &["thumbnails"]);
    assert!(!named.stdout.contains("uv"), "{}", named.stdout);
    assert!(
        named.stdout.ends_with(
            "\nNothing was removed. To remove these: devup --clean --apply thumbnails\n"
        ),
        "{}",
        named.stdout
    );

    let json = clean(&world, &["--json"]);
    let items: Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(items[0]["name"], "uv");
    assert_eq!(items[0]["what"], "uv's download cache");
    assert!((12_000_000..13_000_000).contains(&items[0]["bytes"].as_u64().unwrap()));
    assert_eq!(items[0]["paths"], serde_json::json!(["$HOME/uv-cache"]));
    assert_eq!(items[0]["command"], "uv cache clean");
    assert_eq!(items[0]["sudo"], false);
    assert_eq!(items[0]["renewable"], true);
    assert_eq!(items[0]["held_by"], serde_json::json!([]));
    assert_eq!(items[1]["name"], "thumbnails");
    assert_eq!(items[1]["command"], Value::Null);
    // Nothing worth a line is an empty list, not an error.
    assert_eq!(clean(&world, &["--json", "npm"]).stdout, "[]\n");
    assert_eq!(clean(&world, &["npm"]).stdout, "nothing worth cleaning\n");

    let unknown = clean(&world, &["attic"]);
    assert_eq!(unknown.code, Some(2));
    assert!(unknown.stderr.starts_with("devup: cannot clean 'attic' (one of: apt, brew, npm, "));
    assert!(cache.join("wheels").exists() && thumbnails.join("large/one.png").exists());
}

#[test]
fn clean_removes_what_is_named_and_asks_nobody() {
    let (world, cache) = cluttered();
    let thumbnails = world.home("home").join(".cache/thumbnails");
    // Without names it asks about each, and here nobody is there to answer.
    let nobody = clean(&world, &["--apply"]);
    assert_eq!(nobody.code, Some(2));
    assert_eq!(nobody.stdout, "");
    assert!(nobody.stderr.contains("name what to remove"), "{}", nobody.stderr);
    assert!(cache.exists() && thumbnails.exists());

    let one = clean(&world, &["--apply", "thumbnails"]);
    assert_eq!((one.code, one.stderr.as_str()), (Some(0), ""), "{one:?}");
    assert!(one.stdout.contains("\nRemoving file thumbnails (11 MB)\n"), "{}", one.stdout);
    assert!(one.stdout.contains("+ rm -r $HOME/.cache/thumbnails\n"), "{}", one.stdout);
    assert!(one.stdout.ends_with("\nfreed 11 MB\n"), "{}", one.stdout);
    assert!(cache.exists() && !thumbnails.exists());

    let other = clean(&world, &["uv", "--apply"]);
    assert_eq!(other.code, Some(0), "{other:?}");
    assert!(other.stdout.contains("+ uv cache clean\n"), "{}", other.stdout);
    assert!(!cache.exists());
    assert_eq!(clean(&world, &["--apply", "uv"]).stdout, "nothing worth cleaning\n");
}

/// uv clears nothing while an app holds its cache. With nobody to quit the
/// app, the cache stays and the exit code says so.
#[test]
#[cfg(target_os = "linux")]
fn a_cache_someone_holds_is_named_and_left_alone() {
    let (world, cache) = cluttered();
    let held = fs::File::open(cache.join(".lock")).unwrap();
    let plan = clean(&world, &["uv"]);
    assert!(plan.stdout.contains("in use by "), "{}", plan.stdout);
    let json: Value = serde_json::from_str(&clean(&world, &["--json", "uv"]).stdout).unwrap();
    assert_eq!(json[0]["held_by"].as_array().unwrap().len(), 1);

    let run = clean(&world, &["--apply", "uv"]);
    assert_eq!(run.code, Some(1), "{run:?}");
    assert!(run.stdout.contains("uv's download cache is in use by:\n"), "{}", run.stdout);
    assert!(run.stdout.contains("\nskipped\n"), "{}", run.stdout);
    assert!(run.stdout.ends_with("\nfreed 0 MB\n"), "{}", run.stdout);
    assert!(cache.exists());

    drop(held);
    assert_eq!(clean(&world, &["--apply", "uv"]).code, Some(0));
    assert!(!cache.exists());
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
    let mut command = world.port("home", &["--apply", "--no-self-update"]);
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
        let help = String::from_utf8_lossy(&help.stdout);
        assert!(help.starts_with(&format!("{name}: keep this machine")), "{help}");
        // The usage lines say what to type, which here is the name alone.
        assert!(help.contains(&format!("\nUsage:\n  {name}   ")), "{help}");
        assert!(help.contains(&format!("\n  {name} --apply go node ")), "{help}");
        let bad = world.command(program, "home", &["--nope"]).output().unwrap();
        let want = format!("{name}: unknown flag '--nope' (see {name} --help)\n");
        assert_eq!(String::from_utf8_lossy(&bad.stderr), want);
    }
}

/// From the one binary the tool is two words, and a hint says both: a bare
/// `restock` need not be on the `PATH`.
#[test]
fn a_hint_says_what_to_type() {
    let world = World::new(r#"{"a": {"requires": "sh", "update": ["true"]}}"#, &[]);
    let pot = world.home("bin").join("stockpot");
    std::os::unix::fs::symlink(PORT, &pot).unwrap();
    let said = |args: &[&str]| {
        let mut command = world.command(&pot, "home", args);
        command.env("DEVUP_DIR", world.repo()).env("PATH", world.home("empty"));
        let output = command.output().unwrap();
        (output.status.code(), String::from_utf8_lossy(&output.stderr).into_owned())
    };
    for (args, hint) in [
        (&["--nope"][..], "restock: unknown flag '--nope' (see stockpot restock --help)\n"),
        (&["--json", "--apply"], "(see stockpot restock --help)\n"),
        (&["nope"], "restock: unknown module 'nope' (see stockpot restock --list)\n"),
        (&["--clean", "--apply"], "name what to remove (see stockpot restock --clean)\n"),
    ] {
        let (code, stderr) = said(args);
        assert_eq!(code, Some(2), "{args:?}: {stderr}");
        assert!(stderr.ends_with(hint), "{args:?}: {stderr}");
    }
}

/// A word of the command line can come from a script or a link somebody was
/// sent. What it says back is the word without anything that steers a terminal.
#[test]
fn a_word_it_does_not_know_is_said_back_plain() {
    let world = World::new(r#"{"a": {"requires": "sh", "update": ["true"]}}"#, &[]);
    for (word, want) in [
        ("--no\u{1b}[2Jpe", "devup: unknown flag '--no[2Jpe' (see devup --help)\n"),
        (
            "no\u{1b}]52;c;eA==\u{7}pe",
            "devup: unknown module 'no]52;c;eA==pe' (see devup --list)\n",
        ),
    ] {
        let mut command = world.command(Path::new(PORT), "home", &[word]);
        command.env("DEVUP_DIR", world.repo()).env("PATH", world.home("empty"));
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{word:?}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), want);
    }
}
