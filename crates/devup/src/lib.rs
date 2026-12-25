//! Keeps a machine's dev toolchain up to date from a module manifest.
//!
//! The manifest and its module scripts are built into the binary, so there is
//! nothing to clone. A manifest on disk wins over the embedded one, see
//! [`manifest::Manifest::load`]. Simple tools are declarative entries
//! (`requires`/`update`/`completions`), complex ones name a script. Manifest
//! document order is the run order.

mod cli;
mod engine;
pub mod env;
mod format;
mod interrupt;
pub mod manifest;
mod plan;
mod selfupdate;

use std::ffi::OsString;

pub use plan::{PlanItem, PlanState};

/// Runs the command line and returns the process exit code. `args[0]` is the
/// program name.
///
/// A run that starts modules installs a SIGINT handler for the rest of the
/// process, so that Ctrl-C stops the run after the child has had its say.
#[must_use]
pub fn run(args: Vec<OsString>) -> i32 {
    let args: Vec<String> =
        args.iter().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect();
    cli::run(&args, &env::Env::from_process())
}

/// What a bare run would do with each module, in run order. Runs nothing.
///
/// # Errors
///
/// When the manifest on disk is missing or malformed, or no home directory is
/// known.
pub fn plan() -> color_eyre::Result<Vec<PlanItem>> {
    let env = env::Env::from_process();
    let manifest = manifest::Manifest::load(&env)?;
    plan::plan(&manifest, &env, None)
}
