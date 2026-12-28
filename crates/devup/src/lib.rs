//! `restock`: keeps the dev toolchain of a Mac, or of a Pop!_OS or Ubuntu
//! machine, up to date from a module manifest, and installs what is missing.
//! The crate, its variables and its state keep the name of the bash original,
//! devup, whose stamps and lock it shares.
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
mod install;
mod interrupt;
pub mod manifest;
mod plan;
mod selfupdate;
mod system;

use std::{
    ffi::{OsStr, OsString},
    path::Path,
    sync::OnceLock,
};

#[cfg(unix)]
pub use clean::{NAMES as CLEANABLE, Space, comes_back, human, space};
pub use install::InstallItem;
pub use plan::{PlanItem, PlanState};
pub use system::{
    ELSEWHERE, linux_path, mac, on_windows_disk, supported, windows_drives, with_brew, wsl,
    wsl_kernel,
};

/// The name this process was called by, see [`me`].
static NAME: OnceLock<&'static str> = OnceLock::new();

/// The words this tool was started with, see [`typed`].
static TYPED: OnceLock<String> = OnceLock::new();

/// The name to use in messages: `devup` for someone who still calls it that,
/// else `restock`.
pub(crate) fn me() -> &'static str {
    NAME.get().copied().unwrap_or("restock")
}

/// What to type to reach this tool again, for a line that says how to go on:
/// `stockpot restock` from the one binary, the bare name through a link.
pub(crate) fn typed() -> &'static str {
    TYPED.get().map_or_else(me, String::as_str)
}

/// The words that start the tool `name` when the process was started as
/// `program`: the name alone when that is what the program is called (a link,
/// or a binary of its own), else the program and then the name.
fn typed_as(program: Option<&OsStr>, name: &str) -> String {
    let stem = program.and_then(|program| Path::new(program).file_stem());
    let stem = plain(&stem.map_or_default(|stem| stem.to_string_lossy()));
    if stem.is_empty() || stem == name || stem.contains(char::is_whitespace) {
        name.to_owned()
    } else {
        format!("{stem} {name}")
    }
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
/// Without `--apply` it prints a plan and changes nothing. A run that starts
/// modules installs a SIGINT handler for the rest of the process, so that
/// Ctrl-C stops the run after the child has had its say.
#[must_use]
pub fn run(args: Vec<OsString>) -> i32 {
    run_with(args, None)
}

/// [`run`], with something to say after a plan or a run of the modules.
///
/// The lines `also` returns are printed under the table, before the line that
/// says how to go on. It is only asked when there is a table to put them under.
// Public signature, used by stockpot.
#[allow(clippy::needless_pass_by_value)]
#[must_use]
pub fn run_with(args: Vec<OsString>, also: Option<&dyn Fn() -> String>) -> i32 {
    let called = args.first().and_then(|name| Path::new(name).file_stem());
    let name = if called.is_some_and(|name| name == "devup") { "devup" } else { "restock" };
    let _ = NAME.set(name);
    let _ = TYPED.set(typed_as(std::env::args_os().next().as_deref(), name));
    let args: Vec<String> =
        args.iter().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect();
    cli::run(&args, &env::Env::from_process(), also)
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

/// The tools that are not on this machine and that restock can install, with
/// how it would. Runs nothing.
///
/// # Errors
///
/// As for [`plan`].
pub fn installs() -> color_eyre::Result<Vec<InstallItem>> {
    let env = env::Env::from_process();
    Ok(install::missing(&manifest::Manifest::whole(&env)?, &env))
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
/// date from then on.
///
/// It goes in the home directory, so it needs no sudo and works on any Linux
/// and on a Mac. Returns whether it worked, the module says why not.
///
/// # Errors
///
/// When the module cannot be run.
pub fn install_restic() -> color_eyre::Result<bool> {
    Ok(engine::install("modules/restic.sh")?.success())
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
    fn how_it_was_typed() {
        let typed = |program: &str, name| typed_as(Some(OsStr::new(program)), name);
        assert_eq!(typed("/usr/local/bin/stockpot", "restock"), "stockpot restock");
        assert_eq!(typed("stockpot", "devup"), "stockpot devup");
        assert_eq!(typed("/home/me/.local/bin/restock", "restock"), "restock");
        assert_eq!(typed("target/debug/devup", "devup"), "devup");
        assert_eq!(typed("/opt/my tools/stock pot", "restock"), "restock");
        assert_eq!(typed("/opt/\u{1b}[31mpot", "restock"), "[31mpot restock");
        assert_eq!(typed_as(None, "restock"), "restock");
    }
}
