//! Where backups go, and whether that place is there right now. A backup
//! folder on a drive that is not plugged in is said to be away, before
//! anything is asked or written.

use std::{
    fs,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

use serde::Serialize;

use crate::restic::repo_in;

/// Where drives that come and go are mounted.
const DRIVES: &[&str] = &["/media", "/run/media", "/mnt", "/Volumes"];

/// How the backup folder stands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase", tag = "state", content = "why")]
pub enum Place {
    /// A backup is there, and the next one adds to it.
    Ready,
    /// Nothing is there yet: the first backup makes the folder.
    #[default]
    New,
    /// It was there, or its drive was, and is not now. The words say what
    /// is missing.
    Away(String),
    /// It cannot hold a backup. The words say why.
    Refused(String),
}

/// How the words of a place begin whose drive is out.
const NO_DRIVE: &str = "its drive is not plugged in";

impl Place {
    /// Whether naming the folder again would start a new backup there: not
    /// while its drive is out.
    #[must_use]
    pub fn starts_anew(&self) -> bool {
        matches!(self, Self::Away(why) if !why.starts_with(NO_DRIVE))
    }

    /// Whether a backup can be written there now.
    #[must_use]
    pub const fn usable(&self) -> bool {
        matches!(self, Self::Ready | Self::New)
    }

    /// A few words about it, for after the folder's name.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::Ready => "a backup is there, and this adds to it".into(),
            Self::New => "new: the first backup makes it".into(),
            Self::Away(why) => format!("away: {why}"),
            Self::Refused(why) => why.clone(),
        }
    }
}

/// The places where something is mounted.
#[derive(Debug, Clone, Default)]
pub(crate) struct Mounts {
    /// Where drives that come and go are mounted.
    roots: Vec<PathBuf>,
    /// The mount points, when the system lists them.
    points: Option<Vec<PathBuf>>,
}

impl Mounts {
    /// What is mounted now, from `/proc/self/mountinfo` where there is one.
    pub(crate) fn read() -> Self {
        let points = fs::read_to_string("/proc/self/mountinfo").ok().map(|text| points(&text));
        Self { roots: DRIVES.iter().map(PathBuf::from).collect(), points }
    }

    /// With these roots and mount points, for a test.
    #[cfg(test)]
    pub(crate) fn of(roots: &[&Path], points: &[&Path]) -> Self {
        Self {
            roots: roots.iter().map(|p| p.to_path_buf()).collect(),
            points: Some(points.iter().map(|p| p.to_path_buf()).collect()),
        }
    }

    fn mounted(&self, dir: &Path) -> bool {
        self.points.as_ref().map_or_else(
            // No list (macOS): a mount point is on another disk than its parent.
            || {
                let disk = |path: &Path| path.metadata().map(|meta| meta.dev()).ok();
                dir.parent().is_some_and(|up| disk(dir).is_some() && disk(dir) != disk(up))
            },
            |points| points.iter().any(|point| point == dir),
        )
    }

    /// The place for drives that `path` is under, when no drive is mounted
    /// there for it.
    fn missing_drive(&self, path: &Path) -> Option<&Path> {
        let root = self.roots.iter().find(|root| path.starts_with(root) && path != *root)?;
        let mounted = path.ancestors().take_while(|up| up != root).any(|up| self.mounted(up));
        // A disk mounted on the place itself (`mount /dev/sdb1 /mnt`) is a
        // drive as well. Only the list can say so: without one, the place is
        // on another disk than `/` on a Mac with nothing plugged in.
        let whole = self.points.as_ref().is_some_and(|points| points.contains(root));
        (!mounted && !whole).then_some(root.as_path())
    }
}

/// The mount points in the text of `/proc/self/mountinfo`.
fn points(mountinfo: &str) -> Vec<PathBuf> {
    mountinfo
        .lines()
        .filter_map(|line| line.split(' ').nth(4))
        .map(|point| PathBuf::from(unescape(point)))
        .collect()
}

/// A mount point as the kernel writes it: `\040` for a space, and so on.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let digits: String = rest.clone().take(3).collect();
        match u8::from_str_radix(&digits, 8) {
            Ok(byte) if digits.len() == 3 => {
                out.push(char::from(byte));
                rest.nth(2);
            }
            _ => out.push(c),
        }
    }
    out
}

/// How the folder `to` stands for a backup of `home`. `remembered` when it
/// is the folder the last backup went to and nobody named it again just now:
/// such a folder is expected to hold a backup, and one that does not is away.
pub(crate) fn look(home: &Path, to: &Path, remembered: bool, mounts: &Mounts) -> Place {
    if home.starts_with(to) {
        return Place::Refused(format!(
            "the backup needs a folder of its own, not {}",
            to.display()
        ));
    }
    if repo_in(to).is_some_and(|repo| repo == to.join("repo")) {
        return Place::Ready;
    }
    if let Some(root) = mounts.missing_drive(to) {
        return Place::Away(format!(
            "{NO_DRIVE} (nothing is mounted under {} for it)",
            root.display()
        ));
    }
    let gone = |what: &str| Place::Away(what.to_owned());
    match fs::read_dir(to) {
        Ok(mut entries) => match entries.next() {
            Some(_) => Place::Refused(format!(
                "{} has other files in it: name a new or empty folder",
                to.display()
            )),
            None if remembered => gone("the folder is empty now, and a backup was in it"),
            None => Place::New,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if remembered {
                gone("the folder is not there any more")
            } else {
                Place::New
            }
        }
        Err(e) => Place::Refused(format!("{} cannot be used: {e}", to.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(dir: &Path) {
        fs::create_dir_all(dir.join("repo/keys")).unwrap();
        fs::write(dir.join("repo/config"), "").unwrap();
    }

    #[test]
    fn a_folder_is_ready_new_away_or_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(home.join("Documents")).unwrap();
        let mounts = Mounts::of(&[], &[]);
        let at = |to: &Path, remembered| look(&home, to, remembered, &mounts);

        let safe = home.join("safe");
        assert_eq!(at(&safe, false), Place::New);
        // The last backup went there, and now there is nothing.
        assert!(matches!(at(&safe, true), Place::Away(why) if why.contains("not there any more")));
        assert!(at(&safe, true).starts_anew());
        fs::create_dir(&safe).unwrap();
        assert_eq!(at(&safe, false), Place::New);
        assert!(matches!(at(&safe, true), Place::Away(why) if why.contains("empty now")));
        repo(&safe);
        assert_eq!(at(&safe, true), Place::Ready);
        assert_eq!(at(&safe, false), Place::Ready);

        assert!(matches!(at(&home.join("Documents/.."), false), Place::Refused(_)));
        assert!(matches!(at(tmp.path(), false), Place::Refused(why) if why.contains("of its own")));
        fs::write(home.join("Documents/a"), "").unwrap();
        let other = at(&home.join("Documents"), false);
        assert!(matches!(other, Place::Refused(why) if why.contains("other files")));
        assert!(Place::Ready.usable() && Place::New.usable());
        assert!(!Place::Away(String::new()).usable());
    }

    #[test]
    fn a_drive_that_is_not_in_is_away_and_never_written_under() {
        let tmp = tempfile::tempdir().unwrap();
        let media = tmp.path().join("media");
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).unwrap();
        // An unplugged drive leaves nothing, or an empty folder to mount on.
        fs::create_dir_all(media.join("cook")).unwrap();
        fs::create_dir_all(media.join("fixed")).unwrap();
        let none = Mounts::of(&[&media], &[]);
        let gone = media.join("cook/Backup/stockpot");
        let Place::Away(why) = look(&home, &gone, false, &none) else { panic!("not away") };
        assert!(why.starts_with("its drive is not plugged in"), "{why}");
        assert!(why.contains(&media.display().to_string()), "{why}");
        assert!(!Place::Away(why).starts_anew(), "no folder is made where a drive goes");
        // A mount point that stays when its drive is out is no drive either.
        assert!(matches!(look(&home, &media.join("fixed/stockpot"), false, &none), Place::Away(_)));
        assert!(!gone.exists() && !media.join("fixed/stockpot").exists(), "looking made a folder");

        // Plugged in, it is like any other folder.
        fs::create_dir_all(media.join("cook/Backup")).unwrap();
        let drive = media.join("cook/Backup");
        let mounted = Mounts::of(&[&media], &[&drive]);
        assert_eq!(look(&home, &gone, false, &mounted), Place::New);
        // So is a disk mounted on the place for drives itself, as on /mnt.
        let whole = Mounts::of(&[&media], &[&media]);
        assert_eq!(look(&home, &media.join("first/stockpot"), false, &whole), Place::New);
        repo(&gone);
        // A backup that is there is used wherever it is.
        assert_eq!(look(&home, &gone, true, &none), Place::Ready);
    }

    #[test]
    fn mount_points_are_read_with_their_spaces() {
        let text = "36 25 8:1 / / rw - ext4 /dev/sda1 rw\n\
                    97 36 8:17 / /media/cook/My\\040Drive rw,nosuid - exfat /dev/sdb1 rw\n\
                    short line\n";
        assert_eq!(points(text), [PathBuf::from("/"), PathBuf::from("/media/cook/My Drive")]);
        assert_eq!(unescape("a\\134b\\04"), "a\\b\\04");
    }
}
