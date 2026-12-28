//! Which apps keep a lock file open, by the names their owner knows them by.
//! Reads `/proc`; without one there is nobody to name.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

/// A terminal's own shell. What someone started from it ends below it.
const SHELLS: [&str; 7] = ["bash", "zsh", "fish", "sh", "dash", "ksh", "nu"];

/// Whether a process belongs to the system and not to an app. In WSL those
/// between a terminal of Windows and its shell are Windows' own.
fn is_system(name: &str) -> bool {
    name == "systemd"
        || name.starts_with("init")
        || name.starts_with("Relay(")
        || name == "SessionLeader"
}

/// No process is this many parents deep.
const DEEPEST: usize = 64;

/// How much of a command line to show.
const SHOWN: usize = 60;

/// An app that has the file open, itself or through what it started.
#[derive(Debug, PartialEq, Eq)]
pub struct Holder {
    pid: u32,
    app: String,
    /// The command lines of the processes that have it open.
    commands: Vec<String>,
}

impl Holder {
    /// `claude-desktop (pid 4562): uv tool uvx browser-use, and 4 more`.
    pub fn line(&self) -> String {
        let first = self.commands.first().map_or("", String::as_str);
        let mut shown: String = first.chars().take(SHOWN).collect();
        if shown.len() < first.len() {
            shown.push('…');
        }
        let more = match self.commands.len() {
            0 | 1 => String::new(),
            count => format!(", and {} more", count - 1),
        };
        format!("{} (pid {}): {shown}{more}", self.app, self.pid)
    }
}

/// The apps that have `file` open, as far as this user may see. `proc` is
/// `/proc`, but for the tests.
pub fn holders(file: &Path, proc: &Path) -> Vec<Holder> {
    let Ok(file) = file.canonicalize() else { return Vec::new() };
    let mut found: Vec<Holder> = Vec::new();
    let mut pids: Vec<u32> =
        paths(proc).iter().filter_map(|path| path.file_name()?.to_str()?.parse().ok()).collect();
    pids.sort_unstable();
    for pid in pids {
        let open = paths(&proc.join(pid.to_string()).join("fd"));
        if !open.iter().any(|fd| fs::read_link(fd).is_ok_and(|target| target == file)) {
            continue;
        }
        // One that ended since holds nothing any more.
        let Some(process) = Process::read(pid, proc) else { continue };
        let command = process.command(proc);
        let app = process.app(proc);
        match found.iter_mut().find(|holder| holder.pid == app.pid) {
            Some(holder) => holder.commands.push(command),
            None => found.push(Holder { pid: app.pid, app: app.name, commands: vec![command] }),
        }
    }
    found
}

/// What `/proc/<pid>/stat` says of a process.
struct Process {
    pid: u32,
    name: String,
    parent: u32,
    /// Whether it leads the session of a terminal.
    leads_terminal: bool,
}

impl Process {
    fn read(pid: u32, proc: &Path) -> Option<Self> {
        let bytes = fs::read(proc.join(pid.to_string()).join("stat")).ok()?;
        let stat = String::from_utf8_lossy(&bytes);
        // `pid (name) state parent group session terminal …`, and the name
        // may hold brackets and spaces of its own.
        let (start, rest) = stat.rsplit_once(')')?;
        let (_, name) = start.split_once('(')?;
        let mut fields = rest.split_whitespace().skip(1);
        let parent = fields.next()?.parse().ok()?;
        let session: u32 = fields.nth(1)?.parse().ok()?;
        let terminal = fields.next()?;
        let leads_terminal = session == pid && terminal != "0";
        Some(Self { pid, name: name.to_owned(), parent, leads_terminal })
    }

    fn command(&self, proc: &Path) -> String {
        let bytes = fs::read(proc.join(self.pid.to_string()).join("cmdline")).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let mut words = text.split('\0').filter(|word| !word.is_empty());
        let Some(program) = words.next() else { return self.name.clone() };
        let program = Path::new(program).file_name().and_then(OsStr::to_str).unwrap_or(program);
        // Up to the first option or setting: what follows may be a secret.
        let words = words.take_while(|word| !word.starts_with('-') && !word.contains(['=', ':']));
        std::iter::once(program).chain(words).collect::<Vec<_>>().join(" ")
    }

    /// The app this belongs to: the outermost parent below the system, or
    /// below the shell of the terminal it was started in.
    fn app(self, proc: &Path) -> Self {
        let mut app = self;
        for _ in 0..DEEPEST {
            if app.parent <= 1 || app.leads_terminal {
                break;
            }
            let Some(parent) = Self::read(app.parent, proc) else { break };
            let shell = parent.leads_terminal && SHELLS.contains(&parent.name.as_str());
            if shell || is_system(&parent.name) {
                break;
            }
            app = parent;
        }
        app
    }
}

fn paths(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path()).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test helper may fail the test")]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// A process in a made-up `/proc`. `stat` is parent, group, session and
    /// terminal.
    fn process(proc: &Path, pid: u32, name: &str, stat: &str, cmdline: &str, open: Option<&Path>) {
        let dir = proc.join(pid.to_string());
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("stat"), format!("{pid} ({name}) S {stat} -1 0\n")).unwrap();
        fs::write(dir.join("cmdline"), cmdline).unwrap();
        if let Some(open) = open {
            symlink(open, dir.join("fd/9")).unwrap();
        }
    }

    #[test]
    fn an_app_is_named_once_for_all_it_started() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (proc, lock) = (root.join("proc"), root.join(".lock"));
        fs::write(&lock, "").unwrap();
        let held = Some(lock.as_path());
        process(&proc, 20, "systemd", "1 20 20 0", "systemd\0--user\0", None);
        process(&proc, 30, "claude-desktop", "20 30 30 0", "claude-desktop\0", None);
        process(&proc, 31, "odd) (name", "30 31 31 0", "disclaimer\0", None);
        process(&proc, 32, "uv", "31 31 31 0", "/bin/uv\0tool\0uvx\0browser-use\0", held);
        process(&proc, 33, "uv", "30 31 31 0", "/bin/uv\0run\0--token\0hush\0", held);
        // In a terminal: what runs in its shell, not the terminal.
        process(&proc, 40, "cosmic-term", "20 40 40 0", "cosmic-term\0", None);
        process(&proc, 41, "bash", "40 41 41 34816", "bash\0", None);
        process(&proc, 42, "claude", "41 42 41 34816", "claude\0", None);
        process(&proc, 43, "uv", "42 42 41 34816", "uv\0run\0y\0--key\0hush\0", held);
        process(&proc, 44, "uv", "41 44 41 34816", "uv\0run\0z\0", held);
        process(&proc, 50, "vim", "41 50 41 34816", "vim\0", None);
        // In WSL there is no terminal above what runs, only Windows' own.
        process(&proc, 60, "init-systemd(Ub", "1 60 60 0", "/init\0", None);
        process(&proc, 61, "SessionLeader", "60 61 61 0", "/init\0", None);
        process(&proc, 62, "Relay(63)", "61 61 61 0", "/init\0", None);
        process(&proc, 63, "npm", "62 63 63 0", "npm\0", None);
        process(&proc, 64, "uv", "63 63 63 0", "uv\0sync\0", held);
        let lines: Vec<String> = holders(&lock, &proc).iter().map(Holder::line).collect();
        assert_eq!(
            lines,
            [
                "claude-desktop (pid 30): uv tool uvx browser-use, and 1 more",
                "claude (pid 42): uv run y",
                "uv (pid 44): uv run z",
                "npm (pid 63): uv sync",
            ]
        );
        assert!(holders(&root.join("missing"), &proc).is_empty());
        assert!(holders(&lock, &root.join("no-proc")).is_empty());
    }

    #[test]
    fn a_long_command_is_cut() {
        let holder = Holder { pid: 1, app: "x".into(), commands: vec!["é".repeat(SHOWN + 1)] };
        assert_eq!(holder.line(), format!("x (pid 1): {}…", "é".repeat(SHOWN)));
    }
}
