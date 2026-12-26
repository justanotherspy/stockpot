//! `stockpot freeze`, `thaw` and `stove`: an encrypted backup of a home
//! directory, its restore, and firmware updates that ask for a backup first.
//!
//! The backup itself is restic's work, start to finish: encryption, storage,
//! verification and restore. This crate decides what goes in, asks the
//! questions, and never writes a passphrase anywhere.

mod ask;
mod freeze;
mod groups;
mod home;
mod record;
mod restic;
mod stove;
mod survey;
mod thaw;

use std::{path::PathBuf, time::Duration};

use clap::Args;
use color_eyre::Result;
use serde::Serialize;
pub use stove::Update;

/// What `stockpot freeze` takes.
#[derive(Debug, Default, Args)]
pub struct Freeze {
    /// The groups to back up, instead of asking (documents,keys,config,...)
    #[arg(long, value_delimiter = ',', value_name = "NAMES")]
    pub groups: Vec<String>,
    /// Also back up this file or folder in the home directory (repeatable, remembered)
    #[arg(long, value_name = "PATH")]
    pub include: Vec<PathBuf>,
    /// The backup folder (default: the last one used)
    #[arg(long, value_name = "DIR")]
    pub to: Option<PathBuf>,
    /// Show what would go in and what is skipped, and change nothing
    #[arg(long)]
    pub plan: bool,
    /// Ask nothing: use --groups, or the groups from last time
    #[arg(long, short)]
    pub yes: bool,
    /// Read the passphrase from stdin (one line), for a password manager
    #[arg(long)]
    pub passphrase_stdin: bool,
}

/// What `stockpot thaw` takes.
#[derive(Debug, Default, Args)]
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
    #[arg(long, conflicts_with_all = ["plan", "overwrite"])]
    pub list: bool,
    /// Show what would be restored, and change nothing
    #[arg(long)]
    pub plan: bool,
    /// Replace files that are already there (otherwise they are kept)
    #[arg(long)]
    pub overwrite: bool,
    /// Ask nothing: files that are already there are kept
    #[arg(long, short)]
    pub yes: bool,
    /// Read the passphrase from stdin (one line), for a password manager
    #[arg(long)]
    pub passphrase_stdin: bool,
}

/// What `stockpot stove` takes.
#[derive(Debug, Default, Args)]
pub struct Stove {
    /// Only these devices, by name or id
    #[arg(value_name = "DEVICE")]
    pub devices: Vec<String>,
    /// Install the updates, after the checks and your yes
    #[arg(long, conflicts_with = "plan")]
    pub apply: bool,
    /// Show the updates and change nothing (the default)
    #[arg(long)]
    pub plan: bool,
}

/// What `--groups` takes.
#[must_use]
pub fn group_names() -> Vec<String> {
    groups::GROUPS.iter().map(|group| group.name.to_owned()).collect()
}

/// Makes a backup.
///
/// # Errors
///
/// When nothing was backed up, or the backup could not be verified.
pub fn freeze(args: &Freeze) -> Result<()> {
    freeze::run(args, &home::Home::from_process()?)
}

/// Restores from a backup.
///
/// # Errors
///
/// When the backup cannot be read or the restore did not finish.
pub fn thaw(args: &Thaw) -> Result<()> {
    thaw::run(args, &home::Home::from_process()?)
}

/// Shows or installs firmware updates.
///
/// # Errors
///
/// When fwupd cannot be asked, a check fails, or an update does.
pub fn stove(args: &Stove) -> Result<()> {
    stove::run(args, &home::Home::from_process()?)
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
    let (firmware, firmware_note) = match stove::waiting(Duration::from_secs(5)) {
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
