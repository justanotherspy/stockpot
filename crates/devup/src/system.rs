//! Which system this is: whether restock's modules are made for it, and what
//! is different on a Mac and where Linux runs inside Windows (WSL).

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// What is said where restock has nothing to do.
pub const ELSEWHERE: &str = "restock is only for macOS, Pop!_OS and Ubuntu";

/// Whether this is a system the modules are written for: macOS, or Pop!_OS or
/// Ubuntu, on a machine of its own or in WSL.
///
/// They install packages and builds made for those, so anywhere else a run
/// would do harm. `RESTOCK_ANY_OS=1` skips the question, for the tests.
#[must_use]
pub fn supported() -> bool {
    mac()
        || std::env::var_os("RESTOCK_ANY_OS").is_some_and(|value| value == "1")
        || std::fs::read_to_string("/etc/os-release").is_ok_and(|text| is_ours(&text))
}

/// Whether an `os-release` file is Pop!_OS's or Ubuntu's.
fn is_ours(os_release: &str) -> bool {
    os_release
        .lines()
        .filter_map(|line| line.trim().strip_prefix("ID="))
        .any(|id| matches!(id.trim_matches('"'), "pop" | "ubuntu"))
}

/// Whether this is a Mac. `STOCKPOT_MAC=1` or `0` answers instead, for the
/// tests.
#[must_use]
pub fn mac() -> bool {
    static MAC: OnceLock<bool> = OnceLock::new();
    *MAC.get_or_init(|| {
        std::env::var_os("STOCKPOT_MAC").map_or(cfg!(target_os = "macos"), |said| said == "1")
    })
}

/// Where Homebrew puts its programs: on Apple silicon, and on Intel.
const BREW: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// `path`, a `PATH`, with Homebrew's folders at its end on a Mac. Only a shell
/// that read its profile has them, and a program started from the Dock or by
/// an editor did not.
#[must_use]
pub fn with_brew(path: &OsStr) -> OsString {
    if mac() { with_folders(path, &BREW) } else { path.to_owned() }
}

/// Where installers put programs, under the home directory.
const HOME_BINS: [&str; 4] = [".local/bin", ".cargo/bin", ".bun/bin", ".grok/bin"];

/// `path` with the folders that installers use at its end. A tool that was
/// just installed is in one of them, and only a new terminal looks there.
pub(crate) fn with_installed(path: &OsStr, home: Option<&Path>) -> OsString {
    let home = home.into_iter().flat_map(|home| HOME_BINS.iter().map(|bin| home.join(bin)));
    let folders: Vec<PathBuf> = home.chain([PathBuf::from("/usr/local/go/bin")]).collect();
    let folders: Vec<&str> = folders.iter().filter_map(|folder| folder.to_str()).collect();
    with_folders(path, &folders)
}

fn with_folders(path: &OsStr, folders: &[&str]) -> OsString {
    let mut all: Vec<PathBuf> = std::env::split_paths(path).collect();
    for folder in folders.iter().map(PathBuf::from) {
        if !all.contains(&folder) {
            all.push(folder);
        }
    }
    std::env::join_paths(all).unwrap_or_else(|_| path.to_owned())
}

/// Whether this Linux runs inside Windows. `STOCKPOT_WSL=1` or `0` answers
/// instead of the kernel, for the tests.
#[must_use]
pub fn wsl() -> bool {
    static WSL: OnceLock<bool> = OnceLock::new();
    *WSL.get_or_init(|| {
        std::env::var_os("STOCKPOT_WSL").map_or_else(
            || {
                std::fs::read_to_string("/proc/sys/kernel/osrelease")
                    .is_ok_and(|text| wsl_kernel(&text))
            },
            |said| said == "1",
        )
    })
}

/// Whether a kernel's release is that of WSL's:
/// `6.6.87.2-microsoft-standard-WSL2`, or `4.4.0-19041-Microsoft` in WSL 1.
#[must_use]
pub fn wsl_kernel(release: &str) -> bool {
    release.to_ascii_lowercase().contains("microsoft")
}

/// A Windows drive that WSL mounted.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Drive {
    /// Its letter, where the mount says it.
    letter: Option<char>,
    /// Where it is, `/mnt/c` unless someone changed that.
    at: PathBuf,
}

/// The Windows drives that are mounted now. None outside WSL.
fn drives() -> Vec<Drive> {
    if !wsl() {
        return Vec::new();
    }
    std::fs::read_to_string("/proc/mounts").map_or_default(|text| drives_in(&text))
}

/// Where the Windows drives are mounted now, `/mnt/c` first where there is
/// one. None outside WSL.
#[must_use]
pub fn windows_drives() -> Vec<PathBuf> {
    let mut at: Vec<PathBuf> = drives().into_iter().map(|drive| drive.at).collect();
    at.sort();
    at
}

/// The Windows drives in the text of `/proc/mounts`.
fn drives_in(mounts: &str) -> Vec<Drive> {
    mounts
        .lines()
        .filter_map(|line| {
            let mut words = line.split(' ');
            let (source, at, _kind, options) =
                (words.next()?, words.next()?, words.next()?, words.next()?);
            let letter = drive_letter(source).or_else(|| {
                options.split([',', ';']).find_map(|word| drive_letter(word.strip_prefix("path=")?))
            });
            let windows = letter.is_some() || source.starts_with("drvfs");
            // The kernel writes a space in a folder's name as `\040`.
            windows.then(|| Drive { letter, at: PathBuf::from(at.replace("\\040", " ")) })
        })
        .collect()
}

/// The letter of a drive as Windows writes one, `C:` or `C:\`, which the
/// kernel's list of mounts has as `C:\134`.
fn drive_letter(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    (chars.next() == Some(':') && matches!(chars.as_str(), "" | "\\" | "\\134"))
        .then(|| letter.to_ascii_uppercase())
}

/// Whether `path` is on the drive Windows itself is on. The disk of a Linux in
/// WSL is a file there, so the two are lost together.
#[must_use]
pub fn on_windows_disk(path: &Path) -> bool {
    on_disk_c(&drives(), path)
}

fn on_disk_c(drives: &[Drive], path: &Path) -> bool {
    drives.iter().any(|drive| drive.letter == Some('C') && path.starts_with(&drive.at))
}

/// `path`, a `PATH`, without the folders of Windows.
///
/// WSL puts Windows' own `PATH` after that of Linux. An `npm` or a `claude`
/// found there is a script that starts the Windows one, and updating or
/// cleaning that from here is not what anybody asked for.
#[must_use]
pub fn linux_path(path: &OsStr) -> OsString {
    without(&drives(), path)
}

fn without(drives: &[Drive], path: &OsStr) -> OsString {
    if drives.is_empty() {
        return path.to_owned();
    }
    let ours = std::env::split_paths(path)
        .filter(|dir| !drives.iter().any(|drive| dir.starts_with(&drive.at)));
    std::env::join_paths(ours).unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As WSL 2 writes it, with a second drive over virtiofs and the two
    /// mounts that are not drives.
    const MOUNTS: &str = "\
/dev/sdd / ext4 rw,relatime,discard,errors=remount-ro,data=ordered 0 0
drivers /usr/lib/wsl/drivers 9p ro,nosuid,nodev,noatime,aname=drivers;fmask=222;dmask=222 0 0
none /mnt/wsl tmpfs rw,relatime 0 0
C:\\134 /mnt/c 9p rw,noatime,aname=drvfs;path=C:\\134;uid=1000;gid=1000;symlinkroot=/mnt/ 0 0
drvfsaD /mnt/my\\040d virtiofs rw,noatime 0 0
";

    #[test]
    fn pop_os_and_ubuntu_are_supported_and_nothing_else() {
        assert!(is_ours("NAME=\"Pop!_OS\"\nID=pop\nID_LIKE=\"ubuntu debian\"\n"));
        assert!(is_ours("ID=\"pop\"\n"));
        assert!(is_ours("PRETTY_NAME=\"Ubuntu 26.04.1 LTS\"\nID=ubuntu\nID_LIKE=debian\n"));
        assert!(!is_ours("NAME=\"Linux Mint\"\nID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"));
        assert!(!is_ours("ID=arch\nVARIANT_ID=pop\n"));
        assert!(!is_ours("ID=debian\n"));
        assert!(!is_ours(""));
    }

    #[test]
    fn homebrew_comes_last_and_once() {
        let path = |path: &str| with_folders(OsStr::new(path), &BREW);
        assert_eq!(path("/usr/bin:/bin"), "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin");
        let there = "/opt/homebrew/bin:/usr/local/bin:/usr/bin";
        assert_eq!(path(there), there);
    }

    #[test]
    fn wsl_is_known_by_its_kernel() {
        assert!(wsl_kernel("6.6.87.2-microsoft-standard-WSL2\n"));
        assert!(wsl_kernel("4.4.0-19041-Microsoft"));
        assert!(!wsl_kernel("6.18.0-13-generic"));
    }

    #[test]
    fn the_windows_drives_are_found_among_the_mounts() {
        let found = drives_in(MOUNTS);
        assert_eq!(
            found,
            [
                Drive { letter: Some('C'), at: "/mnt/c".into() },
                Drive { letter: None, at: "/mnt/my d".into() },
            ]
        );
        assert!(on_disk_c(&found, Path::new("/mnt/c/Users/cook/backup")));
        assert!(!on_disk_c(&found, Path::new("/mnt/my d/backup")));
        assert!(!on_disk_c(&found, Path::new("/mnt/cellar")), "whole names of folders");
        assert!(!on_disk_c(&found, Path::new("/home/cook")));
        assert_eq!(drives_in("/dev/sda1 / ext4 rw 0 0\n"), []);
    }

    #[test]
    fn the_folders_of_windows_leave_the_path() {
        let found = drives_in(MOUNTS);
        let path = "/home/cook/.local/bin:/usr/bin:/usr/lib/wsl/lib:/mnt/c/Program Files/nodejs:\
                    /mnt/cellar/bin:/mnt/my d/tools:/snap/bin";
        assert_eq!(
            without(&found, OsStr::new(path)),
            "/home/cook/.local/bin:/usr/bin:/usr/lib/wsl/lib:/mnt/cellar/bin:/snap/bin"
        );
        assert_eq!(without(&[], OsStr::new(path)), path);
    }
}
