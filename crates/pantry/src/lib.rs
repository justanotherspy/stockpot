//! `stockpot pantry`: what Claude Code is set up with (plugins, skills,
//! hooks, MCP servers, the status line) in every scope, and a plan to
//! change it. Nothing is changed without `--apply`.
//!
//! The crate has two halves. [`inventory`] reads the files under a set of
//! [`Roots`] into an [`Inventory`], and only reads: it starts no `claude`,
//! no MCP server, no hook and no plugin. [`plan`] turns [`Change`]s into a
//! [`Plan`] that says, step by step, which command would run or which place
//! in which file would change; [`apply`] carries a plan out.

mod apply;
mod change;
mod doctor;
mod edit;
mod gather;
pub mod mask;
mod model;
mod plan;
mod read;
mod roots;

use std::io::Write;

use clap::{Args, Subcommand};
use color_eyre::Result;
pub use shuck_core::plain::{one_line, plain};

pub use self::{
    apply::apply,
    change::Change,
    doctor::doctor,
    edit::Op,
    gather::inventory,
    model::{
        Brings, Hook, Install, Inventory, Item, ItemKind, Level, Marketplace, Masked, McpKind,
        McpServer, McpState, MemoryFile, Origin, Plugin, Problem, Scope, Setting, Settings, Source,
        StatusLine, Switch,
    },
    plan::{How, Plan, Risk, Step, plan},
    roots::{CONFIG_DIR_ENV, Env, REPO_DEPTH, Roots, find_program, repo_root, repos_under},
};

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
