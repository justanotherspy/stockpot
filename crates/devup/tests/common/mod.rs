//! A fake devup checkout and a fake home. No test here may run a real module.
#![allow(dead_code, reason = "each test binary uses its own part of this")]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, SystemTime},
};

use tempfile::TempDir;

/// The port.
pub(crate) const PORT: &str = env!("CARGO_BIN_EXE_devup");

/// A checkout with a manifest and scripts, in a temp dir with the homes.
pub(crate) struct World {
    root: TempDir,
}

/// What a run printed, with durations and the home path made comparable.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ran {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl World {
    /// Lays out `manifest` and `scripts` (paths relative to the checkout).
    pub(crate) fn new(manifest: &str, scripts: &[(&str, &str)]) -> Self {
        let world = Self { root: tempfile::tempdir().unwrap() };
        fs::create_dir_all(world.repo().join("modules")).unwrap();
        fs::write(world.repo().join("modules.json"), manifest).unwrap();
        for (path, text) in scripts {
            write_script(&world.repo().join(path), text);
        }
        world
    }

    /// The checkout.
    pub(crate) fn repo(&self) -> PathBuf {
        self.root.path().join("repo")
    }

    /// One of the homes.
    pub(crate) fn home(&self, name: &str) -> PathBuf {
        let home = self.root.path().join(name);
        fs::create_dir_all(&home).unwrap();
        home
    }

    /// Records a success of `module` that long ago.
    pub(crate) fn stamp(&self, home: &str, module: &str, age: Duration) {
        let dir = self.home(home).join(".local/state/devup");
        fs::create_dir_all(&dir).unwrap();
        let file = fs::File::create(dir.join(module)).unwrap();
        file.set_modified(SystemTime::now().checked_sub(age).unwrap()).unwrap();
    }

    /// `program` with an environment of its own: a fake home, the system PATH
    /// and nothing of the caller's.
    pub(crate) fn command(&self, program: &Path, home: &str, args: &[&str]) -> Command {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.home(home))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("RESTOCK_ANY_OS", "1")
            .env("STOCKPOT_WSL", "0")
            .env("STOCKPOT_MAC", "0")
            .current_dir(self.root.path())
            .stdin(Stdio::null());
        command
    }

    /// The port, reading this checkout's manifest.
    pub(crate) fn port(&self, home: &str, args: &[&str]) -> Command {
        let mut command = self.command(Path::new(PORT), home, args);
        command.env("DEVUP_DIR", self.repo());
        command
    }

    /// Makes an output comparable between two homes and two moments.
    pub(crate) fn read(&self, home: &str, output: &Output) -> Ran {
        let home = self.home(home).display().to_string();
        let clean =
            |bytes: &[u8]| mask_durations(&String::from_utf8_lossy(bytes).replace(&home, "$HOME"));
        Ran {
            code: output.status.code(),
            stdout: clean(&output.stdout),
            stderr: clean(&output.stderr),
        }
    }
}

/// Writes an executable file.
pub(crate) fn write_script(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Every file under `dir` with its contents, sorted.
pub(crate) fn tree(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).into_iter().flatten() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let text = fs::read_to_string(&path).unwrap();
                files.push((path.strip_prefix(dir).unwrap().to_path_buf(), text));
            }
        }
    }
    files.sort();
    files
}

/// Replaces every `42s` with `Ns`: the runs need not take equally long.
fn mask_durations(text: &str) -> String {
    let mut out = String::new();
    let mut digits = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        let ends_here = !chars.peek().is_some_and(|next| next.is_alphanumeric());
        if c == 's' && !digits.is_empty() && ends_here {
            out.push('N');
        } else {
            out.push_str(&digits);
        }
        digits.clear();
        out.push(c);
    }
    out + &digits
}

/// Says in the test's own output why it checked nothing.
// The harness captures what `eprintln!` writes and shows it with its test.
#[allow(clippy::print_stderr)]
pub(crate) fn skip(why: &str) {
    eprintln!("skipped: {why}");
}

/// Whether `tool` can be run here.
pub(crate) fn has(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}
