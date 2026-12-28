//! What is remembered: the choices for next time, the last backup, and the
//! last try that failed.

use std::{
    fmt::{self, Write as _},
    fs,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use color_eyre::eyre::{Result, WrapErr as _};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    groups,
    home::{Home, size, write_private},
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
    /// Whether the passphrase is kept in the system keyring. Nothing until
    /// the person was asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyring: Option<bool>,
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
    /// How many files it holds. Nothing in a record from before this was kept.
    #[serde(default)]
    pub files: u64,
    /// How many bytes those are, before encryption.
    #[serde(default)]
    pub bytes: u64,
    /// How much this run added to the folder.
    #[serde(default)]
    pub added: u64,
}

/// A try at a backup that started writing and did not end well.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Failure {
    /// Seconds since 1970.
    pub at: u64,
    pub to: PathBuf,
    pub why: String,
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
    pub(crate) fn load(home: &Home) -> Result<Self> {
        Ok(load(&home.choices())?.unwrap_or_default())
    }

    pub(crate) fn save(&self, home: &Home) -> Result<()> {
        write_private(&home.choices(), &(serde_json::to_string_pretty(self)? + "\n"))
    }
}

impl Record {
    /// Writes it, and forgets a failure from before it.
    pub(crate) fn save(&self, home: &Home) -> Result<()> {
        write_private(&home.record(), &(serde_json::to_string_pretty(self)? + "\n"))?;
        Failure::clear(home);
        Ok(())
    }
}

impl Failure {
    /// Notes that a backup into `to` failed just now. Best effort: the
    /// failure itself is what the person is told about.
    pub(crate) fn note(home: &Home, to: &Path, why: &str) {
        let failure = Self { at: now(), to: to.to_path_buf(), why: why.to_owned() };
        if let Ok(text) = serde_json::to_string_pretty(&failure) {
            let _ = write_private(&home.failed(), &(text + "\n"));
        }
    }

    fn clear(home: &Home) {
        let _ = fs::remove_file(home.failed());
    }

    fn load(home: &Home) -> Option<Self> {
        load(&home.failed()).ok().flatten()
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
    pub(crate) const fn is_good(&self) -> bool {
        matches!(self, Self::Good(..) | Self::Moved(_))
    }

    /// The same in a few words, for a row of a table.
    pub(crate) fn brief(&self) -> String {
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
            Self::None => f.write_str("no backup yet (stockpot freeze --apply makes one)"),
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
        let _ = write!(rest, ", without {} unreadable file(s)", record.unreadable);
    }
    let what = What { ago: ago(now.saturating_sub(record.at)), rest };
    // A time in the future is a clock that was wrong, then or now.
    if record.at > now || now.saturating_sub(record.at) > RECENT.as_secs() {
        return Standing::Old(what);
    }
    let without = groups::left_out(&home.dir, &record.groups);
    if !without.is_empty() {
        return Standing::Partial(what, without.join(", "));
    }
    let disk = |path: &Path| path.metadata().map(|m| m.dev());
    match disk(&record.to.join("repo/config")) {
        Err(_) => Standing::Moved(what),
        Ok(there) => {
            let same = disk(&home.dir).is_ok_and(|here| here == there);
            Standing::Good(what, same || devup::on_windows_disk(&record.to))
        }
    }
}

/// How a backup reads at a glance.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    /// There is none.
    #[default]
    None,
    /// Recent, checked and where it was written.
    Good,
    /// There is one, with something to know about it.
    Warn,
    /// The record cannot be read, or the last try failed.
    Bad,
}

/// The last backup with its numbers, for a page that shows where one stands.
/// All of it comes from stockpot's own record: nothing is run to make it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Last {
    /// How it reads at a glance.
    pub health: Health,
    /// Whether there is a recent backup with the usual groups in it: the
    /// question `stockpot doctor` and the Home tab ask. One on this laptop's
    /// own disk is still one, with a note.
    pub recent: bool,
    /// One line: "checked 2 days ago", "none yet".
    pub headline: String,
    /// What there is to know beyond that, a sentence each.
    pub notes: Vec<String>,
    /// The folder it is in, the way a person writes it.
    pub to: Option<String>,
    /// The groups in it.
    pub groups: Vec<String>,
    /// How many files it holds, when the record says.
    pub files: u64,
    /// How many bytes they are, before encryption.
    pub bytes: u64,
    /// How much the last run added to the folder.
    pub added: u64,
    /// Whether it was read back and found whole. A backup is only recorded
    /// when it was, so this is false only when there is none.
    pub checked: bool,
}

impl Last {
    /// The numbers in a line: "1,204 files, 3.1 GB, in ~/safe".
    #[must_use]
    pub fn numbers(&self) -> String {
        let mut parts = Vec::new();
        if self.files > 0 {
            parts.push(format!("{} file(s), {}", self.files, size(self.bytes)));
        }
        if let Some(to) = &self.to {
            parts.push(format!("in {to}"));
        }
        parts.join(", ")
    }
}

/// The last backup, and the last try if that failed since.
pub(crate) fn last(home: &Home) -> Last {
    let record = load::<Record>(&home.record());
    let failure = Failure::load(home);
    describe(home, record, failure.as_ref(), now())
}

fn describe(
    home: &Home,
    record: Result<Option<Record>>,
    failure: Option<&Failure>,
    now: u64,
) -> Last {
    let mut last = match record {
        Err(e) => {
            return Last {
                health: Health::Bad,
                headline: "the record cannot be read".into(),
                notes: vec![format!("{e:#}")],
                ..Last::default()
            };
        }
        Ok(None) => Last { headline: "none yet".into(), ..Last::default() },
        Ok(Some(record)) => {
            let standing = judge(home, &record, now);
            let mut notes = Vec::new();
            match &standing {
                Standing::Old(_) => notes.push("It is more than a week old.".into()),
                Standing::Partial(_, without) => {
                    notes.push(format!("It does not have your {without}."));
                }
                Standing::Moved(_) => notes.push(
                    "Its folder is no longer where it was written. Fine, if you moved it \
                     somewhere safe."
                        .into(),
                ),
                Standing::Good(_, true) => notes.push(
                    "It is on this laptop's own disk: copy the folder somewhere else too.".into(),
                ),
                _ => {}
            }
            if record.unreadable > 0 {
                notes.push(format!(
                    "{} file(s) could not be read, so they are not in it.",
                    record.unreadable
                ));
            }
            let good = matches!(standing, Standing::Good(_, false));
            Last {
                health: if good { Health::Good } else { Health::Warn },
                recent: standing.is_good(),
                headline: standing.brief(),
                notes,
                to: Some(home.show(&record.to)),
                groups: record.groups,
                files: record.files,
                bytes: record.bytes,
                added: record.added,
                checked: true,
            }
        }
    };
    // A good backup clears the failure, so one that is here is the latest news.
    if let Some(failure) = failure {
        last.health = Health::Bad;
        last.notes.insert(
            0,
            format!(
                "The last try, {}, did not finish: {}",
                ago(now.saturating_sub(failure.at)),
                failure.why
            ),
        );
    }
    last
}

/// How long ago, roughly.
pub(crate) fn ago(seconds: u64) -> String {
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

    fn record(home: &Home, at: u64, groups: &[&str]) -> Record {
        Record {
            at,
            to: home.dir.join("safe"),
            snapshot: "abc".into(),
            groups: groups.iter().map(ToString::to_string).collect(),
            unreadable: 0,
            files: 12,
            bytes: 3_400_000,
            added: 1000,
        }
    }

    #[test]
    fn times_read_well() {
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(600), "10 minutes ago");
        assert_eq!(ago(7200), "2 hours ago");
        assert_eq!(ago(172_800), "2 days ago");
    }

    #[test]
    fn a_record_from_before_the_numbers_were_kept_still_reads() {
        let old = r#"{"at": 5, "to": "/b", "snapshot": "s", "groups": ["keys"], "unreadable": 0}"#;
        let record: Record = serde_json::from_str(old).unwrap();
        assert_eq!((record.files, record.bytes, record.added), (0, 0, 0));
        let choices: Choices = serde_json::from_str(r#"{"to": "/b"}"#).unwrap();
        assert_eq!(choices.keyring, None);
        // Nothing about the keyring is written before the person was asked.
        assert!(!serde_json::to_string(&choices).unwrap().contains("keyring"));
    }

    #[test]
    fn where_one_stands_comes_from_the_record_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::at(tmp.path());
        let now = 1_000_000;
        let none = describe(&home, Ok(None), None, now);
        assert_eq!(
            (none.health, none.headline.as_str(), none.checked),
            (Health::None, "none yet", false)
        );

        // Recent, but the folder is on the home directory's own disk.
        fs::create_dir_all(home.dir.join("safe/repo")).unwrap();
        fs::write(home.dir.join("safe/repo/config"), "").unwrap();
        let recent = record(&home, now - 3 * 86_400, &["config"]);
        let last = describe(&home, Ok(Some(recent.clone())), None, now);
        assert_eq!(last.health, Health::Warn);
        // It is a recent backup all the same, as it is for `stockpot doctor`.
        assert!(last.recent && !none.recent);
        assert_eq!(last.headline, "checked 3 days ago");
        assert_eq!(last.numbers(), "12 file(s), 3.4 MB, in ~/safe");
        assert!(last.notes[0].contains("own disk"), "{:?}", last.notes);
        assert!(last.checked);

        let old =
            describe(&home, Ok(Some(record(&home, now - 9 * 86_400, &["config"]))), None, now);
        assert!(old.notes[0].contains("more than a week"), "{:?}", old.notes);
        assert!(!old.recent);

        // Something usual that is here and not in it.
        fs::create_dir_all(home.dir.join("Documents")).unwrap();
        let partial = describe(&home, Ok(Some(recent.clone())), None, now);
        assert!(partial.notes[0].contains("does not have your documents"), "{:?}", partial.notes);
        assert!(!partial.recent);

        let failure = Failure { at: now - 7200, to: home.dir.join("safe"), why: "no space".into() };
        let failed = describe(&home, Ok(Some(recent)), Some(&failure), now);
        assert_eq!(failed.health, Health::Bad);
        assert_eq!(failed.notes[0], "The last try, 2 hours ago, did not finish: no space");
    }

    #[test]
    fn a_good_backup_forgets_the_failure_before_it() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::at(tmp.path());
        Failure::note(&home, &home.dir.join("safe"), "the check failed");
        assert_eq!(last(&home).health, Health::Bad);
        assert!(home.failed().is_file());
        record(&home, now(), &["config"]).save(&home).unwrap();
        assert!(!home.failed().exists());
        assert_ne!(last(&home).health, Health::Bad);
    }
}
