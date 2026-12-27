//! `stockpot pantry`: what Claude Code is set up with (plugins, skills,
//! hooks, MCP servers, the status line) in every scope, and a plan to
//! change it. Nothing is changed without `--apply`.

use std::io::Write;

use clap::{Args, Subcommand};
use color_eyre::Result;

/// What `stockpot pantry` takes.
#[derive(Debug, Args)]
pub struct Cli {
    /// What to do (default: list)
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The pantry's commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Everything Claude Code is set up with, scope by scope
    List {
        /// Print one JSON object
        #[arg(long)]
        json: bool,
    },
}

/// Runs `stockpot pantry`.
///
/// # Errors
///
/// When the answer cannot be written.
pub fn run(cli: &Cli, out: &mut impl Write) -> Result<()> {
    match cli.command {
        Some(Command::List { json: true }) => writeln!(out, "{{}}")?,
        Some(Command::List { json: false }) | None => writeln!(out, "The pantry is empty.")?,
    }
    Ok(())
}
