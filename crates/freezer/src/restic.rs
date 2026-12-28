//! Runs restic. The passphrase only ever goes to it through a pipe.

use std::{
    ffi::OsStr,
    io::{BufRead as _, BufReader, IsTerminal as _, Read as _, Write as _},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use color_eyre::eyre::{Result, WrapErr as _, bail, eyre};
use serde::Deserialize;

use crate::home::{Home, is_program, on_path, path_file, say, size, tool};

/// The first restic whose restore can leave existing files alone.
const OLDEST: (u32, u32) = (0, 17);

/// restic's exit codes that mean something of their own.
const UNREADABLE: i32 = 3;
const LOCKED: i32 = 11;
const WRONG_PASSPHRASE: i32 = 12;

/// The restic that is here: the one `STOCKPOT_RESTIC` names, the one stockpot
/// fetched, or one on `PATH` that is new enough. Only looks.
pub(crate) fn locate(home: &Home) -> Option<PathBuf> {
    if let Some(named) = std::env::var_os("STOCKPOT_RESTIC").filter(|v| !v.is_empty()) {
        return Some(named.into());
    }
    if is_program(&home.restic()) {
        return Some(home.restic());
    }
    on_path("restic").filter(|found| version(found).is_some_and(|version| version >= OLDEST))
}

/// What a plan says where restic is still to be fetched.
pub(crate) const FETCHED: &str =
    "not here yet: --apply fetches the official release from GitHub and checks it";

/// Finds restic, or fetches it: the plan said so.
pub(crate) fn find(home: &Home) -> Result<PathBuf> {
    if let Some(found) = locate(home) {
        return Ok(found);
    }
    say("restic does the encrypting, and stockpot runs it for you. It is not here yet:");
    say("fetching the official release from GitHub and checking it.");
    if !devup::install_restic()? || !is_program(&home.restic()) {
        bail!("restic could not be fetched, see above");
    }
    Ok(home.restic())
}

fn version(program: &Path) -> Option<(u32, u32)> {
    let out = Command::new(program).arg("version").stdin(Stdio::null()).output().ok()?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
}

fn parse_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.strip_prefix("restic ")?.split_whitespace().next()?.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// One restic repository and the way in.
pub(crate) struct Restic {
    program: PathBuf,
    repo: PathBuf,
    passphrase: String,
}

/// One backup in the repository.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Snapshot {
    pub id: String,
    pub short_id: String,
    pub time: String,
    #[serde(default)]
    tags: Vec<String>,
}

/// The tag that says where the home directory was.
const HOME: &str = "home=";
const GROUP: &str = "group=";

impl Snapshot {
    /// The home directory it was made of.
    pub(crate) fn home(&self) -> Option<&str> {
        self.tags.iter().find_map(|tag| tag.strip_prefix(HOME))
    }

    pub(crate) fn groups(&self) -> Vec<&str> {
        self.tags.iter().filter_map(|tag| tag.strip_prefix(GROUP)).collect()
    }

    /// Whether it says it was made after `now`: a clock was wrong.
    pub(crate) fn is_ahead(&self, now: jiff::Timestamp) -> bool {
        self.time.parse::<jiff::Timestamp>().is_ok_and(|made| made > now)
    }

    /// The time, to the minute.
    pub(crate) fn when(&self) -> String {
        self.time.get(..16).unwrap_or(&self.time).replace('T', " ")
    }
}

/// A file or folder in a backup, with its path from the home directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Node {
    pub rel: PathBuf,
    pub dir: bool,
    pub bytes: u64,
}

/// What a backup came to.
#[derive(Debug, Default)]
pub(crate) struct Made {
    pub snapshot: String,
    pub files: u64,
    pub bytes: u64,
    /// What it added to the folder.
    pub added: u64,
    /// What could not be read, with the reason.
    pub unreadable: Vec<String>,
}

// The fields are the keys of restic's JSON lines.
#[allow(clippy::struct_field_names)]
#[derive(Default, Deserialize)]
#[serde(default)]
struct Message {
    message_type: String,
    percent_done: f64,
    total_files_processed: u64,
    total_bytes_processed: u64,
    data_added_packed: u64,
    snapshot_id: String,
    message: String,
    error: Option<Reason>,
    path: Option<PathBuf>,
    r#type: String,
    size: u64,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Reason {
    message: String,
}

impl Restic {
    pub(crate) const fn new(program: PathBuf, repo: PathBuf, passphrase: String) -> Self {
        Self { program, repo, passphrase }
    }

    /// The way in, for the keyring the person asked to keep it in.
    pub(crate) fn passphrase(&self) -> &str {
        &self.passphrase
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        // A RESTIC_PASSWORD or RESTIC_REPOSITORY meant for another backup
        // must not reach this one.
        for (name, _) in std::env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"RESTIC_") {
                command.env_remove(name);
            }
        }
        command.arg("--repo").arg(&self.repo).arg("--no-cache").args(args);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }

    fn start(&self, mut command: Command) -> Result<Child> {
        let mut child =
            command.spawn().wrap_err_with(|| format!("running {}", self.program.display()))?;
        if let Some(mut stdin) = child.stdin.take() {
            // When restic stopped before reading it, its own error says why.
            let _ = writeln!(stdin, "{}", self.passphrase);
        }
        Ok(child)
    }

    /// Runs a command to its end and returns what it printed.
    fn output(&self, command: Command) -> Result<String> {
        let out = self.start(command)?.wait_with_output()?;
        if !out.status.success() {
            return Err(failure(out.status.code(), &String::from_utf8_lossy(&out.stderr)));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Runs a command to its end and hands `each` every line it prints as it
    /// comes: what a long run says (a line for every file of a backup, or
    /// for every second of a restore) is never held whole. When restic
    /// itself failed, that is the error, whatever `each` made of its lines.
    fn each_line(&self, command: Command, mut each: impl FnMut(&str) -> Result<()>) -> Result<()> {
        let mut child = self.start(command)?;
        let errors = child.stderr.take();
        let errors = std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(mut pipe) = errors {
                let _ = pipe.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        });
        let mut read = Ok(());
        let mut line = Vec::new();
        let mut pipe = child.stdout.take().map(BufReader::new);
        while let Some(pipe) = pipe.as_mut() {
            line.clear();
            match pipe.read_until(b'\n', &mut line) {
                Ok(0) => break,
                // After a line that could not be used the rest is still
                // read, so that restic can end and say what it has to.
                Ok(_) if read.is_ok() => {
                    read = each(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']));
                }
                Ok(_) => {}
                Err(e) => {
                    let _ = child.kill();
                    read = read.and(Err(e.into()));
                    break;
                }
            }
        }
        let status = child.wait()?;
        let errors = errors.join().unwrap_or_default();
        if !status.success() {
            return Err(failure(status.code(), &errors));
        }
        read
    }

    /// Makes the repository.
    pub(crate) fn init(&self) -> Result<()> {
        self.output(self.command(&["init", "--json"])).map(drop).inspect_err(|_| {
            // Half a repository would be in the way of the next try. It is only
            // made in an empty folder, so there is nothing else in it.
            let _ = std::fs::remove_dir_all(&self.repo);
        })
    }

    /// Whether the passphrase opens the repository.
    pub(crate) fn opens(&self) -> Result<bool> {
        let out = self.start(self.command(&["cat", "config", "--no-lock"]))?.wait_with_output()?;
        match out.status.code() {
            Some(0) => Ok(true),
            Some(WRONG_PASSPHRASE) => Ok(false),
            code => Err(failure(code, &String::from_utf8_lossy(&out.stderr))),
        }
    }

    /// Clears the lock of a run that was cut off. restic leaves alone the
    /// lock of one that is still going.
    pub(crate) fn unlock(&self) -> Result<()> {
        self.output(self.command(&["unlock"])).map(drop)
    }

    /// Backs up `targets` without what `excludes` matches.
    pub(crate) fn backup(
        &self,
        home: &Path,
        groups: &[&str],
        targets: &[PathBuf],
        excludes: &Path,
    ) -> Result<Made> {
        let home = home
            .to_str()
            .filter(|h| !h.contains(','))
            .ok_or_else(|| eyre!("the path of the home directory has a comma or is not UTF-8"))?;
        // Fewer, larger files upload better than the usual 16 MB ones. The
        // host name is fixed so that every run builds on the one before.
        let mut command = self.command(&["backup", "--json", "--one-file-system"]);
        command.args(["--host", "stockpot", "--group-by", "host", "--pack-size", "64"]);
        command.arg("--tag").arg(format!("{HOME}{home}"));
        for group in groups {
            command.arg("--tag").arg(format!("{GROUP}{group}"));
        }
        // Not as arguments, which every user of the computer can see.
        let targets = path_file(targets)?;
        command.arg("--exclude-file").arg(excludes).arg("--files-from-raw").arg(targets.path());

        let mut child = self.start(command)?;
        let errors = child.stderr.take();
        let errors = std::thread::spawn(move || {
            errors
                .map(|pipe| BufReader::new(pipe).lines().map_while(Result::ok).collect::<Vec<_>>())
        });
        let mut made = Made::default();
        let show = std::io::stdout().is_terminal();
        for line in child.stdout.take().into_iter().flat_map(|pipe| BufReader::new(pipe).lines()) {
            let Ok(message) = serde_json::from_str::<Message>(&line?) else { continue };
            match message.message_type.as_str() {
                "status" if show => progress(&format!("{:.0}%", message.percent_done * 100.0)),
                "summary" => {
                    made.snapshot = message.snapshot_id;
                    made.files = message.total_files_processed;
                    made.bytes = message.total_bytes_processed;
                    made.added = message.data_added_packed;
                }
                _ => {}
            }
        }
        if show {
            progress("");
        }
        let code = child.wait()?.code();
        let errors = errors.join().ok().flatten().unwrap_or_default();
        made.unreadable = errors
            .iter()
            .filter_map(|line| serde_json::from_str::<Message>(line).ok())
            .filter(|message| message.message_type == "error")
            .filter_map(|message| Some(message.error?.message))
            .collect();
        match code {
            Some(0 | UNREADABLE) if !made.snapshot.is_empty() => {
                if code == Some(UNREADABLE) && made.unreadable.is_empty() {
                    made.unreadable.push("a file restic did not name".into());
                }
                Ok(made)
            }
            code => Err(failure(code, &errors.join("\n"))),
        }
    }

    /// Reads the whole repository back and checks every byte of it. The
    /// progress is restic's own, when someone is watching.
    pub(crate) fn check(&self) -> Result<()> {
        let mut command = self.command(&["check", "--read-data"]);
        if !std::io::stdout().is_terminal() {
            return self.output(command).map(drop);
        }
        command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
        let status = self.start(command)?.wait()?;
        if status.success() { Ok(()) } else { Err(failure(status.code(), "see above")) }
    }

    /// Every backup, the oldest first.
    pub(crate) fn snapshots(&self) -> Result<Vec<Snapshot>> {
        let text = self.output(self.command(&["snapshots", "--json", "--no-lock"]))?;
        serde_json::from_str(&text).wrap_err("reading restic's list of backups")
    }

    /// Everything in a backup.
    pub(crate) fn list(&self, of: &Snapshot) -> Result<Vec<Node>> {
        let mut command = self.command(&["ls", "--json", "--no-lock"]);
        command.arg(root(of)?);
        let mut nodes = Vec::new();
        // A line for every file: read one at a time, and only the node kept.
        self.each_line(command, |line| {
            let message: Message = serde_json::from_str(line).wrap_err("reading restic's list")?;
            // A socket is nothing without the program behind it, and stays away.
            if message.r#type == "socket" {
                return Ok(());
            }
            if let ("node", Some(path)) = (message.message_type.as_str(), message.path) {
                let rel = path.strip_prefix("/").unwrap_or(&path).to_path_buf();
                nodes.push(Node { rel, dir: message.r#type == "dir", bytes: message.size });
            }
            Ok(())
        })?;
        Ok(nodes)
    }

    /// Restores what `includes` matches into `to`, and checks what it wrote.
    /// How far it is shows as it goes, when someone is watching.
    pub(crate) fn restore(
        &self,
        from: &Snapshot,
        includes: &Path,
        to: &Path,
        overwrite: bool,
    ) -> Result<()> {
        let mut command = self.command(&["restore", "--json", "--no-lock", "--verify"]);
        command.args(["--overwrite", if overwrite { "always" } else { "never" }]);
        command.arg("--include-file").arg(includes).arg("--target").arg(to).arg(root(from)?);
        let show = std::io::stdout().is_terminal();
        let done = self.each_line(command, |line| {
            if let Some(percent) = restored(line).filter(|_| show) {
                progress(&format!("{percent}%"));
            }
            Ok(())
        });
        if show {
            progress("");
        }
        done
    }
}

/// The home directory inside a backup, the way restic names it.
fn root(of: &Snapshot) -> Result<String> {
    let home = of.home().ok_or_else(|| eyre!("backup {} was not made by stockpot", of.short_id))?;
    Ok(format!("{}:{home}", of.id))
}

/// How much of a restore is done, in percent, when this line of
/// `restic restore --json` says so.
fn restored(line: &str) -> Option<u8> {
    let message: Message = serde_json::from_str(line).ok()?;
    let share = message.percent_done.clamp(0.0, 1.0) * 100.0;
    (message.message_type == "status").then(|| format!("{share:.0}").parse().ok()).flatten()
}

/// Rewrites the line the cursor is on.
fn progress(text: &str) {
    let mut out = std::io::stdout();
    let _ = write!(out, "\r\x1b[K{text}");
    let _ = out.flush();
}

/// What went wrong, in restic's words when there are no better ones.
fn failure(code: Option<i32>, stderr: &str) -> color_eyre::Report {
    match code {
        Some(WRONG_PASSPHRASE) => eyre!("that passphrase does not open this backup"),
        Some(LOCKED) => eyre!("another backup is using this folder"),
        _ => {
            let words: Vec<String> = stderr
                .lines()
                .map(|line| match serde_json::from_str::<Message>(line) {
                    Ok(Message { error: Some(error), .. }) => error.message,
                    Ok(message) if !message.message.is_empty() => message.message,
                    _ => line.to_owned(),
                })
                .collect();
            // restic names files in what it says, and a name can hold anything.
            eyre!("restic failed: {}", devup::plain(&words.join("; ")))
        }
    }
}

/// Where the repository is in a backup folder someone named: in `repo`, or
/// the folder itself.
pub(crate) fn repo_in(dir: &Path) -> Option<PathBuf> {
    [dir.join("repo"), dir.to_path_buf()]
        .into_iter()
        .find(|repo| repo.join("config").is_file() && repo.join("keys").is_dir())
}

/// Bytes free on the disk of `dir`, when `df` can tell.
pub(crate) fn free(dir: &Path) -> Option<u64> {
    let args = [OsStr::new("--output=avail"), OsStr::new("-B1"), dir.as_os_str()];
    let out = tool("df")?.args(args).stderr(Stdio::null()).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().nth(1)?.trim().parse().ok()
}

/// The sentence for a backup that may not fit.
pub(crate) fn tight(need: u64, free: u64) -> String {
    format!("This is up to {}, and {} is free there.", size(need), size(free))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        let of = |s: &str| parse_version(s);
        assert_eq!(of("restic 0.20.0 compiled with go1.27.4 on linux/amd64\n"), Some((0, 20)));
        assert_eq!(of("restic 0.16.4 compiled"), Some((0, 16)));
        assert_eq!(of("something else"), None);
        assert!((0, 16) < OLDEST && (1, 0) > OLDEST);
    }

    /// A stand-in for restic that reads the passphrase and runs `script`.
    fn stand_in(dir: &Path, script: &str) -> Restic {
        use std::os::unix::fs::PermissionsExt as _;
        let program = dir.join("restic");
        std::fs::write(&program, format!("#!/bin/sh\ncat > /dev/null\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Restic::new(program, dir.join("repo"), "a passphrase".into())
    }

    #[test]
    fn a_long_list_is_read_a_line_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let snapshot: Snapshot = serde_json::from_str(
            r#"{"id":"abc","short_id":"ab","time":"2026-01-01T00:00:00Z","tags":["home=/home/cook"]}"#,
        )
        .unwrap();
        let ls = r#"echo '{"message_type":"snapshot","id":"abc"}'
echo '{"message_type":"node","type":"dir","path":"/Documents"}'
echo '{"message_type":"node","type":"file","path":"/Documents/a","size":5}'
echo '{"message_type":"node","type":"socket","path":"/run.sock"}'"#;
        let nodes = stand_in(tmp.path(), ls).list(&snapshot).unwrap();
        let node = |rel: &str, dir, bytes| Node { rel: rel.into(), dir, bytes };
        assert_eq!(nodes, [node("Documents", true, 0), node("Documents/a", false, 5)]);

        // What restic says when it fails is the error, also after a line that
        // made no sense and more output than a pipe holds.
        let fails = "echo 'not json'; head -c 200000 /dev/zero | tr '\\0' x; echo; \
                     echo 'Fatal: no' >&2; exit 1";
        let said = stand_in(tmp.path(), fails).list(&snapshot).unwrap_err();
        assert_eq!(said.to_string(), "restic failed: Fatal: no");
        // A list that cannot be read is said when restic itself was content.
        let said = stand_in(tmp.path(), "echo 'not json'").list(&snapshot).unwrap_err();
        assert_eq!(said.to_string(), "reading restic's list");
    }

    #[test]
    fn how_far_a_restore_is_comes_from_its_status_lines() {
        assert_eq!(restored(r#"{"message_type":"status","percent_done":0.426}"#), Some(43));
        assert_eq!(restored(r#"{"message_type":"status","percent_done":7}"#), Some(100));
        assert_eq!(restored(r#"{"message_type":"summary","percent_done":1}"#), None);
        assert_eq!(restored("Fatal: not json"), None);
    }

    #[test]
    fn a_failure_is_in_words() {
        let says = |code, text: &str| failure(Some(code), text).to_string();
        assert!(says(12, "").contains("passphrase"));
        assert_eq!(
            says(1, r#"{"message_type":"exit_error","code":1,"message":"Fatal: no space"}"#),
            "restic failed: Fatal: no space"
        );
        assert_eq!(says(1, "plain"), "restic failed: plain");
        // The error is printed as it is, so a file's name in it is made safe here.
        assert_eq!(
            says(1, "open /home/cook/a\x1b[2Jb\x07: denied\nand\x1b]0;t\x07 more"),
            "restic failed: open /home/cook/a[2Jb: denied; and]0;t more"
        );
    }
}
