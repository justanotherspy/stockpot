//! What is remembered: the choices for next time, and the last backup.

use std::{
    fmt, fs,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use color_eyre::eyre::{Result, WrapErr as _};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    groups,
    home::{Home, write_private},
};

/// A backup older than this is offered again before a firmware update.
const RECENT: Duration = Duration::from_hours(7 * 24);

/// The answers from last time.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Choices {
    pub to: Option<PathBuf>,
    pub groups: Option<Vec<String>>,
    /// Extra paths, relative to the home directory.
    pub include: Vec<PathBuf>,
}

/// A backup that was read back and found whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    /// Seconds since 1970.
    pub at: u64,
    pub to: PathBuf,
    pub snapshot: String,
    pub groups: Vec<String>,
    /// Files that could not be read, so are not in it.
    pub unreadable: usize,
}

fn load<T: DeserializeOwned>(file: &Path) -> Result<Option<T>> {
    match fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .wrap_err_with(|| format!("{} is damaged", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).wrap_err_with(|| format!("reading {}", file.display())),
    }
}

impl Choices {
    pub fn load(home: &Home) -> Result<Self> {
        Ok(load(&home.choices())?.unwrap_or_default())
    }

    pub fn save(&self, home: &Home) -> Result<()> {
        write_private(&home.choices(), &(serde_json::to_string_pretty(self)? + "\n"))
    }
}

impl Record {
    pub fn save(&self, home: &Home) -> Result<()> {
        write_private(&home.record(), &(serde_json::to_string_pretty(self)? + "\n"))
    }
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// A backup in words.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct What {
    ago: String,
    /// Where it is and what is in it.
    rest: String,
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "checked {} in {}", self.ago, self.rest)
    }
}

/// How the last backup stands.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    None,
    Damaged(String),
    /// Made, but too long ago.
    Old(What),
    /// Recent, but without these groups that are usually in one.
    Partial(What, String),
    /// Recent, but its folder is not where it was written.
    Moved(What),
    /// Recent and there. The flag: on the same disk as the home directory.
    Good(What, bool),
}

impl Standing {
    pub fn is_good(&self) -> bool {
        matches!(self, Self::Good(..) | Self::Moved(_))
    }

    /// The same in a few words, for a row of a table.
    pub fn brief(&self) -> String {
        match self {
            Self::None => "none yet".into(),
            Self::Damaged(_) => "unknown (stockpot doctor)".into(),
            Self::Partial(what, without) => format!("checked {}, without {without}", what.ago),
            Self::Old(what) | Self::Moved(what) | Self::Good(what, _) => {
                format!("checked {}", what.ago)
            }
        }
    }
}

impl fmt::Display for Standing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("no backup yet (stockpot freeze makes one)"),
            Self::Damaged(why) => f.write_str(why),
            Self::Old(what) => write!(f, "{what}, more than a week old"),
            Self::Partial(what, without) => write!(f, "{what}, without {without}"),
            Self::Moved(what) => write!(f, "{what}, but the folder is no longer there"),
            Self::Good(what, _) => write!(f, "{what}"),
        }
    }
}

pub(crate) fn standing(home: &Home) -> Standing {
    match load::<Record>(&home.record()) {
        Ok(None) => Standing::None,
        Ok(Some(record)) => judge(home, &record, now()),
        Err(e) => Standing::Damaged(format!("{e:#}")),
    }
}

fn judge(home: &Home, record: &Record, now: u64) -> Standing {
    let mut rest = format!("{} ({})", home.show(&record.to), record.groups.join(", "));
    if record.unreadable > 0 {
        rest += &format!(", without {} unreadable file(s)", record.unreadable);
    }
    let what = What { ago: ago(now.saturating_sub(record.at)), rest };
    // A time in the future is a clock that was wrong, then or now.
    if record.at > now || now - record.at > RECENT.as_secs() {
        return Standing::Old(what);
    }
    let without = groups::left_out(&home.dir, &record.groups);
    if !without.is_empty() {
        return Standing::Partial(what, without.join(", "));
    }
    let disk = |path: &Path| path.metadata().map(|m| m.dev());
    match disk(&record.to.join("repo/config")) {
        Err(_) => Standing::Moved(what),
        Ok(there) => Standing::Good(what, disk(&home.dir).is_ok_and(|here| here == there)),
    }
}

/// How long ago, roughly.
fn ago(seconds: u64) -> String {
    let some = |n: u64, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match seconds {
        0..120 => "just now".into(),
        120..7200 => some(seconds / 60, "minute"),
        7200..172_800 => some(seconds / 3600, "hour"),
        _ => some(seconds / 86_400, "day"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_well() {
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(600), "10 minutes ago");
        assert_eq!(ago(7200), "2 hours ago");
        assert_eq!(ago(172_800), "2 days ago");
    }
}
