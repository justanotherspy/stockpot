//! `stockpot skim`: the health of your repositories. Dependency updates
//! (Renovate), pull requests and whether they can merge, the security
//! settings, and a review of a pull request in the terminal. Nothing is
//! changed on GitHub without `--apply`.

use std::io::Write;

use clap::{Args, Subcommand};
use color_eyre::Result;

/// What `stockpot skim` takes.
#[derive(Debug, Args)]
pub struct Cli {
    /// What to do (default: repos)
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Skim's commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Your repositories, the ones that need you first
    Repos {
        /// Print one JSON object
        #[arg(long)]
        json: bool,
    },
}

/// Runs `stockpot skim`.
///
/// # Errors
///
/// When the answer cannot be written.
pub fn run(cli: &Cli, out: &mut impl Write) -> Result<()> {
    match cli.command {
        Some(Command::Repos { json: true }) => writeln!(out, "{{}}")?,
        Some(Command::Repos { json: false }) | None => writeln!(out, "No repositories yet.")?,
    }
    Ok(())
}
