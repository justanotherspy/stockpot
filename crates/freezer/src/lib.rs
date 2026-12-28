//! `stockpot freeze`, `thaw` and `stove`: an encrypted backup of a home
//! directory, its restore, and firmware updates that ask for a backup first.
//!
//! Each shows a plan and changes nothing until `--apply`. The backup itself
//! is restic's work, start to finish: encryption, storage, verification and
//! restore. This crate decides what goes in, says what it would do, and
//! never writes a passphrase anywhere but the system keyring, and there only
//! when asked to.

mod ask;
mod facts;
mod freeze;
mod groups;
mod home;
mod keyring;
mod num;
mod place;
mod record;
mod restic;
mod stove;
mod survey;
mod thaw;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use clap::Args;
use color_eyre::Result;
pub use facts::Fact;
pub use freeze::{BackupPlan, GroupPlan, Passphrase, Skipped};
pub use place::Place;
pub use record::{Health, Last};
use serde::Serialize;
pub use stove::{Check, Firmware, Mark, Update};
pub use thaw::{Contents, Inside, Kept, Opened, RestorePlan, Vault};

/// How long fwupd gets to say what is waiting.
const FWUPD_PATIENCE: Duration = Duration::from_secs(5);

/// What `stockpot freeze` takes.
// One field for each flag of the command line, and each is a switch.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default, Clone, Args)]
pub struct Freeze {
    /// The groups to back up (documents,keys,config,...) instead of the ones from last time
    #[arg(long, value_delimiter = ',', value_name = "NAMES")]
    pub groups: Vec<String>,
    /// Also back up this file or folder in the home directory (repeatable, remembered)
    #[arg(long, value_name = "PATH")]
    pub include: Vec<PathBuf>,
    /// The backup folder (default: the last one used)
    #[arg(long, value_name = "DIR")]
    pub to: Option<PathBuf>,
    /// Show what would go in, where and what is skipped, and change nothing (the default)
    #[arg(long, conflicts_with = "apply")]
    pub plan: bool,
    /// Make the backup the plan shows
    #[arg(long)]
    pub apply: bool,
    /// Print the plan as JSON
    #[arg(long, conflicts_with = "apply")]
    pub json: bool,
    /// Read the passphrase from stdin (one line), for a password manager
    #[arg(long)]
    pub passphrase_stdin: bool,
    /// With --apply: keep the passphrase in the system keyring from this backup on
    #[arg(long, conflicts_with = "forget_passphrase")]
    pub keep_passphrase: bool,
    /// Take the passphrase out of the system keyring again (with --apply), and make no backup
    #[arg(long, conflicts_with_all = ["passphrase_stdin", "when_there"])]
    pub forget_passphrase: bool,
    /// With --apply: when the backup folder is away, say so and stop without an error
    #[arg(long)]
    pub when_there: bool,
}

/// What `stockpot thaw` takes.
// One field for each flag of the command line, and each is a switch.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default, Clone, Args)]
pub struct Thaw {
    /// Groups or paths to restore (default: everything), such as keys or .config/nvim
    pub items: Vec<String>,
    /// The backup folder (default: the last one used)
    #[arg(long, value_name = "DIR")]
    pub from: Option<PathBuf>,
    /// Where the files go (default: a new folder in the home directory)
    #[arg(long, value_name = "DIR")]
    pub to: Option<PathBuf>,
    /// Which backup, by the id --list shows (default: the newest)
    #[arg(long, value_name = "ID")]
    pub snapshot: Option<String>,
    /// List the backups in the folder and what is in the chosen one
    #[arg(long, conflicts_with_all = ["plan", "apply", "overwrite"])]
    pub list: bool,
    /// Show what would be restored and where, and change nothing (the default)
    #[arg(long, conflicts_with = "apply")]
    pub plan: bool,
    /// Restore what the plan shows
    #[arg(long)]
    pub apply: bool,
    /// Replace files that are already there (otherwise they are kept)
    #[arg(long)]
    pub overwrite: bool,
    /// Print the plan, or the list, as JSON
    #[arg(long, conflicts_with = "apply")]
    pub json: bool,
    /// Read the passphrase from stdin (one line), for a password manager
    #[arg(long)]
    pub passphrase_stdin: bool,
}

/// What `stockpot stove` takes.
#[derive(Debug, Default, Clone, Args)]
pub struct Stove {
    /// Only these devices, by name or id
    #[arg(value_name = "DEVICE")]
    pub devices: Vec<String>,
    /// Show the updates and the checks, and change nothing (the default)
    #[arg(long, conflicts_with = "apply")]
    pub plan: bool,
    /// Install the updates, after the checks, the backup and the word it asks for
    #[arg(long)]
    pub apply: bool,
    /// Print the plan as JSON
    #[arg(long, conflicts_with = "apply")]
    pub json: bool,
    /// With --apply: the word the last question asks for, when it was asked already
    #[arg(long, value_name = "WORD", requires = "apply")]
    pub word: Option<String>,
}

/// What `--groups` takes.
#[must_use]
pub fn group_names() -> Vec<String> {
    groups::GROUPS.iter().map(|group| group.name.to_owned()).collect()
}

/// A size the way the plans write it: "3.1 GB".
#[must_use]
pub fn size(bytes: u64) -> String {
    home::size(bytes)
}

/// Shows the plan of a backup, or with `--apply` makes it.
///
/// # Errors
///
/// When nothing was backed up, or the backup could not be verified.
pub fn freeze(args: &Freeze) -> Result<()> {
    freeze::run(args, &home::Home::from_process()?)
}

/// Shows the plan of a restore, or with `--apply` restores.
///
/// # Errors
///
/// When the backup cannot be read or the restore did not finish.
pub fn thaw(args: &Thaw) -> Result<()> {
    thaw::run(args, &home::Home::from_process()?)
}

/// Shows firmware updates, or with `--apply` installs them.
///
/// # Errors
///
/// When fwupd cannot be asked, a check fails, or an update does.
pub fn stove(args: &Stove) -> Result<()> {
    stove::run(args, &home::Home::from_process()?)
}

/// The plan `stockpot freeze` would show for these arguments, for a page.
/// Reads the home directory and changes nothing.
///
/// # Errors
///
/// When a group or a path that was named does not exist.
pub fn backup_plan(args: &Freeze) -> Result<BackupPlan> {
    freeze::plan(args, &home::Home::from_process()?)
}

/// The last backup with its numbers, from stockpot's own record. Nothing is
/// run to make it.
#[must_use]
pub fn last_backup() -> Last {
    match home::Home::from_process() {
        Ok(home) => record::last(&home),
        Err(e) => Last {
            health: Health::Bad,
            headline: "unknown".into(),
            notes: vec![format!("{e:#}")],
            ..Last::default()
        },
    }
}

/// Opens the backup folder `from` (the one the last backup went to when
/// `None`) to look inside, with `passphrase` or the one the system keyring
/// keeps. Writes nothing and fetches nothing.
///
/// # Errors
///
/// When stockpot's own choices cannot be read, or restic cannot be run.
pub fn open_backup(from: Option<&Path>, passphrase: Option<&str>) -> Result<Opened> {
    thaw::open(&home::Home::from_process()?, from, passphrase)
}

/// The firmware updates that are waiting and the checks that go before
/// them, for a page. Changes nothing, uses no network, and says why when
/// nothing can be known.
#[must_use]
pub fn firmware() -> Firmware {
    match home::Home::from_process() {
        Ok(home) => stove::firmware(&home, FWUPD_PATIENCE),
        Err(e) => Firmware { note: Some(format!("{e:#}")), ..Firmware::default() },
    }
}

/// What this laptop is: model, firmware, battery, disks, memory, kernel.
/// A fact that cannot be read is left out.
#[must_use]
pub fn laptop_facts() -> Vec<Fact> {
    facts::read()
}

/// How the laptop stands, for the parts of stockpot that show it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Laptop {
    /// The last backup.
    pub backup: Backup,
    /// Firmware updates that are waiting.
    pub firmware: Vec<Update>,
    /// Why nothing is known about firmware.
    pub firmware_note: Option<String>,
}

/// The last backup, in words.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Backup {
    /// Whether there is a checked one from the last week.
    pub recent: bool,
    /// A few words.
    pub brief: String,
    /// All of it: when, where and what.
    pub detail: String,
}

/// The last backup, from stockpot's own record.
#[must_use]
pub fn backup() -> Backup {
    match home::Home::from_process() {
        Ok(home) => {
            let standing = record::standing(&home);
            Backup {
                recent: standing.is_good(),
                brief: standing.brief(),
                detail: standing.to_string(),
            }
        }
        Err(e) => Backup { recent: false, brief: "unknown".into(), detail: format!("{e:#}") },
    }
}

/// Looks at the last backup and at what fwupd has waiting. Changes nothing
/// and uses no network.
#[must_use]
pub fn laptop() -> Laptop {
    let (firmware, firmware_note) = match stove::waiting(FWUPD_PATIENCE) {
        Ok(updates) => (updates, None),
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    Laptop { backup: backup(), firmware, firmware_note }
}

impl Laptop {
    /// The firmware updates in one line.
    #[must_use]
    pub fn firmware_line(&self) -> String {
        if let Some(note) = &self.firmware_note {
            return note.lines().next().unwrap_or_default().to_owned();
        }
        let urgent = |u: &&Update| matches!(u.urgency.as_deref(), Some("High" | "Critical"));
        match (self.firmware.len(), self.firmware.iter().filter(urgent).count()) {
            (0, _) => "nothing waiting".into(),
            (n, 0) => format!("{n} waiting"),
            (n, urgent) => format!("{n} waiting, {urgent} urgent"),
        }
    }
}
