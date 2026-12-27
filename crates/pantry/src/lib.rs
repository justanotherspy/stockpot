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
    plan::{How, Plan, Risk, Step, plan},
    roots::{CONFIG_DIR_ENV, Env, REPO_DEPTH, Roots, find_program, repo_root, repos_under},
};
