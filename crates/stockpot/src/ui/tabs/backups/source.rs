//! Where the Backups pages get what they show: the record of the last
//! backup, the plan of the next one, and a backup folder opened to look
//! inside. The pages ask through these, so that a test can answer in place
//! of the home directory and restic. Every answer only reads.

use std::{path::Path, sync::Arc};

use freezer::{BackupPlan, Freeze, Inside, Kept, Last, Opened, RestorePlan};

use crate::ui::kit::text::plain;

/// What the pages ask about backups.
pub(super) trait Freezer: Send + Sync {
    /// The last backup, from stockpot's own record.
    fn last(&self) -> Last;

    /// The plan of a backup with these choices.
    fn plan(&self, args: &Freeze) -> Result<BackupPlan, String>;

    /// Opens the backup folder `from` (the one the last backup went to for
    /// `None`) with `passphrase`, or with the one the keyring keeps.
    fn open(&self, from: Option<&Path>, passphrase: Option<&str>) -> Result<Door, String>;
}

/// What came of trying to open a backup folder.
pub(super) enum Door {
    /// It is open.
    Open(Arc<dyn Shelf>),
    /// It needs a passphrase, or another one. The words say which.
    Locked(String),
    /// There is nothing to open. The words say why.
    Nothing(String),
}

/// A backup folder that is open.
pub(super) trait Shelf: Send + Sync {
    /// The folder, the way a person writes it.
    fn folder(&self) -> String;

    /// The backups in it, the newest first.
    fn backups(&self) -> Result<Vec<Kept>, String>;

    /// What is in the backup with this id.
    fn contents(&self, id: &str) -> Result<Arc<dyn Tub>, String>;
}

/// One backup, with everything that is in it.
pub(super) trait Tub: Send + Sync {
    /// What is in it, group by group.
    fn groups(&self) -> Vec<Inside>;

    /// The plan of restoring `items` (everything when empty) into `to` (a
    /// new folder in the home directory for `None`). Writes nothing.
    fn plan(
        &self,
        items: &[String],
        to: Option<&Path>,
        overwrite: bool,
    ) -> Result<RestorePlan, String>;
}

/// An error as one line that is safe to draw.
fn words(error: impl std::fmt::Display) -> String {
    plain(&format!("{error:#}"))
}

/// The home directory and restic, through the freezer crate.
pub(super) struct Real;

impl Freezer for Real {
    fn last(&self) -> Last {
        freezer::last_backup()
    }

    fn plan(&self, args: &Freeze) -> Result<BackupPlan, String> {
        freezer::backup_plan(args).map_err(words)
    }

    fn open(&self, from: Option<&Path>, passphrase: Option<&str>) -> Result<Door, String> {
        Ok(match freezer::open_backup(from, passphrase).map_err(words)? {
            Opened::Open(vault) => Door::Open(Arc::new(vault)),
            Opened::Locked(why) => Door::Locked(why),
            Opened::Nothing(why) => Door::Nothing(why),
        })
    }
}

impl Shelf for freezer::Vault {
    fn folder(&self) -> String {
        Self::folder(self)
    }

    fn backups(&self) -> Result<Vec<Kept>, String> {
        Self::backups(self).map_err(words)
    }

    fn contents(&self, id: &str) -> Result<Arc<dyn Tub>, String> {
        let contents = Self::contents(self, id).map_err(words)?;
        Ok(Arc::new(contents))
    }
}

impl Tub for freezer::Contents {
    fn groups(&self) -> Vec<Inside> {
        Self::groups(self)
    }

    fn plan(
        &self,
        items: &[String],
        to: Option<&Path>,
        overwrite: bool,
    ) -> Result<RestorePlan, String> {
        Self::plan(self, items, to, overwrite).map_err(words)
    }
}

/// A freezer that answers from what a test gave it.
#[cfg(test)]
pub(super) mod fake {
    use std::sync::Mutex;

    use freezer::Place;

    use super::*;

    /// The passphrase that opens the fake backup folder.
    pub(crate) const PASSPHRASE: &str = "correct horse battery";

    /// How the fake backup folder answers a knock.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub(crate) enum Lock {
        /// There is no folder.
        #[default]
        Nothing,
        /// It opens with [`PASSPHRASE`] only.
        Locked,
        /// The keyring has the passphrase, so it opens unasked.
        Kept,
    }

    /// Answers from what it holds, and notes what it was asked.
    #[derive(Default)]
    pub(crate) struct Fake {
        /// The last backup.
        pub last: Last,
        /// The plan of the next one, or none to have planning fail.
        pub plan: Option<BackupPlan>,
        /// How the backup folder opens.
        pub lock: Lock,
        /// What was asked, in order: `plan ...`, `open ...`.
        pub asked: Mutex<Vec<String>>,
    }

    impl Fake {
        /// What was asked so far.
        pub(crate) fn asked(&self) -> Vec<String> {
            self.asked.lock().map_or_default(|asked| asked.clone())
        }

        fn note(&self, what: String) {
            if let Ok(mut asked) = self.asked.lock() {
                asked.push(what);
            }
        }
    }

    /// A plan of three groups, two of them chosen, into a folder that is ready.
    pub(crate) fn plan() -> BackupPlan {
        let group = |name: &str, chosen, files, bytes: u64| freezer::GroupPlan {
            name: name.to_owned(),
            about: format!("the {name} of the house"),
            chosen,
            files,
            bytes,
            size: freezer::size(bytes),
            also: (name == "keys").then(|| "the list of what is on the key ring".to_owned()),
        };
        BackupPlan {
            groups: vec![
                group("documents", true, 1200, 3_000_000_000),
                group("keys", true, 4, 9000),
                group("media", false, 300, 80_000_000_000),
            ],
            files: 1204,
            bytes: 3_000_009_000,
            to: "~/safe".into(),
            place: Place::Ready,
            free: Some(500_000_000_000),
            passphrase: freezer::Passphrase {
                keyring: Some("the test keyring".into()),
                kept: false,
                words: "asked for when the backup starts".into(),
            },
            restic: true,
            skipped: vec![freezer::Skipped {
                why: "a cache".into(),
                paths: vec!["~/documents/.cache".into(), "~/documents/target".into()],
            }],
            unclaimed: vec!["~/odds".into()],
            command: "stockpot freeze --apply".into(),
            ..BackupPlan::default()
        }
    }

    /// The backups in the fake folder, the newest first.
    pub(crate) fn backups() -> Vec<Kept> {
        let kept = |short: &str, when: &str, groups: &[&str]| Kept {
            id: format!("{short}{short}"),
            short: short.to_owned(),
            when: when.to_owned(),
            groups: groups.iter().map(ToString::to_string).collect(),
            ahead: false,
        };
        vec![
            kept("ab12cd34", "2026-12-27 10:30", &["documents", "keys"]),
            kept("99aa00ff", "2026-12-20 09:00", &["documents"]),
        ]
    }

    impl Freezer for Fake {
        fn last(&self) -> Last {
            self.last.clone()
        }

        fn plan(&self, args: &Freeze) -> Result<BackupPlan, String> {
            let to = args.to.as_ref().map(|to| to.display().to_string());
            self.note(format!(
                "plan groups={} to={}",
                args.groups.join(","),
                to.unwrap_or_default()
            ));
            self.plan.clone().ok_or_else(|| "the home directory cannot be read".to_owned())
        }

        fn open(&self, from: Option<&Path>, passphrase: Option<&str>) -> Result<Door, String> {
            let from = from.map_or_default(|from| from.display().to_string());
            // Whether one was given is all a note may say about a passphrase.
            self.note(format!("open from={from} typed={}", passphrase.is_some()));
            let opened = || Door::Open(Arc::new(FakeShelf));
            Ok(match (self.lock, passphrase) {
                (Lock::Nothing, _) => Door::Nothing("No backup was made from here yet.".into()),
                (Lock::Kept, None) | (_, Some(PASSPHRASE)) => opened(),
                (Lock::Locked, None) => Door::Locked("It needs its passphrase.".into()),
                (_, Some(_)) => Door::Locked("That passphrase does not open it.".into()),
            })
        }
    }

    /// The fake backup folder, open.
    pub(crate) struct FakeShelf;

    impl Shelf for FakeShelf {
        fn folder(&self) -> String {
            "~/safe".into()
        }

        fn backups(&self) -> Result<Vec<Kept>, String> {
            Ok(backups())
        }

        fn contents(&self, id: &str) -> Result<Arc<dyn Tub>, String> {
            let backup = backups()
                .into_iter()
                .find(|kept| kept.id == id)
                .ok_or_else(|| format!("there is no such backup: {id}"))?;
            Ok(Arc::new(FakeTub { backup }))
        }
    }

    /// One fake backup: documents and keys, two of whose files are in the
    /// way wherever it is restored.
    pub(crate) struct FakeTub {
        backup: Kept,
    }

    impl Tub for FakeTub {
        fn groups(&self) -> Vec<Inside> {
            vec![
                Inside { name: "documents".into(), files: 1200, bytes: 3_000_000_000 },
                Inside { name: "keys".into(), files: 4, bytes: 9000 },
            ]
        }

        fn plan(
            &self,
            items: &[String],
            to: Option<&Path>,
            overwrite: bool,
        ) -> Result<RestorePlan, String> {
            if items.iter().any(|item| item == "nope") {
                return Err("there is no 'nope' in this backup".into());
            }
            let wanted = |inside: &&Inside| items.is_empty() || items.contains(&inside.name);
            let groups = self.groups();
            // A path that is no group is one small file.
            let paths = items.iter().filter(|item| groups.iter().all(|g| g.name != **item)).count();
            let paths = u64::try_from(paths).unwrap_or(0);
            let files = groups
                .iter()
                .filter(wanted)
                .map(|inside| inside.files)
                .sum::<u64>()
                .saturating_add(paths);
            let bytes = groups
                .iter()
                .filter(wanted)
                .map(|inside| inside.bytes)
                .sum::<u64>()
                .saturating_add(paths.saturating_mul(100));
            let to =
                to.map_or_else(|| "/home/cook/thawed".to_owned(), |to| to.display().to_string());
            let mut command = vec![
                "stockpot thaw --apply --from /mnt/safe".to_owned(),
                format!("--snapshot {}", self.backup.short),
                format!("--to '{to}'"),
            ];
            if overwrite {
                command.push("--overwrite".to_owned());
            }
            command.extend(items.iter().map(|item| format!("'{item}'")));
            let command = command.join(" ");
            Ok(RestorePlan {
                from: "/mnt/safe".into(),
                backup: self.backup.clone(),
                items: items.to_vec(),
                files,
                bytes,
                to,
                taken: 2,
                taken_some: vec!["~/documents/tax.ods".into(), "~/documents/will.odt".into()],
                overwrite,
                blocked: Vec::new(),
                command,
            })
        }
    }
}
