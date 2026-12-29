//! The self-hosted half: dead-drop ingest and garlic's shared state in one server.
//!
//! `stockpot serve` ([`run`]) replaces two deployments with one process and
//! one data directory:
//!
//! - [`dropbox`]: the Dead Drop API (a Cloudflare Worker before): validate,
//!   rate-limit, sanitize, queue on disk, deliver to a private Slack channel.
//! - [`state`]: garlic's shared state backend (axum and Redis before), with a
//!   JSON file per token.
//!
//! `stockpot drop` ([`drop_cli`]) is the client and the queue's caretaker.

pub mod cli;
#[path = "drop/mod.rs"]
pub mod dropbox;
pub mod http;
pub mod listener;
mod num;
pub mod paths;
pub mod server;
#[path = "garlic/mod.rs"]
pub mod state;

use std::{ffi::OsString, path::Path};

/// Run `stockpot serve` until SIGINT or SIGTERM.
///
/// `args` starts with the program's own name (`serve`), like a process's
/// arguments. Returns the exit code: 0 after a clean stop, 1 when the server
/// could not run, 2 for a usage or configuration error.
#[must_use]
pub fn run(args: Vec<OsString>) -> i32 {
    cli::serve_main(args)
}

/// Run `stockpot drop`: send one drop, or `queue` / `retry`.
///
/// `args` starts with the program's own name (`drop`), like a process's
/// arguments. Returns the exit code: 0 done, 1 refused or failed, 2 for a
/// usage error.
#[must_use]
pub fn drop_cli(args: Vec<OsString>) -> i32 {
    cli::drop_main(args)
}

/// How many drops are waiting and how many are dead-lettered in `data_dir`
/// (the default data directory when `None`); (0, 0) when there is none.
#[must_use]
pub fn queue_counts(data_dir: Option<&Path>) -> (usize, usize) {
    let dir = match data_dir {
        Some(dir) => dir.to_path_buf(),
        None => match paths::default_data_dir() {
            Some(dir) => dir,
            None => return (0, 0),
        },
    };
    dropbox::queue::Queue::at(&dir).counts()
}
