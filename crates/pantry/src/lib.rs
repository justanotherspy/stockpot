//! `stockpot pantry`: what Claude Code is set up with (plugins, skills,
//! hooks, MCP servers, the status line) in every scope, and a plan to
//! change it. Nothing is changed without `--apply`.
//!
//! The crate has two halves. [`inventory`] reads the files under a set of
//! [`Roots`] into an [`Inventory`], and only reads: it starts no `claude`,
//! no MCP server, no hook and no plugin. [`plan`] turns [`Change`]s into a
//! [`Plan`] that says, step by step, which command would run or which place
//! in which file would change; [`apply`] carries a plan out.
//!
//! # For a screen
//!
//! A page reads with `inventory(&Roots::from_env(None)?)` and may add
//! [`doctor`]'s findings. To change something it builds a [`Change`], shows
//! the steps of `plan(&[change], &inventory)` in its question
//! ([`Step::how_lines`], [`Plan::risk`], [`Plan::refused`]), and on a yes
//! runs `stockpot` with [`Change::words`] and `--apply` after them. It never
//! calls [`apply`] itself.
//!
//! The text an [`Inventory`] holds is safe to draw: it has been through
//! [`one_line`], and a secret is the mask ([`mask::MASK`]) by the time it is
//! in a field. Two things are kept as they are and are the caller's to
//! tidy: a path (`PathBuf`; pass what is drawn of it through [`plain`]),
//! and [`Op::after`], the value a step would write, which only
//! [`Step::how_lines`], `Debug` and JSON show masked.

mod apply;
mod change;
mod cli;
mod doctor;
mod edit;
mod gather;
pub mod mask;
mod model;
mod plan;
mod read;
mod render;
mod roots;

pub use shuck_core::plain::{one_line, plain};

pub use self::{
    apply::apply,
    change::Change,
    cli::{Cli, run},
    doctor::doctor,
    edit::Op,
    gather::inventory,
    model::{
        Brings, Hook, Install, Inventory, Item, ItemKind, Level, Marketplace, Masked, McpKind,
        McpServer, McpState, MemoryFile, Origin, Plugin, Problem, Scope, Setting, Settings, Source,
        StatusLine, Switch,
    },
    plan::{Drafts, How, Plan, Risk, Step, claude_step, plan},
    render::{tilde, tilded},
    roots::{CONFIG_DIR_ENV, Env, REPO_DEPTH, Roots, find_program, repo_root, repos_under},
};
