//! The command line: flags, module selection and exit codes.

use color_eyre::eyre::Result;
use serde::Serialize;

use crate::{
    engine::{self, Engine},
    env::Env,
    interrupt::{self, Interrupt},
    manifest::{Manifest, Module, Source},
    me, plan, selfupdate,
};

/// A run in which a module failed, or that could not start.
const FAILED: i32 = 1;
/// A command line that makes no sense.
const USAGE: i32 = 2;

/// What `--help` prints, with `{me}` for the name it was called by.
const HELP: &str = "\
{me} \u{2014} keep this machine's dev toolchain up to date.

Usage:
  {me}                    self-update, then run every module
  {me} go node            run only the named modules
  {me} --list             show available modules
  {me} --plan [names]     show what a run would do, without running it
  {me} --clean [names]    show what takes up space, then ask what to remove
  {me} --no-self-update   skip the repo pull (for testing local changes)

Options:
  -l, --list               print the module names in run order
      --plan               add names to plan a run of just those modules
      --clean              with --plan, only show it
      --json               print --list or --plan as JSON
      --no-self-update     leave the checkout in DEVUP_DIR as it is
  -h, --help               print this help

The manifest and its scripts are built in. One on disk wins, in this order:
DEVUP_MANIFEST=<file>, ~/.config/stockpot/devup.json, then modules.json in the
checkout DEVUP_DIR=<dir> names. Scripts are looked up next to that manifest
first, then among the built-in ones. When the manifest comes from DEVUP_DIR
and that is a clean git checkout on main, a run first fast-forwards it from
origin/main.

Modules are declarative entries (requires/update/completions) or point at a
script. Manifest document order is the run order. Modules skip cleanly when
their tool isn't installed (exit 90) and each runs in a process of its own, so
no failure can stop the rest; a summary prints at the end.

A module with a cadence (\"12h\", \"1d\", \"2w\") is skipped by a bare run while its
last success is younger than that. Naming a module always runs it. The stamps
live in ${XDG_STATE_HOME:-~/.local/state}/devup.

Exit codes: 0 all fine, 1 a module failed, 2 bad usage, 130 interrupted.
";

/// The parsed command line of a run or a plan.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    no_self_update: bool,
    plan: bool,
    clean: bool,
    json: bool,
    names: Vec<String>,
}

/// A module as `--list --json` shows it.
#[derive(Serialize)]
struct Listed<'a> {
    name: &'a str,
    description: &'a str,
    cadence: Option<&'a str>,
    script: Option<&'a str>,
}

/// Runs the command line `args`, without the program name.
pub fn run(args: &[String], env: &Env) -> i32 {
    let options = match scan(args, env) {
        Ok(options) => options,
        Err(code) => return code,
    };
    if !crate::supported() {
        eprintln!("{}: only for Pop!_OS, so there is nothing to do here", me());
        return FAILED;
    }
    #[cfg(unix)]
    if options.clean {
        return crate::clean::run(&options.names, options.plan, env)
            .unwrap_or_else(|error| fail(&error));
    }
    let result = if options.plan { show_plan(&options, env) } else { update(&options, env) };
    result.unwrap_or_else(|error| fail(&error))
}

/// Reads the flags in order, so that `--list` and `--help` answer as soon as
/// they are met. `Err` is the exit code of a command line that is done.
fn scan(args: &[String], env: &Env) -> Result<Options, i32> {
    let mut options = Options::default();
    for arg in args {
        match arg.as_str() {
            "--no-self-update" => options.no_self_update = true,
            "--plan" => options.plan = true,
            "--clean" => options.clean = true,
            "--json" => options.json = true,
            "--list" | "-l" => {
                let json = args.iter().any(|arg| arg == "--json");
                return Err(list(json, env).map_or_else(|error| fail(&error), |()| 0));
            }
            "--help" | "-h" => {
                engine::print(&HELP.replace("{me}", me()));
                return Err(0);
            }
            flag if flag.starts_with('-') => {
                eprintln!("{0}: unknown flag '{flag}' (see {0} --help)", me());
                return Err(USAGE);
            }
            name => options.names.push(name.to_owned()),
        }
    }
    if options.json && (options.clean || !options.plan) {
        eprintln!("{0}: --json needs --list or --plan (see {0} --help)", me());
        return Err(USAGE);
    }
    Ok(options)
}

/// Says why nothing could be done.
fn fail(error: &color_eyre::Report) -> i32 {
    eprintln!("{}: {error:#}", me());
    FAILED
}

/// `--list`.
fn list(json: bool, env: &Env) -> Result<()> {
    let manifest = Manifest::load(env)?;
    if json {
        let listed: Vec<Listed<'_>> = manifest
            .modules
            .iter()
            .map(|module| Listed {
                name: &module.name,
                description: &module.description,
                cadence: module.cadence.as_deref(),
                script: module.script.as_deref(),
            })
            .collect();
        engine::print(&format!("{}\n", serde_json::to_string_pretty(&listed)?));
    } else {
        let names: String = manifest.modules.iter().map(|m| format!("{}\n", m.name)).collect();
        engine::print(&names);
    }
    Ok(())
}

/// The first of `names` that `manifest` does not have, reported.
fn unknown(names: &[String], manifest: &Manifest) -> Option<i32> {
    let name = names.iter().find(|name| manifest.get(name).is_none())?;
    eprintln!("{0}: unknown module '{name}' (see {0} --list)", me());
    Some(USAGE)
}

/// `--plan`. Leaves the checkout alone too.
fn show_plan(options: &Options, env: &Env) -> Result<i32> {
    let manifest = Manifest::load(env)?;
    if let Some(code) = unknown(&options.names, &manifest) {
        return Ok(code);
    }
    let names = (!options.names.is_empty()).then_some(options.names.as_slice());
    let items = plan::plan(&manifest, env, names)?;
    if options.json {
        engine::print(&format!("{}\n", serde_json::to_string_pretty(&items)?));
    } else {
        engine::print(&engine::plan_text(&items));
    }
    Ok(0)
}

/// A real run.
fn update(options: &Options, env: &Env) -> Result<i32> {
    let interrupt = Interrupt::watch();
    let source = Source::find(env)?;
    if let Source::Checkout(dir) = &source
        && !options.no_self_update
        && !env.self_updated
        && source.path().is_some_and(|manifest| manifest.is_file())
    {
        let updated = selfupdate::pull(dir, &interrupt);
        if interrupt.seen() {
            return Ok(interrupted());
        }
        if let Some(line) = updated {
            engine::print(&line);
        }
    }
    // Read only now: a module that exists upstream but not locally yet must
    // still resolve.
    let manifest = Manifest::read(source)?;
    if let Some(code) = unknown(&options.names, &manifest) {
        return Ok(code);
    }
    let forced = !options.names.is_empty();
    let selected: Vec<&Module> = if forced {
        options.names.iter().filter_map(|name| manifest.get(name)).collect()
    } else {
        manifest.modules.iter().collect()
    };
    Ok(match Engine::new(&manifest, env, &interrupt, forced)?.run(&selected) {
        None => interrupted(),
        Some(0) => 0,
        Some(_) => FAILED,
    })
}

/// Says that Ctrl-C stopped the run.
fn interrupted() -> i32 {
    eprintln!("\n{}: interrupted", me());
    interrupt::EXIT
}
