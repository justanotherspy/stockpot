//! `restock --clean`: shows what can be downloaded or built again and how much
//! room it takes. Nothing goes without `--apply`, and then only what was named
//! or what gets a yes.

use std::{
    collections::HashSet,
    fmt::Write as _,
    fs,
    io::{BufRead, IsTerminal as _},
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

use color_eyre::eyre::{Result, WrapErr as _, bail};
use serde::Serialize;

use crate::{
    engine::{self, complain, print},
    env::Env,
    holders::{Holder, holders},
    me, plain, typed,
};

/// Less than this is not worth a question.
const WORTH_ASKING: u64 = 10_000_000;

/// How much of the system log to keep, in the words of journalctl and in bytes.
const KEEP_LOG: (&str, u64) = ("--vacuum-size=200M", 200 << 20);

/// A build folder nobody built in for this long is left over.
const STALE_BUILD: Duration = Duration::from_hours(14 * 24);

/// How many seconds uv may wait for its cache. Its own five minutes look like
/// a hang.
const UV_PATIENCE: &str = "10";

/// Folders in the home directory that hold checkouts.
const CODE: [&str; 5] = ["repos", "src", "code", "projects", "dev"];

/// How deep below those a crate may be.
const CODE_DEPTH: usize = 7;

/// The names `--clean` takes, in the order it asks.
pub const NAMES: [&str; 10] = [
    "apt",
    "brew",
    "npm",
    "uv",
    "go-build",
    "go-modules",
    "node",
    "rust-builds",
    "logs",
    "thumbnails",
];

/// The one of [`NAMES`] that does not come back: a cache is downloaded or
/// built again when it is needed, old log lines are gone.
const GONE_FOR_GOOD: &str = "logs";

/// Whether what `--clean` calls `name` comes back by itself when it is needed
/// again. What does not is gone for good once it is removed.
#[must_use]
pub fn comes_back(name: &str) -> bool {
    name != GONE_FOR_GOOD
}

/// How to clear an item.
#[derive(Debug, PartialEq, Eq)]
enum How {
    /// The owner's own command, which knows what is safe.
    Run(Vec<&'static str>),
    /// Delete exactly these directories.
    Delete,
}

/// One thing to ask about.
#[derive(Debug)]
struct Item {
    name: &'static str,
    what: String,
    /// What it takes up.
    paths: Vec<PathBuf>,
    /// The part of that which stays.
    keeps: u64,
    how: How,
}

impl Item {
    /// The room clearing it would give back.
    fn size(&self) -> u64 {
        size_of(&self.paths).saturating_sub(self.keeps)
    }

    /// The apps that have to go first. uv clears nothing while any uv runs,
    /// and an MCP server started with uvx runs for as long as its app does.
    fn users(&self) -> Vec<Holder> {
        let cache = self.paths.first().filter(|_| self.name == "uv");
        cache.map_or_default(|cache| holders(&cache.join(".lock"), Path::new("/proc")))
    }

    /// The command that clears it, for the ones that have one.
    fn command(&self) -> Option<String> {
        match &self.how {
            How::Run(words) => Some(words.join(" ")),
            How::Delete => None,
        }
    }
}

/// Room that something takes up and could give back, as a step of the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Space {
    /// What `--clean` calls it.
    pub name: &'static str,
    /// What it is.
    pub what: String,
    /// How much clearing it would give back, in bytes.
    pub bytes: u64,
    /// The folders it is in.
    pub paths: Vec<String>,
    /// The command that clears it. Without one the folders are deleted.
    pub command: Option<String>,
    /// Whether clearing it asks for the password.
    pub sudo: bool,
    /// Whether it comes back by itself when it is needed again. What does not
    /// is gone for good.
    pub renewable: bool,
    /// The apps that keep it busy, one line each. They have to quit first.
    pub held_by: Vec<String>,
}

impl Space {
    /// What the plan says of an item of that size.
    fn of(item: &Item, bytes: u64) -> Self {
        Self {
            name: item.name,
            what: plain(&item.what),
            bytes,
            paths: item.paths.iter().map(|path| plain(&path.display().to_string())).collect(),
            command: item.command(),
            sudo: matches!(&item.how, How::Run(words) if words.first() == Some(&"sudo")),
            renewable: comes_back(item.name),
            held_by: item.users().iter().map(|user| plain(&user.line())).collect(),
        }
    }
}

/// Everything worth cleaning on this machine. Removes nothing.
#[must_use]
pub fn space() -> Vec<Space> {
    plan(&look(&[], &Env::from_process()))
}

/// What a plan says of what was found.
fn plan(found: &[(Item, u64)]) -> Vec<Space> {
    found.iter().map(|(item, size)| Space::of(item, *size)).collect()
}

/// What there is of `names`, or of everything, and its size.
fn look(names: &[String], env: &Env) -> Vec<(Item, u64)> {
    NAMES
        .into_iter()
        .filter(|name| names.is_empty() || names.iter().any(|n| n == name))
        .filter_map(|name| find(name, env))
        .map(|item| {
            let size = item.size();
            (item, size)
        })
        .filter(|(_, size)| *size >= WORTH_ASKING)
        .collect()
}

/// Runs `--clean` for `names`, or for everything. Without `apply` it shows the
/// plan, as JSON when `json`. With it, named things go without a question, and
/// without names each gets one.
pub(crate) fn run(names: &[String], apply: bool, json: bool, env: &Env) -> Result<i32> {
    if let Some(name) = names.iter().find(|name| !NAMES.contains(&name.as_str())) {
        complain(&format!(
            "{}: cannot clean '{}' (one of: {})",
            me(),
            plain(name),
            NAMES.join(", ")
        ));
        return Ok(2);
    }
    let stdin = std::io::stdin();
    let someone = stdin.is_terminal();
    if apply && names.is_empty() && !someone {
        complain(&format!(
            "{}: --clean --apply asks about each thing, and nobody is at a terminal to answer: \
             name what to remove (see {} --clean)",
            me(),
            typed()
        ));
        return Ok(2);
    }
    let found = look(names, env);
    if json {
        print(&format!("{}\n", serde_json::to_string_pretty(&plan(&found))?));
        return Ok(0);
    }
    if found.is_empty() {
        print("nothing worth cleaning\n");
        return Ok(0);
    }
    print(&table(&plan(&found)));
    if !apply {
        print(&format!("\n{}\n", how_to_remove(names, typed())));
        if crate::wsl() {
            print(&format!("{IN_WINDOWS}\n"));
        }
        return Ok(0);
    }
    // An update may be filling the very caches this empties.
    let _lock = engine::lock(&env.state_dir()?)?;
    let mut answers = stdin.lock();
    if names.is_empty() {
        ask(&found, &mut answers, env)
    } else if someone {
        remove(&found, Some(&mut answers), env)
    } else {
        remove(&found, None, env)
    }
}

/// Said in WSL, where the space goes back to Linux and not to Windows.
const IN_WINDOWS: &str = "This frees space inside Linux. The file on the Windows drive that holds \
                          it stays as big as it is until Windows shrinks it.";

/// The last line of a plan: that nothing went, and what to type so that it
/// does.
fn how_to_remove(names: &[String], typed: &str) -> String {
    if names.is_empty() {
        format!(
            "Nothing was removed. To be asked about each: {typed} --clean --apply (add names to \
             remove just those, unasked)"
        )
    } else {
        format!("Nothing was removed. To remove these: {typed} --clean --apply {}", names.join(" "))
    }
}

/// Asks about each item and clears the ones answered with yes.
fn ask(found: &[(Item, u64)], answers: &mut dyn BufRead, env: &Env) -> Result<i32> {
    let (mut freed, mut failed) = (0_u64, false);
    for (item, size) in found {
        print("\n");
        show_paths(item);
        print(&format!("Remove {} ({})? [y/N] ", plain(&item.what), human(*size)));
        let mut answer = String::new();
        if answers.read_line(&mut answer)? == 0 {
            print("\n");
            break;
        }
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            continue;
        }
        if !wait_until_free(item, answers)? {
            print("skipped\n");
            continue;
        }
        if let Err(error) = clear(item, env) {
            complain(&format!("{}: {}: {error:#}", me(), item.name));
            failed = true;
        }
        freed = freed.saturating_add(size.saturating_sub(item.size()));
    }
    print(&format!("\nfreed {}\n", human(freed)));
    Ok(i32::from(failed))
}

/// Clears every item of `found` without a question: each was named, and
/// `--apply` was the yes. One that is in use is waited for when somebody can
/// answer, and left alone, as a failure, when nobody can.
fn remove(found: &[(Item, u64)], mut answers: Option<&mut dyn BufRead>, env: &Env) -> Result<i32> {
    let (mut freed, mut failed) = (0_u64, false);
    for (item, size) in found {
        print("\n");
        show_paths(item);
        print(&format!("Removing {} ({})\n", plain(&item.what), human(*size)));
        let free = if let Some(answers) = answers.as_mut() {
            wait_until_free(item, &mut **answers)?
        } else {
            let users = item.users();
            show_users(item, &users);
            users.is_empty()
        };
        if !free {
            print("skipped\n");
            failed |= answers.is_none();
            continue;
        }
        if let Err(error) = clear(item, env) {
            complain(&format!("{}: {}: {error:#}", me(), item.name));
            failed = true;
        }
        freed = freed.saturating_add(size.saturating_sub(item.size()));
    }
    print(&format!("\nfreed {}\n", human(freed)));
    Ok(i32::from(failed))
}

/// What goes, by name: the tool, or a file of its own, chose the place.
fn show_paths(item: &Item) {
    for path in &item.paths {
        print(&plain(&format!("  {}\n", path.display())));
    }
}

/// Names the apps that keep an item busy, when any do.
fn show_users(item: &Item, users: &[Holder]) {
    if users.is_empty() {
        return;
    }
    print(&format!("\n{} is in use by:\n", plain(&item.what)));
    for user in users {
        print(&plain(&format!("  {}\n", user.line())));
    }
    print("Quit what is listed; closing its window may not be enough.\n");
}

/// Names the apps that use an item until they are closed. False to skip it.
fn wait_until_free(item: &Item, answers: &mut dyn BufRead) -> Result<bool> {
    loop {
        let users = item.users();
        if users.is_empty() {
            return Ok(true);
        }
        show_users(item, &users);
        print("Press Enter to try again, or s to skip: ");
        let mut answer = String::new();
        if answers.read_line(&mut answer)? == 0 {
            print("\n");
            return Ok(false);
        }
        if matches!(answer.trim().to_ascii_lowercase().as_str(), "s" | "skip" | "n" | "no") {
            return Ok(false);
        }
    }
}

/// Clears one item.
fn clear(item: &Item, env: &Env) -> Result<()> {
    match &item.how {
        How::Run(words) => {
            print(&format!("+ {}\n", words.join(" ")));
            let Some((program, args)) = words.split_first() else { bail!("no command") };
            let mut command = Command::new(program);
            command.args(args);
            at_home(&mut command, env);
            // For a uv that started since, or that `users` cannot see.
            if *program == "uv" {
                command.env("UV_LOCK_TIMEOUT", UV_PATIENCE);
            }
            let status = command.status().wrap_err_with(|| format!("cannot run {program}"))?;
            if !status.success() {
                bail!("{program} failed ({status})");
            }
        }
        How::Delete => {
            // One that will not go does not keep the others.
            let mut stuck = Vec::new();
            for path in &item.paths {
                print(&plain(&format!("+ rm -r {}\n", path.display())));
                match fs::remove_dir_all(path) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        stuck.push(format!("{}: {error}", path.display()));
                    }
                    _ => {}
                }
            }
            if !stuck.is_empty() {
                bail!("{}", plain(&stuck.join("; ")));
            }
        }
    }
    Ok(())
}

/// Looks for one item. `None` when this machine does not have it.
fn find(name: &'static str, env: &Env) -> Option<Item> {
    let home = env.home.as_ref()?;
    let run = |tool: &str, what: &str, path: Option<PathBuf>, words: &[&'static str]| {
        let paths = vec![path.filter(|path| env.has_tool(tool) && path.is_dir())?];
        Some(Item { name, what: what.to_owned(), paths, keeps: 0, how: How::Run(words.to_vec()) })
    };
    let delete = |what: String, paths: Vec<PathBuf>| {
        (!paths.is_empty()).then_some(Item { name, what, paths, keeps: 0, how: How::Delete })
    };
    match name {
        "apt" => run(
            "apt-get",
            "downloaded apt packages",
            Some("/var/cache/apt/archives".into()),
            &["sudo", "apt-get", "clean"],
        ),
        "brew" => run(
            "brew",
            "Homebrew's downloads, and versions a newer one replaced",
            told(env, "brew", &["--cache"]),
            &["brew", "cleanup", "--prune=all", "-s"],
        ),
        "npm" => run(
            "npm",
            "npm's download cache",
            told(env, "npm", &["config", "get", "cache"]).map(|dir| dir.join("_cacache")),
            &["npm", "cache", "clean", "--force"],
        ),
        "uv" => run(
            "uv",
            "uv's download cache",
            told(env, "uv", &["cache", "dir"]),
            &["uv", "cache", "clean"],
        ),
        "go-build" => run(
            "go",
            "Go's build cache",
            told(env, "go", &["env", "GOCACHE"]),
            &["go", "clean", "-cache"],
        ),
        "go-modules" => run(
            "go",
            "downloaded Go modules",
            told(env, "go", &["env", "GOMODCACHE"]),
            &["go", "clean", "-modcache"],
        ),
        "logs" => run(
            "journalctl",
            "system logs beyond the newest 200 MB",
            Some("/var/log/journal".into()),
            &["sudo", "journalctl", KEEP_LOG.0],
        )
        .map(|item| Item { keeps: KEEP_LOG.1, ..item }),
        "node" => {
            let old = old_nodes(home, env);
            let names: Vec<String> = old.iter().map(|path| file_name(path)).collect();
            delete(format!("superseded Node versions {}", names.join(", ")), old)
        }
        "rust-builds" => {
            let mut stale = Vec::new();
            for dir in CODE {
                stale_builds(&home.join(dir), CODE_DEPTH, &mut stale);
            }
            stale.sort();
            let count = stale.len();
            let plural = if count == 1 { "folder" } else { "folders" };
            delete(format!("{count} Rust build {plural} unused for two weeks"), stale)
        }
        "thumbnails" => {
            let dir = home.join(".cache/thumbnails");
            delete("file thumbnails".into(), if is_dir(&dir) { vec![dir] } else { Vec::new() })
        }
        _ => None,
    }
}

/// Runs a tool from the home directory: the settings of a checkout someone
/// happens to stand in would name another cache.
fn at_home(command: &mut Command, env: &Env) {
    if let Some(path) = &env.path {
        command.env("PATH", path);
    }
    if let Some(home) = env.home.as_ref().filter(|home| home.is_dir()) {
        command.current_dir(home);
    }
}

/// The absolute path a tool prints when asked where it keeps something.
fn told(env: &Env, tool: &str, args: &[&str]) -> Option<PathBuf> {
    let mut command = Command::new(tool);
    command.args(args).stdin(Stdio::null()).stderr(Stdio::null());
    at_home(&mut command, env);
    let output = command.output().ok().filter(|output| output.status.success())?;
    let path = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    path.is_absolute().then_some(path)
}

/// nvm's Node versions that a newer one of the same major replaced. One that is
/// the default, first on `PATH`, running, or has global packages of its own stays.
fn old_nodes(home: &Path, env: &Env) -> Vec<PathBuf> {
    let root = home.join(".nvm/versions/node");
    let mut versions: Vec<([u64; 3], PathBuf)> = entries(&root)
        .into_iter()
        .filter(|path| is_dir(path))
        .filter_map(|path| Some((version(&file_name(&path))?, path)))
        .collect();
    versions.sort();
    let mut used: Vec<PathBuf> = entries(Path::new("/proc"))
        .into_iter()
        .filter_map(|process| fs::read_link(process.join("exe")).ok())
        .collect();
    if used.is_empty() {
        // macOS has no /proc. Without an answer nothing counts as left over.
        let Some(running) = running() else { return Vec::new() };
        used.extend(running);
    }
    // Every version may be on PATH, but only the first one is ever run.
    let mut on_path = env.path.iter().flat_map(std::env::split_paths).map(|dir| dir.join("node"));
    let first = on_path.find_map(|path| path.canonicalize().ok());
    used.extend(first);
    used.extend(home.join(".local/bin/node").canonicalize());
    let default = nvm_default(home);
    // nvm takes 24 or 24.5 for the newest that starts with it.
    let default = versions.iter().rev().map(|(_, path)| path).find(|path| {
        let name = file_name(path);
        !default.is_empty()
            && name
                .strip_prefix(&format!("v{default}"))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    });
    versions
        .iter()
        .enumerate()
        .filter(|(at, (this, _))| {
            versions.get(at.saturating_add(1)).is_some_and(|(next, _)| next[0] == this[0])
        })
        .map(|(_, (_, path))| path)
        .filter(|path| Some(*path) != default)
        .filter(|path| {
            let real = path.canonicalize().unwrap_or_else(|_| (*path).clone());
            !used.iter().any(|exe| exe.starts_with(&real))
        })
        .filter(|path| {
            entries(&path.join("lib/node_modules"))
                .iter()
                .all(|package| matches!(file_name(package).as_str(), "npm" | "corepack"))
        })
        .cloned()
        .collect()
}

/// The programs that run now, as `ps` of macOS names them: by their paths,
/// where they were started by one.
fn running() -> Option<Vec<PathBuf>> {
    let output = Command::new("ps").args(["-axo", "comm="]).stdin(Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let paths: Vec<PathBuf> = text.lines().map(|line| line.trim().into()).collect();
    (output.status.success() && !paths.is_empty()).then_some(paths)
}

/// What nvm's default alias comes to, without the `v`: an alias can name
/// another one, such as `lts/*` or `lts/krypton`.
fn nvm_default(home: &Path) -> String {
    let mut name = "default".to_owned();
    for _ in 0..5 {
        // Not a way out of the folder.
        if name.starts_with('/') || name.split('/').any(|part| part == "..") {
            break;
        }
        match fs::read_to_string(home.join(".nvm/alias").join(&name)) {
            Ok(next) => next.trim().clone_into(&mut name),
            Err(_) => break,
        }
    }
    name.trim_start_matches('v').to_owned()
}

/// `v24.5.0` as numbers, so that 24.18 comes after 24.5.
fn version(name: &str) -> Option<[u64; 3]> {
    let mut parts = name.strip_prefix('v')?.split('.').map(|part| part.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

/// Adds the cargo build folders at or below `dir` that went stale.
fn stale_builds(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if depth == 0 || !is_dir(dir) {
        return;
    }
    let target = dir.join("target");
    // cargo writes the tag; a folder that is only called target has none.
    let built = dir.join("Cargo.toml").is_file()
        && is_dir(&target)
        && target.join("CACHEDIR.TAG").is_file();
    if built && last_built(&target).is_some_and(|age| age > STALE_BUILD) {
        found.push(target.clone());
    }
    for path in entries(dir) {
        let name = file_name(&path);
        let skip = name == "node_modules" || name == ".git" || (built && path == target);
        if !skip {
            stale_builds(&path, depth.saturating_sub(1), found);
        }
    }
}

/// How long ago something changed in the top two levels of a build folder.
/// `None` when that cannot be told, or lies in the future.
fn last_built(target: &Path) -> Option<Duration> {
    let profiles = entries(target);
    let inside = profiles.iter().filter(|path| is_dir(path)).flat_map(|path| entries(path));
    let newest = inside
        .chain(profiles.iter().cloned())
        .chain([target.to_path_buf()])
        .filter_map(|path| path.symlink_metadata().ok()?.modified().ok())
        .max()?;
    SystemTime::now().duration_since(newest).ok()
}

/// What `paths` take up on disk. A file with several links counts once, and a
/// symlink is never followed.
fn size_of(paths: &[PathBuf]) -> u64 {
    let (mut total, mut seen) = (0_u64, HashSet::new());
    let mut pending = paths.to_vec();
    while let Some(path) = pending.pop() {
        let Ok(meta) = path.symlink_metadata() else { continue };
        if meta.nlink() < 2 || meta.is_dir() || seen.insert((meta.dev(), meta.ino())) {
            total = total.saturating_add(meta.blocks().saturating_mul(512));
        }
        if meta.is_dir() {
            pending.extend(entries(&path));
        }
    }
    total
}

/// What is in `dir`; nothing when it cannot be read.
fn entries(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
}

/// Whether `path` is a directory itself, not a link to one.
fn is_dir(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| meta.is_dir())
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The plan as a list, biggest number at a glance. Under an item: what holds
/// it busy, and a word when it does not come back.
fn table(found: &[Space]) -> String {
    let mut text = String::new();
    for item in found {
        let sudo = if item.sudo { " (sudo)" } else { "" };
        let _ = writeln!(text, "  {:<12} {:>8}  {}{sudo}", item.name, human(item.bytes), item.what);
        let under = |line: &str| format!("  {:<12} {:>8}  {line}\n", "", "");
        if !item.renewable {
            text += &under("gone for good once removed");
        }
        for holder in &item.held_by {
            text += &under(&format!("in use by {holder}"));
        }
    }
    let total = found.iter().map(|item| item.bytes).sum();
    text + &format!("  {:<12} {:>8}\n", "total", human(total))
}

/// Bytes as `1.2 GB` or `340 MB`.
#[must_use]
pub fn human(bytes: u64) -> String {
    let tenths = bytes / 100_000_000;
    if tenths >= 10 {
        format!("{}.{} GB", tenths / 10, tenths % 10)
    } else {
        format!("{} MB", bytes / 1_000_000)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test helper may fail the test")]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use tempfile::TempDir;

    use super::*;

    fn home() -> (TempDir, Env) {
        let home = tempfile::tempdir().unwrap();
        let env = Env {
            home: Some(home.path().to_path_buf()),
            path: Some(home.path().join("bin").into_os_string()),
            ..Env::default()
        };
        (home, env)
    }

    fn file(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![1; bytes]).unwrap();
    }

    fn tool(home: &Path, name: &str, script: &str) {
        let path = home.join("bin").join(name);
        file(&path, 0);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn age(path: &Path, days: u64) {
        let ago = Duration::from_secs(days.saturating_mul(24 * 60 * 60));
        let when = SystemTime::now().checked_sub(ago).unwrap();
        fs::File::open(path).unwrap().set_modified(when).unwrap();
    }

    fn item(name: &'static str, paths: Vec<PathBuf>) -> (Item, u64) {
        let item = Item { name, what: name.into(), paths, keeps: 0, how: How::Delete };
        let size = item.size();
        (item, size)
    }

    #[test]
    fn only_a_yes_removes_anything() {
        let (home, env) = home();
        let dirs: Vec<PathBuf> =
            ["a", "b", "c", "d", "e"].iter().map(|name| home.path().join(name)).collect();
        for dir in &dirs {
            file(&dir.join("x"), 5000);
        }
        let found: Vec<_> = dirs.iter().map(|dir| item("apt", vec![dir.clone()])).collect();
        // Yes, no, just Enter, something else, then the input ends.
        let code = ask(&found, &mut b"y\nn\n\nyep\n".as_slice(), &env).unwrap();
        assert_eq!(code, 0);
        let left: Vec<bool> = dirs.iter().map(|dir| dir.exists()).collect();
        assert_eq!(left, [false, true, true, true, true]);
    }

    #[test]
    fn one_failure_does_not_stop_the_next_item() {
        let (home, env) = home();
        let dir = home.path().join("cache");
        file(&dir.join("x"), 5000);
        let broken = Item {
            name: "npm",
            what: String::new(),
            paths: Vec::new(),
            keeps: 0,
            how: How::Run(vec!["missing-tool"]),
        };
        let found = [(broken, 0), item("uv", vec![dir.clone()])];
        assert_eq!(ask(&found, &mut b"y\ny\n".as_slice(), &env).unwrap(), 1);
        assert!(!dir.exists());
    }

    #[test]
    fn a_folder_that_will_not_go_does_not_keep_the_others() {
        let (home, env) = home();
        let stuck = home.path().join("stuck");
        // Not a folder, so removing it as one fails, also for root.
        fs::write(&stuck, "").unwrap();
        let (gone, last) = (home.path().join("gone"), home.path().join("last"));
        file(&last.join("x"), 5000);
        let found = [item("node", vec![stuck.clone(), gone, last.clone()])];
        assert_eq!(ask(&found, &mut b"y\n".as_slice(), &env).unwrap(), 1);
        assert!(!last.exists() && stuck.exists());
    }

    #[test]
    fn a_tool_is_asked_from_the_home_directory() {
        let (home, env) = home();
        tool(home.path(), "uv", "pwd");
        assert_eq!(told(&env, "uv", &[]).unwrap(), home.path().canonicalize().unwrap());
    }

    #[test]
    fn a_default_alias_is_followed_to_its_version() {
        let (home, env) = home();
        for name in ["v24.1.0", "v24.5.0", "v24.18.0", "v22.1.0", "v22.2.0"] {
            file(&home.path().join(".nvm/versions/node").join(name).join("bin/node"), 1);
        }
        let old = |default: &str| {
            file(&home.path().join(".nvm/alias/default"), 0);
            fs::write(home.path().join(".nvm/alias/default"), default).unwrap();
            old_nodes(home.path(), &env).iter().map(|p| file_name(p)).collect::<Vec<_>>()
        };
        assert_eq!(old("24.5\n"), ["v22.1.0", "v24.1.0"]);
        assert_eq!(old("24\n"), ["v22.1.0", "v24.1.0", "v24.5.0"]);
        file(&home.path().join(".nvm/alias/lts/jod"), 0);
        fs::write(home.path().join(".nvm/alias/lts/jod"), "v22.1.0\n").unwrap();
        fs::write(home.path().join(".nvm/alias/lts/*"), "lts/jod\n").unwrap();
        assert_eq!(old("lts/*\n"), ["v24.1.0", "v24.5.0"]);
        // An alias that names itself ends too.
        assert_eq!(old("default\n").len(), 3);
    }

    #[test]
    fn a_tool_says_where_its_cache_is_and_clears_it() {
        let (home, env) = home();
        let cache = home.path().join("elsewhere");
        file(&cache.join("x"), 5000);
        tool(
            home.path(),
            "uv",
            &format!(
                "case \"$2\" in dir) echo '{0}' ;; clean) /bin/rm -r '{0}' ;; esac",
                cache.display()
            ),
        );
        let item = find("uv", &env).unwrap();
        assert_eq!(item.paths, std::slice::from_ref(&cache));
        clear(&item, &env).unwrap();
        assert!(!cache.exists());
        assert!(find("uv", &env).is_none(), "nothing left to clear");
        assert!(find("npm", &env).is_none(), "npm is not installed here");
        tool(home.path(), "npm", "echo undefined");
        assert!(find("npm", &env).is_none(), "not a path");
    }

    /// Answers yes, then Enter for ever, and lets go of the file at the first.
    #[cfg(target_os = "linux")]
    struct Quits(Option<fs::File>, bool);

    #[cfg(target_os = "linux")]
    impl std::io::Read for Quits {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let answer: &[u8] = if self.1 { b"\n" } else { b"y\n" };
            if self.1 {
                self.0 = None;
            }
            self.1 = true;
            buffer[..answer.len()].copy_from_slice(answer);
            Ok(answer.len())
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_cache_in_use_is_skipped_or_waited_for() {
        let (home, env) = home();
        let (cache, next) = (home.path().join("uv"), home.path().join("next"));
        file(&cache.join(".lock"), 5000);
        file(&next.join("x"), 5000);
        let open = fs::File::open(cache.join(".lock")).unwrap();
        let found = [item("uv", vec![cache.clone()]), item("npm", vec![next.clone()])];
        assert_eq!(ask(&found[..1], &mut b"y\n".as_slice(), &env).unwrap(), 0);
        // Still in use after Enter, then skipped. The next one has its turn.
        assert_eq!(ask(&found, &mut b"y\n\ns\ny\n".as_slice(), &env).unwrap(), 0);
        assert!(cache.exists() && !next.exists());

        let mut answers = std::io::BufReader::new(Quits(Some(open), false));
        assert_eq!(ask(&found[..1], &mut answers, &env).unwrap(), 0);
        assert!(!cache.exists());
    }

    #[test]
    fn uv_does_not_wait_long() {
        let (home, env) = home();
        let said = home.path().join("said");
        tool(home.path(), "uv", &format!("echo \"$UV_LOCK_TIMEOUT\" > '{}'", said.display()));
        let how = How::Run(vec!["uv", "cache", "clean"]);
        let item = Item { name: "uv", what: String::new(), paths: Vec::new(), keeps: 0, how };
        clear(&item, &env).unwrap();
        assert_eq!(fs::read_to_string(said).unwrap().trim(), UV_PATIENCE);
    }

    #[test]
    fn a_node_version_in_use_stays() {
        let (home, env) = home();
        let root = home.path().join(".nvm/versions/node");
        for name in ["v22.1.0", "v24.5.0", "v24.6.0", "v24.7.0", "v24.8.0", "v24.18.0", "v24.9.0"] {
            file(&root.join(name).join("bin/node"), 10);
            file(&root.join(name).join("lib/node_modules/npm/x"), 10);
        }
        file(&root.join("v24.6.0/lib/node_modules/some-cli/x"), 10);
        fs::create_dir_all(home.path().join(".nvm/alias")).unwrap();
        fs::write(home.path().join(".nvm/alias/default"), "v24.7.0\n").unwrap();
        fs::create_dir_all(home.path().join("bin")).unwrap();
        symlink(root.join("v24.8.0/bin/node"), home.path().join("bin/node")).unwrap();
        let path = [home.path().join("bin"), root.join("v24.5.0/bin"), root.join("v24.9.0/bin")];
        let env = Env { path: Some(std::env::join_paths(path).unwrap()), ..env };
        // 24.18 is the newest 24, and 22.1 the only 22.
        assert_eq!(old_nodes(home.path(), &env), [root.join("v24.5.0"), root.join("v24.9.0")]);
    }

    #[test]
    fn only_stale_cargo_builds_are_found() {
        let (home, _) = home();
        let repos = home.path().join("repos");
        let build = |name: &str, days: u64, tag: bool| {
            let dir = repos.join(name);
            file(&dir.join("Cargo.toml"), 1);
            file(&dir.join("target/debug/x"), 10);
            if tag {
                file(&dir.join("target/CACHEDIR.TAG"), 1);
                age(&dir.join("target/CACHEDIR.TAG"), 90);
            }
            for path in ["target/debug/x", "target/debug", "target"] {
                age(&dir.join(path), days);
            }
            dir.join("target")
        };
        let old = build("old", 30, true);
        let nested = build("work/tree/deep", 30, true);
        build("fresh", 1, true);
        build("not-cargos", 30, false);
        // Rebuilt lately, though the folder itself has not changed since.
        file(&build("rebuilt", 30, true).join("debug/new"), 1);
        symlink(&old, repos.join("link")).unwrap();
        let mut found = Vec::new();
        stale_builds(&repos, CODE_DEPTH, &mut found);
        found.sort();
        assert_eq!(found, [old, nested]);
    }

    #[test]
    fn a_size_counts_a_file_once_and_follows_no_link() {
        let (home, _) = home();
        let dir = home.path().join("cache");
        file(&dir.join("a"), 1 << 20);
        let alone = size_of(std::slice::from_ref(&dir));
        assert!(alone >= 1 << 20);
        fs::hard_link(dir.join("a"), dir.join("b")).unwrap();
        file(&home.path().join("big"), 4 << 20);
        symlink(home.path().join("big"), dir.join("c")).unwrap();
        assert!(size_of(&[dir]) < alone + (1 << 19));
    }

    #[test]
    fn named_things_go_without_a_question() {
        let (home, env) = home();
        let (first, second) = (home.path().join("first"), home.path().join("second"));
        file(&first.join("x"), 5000);
        file(&second.join("x"), 5000);
        let found = [item("npm", vec![first.clone()]), item("thumbnails", vec![second.clone()])];
        assert_eq!(remove(&found, None, &env).unwrap(), 0);
        assert!(!first.exists() && !second.exists());
        // A failure is told by the exit code, and does not keep the next one.
        file(&second.join("x"), 5000);
        let how = How::Run(vec!["missing-tool"]);
        let broken = Item { name: "uv", what: String::new(), paths: Vec::new(), keeps: 0, how };
        let found = [(broken, 0), item("thumbnails", vec![second.clone()])];
        assert_eq!(remove(&found, None, &env).unwrap(), 1);
        assert!(!second.exists());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_named_cache_in_use_stays_unless_someone_says_to_wait() {
        let (home, env) = home();
        let (cache, next) = (home.path().join("uv"), home.path().join("next"));
        file(&cache.join(".lock"), 5000);
        file(&next.join("x"), 5000);
        let open = fs::File::open(cache.join(".lock")).unwrap();
        let found = [item("uv", vec![cache.clone()]), item("npm", vec![next.clone()])];
        // Nobody to answer: it is left alone, which is a failure to say so.
        assert_eq!(remove(&found, None, &env).unwrap(), 1);
        assert!(cache.exists() && !next.exists());
        // Somebody there who skips it: their choice, so no failure.
        let mut skip = b"s\n".as_slice();
        assert_eq!(remove(&found[..1], Some(&mut skip), &env).unwrap(), 0);
        assert!(cache.exists());
        assert_eq!(plan(&found[..1])[0].held_by.len(), 1, "the plan names who holds it");
        // Somebody who quits the app and presses Enter.
        let mut answers = std::io::BufReader::new(Quits(Some(open), true));
        assert_eq!(remove(&found[..1], Some(&mut answers), &env).unwrap(), 0);
        assert!(!cache.exists());
    }

    #[test]
    fn a_plan_says_what_each_thing_costs_to_lose() {
        let step = |name: &'static str, how: How| {
            let what = format!("{name}\u{1b}[31m things");
            Space::of(&Item { name, what, paths: Vec::new(), keeps: 0, how }, 12_000_000)
        };
        let apt = step("apt", How::Run(vec!["sudo", "apt-get", "clean"]));
        assert!(apt.sudo && apt.renewable);
        assert_eq!(apt.command.as_deref(), Some("sudo apt-get clean"));
        assert_eq!(apt.what, "apt[31m things", "nothing that steers a terminal");
        let logs = step("logs", How::Run(vec!["sudo", "journalctl", KEEP_LOG.0]));
        assert!(logs.sudo && !logs.renewable, "old log lines do not come back");
        let node = step("node", How::Delete);
        assert!(!node.sudo && node.renewable && node.command.is_none());
        let held = Space { held_by: vec!["claude (pid 7): uvx serve".into()], ..node };
        let text = table(&[apt, logs, held]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "  apt             12 MB  apt[31m things (sudo)",
                "  logs            12 MB  logs[31m things (sudo)",
                "                         gone for good once removed",
                "  node            12 MB  node[31m things",
                "                         in use by claude (pid 7): uvx serve",
                "  total           36 MB",
            ]
        );
    }

    #[test]
    fn a_plan_ends_with_how_to_remove() {
        assert_eq!(
            how_to_remove(&[], "stockpot restock"),
            "Nothing was removed. To be asked about each: stockpot restock --clean --apply (add \
             names to remove just those, unasked)"
        );
        assert_eq!(
            how_to_remove(&["uv".into(), "npm".into()], "restock"),
            "Nothing was removed. To remove these: restock --clean --apply uv npm"
        );
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(human(26_843_545_600), "26.8 GB");
        assert_eq!(human(1_000_000_000), "1.0 GB");
        assert_eq!(human(999_000_000), "999 MB");
    }
}
