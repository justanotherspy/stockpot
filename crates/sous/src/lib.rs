//! `stockpot sous`: a small companion of your own. Every machine gets a
//! different one, worked out from the machine and nothing else, and you
//! can dress it as you like.

use std::io::Write;

use clap::{Args, Subcommand};
use color_eyre::Result;

/// What `stockpot sous` takes.
#[derive(Debug, Args)]
pub struct Cli {
    /// What to do (default: show)
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The sous's commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Meet your sous
    Show {
        /// Print one JSON object
        #[arg(long)]
        json: bool,
    },
}

/// Runs `stockpot sous`.
///
/// # Errors
///
/// When the answer cannot be written.
pub fn run(cli: &Cli, out: &mut impl Write) -> Result<()> {
    match cli.command {
        Some(Command::Show { json: true }) => writeln!(out, "{{}}")?,
        Some(Command::Show { json: false }) | None => writeln!(out, "Your sous is on its way.")?,
    }
    Ok(())
}
