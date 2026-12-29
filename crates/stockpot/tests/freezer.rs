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
        for tool in ["df", "script", "sh", "bash", "cat", "rm"] {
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
            .env("STOCKPOT_WSL", "0")
            .env("STOCKPOT_MAC", "0")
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
        self.run(&[&["freeze", "--apply", "--passphrase-stdin"], args].concat(), PASS)
    }

    fn thaw(&self, args: &[&str]) -> Ran {
        self.run(&[&["thaw", "--apply", "--passphrase-stdin"], args].concat(), PASS)
    }

    /// A `secret-tool` that keeps one secret in a file outside the home
    /// directory, and writes down how it was called.
    fn keyring(&self) {
        self.tool(
            "secret-tool",
            r#"echo "$*" >> "$HOME/../keyring.log"
case "$1" in
  store) cat > "$HOME/../kept" ;;
  lookup) [ -f "$HOME/../kept" ] || exit 1; cat "$HOME/../kept" ;;
  clear) rm -f "$HOME/../kept" ;;
esac"#,
        );
    }

    fn json(&self, args: &[&str], input: &str) -> serde_json::Value {
        let said = self.run(args, input).good();
        let read = serde_json::from_str(&said);
        assert!(read.is_ok(), "{said}");
        read.unwrap()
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
    let mut text = String::from_utf8_lossy(&stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&stderr));
    Ran { ok: status.success(), text }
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

/// The first backup into a new folder inside something it backs up does not
/// take the folder it is writing into, and the plan says so.
#[test]
fn a_first_backup_into_a_folder_it_backs_up_leaves_itself_out() {
    let world = furnished();
    let to = ["--to", "~/Documents/safe", "--groups", "documents"];
    let plan = world.json(&[&["freeze", "--json"], &to[..]].concat(), "");
    let own = plan["skipped"].as_array().unwrap().iter().find(|s| s["why"] == "the backup itself");
    assert_eq!(own.map(|own| &own["paths"][0]), Some(&"~/Documents/safe".into()), "{plan}");
    world.freeze(&to).good();
    world.thaw(&["--to", "~/back"]).good();
    assert!(world.home().join("back/Documents/plan.txt").exists());
    assert!(!world.home().join("back/Documents/safe").exists(), "the backup is in the backup");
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
fn a_part_comes_back_alone() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents,keys"]).good();

    world.thaw(&["keys", "Documents/run.sh", "--to", "~/part"]).good();
    let part = tree(&world.home().join("part"));
    let files: Vec<_> = part.keys().map(|p| p.display().to_string()).collect();
    assert_eq!(files, [".ssh", ".ssh/id_test", "Documents", "Documents/run.sh"]);
    assert_eq!(part[Path::new(".ssh")].0 & 0o777, 0o700);
}

/// config is a group of its own, and the browser is not in it.
#[test]
fn a_group_comes_back_without_what_another_group_holds() {
    let world = furnished();
    world.freeze(&["--to", "~/safe"]).good();
    world.thaw(&["config", "--to", "~/conf"]).good();
    assert!(world.home().join("conf/.config/app/settings").exists());
    assert!(!world.home().join("conf/.config/chromium").exists());
}

/// A backup of the documents, after which one file changed and one is gone.
fn changed_since() -> (World, PathBuf) {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    let run = world.home().join("Documents/run.sh");
    fs::write(&run, "newer").unwrap();
    fs::remove_file(world.home().join("Documents/plan.txt")).unwrap();
    (world, run)
}

/// The plan says what is in the way and how to go on, and restores nothing.
/// `--plan` is the name of what happens without it (the other plans here go
/// without).
#[test]
fn a_restore_plan_says_what_is_kept_and_restores_nothing() {
    let (world, run) = changed_since();
    let plan = ["thaw", "documents", "--to", "~", "--passphrase-stdin", "--plan"];
    let said = world.run(&plan, PASS).good();
    assert!(said.contains("already there") && said.contains("kept as they are"), "{said}");
    let how = "Nothing was changed. stockpot thaw --apply --to ~ --passphrase-stdin documents";
    assert!(said.contains(how), "{said}");
    assert!(!world.home().join("Documents/plan.txt").exists(), "a plan restored a file");
    assert_eq!(fs::read_to_string(&run).unwrap(), "newer");
}

/// What is already there is kept, and what is missing comes back.
#[test]
fn existing_files_are_kept() {
    let (world, run) = changed_since();
    let said = world.thaw(&["documents", "--to", "~"]).good();
    assert!(said.contains("were kept as they are"), "{said}");
    assert_eq!(fs::read_to_string(&run).unwrap(), "newer");
    assert!(world.home().join("Documents/plan.txt").exists());
}

/// The plan of a restore with --overwrite says what would go, and keeps it.
#[test]
fn a_plan_to_replace_files_says_which_and_replaces_none() {
    let (world, run) = changed_since();
    let plan = ["thaw", "documents", "--to", "~", "--overwrite", "--passphrase-stdin"];
    let said = world.run(&plan, PASS).good();
    assert!(said.contains("they are REPLACED by the ones from the backup"), "{said}");
    assert_eq!(fs::read_to_string(&run).unwrap(), "newer");
    let plan = world.json(&[&plan[..], &["--json"]].concat(), PASS);
    assert_eq!((&plan["overwrite"], &plan["to"]), (&true.into(), &"~".into()));
    assert!(plan["taken"].as_u64().unwrap() > 0 && plan["items"][0] == "documents", "{plan}");
    assert_eq!(fs::read_to_string(&run).unwrap(), "newer");
}

/// Replacing what is there takes --overwrite.
#[test]
fn existing_files_are_replaced_only_when_asked() {
    let (world, run) = changed_since();
    world.thaw(&["documents", "--to", "~", "--overwrite"]).good();
    assert_eq!(fs::read_to_string(&run).unwrap(), "#!/bin/sh\n");
}

/// A link where the backup has a folder is never replaced.
#[test]
fn a_link_in_the_way_is_never_replaced() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    fs::create_dir_all(world.home().join("linked/elsewhere")).unwrap();
    symlink("elsewhere", world.home().join("linked/Documents")).unwrap();
    let said = world.thaw(&["--to", "~/linked", "--overwrite"]).bad();
    assert!(said.contains("in the way"), "{said}");
    assert!(world.home().join("linked/Documents").is_symlink());
    // The plan says so too, before anyone tries.
    let plan = ["thaw", "--to", "~/linked", "--overwrite", "--passphrase-stdin"];
    let said = world.run(&plan, PASS).good();
    assert!(said.contains("--apply would stop") && said.contains("in the way"), "{said}");
}

/// Two backups into one folder, the second with the choices of the first and
/// one more file.
fn backed_up_twice() -> World {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents", "--include", "~/Loose"]).good();
    world.write("Documents/later", "later", 0o644);
    let said = world.freeze(&[]).good();
    assert!(said.contains("Going in: documents, ~/Loose"), "{said}");
    world
}

#[test]
fn the_choices_are_remembered_and_a_second_run_adds_to_the_first() {
    let world = backed_up_twice();
    let list = world.json(&["thaw", "--list", "--json", "--passphrase-stdin"], PASS);
    assert_eq!(list["backups"].as_array().unwrap().len(), 2);
    assert_eq!(list["backups"][1]["id"], list["chosen"]);
    assert_eq!(list["inside"][0]["name"], "documents");
}

#[test]
fn the_newest_backup_is_the_one_that_comes_back() {
    let world = backed_up_twice();
    world.thaw(&["--to", "~/back"]).good();
    assert!(world.home().join("back/Loose/file").exists());
    assert!(world.home().join("back/Documents/later").exists());
    assert!(!world.home().join("back/.ssh").exists());
}

#[test]
fn the_backups_in_a_folder_are_listed() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    let said = world.run(&["thaw", "--list", "--passphrase-stdin"], PASS).good();
    assert!(said.contains("Backups, the newest last:\n> "), "{said}");
    assert_eq!(said.matches("  documents\n").count(), 1, "{said}");
    assert!(said.contains(", by group:\n  documents "), "{said}");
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
    for args in [&["freeze"][..], &["freeze", "--plan"]] {
        let said = world.run(args, "").good();
        assert!(said.contains("[x] documents"), "{said}");
        assert!(said.contains("Where        ~/stockpot-backup (new"), "{said}");
        assert!(said.contains("Passphrase   you choose one"), "{said}");
        assert!(said.contains("In no group, so NOT going in"), "{said}");
        // What is only made when the backup starts is named, since no count has it.
        let lists = ", and the lists of installed packages, written when the backup starts.";
        assert!(said.contains(lists), "{said}");
        let last = said.trim_end().lines().last().unwrap();
        assert_eq!(last, "Nothing was changed. stockpot freeze --apply makes this backup.");
    }
    let said = world.run(&["freeze", "--groups", "keys", "--to", "~/my safe"], "").good();
    let how = "stockpot freeze --apply --groups keys --to '~/my safe' makes this backup.";
    assert!(said.contains(how) && said.contains("Going in: keys."), "{said}");
    assert!(!said.contains("lists of installed packages, written"), "{said}");

    let plan = world.json(&["freeze", "--json"], "");
    assert_eq!(plan["to"], "~/stockpot-backup");
    assert_eq!(plan["place"]["state"], "new");
    assert_eq!(plan["command"], "stockpot freeze --apply");
    assert_eq!(plan["blocked"].as_array().unwrap().len(), 0);
    let documents = &plan["groups"].as_array().unwrap()[0];
    assert_eq!((&documents["name"], &documents["chosen"]), (&"documents".into(), &true.into()));
    assert!(plan["bytes"].as_u64().unwrap() > 0 && plan["restic"] == true, "{plan}");
    assert!(world.run(&["freeze", "--json", "--apply"], "").bad().contains("cannot be used with"));
    assert_eq!(tree(&world.home()), before);
}

/// A drive that is not plugged in is said in the plan, and stops a backup
/// before it asks or writes anything.
#[test]
fn a_backup_folder_that_is_away_is_said_plainly() {
    let world = furnished();
    world.freeze(&["--to", "~/drive/safe", "--groups", "documents"]).good();
    fs::rename(world.home().join("drive"), world.path("unplugged")).unwrap();
    let before = tree(&world.home());

    let said = world.run(&["freeze"], "").good();
    assert!(said.contains("Where        ~/drive/safe (away: the folder is not there"), "{said}");
    assert!(said.contains("--apply would stop: the backup folder ~/drive/safe is away"), "{said}");
    assert!(said.contains("Plug its drive in, or name a folder with --to DIR"), "{said}");
    assert!(said.contains("(the same one starts a new backup there)"), "{said}");
    assert!(!said.contains("Free there"), "{said}");
    let plan = world.json(&["freeze", "--json"], "");
    assert_eq!(plan["place"]["state"], "away");

    // No passphrase is read: the run stops before it would be.
    let said = world.run(&["freeze", "--apply"], "").bad();
    assert!(said.contains("is away") && said.contains("Nothing was changed"), "{said}");
    let said = world.run(&["freeze", "--apply", "--when-there"], "").good();
    assert!(said.contains("so no backup was made this time"), "{said}");
    let said = world.run(&["thaw", "--passphrase-stdin"], PASS).bad();
    assert!(said.contains("the backup folder ~/drive/safe is away"), "{said}");
    assert_eq!(tree(&world.home()), before, "something was written with the folder away");
}

/// Nothing is mounted where the drive goes: the free space there is that of
/// another disk, and no folder is started in its place.
#[test]
fn a_drive_that_is_not_there_has_no_free_space() {
    let world = furnished();
    let to = "/media/no-such-drive/backup";
    let said = world.run(&["freeze", "--to", to], "").good();
    assert!(said.contains("its drive is not plugged in"), "{said}");
    assert!(!said.contains("Free there") && !said.contains("the same one"), "{said}");
    assert!(world.json(&["freeze", "--json", "--to", to], "")["free"].is_null());
    assert!(world.run(&["freeze", "--to", "~/safe"], "").good().contains("Free there"));
}

/// Back in, the same command goes on where it was.
#[test]
fn a_folder_that_comes_back_is_used_again() {
    let world = furnished();
    world.freeze(&["--to", "~/drive/safe", "--groups", "documents"]).good();
    fs::rename(world.home().join("drive"), world.path("unplugged")).unwrap();
    let said = world.run(&["freeze", "--apply", "--when-there"], "").good();
    assert!(said.contains("so no backup was made this time"), "{said}");
    fs::rename(world.path("unplugged"), world.home().join("drive")).unwrap();
    // While it was away, a link took the place of the note in it.
    let how = world.home().join("drive/safe/HOW-TO-RESTORE.txt");
    fs::write(world.path("elsewhere"), "not stockpot's").unwrap();
    fs::remove_file(&how).unwrap();
    symlink(world.path("elsewhere"), &how).unwrap();
    let said = world.freeze(&["--when-there"]).good();
    assert!(said.contains("(a backup is there, and this adds to it)"), "{said}");
    assert!(said.contains("complete and checked"), "{said}");
    // The note is written beside the link and moved over it, never through it.
    assert_eq!(fs::read_to_string(world.path("elsewhere")).unwrap(), "not stockpot's");
    assert!(how.symlink_metadata().unwrap().is_file());
    assert!(fs::read_to_string(&how).unwrap().contains("stockpot thaw"));
}

/// Named again while it is away, the folder is made new: that is how a
/// person says they mean it. The plan decides it, and a backup into a new
/// folder is what every first backup here is.
#[test]
fn a_folder_named_again_while_it_is_away_is_made_new() {
    let world = furnished();
    world.freeze(&["--to", "~/drive/safe", "--groups", "documents"]).good();
    fs::rename(world.home().join("drive"), world.path("unplugged")).unwrap();
    let said = world.run(&["freeze"], "").good();
    assert!(said.contains("--apply would stop"), "{said}");
    let said = world.run(&["freeze", "--to", "~/drive/safe"], "").good();
    assert!(said.contains("Where        ~/drive/safe (new: the first backup makes it)"), "{said}");
    assert!(!said.contains("--apply would stop"), "{said}");
    let plan = world.json(&["freeze", "--to", "~/drive/safe", "--json"], "");
    assert_eq!(plan["place"]["state"], "new");
    assert_eq!(plan["blocked"].as_array().unwrap().len(), 0);
}

/// The passphrase is kept by the system keyring when asked, and then a backup
/// and a restore ask nothing.
#[test]
fn the_keyring_keeps_the_passphrase_when_asked() {
    let world = furnished();
    world.keyring();
    let kept = world.path("kept");
    let first = ["--to", "~/safe", "--groups", "documents", "--keep-passphrase"];
    let said = world.freeze(&first).good();
    assert!(said.contains("The passphrase is kept in the system keyring (secret-tool)"), "{said}");
    assert_eq!(fs::read_to_string(&kept).unwrap(), PASS);
    // One step from here on: no passphrase on stdin, no terminal, no answers.
    let said = world.run(&["freeze"], "").good();
    assert!(said.contains("Passphrase   kept in the system keyring (secret-tool)"), "{said}");
    let said = world.run(&["freeze", "--apply"], "").good();
    assert!(said.contains("complete and checked"), "{said}");

    // It never was an argument, and stockpot wrote it nowhere itself.
    let calls = fs::read_to_string(world.path("keyring.log")).unwrap();
    assert!(
        calls.contains("service stockpot-freeze folder") && !calls.contains("horse"),
        "{calls}"
    );
    for (path, (_, _, bytes)) in tree(&world.home()) {
        let hit = bytes.windows(PASS.len()).any(|w| w == PASS.as_bytes());
        assert!(!hit, "{}", path.display());
    }
}

/// Nothing is kept without the wish, and a later backup can still ask for it.
#[test]
fn the_keyring_is_left_alone_unasked() {
    let world = furnished();
    world.keyring();
    let kept = world.path("kept");
    // Without the wish, nothing is kept, and nothing can be asked on a pipe.
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    assert!(!kept.exists());
    assert!(world.run(&["freeze", "--apply"], "").bad().contains("no terminal"));
    world.freeze(&["--keep-passphrase"]).good();
    assert_eq!(fs::read_to_string(&kept).unwrap(), PASS);
}

/// A backup whose passphrase the keyring keeps, and where it is kept.
fn kept_in_the_keyring() -> (World, PathBuf) {
    let world = furnished();
    world.keyring();
    let kept = world.path("kept");
    world.freeze(&["--to", "~/safe", "--groups", "documents", "--keep-passphrase"]).good();
    assert_eq!(fs::read_to_string(&kept).unwrap(), PASS);
    (world, kept)
}

/// With the passphrase kept, a restore asks nothing either.
#[test]
fn a_restore_asks_nothing_when_the_keyring_keeps_the_passphrase() {
    let (world, _) = kept_in_the_keyring();
    let said = world.run(&["thaw", "--apply", "--to", "~/back"], "").good();
    assert!(said.contains("Restored and checked"), "{said}");
    assert!(world.home().join("back/Documents/plan.txt").exists());
}

/// What is kept is forgotten when told, and forgetting is a plan first, too.
#[test]
fn the_keyring_forgets_when_told() {
    let (world, kept) = kept_in_the_keyring();
    let said = world.run(&["freeze", "--forget-passphrase"], "").good();
    assert!(said.contains("Nothing was changed. stockpot freeze --forget-passphrase --apply"));
    assert!(kept.exists());
    let said = world.run(&["freeze", "--forget-passphrase", "--apply"], "").good();
    assert!(said.contains("no longer has the passphrase"), "{said}");
    assert!(!kept.exists());
    assert!(world.run(&["freeze", "--apply"], "").bad().contains("no terminal"));
    let said = world.run(&["freeze"], "").good();
    assert!(said.contains("Passphrase   asked for when the backup starts\n"), "{said}");
}

/// A passphrase in the keyring that is wrong is said, and not used.
#[test]
fn a_wrong_passphrase_in_the_keyring_is_said() {
    let (world, kept) = kept_in_the_keyring();
    fs::write(&kept, "some other passphrase").unwrap();
    let said = world.run(&["freeze", "--apply"], "").bad();
    assert!(said.contains("does not open this backup"), "{said}");
    assert_eq!(fs::read_to_string(&kept).unwrap(), "some other passphrase");
}

/// What the keyring could not do is said beside the answer, never in it:
/// `--json` on stdout stays something a program can read.
#[test]
fn a_note_about_the_keyring_stays_out_of_the_json() {
    let (world, kept) = kept_in_the_keyring();
    fs::remove_file(&kept).unwrap();
    let list = world.path("list.json");
    let line = format!("thaw --list --json > '{}'", list.display());
    let said = world.typed(&line, &format!("{PASS}\n")).good();
    assert!(said.contains("has no passphrase for it"), "{said}");
    let json = fs::read_to_string(&list).unwrap();
    let read: serde_json::Value =
        serde_json::from_str(&json).unwrap_or_else(|e| panic!("{e}: {json}"));
    assert_eq!(read["backups"].as_array().unwrap().len(), 1, "{json}");
}

/// The right one, given once, takes the place of a wrong one.
#[test]
fn the_right_passphrase_replaces_a_wrong_one_in_the_keyring() {
    let (world, kept) = kept_in_the_keyring();
    fs::write(&kept, "some other passphrase").unwrap();
    world.freeze(&[]).good();
    assert_eq!(fs::read_to_string(&kept).unwrap(), PASS, "the right one replaces it");
}

/// At a terminal the keyring is offered once, after the first passphrase.
#[test]
fn the_keyring_is_offered_once() {
    let world = furnished();
    world.keyring();
    let first = format!("{PASS}\n{PASS}\ny\n");
    let said = world.typed("freeze --apply --to ~/safe --groups keys", &first).good();
    assert!(said.contains("Keep the passphrase there?"), "{said}");
    assert!(said.contains("complete and checked"), "{said}");
    assert_eq!(fs::read_to_string(world.path("kept")).unwrap(), PASS);
    // The next backup asks nothing at all.
    let said = world.typed("freeze --apply", "").good();
    assert!(said.contains("complete and checked") && !said.contains("Keep the"), "{said}");

    // A no is remembered just as well.
    let other = furnished();
    other.keyring();
    let said =
        other.typed("freeze --apply --to ~/safe --groups keys", &format!("{PASS}\n{PASS}\nn\n"));
    assert!(said.good().contains("Keep the passphrase there?"));
    let said = other.typed("freeze --apply", &format!("{PASS}\n")).good();
    assert!(said.contains("complete and checked") && !said.contains("Keep the"), "{said}");
    assert!(!other.path("kept").exists());
}

/// What the tab shows without running anything comes from the record.
#[test]
fn the_record_says_how_big_the_last_backup_was() {
    let world = furnished();
    world.freeze(&["--to", "~/safe", "--groups", "documents"]).good();
    let state = world.home().join(".local/state/stockpot");
    let record: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(state.join("freeze.json")).unwrap()).unwrap();
    assert!(record["files"].as_u64().unwrap() >= 4, "{record}");
    assert!(record["bytes"].as_u64().unwrap() > 0 && record["added"].as_u64().unwrap() > 0);
    assert!(!state.join("freeze-failed.json").exists());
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
    let yes = ["freeze", "--apply", "--passphrase-stdin"];
    refused(&["freeze", "--apply"], "", "no terminal");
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
    let wrong = ["thaw", "--apply", "--passphrase-stdin", "--to", "~/back"];
    assert!(world.run(&wrong, "not the passphrase").bad().contains("does not open"));

    let data = world.home().join("safe/repo/data");
    let pack = tree(&data).into_iter().max_by_key(|(_, (_, _, bytes))| bytes.len()).unwrap().0;
    let pack = data.join(pack);
    let mut bytes = fs::read(&pack).unwrap();
    bytes[10] ^= 1;
    fs::set_permissions(&pack, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&pack, bytes).unwrap();
    let failed = record.with_file_name("freeze-failed.json");
    assert!(!failed.exists());
    world.freeze(&[]).bad();
    assert_eq!(fs::read_to_string(&record).unwrap(), first, "a bad backup was recorded as good");
    // The try is noted beside it, for the page that says where one stands.
    let note: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&failed).unwrap()).unwrap();
    assert!(note["why"].as_str().is_some_and(|why| !why.is_empty()), "{note}");
    assert!(world.run(&["doctor"], "").text.contains("checked just now"));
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
    command.args(["freeze", "--apply", "--passphrase-stdin", "--to", "~/safe"]);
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
        assert!(said.contains("Power        charger in\nBattery      90%\n"), "{said}");
        let last = said.trim_end().lines().last().unwrap();
        let how = "Nothing was changed. stockpot stove --apply installs them, after the checks \
                   and the word flash.";
        assert_eq!(last, how);
    }
    let said = world.run(&["stove", "reader"], "").good();
    assert!(said.contains("stockpot stove --apply reader installs them"), "{said}");
    let plan = world.json(&["stove", "--json"], "");
    assert_eq!(plan["updates"][0]["id"], "aa11");
    assert_eq!(plan["updates"][1]["name"], "Reader");
    assert_eq!((&plan["word"], &plan["available"]), (&"flash".into(), &true.into()));
    assert_eq!(plan["checks"][0]["mark"], "good");
    assert_eq!(plan["blocked"].as_array().unwrap().len(), 0);
    // What stands in the way is in the plan, before anyone tries.
    world.power(false, 20);
    let said = world.run(&["stove"], "").good();
    assert!(said.contains("--apply would stop: the battery is below 30%"), "{said}");
    assert_eq!(world.json(&["stove", "--json"], "")["checks"][1]["mark"], "bad");
    world.power(true, 90);
    assert_eq!(tree(&world.home()), before);
    assert!(world.run(&["stove", "--apply"], "y\ny\ny\n").bad().contains("terminal"));
    assert_eq!(installed(&world), Vec::<String>::new());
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
    // Enter alone is not the word, and neither is a yes.
    for answer in ["", "y", "yes"] {
        let said = world.typed("stove --apply engine", &format!("y\n{answer}\n")).bad();
        assert!(said.contains("Type flash to go on"), "{said}");
        assert!(said.contains("passphrase") && said.contains("nothing was changed"), "{said}");
    }
    assert!(world.typed("stove --apply --word please engine", "y\n").bad().contains("is not it"));
    assert_eq!(installed(&world), Vec::<String>::new());

    // Two on offer, one named.
    let said = world.typed("stove --apply engine", "y\nflash\n").good();
    assert!(said.contains("restart when you are ready"), "{said}");
    assert_eq!(installed(&world), ["update aa11"]);
    // The screen asked for the word already, and hands it over.
    let said = world.typed("stove --apply --word flash bb22", "y\n").good();
    assert!(!said.contains("Type flash"), "{said}");
    assert_eq!(installed(&world), ["update aa11", "update bb22"]);
}

#[test]
fn without_fwupd_the_stove_says_so() {
    let world = World::new();
    assert!(world.run(&["stove"], "").bad().contains("fwupdmgr is not installed"));
    let plan = world.json(&["stove", "--json"], "");
    assert_eq!(plan["available"], false);
    assert!(plan["note"].as_str().unwrap().contains("fwupd is not installed"), "{plan}");
}

/// In WSL there is no firmware to see to, and a folder in the home directory
/// is on the same drive as Windows.
#[test]
fn in_wsl_the_stove_and_the_backup_say_where_they_are() {
    let world = stove();
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_stockpot"));
        command.args(args);
        world.dress(&mut command);
        command.env("STOCKPOT_WSL", "1");
        feed(command, "")
    };
    assert!(run(&["stove"]).good().contains("Windows updates the firmware"));
    assert!(run(&["stove", "--apply"]).bad().contains("Windows updates the firmware"));
    assert_eq!(installed(&world), Vec::<String>::new());
    let said = run(&["freeze", "--to", "~/back"]).good();
    assert!(said.contains("a file on the Windows drive"), "{said}");
    assert!(!world.run(&["freeze", "--to", "~/back"], "").good().contains("Windows"));
}

/// macOS brings its own firmware, keeps settings in Library, and its programs
/// come from Homebrew.
#[test]
fn on_a_mac_the_library_is_taken_in_parts_and_the_stove_stays_off() {
    let world = stove();
    let run = |args: &[&str], input: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_stockpot"));
        command.args(args);
        world.dress(&mut command);
        command.env("STOCKPOT_MAC", "1");
        feed(command, input)
    };
    assert!(run(&["stove"], "").good().contains("Software Update"));
    assert!(run(&["stove", "--apply"], "").bad().contains("Software Update"));
    assert_eq!(installed(&world), Vec::<String>::new());

    world.tool("brew", "echo \"$*\" >> \"$HOME/../brew.log\"; echo 'brew \"jq\"'");
    world.write("Library/Preferences/com.example.app.plist", "set", 0o600);
    world.write("Library/Caches/com.example.app/blob", "again", 0o600);
    world.write("Library/Application Support/Example Chat/history", "hello", 0o600);
    world.write("Library/Application Support/Firefox/profiles.ini", "me", 0o600);
    let plan = run(&["freeze", "--to", "~/safe"], "").good();
    assert!(plan.contains("~/Library (the rest of it)"), "{plan}");
    assert!(plan.contains("Full Disk Access"), "{plan}");

    let words = ["freeze", "--apply", "--passphrase-stdin", "--to", "~/safe"];
    run(&words, PASS).good();
    world.thaw(&["--from", "~/safe", "--to", "~/back"]).good();
    let back = world.home().join("back");
    let library = back.join("Library");
    assert!(library.join("Preferences/com.example.app.plist").is_file());
    assert!(library.join("Application Support/Firefox/profiles.ini").is_file());
    assert!(!library.join("Caches").exists());
    assert!(!library.join("Application Support/Example Chat").exists(), "apps is not usual");
    let list = back.join(".local/state/stockpot/packages/brew.txt");
    let list = fs::read_to_string(list).unwrap();
    assert_eq!(list, "# brew bundle dump --file=-\nbrew \"jq\"\n");
    assert_eq!(fs::read_to_string(world.path("brew.log")).unwrap(), "bundle dump --file=-\n");
}

#[test]
fn the_stove_makes_the_backup_it_asks_for() {
    let world = stove();
    // Yes to a backup, the passphrase twice, a copy exists, and the word.
    let typed = format!("y\n{PASS}\n{PASS}\ny\nflash\n");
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
    assert_eq!(installed(&world), Vec::<String>::new());
}
