//! `restock`: keeps one Pop!_OS laptop's dev toolchain up to date from a module
//! manifest. The crate, its variables and its state keep the name of the bash
//! original, devup, whose stamps and lock it shares.
//!
//! The manifest and its module scripts are built into the binary, so there is
//! nothing to clone. A manifest on disk wins over the embedded one, see
//! [`manifest::Manifest::load`]. Simple tools are declarative entries
//! (`requires`/`update`/`completions`), complex ones name a script. Manifest
//! document order is the run order.

#[cfg(unix)]
mod clean;
mod cli;
mod engine;
pub mod env;
mod format;
#[cfg(unix)]
mod holders;
mod interrupt;
pub mod manifest;
mod plan;
mod selfupdate;

use std::{ffi::OsString, path::Path, sync::OnceLock};

#[cfg(unix)]
pub use clean::{NAMES as CLEANABLE, Space, human, space};
pub use plan::{PlanItem, PlanState};

/// The name this process was called by, see [`me`].
static NAME: OnceLock<&'static str> = OnceLock::new();

/// The name to use in messages: `devup` for someone who still calls it that,
/// else `restock`.
pub(crate) fn me() -> &'static str {
    NAME.get().copied().unwrap_or("restock")
}

/// Whether this is the system the modules are written for. They install apt
/// packages and Linux builds, so anywhere else a run would do harm.
/// `RESTOCK_ANY_OS=1` skips the question, for the tests.
#[must_use]
pub fn supported() -> bool {
    std::env::var_os("RESTOCK_ANY_OS").is_some_and(|value| value == "1")
        || std::fs::read_to_string("/etc/os-release").is_ok_and(|text| is_pop(&text))
}

/// Whether an `os-release` file is Pop!_OS's.
fn is_pop(os_release: &str) -> bool {
    os_release.lines().any(|line| matches!(line.trim(), "ID=pop" | "ID=\"pop\""))
}

/// `text` for a terminal: lines and tabs stay, but nothing that colours, moves
/// the cursor, writes the clipboard or turns the reading direction.
/// The names of files and folders can hold anything.
#[must_use]
pub fn plain(text: &str) -> String {
    let steers = |c: char| {
        (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.chars().filter(|c| !steers(*c)).collect()
}

/// Runs the command line and returns the process exit code. `args[0]` is the
/// program name, `devup` or `restock`.
///
/// A run that starts modules installs a SIGINT handler for the rest of the
/// process, so that Ctrl-C stops the run after the child has had its say.
#[must_use]
pub fn run(args: Vec<OsString>) -> i32 {
    let called = args.first().and_then(|name| Path::new(name).file_stem());
    let _ = NAME.set(if called.is_some_and(|name| name == "devup") { "devup" } else { "restock" });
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

/// The modules' names, in run order.
///
/// # Errors
///
/// As for [`plan`].
pub fn modules() -> color_eyre::Result<Vec<String>> {
    let manifest = manifest::Manifest::load(&env::Env::from_process())?;
    Ok(manifest.modules.into_iter().map(|module| module.name).collect())
}

/// Fetches restic for `stockpot freeze`, with the module that keeps it up to
/// date from then on. It goes in the home directory, so it needs no sudo and
/// works on any Linux. Returns whether it worked, the module says why not.
///
/// # Errors
///
/// When the module cannot be run.
pub fn install_restic() -> color_eyre::Result<bool> {
    Ok(engine::install("modules/restic.sh", "RESTIC_INSTALL")?.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_steer_the_terminal() {
        assert_eq!(plain("a\tb\n"), "a\tb\n");
        assert_eq!(plain("x\u{1b}[2J\u{1b}]52;c;eA==\u{7}y\r"), "x[2J]52;c;eA==y");
        assert_eq!(plain("a\u{9b}2Jb\u{202e}c\u{2066}é"), "a2Jbcé");
    }

    #[test]
    fn only_pop_os_is_supported() {
        assert!(is_pop("NAME=\"Pop!_OS\"\nID=pop\nID_LIKE=\"ubuntu debian\"\n"));
        assert!(is_pop("ID=\"pop\"\n"));
        assert!(!is_pop("NAME=\"Ubuntu\"\nID=ubuntu\n"));
        assert!(!is_pop("ID=arch\nVARIANT_ID=pop\n"));
        assert!(!is_pop(""));
    }
}
