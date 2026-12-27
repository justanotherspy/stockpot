//! shuck's background monitor: follows working trees and turns CI and review changes into events.
//!
//! A long-lived local daemon keeps track of the pull requests you are actually
//! working on. Point it at a working tree once, or let a Claude Code session do
//! so, and it follows that tree: it reads the branch out of HEAD, finds the
//! open PR for it, and re-checks on a cadence that tightens while CI is running
//! and relaxes when nothing is happening.
//!
//! The daemon owns one socket and one append-only journal under the monitor's
//! state directory; short-lived clients (the `shuck monitor` subcommands and
//! the Claude Code hooks) connect, ask one question, and exit.
//!
//! - `git` reads a working tree's repository and branch, worktrees included
//! - `child` asks another program a question and gives it a bounded time
//! - `event` is the event model and its agent-facing rendering
//! - `journal` is the durable event log and the per-consumer cursors
//! - `watch` is the set of things being followed
//! - `poll` is one pull request's GitHub round
//! - `protocol`, `server`, `client` are the local IPC
//! - `daemon` runs the rounds
//! - `hook` and `stream` are the Claude Code integration
//! - `standing` is the state file a status line reads without asking the daemon

mod child;
pub mod cli;
pub mod client;
pub mod daemon;
pub mod event;
pub mod git;
pub mod github;
pub mod hook;
pub mod journal;
pub mod pins;
pub mod poll;
pub mod protocol;
pub mod server;
mod sets;
pub mod standing;
pub mod store;
pub mod stream;
#[cfg(test)]
mod testing;
pub mod watch;

pub use standing::{Standing, last_known};
