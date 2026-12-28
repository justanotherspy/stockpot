//! The system keyring, for a passphrase the person asked to have kept:
//! `secret-tool` (libsecret) on Linux, `security` (the Keychain) on macOS.
//!
//! The passphrase goes to and from those programs through a pipe. It is never
//! an argument, never in a file and never in anyone's environment.

use std::{
    ffi::OsStr,
    fmt::Write as _,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use color_eyre::eyre::{Result, WrapErr as _, bail};

use crate::home::is_program;

/// The name every entry is kept under.
const SERVICE: &str = "stockpot-freeze";

/// How long a keyring gets to answer. A locked one may be asking the person
/// to unlock it, so this is not short.
const PATIENCE: Duration = Duration::from_secs(60);

/// `security`'s exit code for an entry that is not there.
const NOT_FOUND: i32 = 44;

/// Somewhere the system keeps secrets, one for each backup folder.
pub(crate) trait Keyring {
    /// What it is, for a sentence: "the system keyring (secret-tool)".
    fn name(&self) -> &'static str;

    /// The passphrase kept for `folder`, when there is one.
    fn get(&self, folder: &Path) -> Result<Option<String>>;

    /// Keeps `passphrase` for `folder`, in place of one that was there.
    fn put(&self, folder: &Path, passphrase: &str) -> Result<()>;

    /// Forgets the passphrase for `folder`. Fine when there was none.
    fn forget(&self, folder: &Path) -> Result<()>;
}

/// The keyring of this system, when its program is here.
pub(crate) fn system() -> Option<Box<dyn Keyring>> {
    find(&std::env::var_os("PATH")?, cfg!(target_os = "macos"))
}

/// The keyring whose program is on `path`: the Keychain on macOS, libsecret
/// anywhere else.
fn find(path: &OsStr, macos: bool) -> Option<Box<dyn Keyring>> {
    // Never a program from a folder named by a relative path.
    let program = |tool: &str| {
        std::env::split_paths(path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(tool))
            .find(|file| is_program(file))
    };
    if macos {
        program("security").map(|program| -> Box<dyn Keyring> { Box::new(Security { program }) })
    } else {
        program("secret-tool")
            .map(|program| -> Box<dyn Keyring> { Box::new(SecretTool { program }) })
    }
}

/// What a keyring program said.
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

/// Runs `program` with `input` on its stdin, for as long as [`PATIENCE`].
fn run(program: &Path, args: &[&OsStr], input: &str) -> Result<Said> {
    type Pipe = Box<dyn std::io::Read + Send>;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .wrap_err_with(|| format!("running {}", program.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A program that stopped before reading says why itself.
        let _ = stdin.write_all(input.as_bytes());
    }
    let read = |pipe: Option<Pipe>| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|pipe| -> Pipe { Box::new(pipe) }));
    let err = read(child.stderr.take().map(|pipe| -> Pipe { Box::new(pipe) }));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > PATIENCE {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{} did not answer", program.display());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Ok(Said {
        code: status.code(),
        out: out.join().unwrap_or_default(),
        err: err.join().unwrap_or_default(),
    })
}

/// Why a keyring program failed, without anything it was given.
fn failed(what: &str, said: &Said) -> color_eyre::Report {
    let why = said.err.lines().next().unwrap_or_default().trim();
    if why.is_empty() {
        color_eyre::eyre::eyre!("the keyring could not {what}")
    } else {
        color_eyre::eyre::eyre!("the keyring could not {what}: {}", devup::plain(why))
    }
}

/// The folder as one word that needs no quoting anywhere.
fn account(folder: &Path) -> String {
    let mut out = String::new();
    for byte in folder.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'-' => {
                out.push(char::from(*byte));
            }
            other => {
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

/// libsecret, through `secret-tool`.
pub(crate) struct SecretTool {
    program: PathBuf,
}

impl SecretTool {
    fn ask(&self, verb: &str, more: &[&str], folder: &Path, input: &str) -> Result<Said> {
        let account = account(folder);
        let mut args: Vec<&OsStr> = vec![OsStr::new(verb)];
        args.extend(more.iter().map(OsStr::new));
        args.extend(["service", SERVICE, "folder", &account].map(OsStr::new));
        run(&self.program, &args, input)
    }
}

impl Keyring for SecretTool {
    fn name(&self) -> &'static str {
        "the system keyring (secret-tool)"
    }

    fn get(&self, folder: &Path) -> Result<Option<String>> {
        let said = self.ask("lookup", &[], folder, "")?;
        let found = said.out.strip_suffix('\n').unwrap_or(&said.out);
        match said.code {
            Some(0) if !found.is_empty() => Ok(Some(found.to_owned())),
            // It says nothing and exits 1 when there is no such entry.
            Some(0 | 1) if said.err.trim().is_empty() => Ok(None),
            _ => Err(failed("be read", &said)),
        }
    }

    fn put(&self, folder: &Path, passphrase: &str) -> Result<()> {
        // It reads the secret from its stdin, to the end.
        let said = self.ask("store", &["--label", "stockpot backup"], folder, passphrase)?;
        if said.code == Some(0) { Ok(()) } else { Err(failed("keep the passphrase", &said)) }
    }

    fn forget(&self, folder: &Path) -> Result<()> {
        let said = self.ask("clear", &[], folder, "")?;
        if said.code == Some(0) { Ok(()) } else { Err(failed("forget the passphrase", &said)) }
    }
}

/// The macOS Keychain, through `security`.
pub(crate) struct Security {
    program: PathBuf,
}

impl Keyring for Security {
    fn name(&self) -> &'static str {
        "the macOS Keychain"
    }

    fn get(&self, folder: &Path) -> Result<Option<String>> {
        let account = account(folder);
        let args = ["find-generic-password", "-s", SERVICE, "-a", &account, "-w"];
        let said = run(&self.program, &args.map(OsStr::new), "")?;
        let found = said.out.strip_suffix('\n').unwrap_or(&said.out);
        match said.code {
            Some(0) if !found.is_empty() => Ok(Some(found.to_owned())),
            Some(NOT_FOUND) => Ok(None),
            _ => Err(failed("be read", &said)),
        }
    }

    fn put(&self, folder: &Path, passphrase: &str) -> Result<()> {
        // As a command on its stdin, so the passphrase is in nobody's list of
        // processes. In hex, so no character of it can end the command.
        let hex = passphrase.bytes().fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
        let command =
            format!("add-generic-password -U -s {SERVICE} -a {} -X {hex}\n", account(folder));
        let said = run(&self.program, &[OsStr::new("-i")], &command)?;
        // In this mode it goes on after a command that failed, so the only
        // sure sign is that the passphrase reads back.
        if said.code == Some(0) && self.get(folder).ok().flatten().as_deref() == Some(passphrase) {
            Ok(())
        } else {
            Err(failed("keep the passphrase", &said))
        }
    }

    fn forget(&self, folder: &Path) -> Result<()> {
        let account = account(folder);
        let args = ["delete-generic-password", "-s", SERVICE, "-a", &account];
        let said = run(&self.program, &args.map(OsStr::new), "")?;
        match said.code {
            Some(0 | NOT_FOUND) => Ok(()),
            _ => Err(failed("forget the passphrase", &said)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _};

    use super::*;

    /// A `secret-tool` that keeps its secrets in files beside itself, and
    /// writes down how it was called.
    const SECRET_TOOL: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$@" >> "$here/calls"
verb=$1; shift
[ "$verb" = store ] && shift 2
key=$(echo "$@" | tr -c 'A-Za-z0-9\n' _)
case $verb in
  store) cat > "$here/$key" ;;
  lookup) [ -f "$here/$key" ] || exit 1; cat "$here/$key" ;;
  clear) rm -f "$here/$key" ;;
  *) echo "what is $verb" >&2; exit 2 ;;
esac
"#;

    /// A `security` that does the same, and reads `-i` commands from stdin.
    const SECURITY: &str = r#"#!/bin/bash
here=$(dirname "$0")
echo "$@" >> "$here/calls"
unhex() { printf "$(echo "$1" | sed 's/../\\x&/g')"; }
case $1 in
  -i)
    read -r verb u s service a account x hex
    [ "$verb $u $s $a $x" = "add-generic-password -U -s -a -X" ] || { echo "bad command" >&2; exit 0; }
    unhex "$hex" > "$here/$service$(echo "$account" | tr / _)" ;;
  find-generic-password)
    file="$here/$3$(echo "$5" | tr / _)"
    [ -f "$file" ] || { echo "The specified item could not be found in the keychain." >&2; exit 44; }
    cat "$file"; echo ;;
  delete-generic-password)
    file="$here/$3$(echo "$5" | tr / _)"
    [ -f "$file" ] || exit 44
    rm "$file" ;;
esac
"#;

    fn stub(dir: &Path, name: &str, script: &str) -> PathBuf {
        let file = dir.join(name);
        fs::write(&file, script).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        file
    }

    /// Keeps, reads back, replaces and forgets, and never names the
    /// passphrase on a command line.
    fn round_trip(keyring: &dyn Keyring, calls: &Path) {
        let folder = Path::new("/media/cook/My Drive/stockpot");
        let other = Path::new("/media/cook/other");
        assert_eq!(keyring.get(folder).unwrap(), None);
        let passphrase = "correct horse battery 'staple' \"$HOME\" \\ é";
        keyring.put(folder, passphrase).unwrap();
        assert_eq!(keyring.get(folder).unwrap().as_deref(), Some(passphrase));
        assert_eq!(keyring.get(other).unwrap(), None, "one entry for each folder");
        keyring.put(folder, "another one entirely").unwrap();
        assert_eq!(keyring.get(folder).unwrap().as_deref(), Some("another one entirely"));
        keyring.forget(folder).unwrap();
        assert_eq!(keyring.get(folder).unwrap(), None);
        keyring.forget(folder).unwrap();

        let calls = fs::read_to_string(calls).unwrap();
        assert!(calls.contains(SERVICE), "{calls}");
        assert!(calls.contains("/media/cook/My%20Drive/stockpot"), "{calls}");
        for secret in ["horse", "staple", "another one"] {
            assert!(!calls.contains(secret), "the passphrase was an argument: {calls}");
        }
    }

    #[test]
    fn secret_tool_keeps_reads_and_forgets() {
        let tmp = tempfile::tempdir().unwrap();
        let program = stub(tmp.path(), "secret-tool", SECRET_TOOL);
        round_trip(&SecretTool { program }, &tmp.path().join("calls"));
    }

    #[test]
    fn the_keychain_keeps_reads_and_forgets() {
        let tmp = tempfile::tempdir().unwrap();
        let program = stub(tmp.path(), "security", SECURITY);
        round_trip(&Security { program }, &tmp.path().join("calls"));
    }

    #[test]
    fn the_keyring_is_the_one_whose_program_is_on_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        let (linux, mac) = (tmp.path().join("linux"), tmp.path().join("mac"));
        fs::create_dir_all(&linux).unwrap();
        fs::create_dir_all(&mac).unwrap();
        stub(&linux, "secret-tool", SECRET_TOOL);
        stub(&mac, "security", SECURITY);
        let path = std::env::join_paths([&linux, &mac]).unwrap();
        let name = |macos| find(&path, macos).map(|keyring| keyring.name());
        assert_eq!(name(false), Some("the system keyring (secret-tool)"));
        assert_eq!(name(true), Some("the macOS Keychain"));
        // Neither is found where it is not, or by a relative path.
        assert!(find(mac.as_os_str(), false).is_none());
        assert!(find(linux.as_os_str(), true).is_none());
        assert!(find(OsStr::new("."), false).is_none());
    }

    #[test]
    fn a_keyring_that_fails_says_so_without_the_passphrase() {
        let tmp = tempfile::tempdir().unwrap();
        let script = "#!/bin/sh\ncat > /dev/null\necho 'Cannot autolaunch D-Bus' >&2\nexit 1\n";
        let keyring = SecretTool { program: stub(tmp.path(), "secret-tool", script) };
        let folder = Path::new("/b");
        let why = keyring.put(folder, "a secret passphrase").unwrap_err().to_string();
        assert_eq!(why, "the keyring could not keep the passphrase: Cannot autolaunch D-Bus");
        assert!(keyring.get(folder).is_err());
        let gone = SecretTool { program: tmp.path().join("nothing-here") };
        assert!(gone.get(folder).is_err());
    }
}
