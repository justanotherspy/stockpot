//! `freeze`, `thaw` and `stove` as someone runs them, with a real restic, a
//! made-up home directory and a stand-in for fwupdmgr.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)] // test helpers

use std::{
    collections::BTreeMap,
    fs,
    io::Write as _,
    os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const PASS: &str = "correct horse battery staple";

/// A home directory, and a PATH with only what is put on it.
struct World {
    root: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        let world = Self { root: tempfile::tempdir().unwrap() };
        fs::create_dir_all(world.home()).unwrap();
        fs::create_dir_all(world.path("bin")).unwrap();
        for tool in ["df", "script", "sh", "bash", "cat"] {
            let real = ["/usr/bin", "/bin"].map(|d| Path::new(d).join(tool));
            let real = real.iter().find(|p| p.exists()).unwrap();
            symlink(real, world.path("bin").join(tool)).unwrap();
        }
        world.tool("apt-mark", "echo some-package");
        world.tool("lsblk", "echo ext4; echo crypto_LUKS");
        world.power(true, 90);
        world
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn home(&self) -> PathBuf {
        self.path("home")
    }

    fn tool(&self, name: &str, body: &str) {
        let file = self.path("bin").join(name);
        fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn power(&self, plugged: bool, charge: u8) {
        let root = self.path("sysroot/sys/class/power_supply");
        for (dir, files) in [
            ("AC", vec![("type", "Mains".into()), ("online", u8::from(plugged).to_string())]),
            ("BAT0", vec![("type", "Battery".into()), ("capacity", charge.to_string())]),
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
            for (name, text) in files {
                fs::write(root.join(dir).join(name), text + "\n").unwrap();
            }
        }
    }

    fn write(&self, file: &str, text: &str, mode: u32) {
        let path = self.home().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn dress(&self, command: &mut Command) {
        let restic = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tools/restic");
        assert!(restic.is_file(), "no restic to test with: run `just tools`");
        command
            .env_clear()
            .env("PATH", self.path("bin"))
            .env("HOME", self.home())
            .env("STOCKPOT_RESTIC", restic)
            .env("STOCKPOT_ROOT", self.path("sysroot"))
            // Meant for some other backup: must not be used.
            .env("RESTIC_PASSWORD", "wrong")
            .env("RESTIC_REPOSITORY", "/nonexistent")
            .current_dir(self.home());
    }

    /// Runs stockpot with `input` on a pipe.
    fn run(&self, args: &[&str], input: &str) -> Ran {
        let mut command = Command::new(env!("CARGO_BIN_EXE_stockpot"));
        command.args(args);
        self.dress(&mut command);
        feed(command, input)
    }

    /// Runs stockpot in a terminal, with `input` typed into it.
    fn typed(&self, args: &str, input: &str) -> Ran {
        let mut command = Command::new(self.path("bin/script"));
        let line = format!("{} {args}", env!("CARGO_BIN_EXE_stockpot"));
        command.args(["--quiet", "--return", "--command", &line, "/dev/null"]);
        self.dress(&mut command);
        command.env("SHELL", "/bin/sh");
        feed(command, input)
    }

    fn freeze(&self, args: &[&str]) -> Ran {
        self.run(&[&["freeze", "--yes", "--passphrase-stdin"], args].concat(), PASS)
    }

    fn thaw(&self, args: &[&str]) -> Ran {
        self.run(&[&["thaw", "--yes", "--passphrase-stdin"], args].concat(), PASS)
    }
}

struct Ran {
    ok: bool,
    text: String,
}

impl Ran {
    #[track_caller]
    fn good(self) -> String {
        assert!(self.ok, "{}", self.text);
        self.text
    }

    #[track_caller]
    fn bad(self) -> String {
        assert!(!self.ok, "{}", self.text);
        self.text
    }
}

fn feed(mut command: Command, input: &str) -> Ran {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program that needs no input may be gone already.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&stdout) + String::from_utf8_lossy(&stderr);
    Ran { ok: status.success(), text: text.into_owned() }
}

/// Everything under `dir`: mode, and the contents or where a link leads.
fn tree(dir: &Path) -> BTreeMap<PathBuf, (u32, i64, Vec<u8>)> {
    let mut found = BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            let meta = path.symlink_metadata().unwrap();
            let what = if meta.is_dir() {
                pending.push(path.clone());
                b"dir".to_vec()
            } else if meta.is_symlink() {
                fs::read_link(&path).unwrap().into_os_string().into_encoded_bytes()
            } else {
                fs::read(&path).unwrap()
            };
            let rel = path.strip_prefix(dir).unwrap().to_path_buf();
            found.insert(rel, (meta.mode(), meta.mtime(), what));
        }
    }
    found
}

/// A home directory with something in every corner that can go wrong.
fn furnished() -> World {
    let world = World::new();
    world.write("Documents/plan.txt", "a plan that must not be readable outside", 0o644);
    world.write("Documents/odd [1] *$HOME\\ name ", "odd", 0o640);
    world.write("Documents/Cache/mine", "a folder of mine", 0o644);
    world.write("Documents/run.sh", "#!/bin/sh\n", 0o755);
    fs::create_dir(world.home().join("Documents/empty")).unwrap();
    symlink("plan.txt", world.home().join("Documents/link")).unwrap();
    symlink("/nowhere", world.home().join("Documents/broken")).unwrap();
    world.write(".ssh/id_test", "not a key", 0o600);
    fs::set_permissions(world.home().join(".ssh"), fs::Permissions::from_mode(0o700)).unwrap();
    world.write(".bashrc", "alias x=y", 0o644);
    world.write(".config/app/settings", "dark", 0o600);
    world.write(".config/app/Cache/blob", "again", 0o600);
    world.write(".config/chromium/Default/Bookmarks", "{}", 0o600);
    world.write(".cache/thing", "again", 0o644);
    world.write("repos/tool/Cargo.toml", "", 0o644);
    world.write("repos/tool/src/main.rs", "uncommitted work", 0o644);
    world.write("repos/tool/target/debug/tool", "again", 0o755);
    world.write("repos/tool/.git/refs/heads/node_modules/x", "a branch", 0o644);
    world.write("repos/site/node_modules/lib/index.js", "again", 0o644);
    world.write("Loose/file", "nobody asked", 0o644);
    world
}

#[test]
fn everything_comes_back_as_it_was() {
    let world = furnished();
    let before = tree(&world.home());
    let said = world.freeze(&["--to", "~/safe"]).good();
    assert!(said.contains("complete and checked"), "{said}");
    assert!(said.contains("~/repos/tool/target") && said.contains("~/.cache"), "{said}");
    assert!(said.contains("~/Loose"), "{said}");
    assert!(!said.contains(PASS), "{said}");

    world.thaw(&["--to", "~/back"]).good();
    let mut after = tree(&world.home().join("back"));
    // What stockpot wrote itself: the package lists, and folders for them.
    after.retain(|path, _| !path.starts_with(".local"));
    let skipped =
        [".cache", ".config/app/Cache", "repos/tool/target", "repos/site/node_modules", "Loose"];
    // Writing the choices touched the folder's time.
    let settle = |mut tree: BTreeMap<PathBuf, (u32, i64, Vec<u8>)>| {
        tree.entry(".config".into()).and_modify(|entry| entry.1 = 0);
        tree.retain(|path, _| !path.starts_with(".config/stockpot"));
        tree
    };
    let expected: BTreeMap<_, _> = before
        .into_iter()
        .filter(|(path, _)| !skipped.iter().any(|skip| path.starts_with(skip)))
        .collect();
    assert_eq!(settle(after), settle(expected));
    let list = world.home().join("back/.local/state/stockpot/packages/apt-mark.txt");
    assert_eq!(fs::read_to_string(list).unwrap(), "# apt-mark showmanual\nsome-package\n");
}

#[test]
fn nothing_in_the_folder_gives_anything_away() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents,keys"]).good();
    for (path, (mode, _, bytes)) in tree(&world.home().join("safe")) {
        let hay = [path.as_os_str().as_encoded_bytes(), &bytes].concat();
        for needle in ["plan", "not a key", "id_test", "Documents", PASS] {
            let hit = hay.windows(needle.len()).any(|w| w == needle.as_bytes());
            assert!(!hit, "{needle} is in {}", path.display());
        }
        assert_eq!(mode & 0o002, 0, "{}", path.display());
    }
    // Nor does anything stockpot remembers hold the passphrase.
    for (path, (_, _, bytes)) in tree(&world.home()) {
        let hit = bytes.windows(PASS.len()).any(|w| w == PASS.as_bytes());
        assert!(!hit, "{}", path.display());
    }
}

#[test]
fn a_part_comes_back_alone_and_existing_files_are_kept() {
    let world = furnished();
    world.freeze(&["--to", "~/safe"]).good();

    world.thaw(&["keys", "Documents/run.sh", "--to", "~/part"]).good();
    let part = tree(&world.home().join("part"));
    let files: Vec<_> = part.keys().map(|p| p.display().to_string()).collect();
    assert_eq!(files, [".ssh", ".ssh/id_test", "Documents", "Documents/run.sh"]);
    assert_eq!(part[Path::new(".ssh")].0 & 0o777, 0o700);

    // config without the browser inside it.
    world.thaw(&["config", "--to", "~/conf"]).good();
    assert!(world.home().join("conf/.config/app/settings").exists());
    assert!(!world.home().join("conf/.config/chromium").exists());

    let run = world.home().join("Documents/run.sh");
    fs::write(&run, "newer").unwrap();
    let said = world.run(&["thaw", "documents", "--to", "~", "--passphrase-stdin"], PASS).bad();
    assert!(said.contains("already there") && said.contains("nothing was changed"), "{said}");
    let said = world.thaw(&["documents", "--to", "~", "--plan"]).good();
    assert!(said.contains("Nothing was changed"), "{said}");
    fs::remove_file(world.home().join("Documents/plan.txt")).unwrap();
    let said = world.thaw(&["documents", "--to", "~"]).good();
    assert!(said.contains("were kept as they are"), "{said}");
    assert_eq!(fs::read_to_string(&run).unwrap(), "newer");
    assert!(world.home().join("Documents/plan.txt").exists());
    world.thaw(&["documents", "--to", "~", "--overwrite"]).good();
    assert_eq!(fs::read_to_string(&run).unwrap(), "#!/bin/sh\n");

    // A link where the backup has a folder is never replaced.
    fs::create_dir_all(world.home().join("linked/elsewhere")).unwrap();
    symlink("elsewhere", world.home().join("linked/Documents")).unwrap();
    let said = world.thaw(&["--to", "~/linked", "--overwrite"]).bad();
    assert!(said.contains("in the way"), "{said}");
    assert!(world.home().join("linked/Documents").is_symlink());
}

#[test]
fn the_choices_are_remembered_and_a_second_run_adds_to_the_first() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents", "--include", "~/Loose"]).good();
    world.write("Documents/later", "later", 0o644);
    let said = world.freeze(&[]).good();
    assert!(said.contains("Going in: documents, ~/Loose"), "{said}");
    let said = world.thaw(&["--list"]).good();
    assert_eq!(said.matches("  documents\n").count(), 2, "{said}");
    world.thaw(&["--to", "~/back"]).good();
    assert!(world.home().join("back/Loose/file").exists());
    assert!(world.home().join("back/Documents/later").exists());
    assert!(!world.home().join("back/.ssh").exists());
}

/// What a download from an online drive does: other permissions, and folders
/// with nothing in them gone.
#[test]
fn a_folder_that_was_downloaded_again_still_opens() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    let new = World::new();
    let copy = new.home().join("copy");
    for (path, (_, _, bytes)) in tree(&world.home().join("safe")) {
        if bytes != b"dir" {
            fs::create_dir_all(copy.join(&path).parent().unwrap()).unwrap();
            fs::write(copy.join(&path), bytes).unwrap();
        }
    }
    new.thaw(&["--from", "~/copy", "--to", "~/back"]).good();
    assert!(new.home().join("back/Documents/plan.txt").exists());
}

#[test]
fn a_plan_changes_nothing() {
    let world = furnished();
    let before = tree(&world.home());
    let said = world.run(&["freeze", "--plan"], "").good();
    assert!(said.contains("[x] documents"), "{said}");
    assert!(said.contains("Nothing was changed"), "{said}");
    assert_eq!(tree(&world.home()), before);
}

#[test]
fn what_cannot_work_is_refused_before_anything_is_written() {
    let world = furnished();
    let before = tree(&world.home());
    let refused = |args: &[&str], input: &str, why: &str| {
        let said = world.run(args, input).bad();
        assert!(said.contains(why), "{said}");
        assert_eq!(tree(&world.home()), before, "{args:?}");
    };
    let yes = ["freeze", "--yes", "--passphrase-stdin"];
    refused(&["freeze"], "", "no terminal");
    refused(&yes, "short\n", "at least 12");
    refused(&yes, "", "empty");
    refused(&[&yes[..], &["--to", "~/Loose"]].concat(), PASS, "other files");
    refused(&[&yes[..], &["--to", "~"]].concat(), PASS, "folder of its own");
    refused(&[&yes[..], &["--groups", "nope"]].concat(), PASS, "no group 'nope'");
    refused(&[&yes[..], &["--include", "/etc"]].concat(), PASS, "outside the home");
    refused(&["thaw"], "", "--from");
}

#[test]
fn damage_and_a_wrong_passphrase_are_noticed() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    let record = world.home().join(".local/state/stockpot/freeze.json");
    let first = fs::read_to_string(&record).unwrap();
    let wrong = ["thaw", "--yes", "--passphrase-stdin", "--to", "~/back"];
    assert!(world.run(&wrong, "not the passphrase").bad().contains("does not open"));

    let data = world.home().join("safe/repo/data");
    let pack = tree(&data).into_iter().max_by_key(|(_, (_, _, bytes))| bytes.len()).unwrap().0;
    let pack = data.join(pack);
    let mut bytes = fs::read(&pack).unwrap();
    bytes[10] ^= 1;
    fs::set_permissions(&pack, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&pack, bytes).unwrap();
    world.freeze(&[]).bad();
    assert_eq!(fs::read_to_string(&record).unwrap(), first, "a bad backup was recorded as good");
}

#[test]
fn an_unreadable_file_is_named() {
    let world = furnished();
    world.write("Documents/locked", "x", 0o000);
    if fs::read(world.home().join("Documents/locked")).is_ok() {
        return; // root reads everything
    }
    let said = world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    assert!(said.contains("NOT in it") && said.contains("Documents/locked"), "{said}");
    let said = world.run(&["doctor"], "").text;
    assert!(said.contains("without 1 unreadable"), "{said}");
}

#[test]
fn a_name_that_is_not_utf8_does_not_stop_the_rest() {
    use std::os::unix::ffi::OsStrExt as _;
    let world = furnished();
    let odd = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
    let skipped = std::ffi::OsStr::from_bytes(b"d\xe9p");
    fs::write(world.home().join("Documents").join(odd), "odd").unwrap();
    let project = world.home().join("repos").join(skipped);
    fs::create_dir_all(project.join("node_modules/x")).unwrap();
    fs::write(project.join("main.js"), "mine").unwrap();
    world.freeze(&["--to", "~/safe"]).good();
    let said = world.thaw(&["--to", "~/back"]).good();
    assert!(said.contains("not UTF-8"), "{said}");
    let back = world.home().join("back");
    assert_eq!(fs::read_to_string(back.join("Documents").join(odd)).unwrap(), "odd");
    assert!(back.join("repos").join(skipped).join("main.js").exists());
    assert!(!back.join("repos").join(skipped).join("node_modules").exists());
}

#[test]
fn a_backup_from_the_future_is_not_the_newest() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    let mut restic = Command::new("restic");
    world.dress(&mut restic);
    let program = restic.get_envs().find(|(k, _)| *k == "STOCKPOT_RESTIC").unwrap().1.unwrap();
    let mut restic = Command::new(program);
    let done = restic
        .args([
            "backup",
            "--tag",
            &format!("home={}", world.home().display()),
            "--time",
            "2099-01-01 00:00:00",
            "--repo",
        ])
        .arg(world.home().join("safe/repo"))
        .arg(world.home().join("Loose"))
        .env("RESTIC_PASSWORD", PASS)
        .env("HOME", world.home())
        .output()
        .unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    let said = world.thaw(&["--to", "~/back"]).good();
    assert!(said.contains("in the future"), "{said}");
    assert!(world.home().join("back/Documents/plan.txt").exists());
    assert!(!world.home().join("back/Loose").exists());
}

#[test]
fn nothing_to_back_up_leaves_no_folder_behind() {
    let world = World::new();
    let said = world.freeze(&["--to", "~/safe", "--groups", "documents"]).bad();
    assert!(said.contains("nothing of that to back up"), "{said}");
    assert!(!world.home().join("safe").exists());
}

/// A cargo or npm named by the checkout someone stands in must not run.
#[test]
fn package_lists_are_made_from_the_home_directory() {
    let world = furnished();
    world.tool("cargo", "pwd");
    let mut command = Command::new(env!("CARGO_BIN_EXE_stockpot"));
    command.args(["freeze", "--yes", "--passphrase-stdin", "--to", "~/safe"]);
    world.dress(&mut command);
    command.current_dir(world.home().join("repos/tool"));
    feed(command, PASS).good();
    let list = world.home().join(".local/state/stockpot/packages/cargo.txt");
    let list = fs::read_to_string(list).unwrap();
    let home = world.home().canonicalize().unwrap();
    assert_eq!(list.lines().last(), home.to_str(), "{list}");
}

const FWUPD: &str = r#"
echo "$*" >> "$HOME/../fwupd.log"
case "$*" in
  *get-updates*--json*) cat <<'END'
{"Devices": [
  {"DeviceId": "aa11", "Name": "Engine", "Version": "1.0", "Flags": ["require-ac", "needs-reboot"],
   "Releases": [{"Version": "1.2"}]},
  {"DeviceId": "bb22", "Name": "Reader", "Version": "5", "Flags": [], "Releases": [{"Version": "6"}]}
]}
END
  ;;
  *get-updates*) printf '├─Engine:\n│ │   Device ID:  aa11\n│ │   New version: 1.2\n│ │   Urgency:  High\n' ;;
  update*) echo "updating $2" ;;
esac
"#;

fn stove() -> World {
    let world = World::new();
    world.tool("fwupdmgr", FWUPD);
    world.write("Documents/a", "a", 0o644);
    world
}

fn installed(world: &World) -> Vec<String> {
    let log = fs::read_to_string(world.path("fwupd.log")).unwrap_or_default();
    log.lines()
        .filter(|line| !line.starts_with("get-updates"))
        .map(|line| line.split(' ').take(2).collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn the_stove_shows_updates_and_installs_none() {
    let world = stove();
    let before = tree(&world.home());
    for args in [&["stove"][..], &["stove", "--plan"]] {
        let said = world.run(args, "").good();
        assert!(said.contains("Engine  1.0 -> 1.2"), "{said}");
        assert!(said.contains("urgency High, needs a restart, needs the charger"), "{said}");
        assert!(said.contains("urgency unknown, installs right away"), "{said}");
        assert!(said.contains("LUKS") && said.contains("no backup yet"), "{said}");
    }
    assert_eq!(tree(&world.home()), before);
    assert!(world.run(&["stove", "--apply"], "y\ny\ny\n").bad().contains("terminal"));
    assert!(installed(&world).is_empty());
}

#[test]
fn firmware_waits_for_power_a_backup_and_a_yes() {
    let world = stove();
    world.power(false, 90);
    assert!(world.typed("stove --apply engine", "").bad().contains("charger"));
    // The other one does not need the charger, but it does need a backup.
    let said = world.typed("stove --apply reader", "n\nn\n").bad();
    assert!(said.contains("WITHOUT a backup"), "{said}");
    world.power(true, 10);
    assert!(world.typed("stove --apply reader", "").bad().contains("30%"));
    world.power(true, 90);

    // One that leaves out something usual is not enough by itself.
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    let said = world.typed("stove --apply engine", "n\nn\n").bad();
    assert!(said.contains("does not have your config"), "{said}");
    world.freeze(&["--groups", "documents,config"]).good();
    // A backup on the same disk needs a copy elsewhere.
    let said = world.typed("stove --apply engine", "n\n").bad();
    assert!(said.contains("somewhere else"), "{said}");
    // Enter alone is not a yes to installing.
    let said = world.typed("stove --apply engine", "y\n\n").bad();
    assert!(said.contains("passphrase") && said.contains("nothing was changed"), "{said}");
    assert!(installed(&world).is_empty());

    // Two on offer, the second switched off.
    let said = world.typed("stove --apply", "2\n\ny\ny\n").good();
    assert!(said.contains("restart when you are ready"), "{said}");
    assert_eq!(installed(&world), ["update aa11"]);
}

#[test]
fn the_stove_makes_the_backup_it_asks_for() {
    let world = stove();
    // Yes to a backup, the usual groups, a folder, the passphrase twice, a
    // copy exists, and yes to the update.
    let typed = format!("y\n\n~/safe\n{PASS}\n{PASS}\ny\ny\n");
    let said = world.typed("stove --apply reader", &typed).good();
    assert!(said.contains("complete and checked"), "{said}");
    // The terminal shows what was typed ahead. Nothing may show it later.
    let (_, after) = said.split_once("New passphrase").unwrap();
    assert!(!after.contains(PASS), "{said}");
    assert_eq!(installed(&world), ["update bb22"]);
    world.thaw(&["--to", "~/back"]).good();
    assert!(world.home().join("back/Documents/a").exists());
}

/// restock says what it leaves alone, and leaves it alone.
#[test]
fn restock_mentions_firmware_and_the_backup_and_touches_neither() {
    let world = stove();
    world.write(
        ".config/stockpot/devup.json",
        r#"{"ok": {"requires": [], "update": ["true"]}}"#,
        0o644,
    );
    let restock = |args: &str| {
        let line = format!("RESTOCK_ANY_OS=1 {} restock {args}", env!("CARGO_BIN_EXE_stockpot"));
        let mut command = Command::new(world.path("bin/sh"));
        command.args(["-c", &line]);
        world.dress(&mut command);
        feed(command, "").good()
    };
    // Under a plan of everything, and under a run of everything.
    for args in ["", "--plan", "--apply", "--apply --no-self-update"] {
        let said = restock(args);
        assert!(said.contains("firmware  2 waiting, 1 urgent (stockpot stove)"), "{args}: {said}");
        assert!(said.contains("backup    none yet (stockpot freeze)"), "{args}: {said}");
    }
    // A plan still ends with how to run it, after those two lines.
    let plan = restock("");
    let (rows, last) = plan.trim_end().rsplit_once('\n').unwrap();
    assert!(rows.contains("backup    none yet"), "{plan}");
    assert_eq!(last, "Nothing was changed. To run this plan: stockpot restock --apply");
    assert!(!restock("ok").contains("firmware"));
    assert!(!restock("--apply ok").contains("firmware"));
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    assert!(restock("").contains("backup    checked just now, without config"));
    world.freeze(&["--groups", "documents,config"]).good();
    let said = restock("");
    assert!(said.contains("backup    checked just now\n"), "{said}");
    assert!(installed(&world).is_empty());
}
