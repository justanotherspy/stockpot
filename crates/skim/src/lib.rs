//! `stockpot skim`: the health of your repositories. Dependency updates
//! (Renovate), pull requests and whether they can merge, the security
//! settings, and a review of a pull request in the terminal. Nothing is
//! changed on GitHub without `--apply`.
//!
//! The parts, for whoever builds on them:
//!
//! - [`load::Session`] reads: [`Session::repo`](load::Session::repo) one
//!   repository, [`Session::many`](load::Session::many) several at once,
//!   [`Session::pull`](load::Session::pull) one pull request with its
//!   files parsed into hunks ([`diff`]). Every call blocks; none writes.
//! - [`model`] is what they return: plain values that serialise to JSON.
//! - [`plan`] turns what was read into a [`plan::Plan`]: steps that each
//!   carry the exact request and the command that applies it alone.
//! - [`apply::apply`] runs a plan. It is the one place that sends a write.
//! - [`show`] prints all of it, made safe for a terminal.
//! - [`pending`] is a review being written: comments on lines, a verdict
//!   and a summary, kept in a file until `skim pr --review` submits them
//!   in one request. [`keep`] is where such files live and how they are
//!   written.

pub mod apply;
mod cli;
pub mod diff;
pub mod hold;
pub mod keep;
pub mod load;
pub mod model;
pub mod pending;
pub mod plan;
pub mod posture;
pub mod ready;
pub mod renovate;
pub mod show;

pub use cli::{
    Change, Cli, Command, How, ListArgs, PrArgs, ReposArgs, Scope, SecureArgs, UpdatesArgs, run,
    run_in,
};
