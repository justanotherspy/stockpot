//! The command line: flags, module selection and exit codes.
//!
//! Without `--apply` every command only shows a plan.

use color_eyre::eyre::Result;
use serde::Serialize;

use crate::{
    engine::{self, Engine},
    env::Env,
    interrupt::{self, Interrupt},
    manifest::{Manifest, Module, Source},
    me, plain,
    plan::{self, PlanItem, PlanState},
    selfupdate, typed,
};

/// A run in which a module failed, or that could not start.
const FAILED: i32 = 1;
/// A command line that makes no sense.
const USAGE: i32 = 2;

/// The usage lines of `--help`: what follows the name, and what that does.
const USAGE_LINES: [(&str, &str); 8] = [
    ("", "show what a run would do, and change nothing"),
    ("go node", "the same, for a run of just the named modules"),
    ("--apply", "update itself, then run every module that is due"),
    ("--apply go node", "run the named modules, due or not"),
    ("--clean", "show what takes up space, and remove nothing"),
    ("--clean --apply", "ask about each of those, and remove what gets a yes"),
    ("--clean --apply uv npm", "remove the named ones without asking again"),
    ("--list", "show the available modules"),
];

/// The rest of what `--help` prints, under the usage lines.
const HELP: &str = "\
Options:
      --apply              do it: without this, nothing on the machine changes
      --plan               only show the plan (the default, so it can be left out)
      --clean              free disk space instead of updating
      --json               print the plan, the --clean plan or --list as JSON
  -l, --list               print the module names in run order
      --no-self-update     with --apply, leave the checkout in DEVUP_DIR as it is
  -h, --help               print this help

A plan only reads: it starts no module, takes no lock and leaves the checkout
alone. It ends with the command that would run it.

--clean looks at apt, brew, npm, uv, go-build, go-modules, node, rust-builds,
logs and thumbnails, and shows the ones that take more than 10 MB. Everything but
the logs comes back by itself when it is needed again.

The manifest and its scripts are built in. One on disk wins, in this order:
DEVUP_MANIFEST=<file>, ~/.config/stockpot/devup.json, then modules.json in the
checkout DEVUP_DIR=<dir> names. Scripts are looked up next to that manifest
first, then among the built-in ones. When the manifest comes from DEVUP_DIR
and that is a clean git checkout on main, a run first fast-forwards it from
origin/main.

On a Mac the brew module leads. It installs what your Brewfile lists and is not
there yet (~/.Brewfile, or where Homebrew's own variables say), then upgrades
everything Homebrew installed. Modules made for Linux are not on the list there.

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
    apply: bool,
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

/// Runs the command line `args`, without the program name. `also` adds lines
/// under the table of a plan or a run, see [`crate::run_with`].
pub fn run(args: &[String], env: &Env, also: Option<&dyn Fn() -> String>) -> i32 {
    let options = match scan(args, env) {
        Ok(options) => options,
        Err(code) => return code,
    };
    if !crate::supported() {
        eprintln!("{}: only for macOS, Pop!_OS and Ubuntu, so there is nothing to do here", me());
        return FAILED;
    }
    #[cfg(unix)]
    if options.clean {
        return crate::clean::run(&options.names, options.apply, options.json, env)
            .unwrap_or_else(|error| fail(&error));
    }
    let result =
        if options.apply { update(&options, env, also) } else { show_plan(&options, env, also) };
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
            "--apply" => options.apply = true,
            "--clean" => options.clean = true,
            "--json" => options.json = true,
            "--list" | "-l" => {
                let json = args.iter().any(|arg| arg == "--json");
                return Err(list(json, env).map_or_else(|error| fail(&error), |()| 0));
            }
            "--help" | "-h" => {
                engine::print(&help(me(), typed()));
                return Err(0);
            }
            flag if flag.starts_with('-') => {
                eprintln!("{}: unknown flag '{}' (see {} --help)", me(), plain(flag), typed());
                return Err(USAGE);
            }
            name => options.names.push(name.to_owned()),
        }
    }
    let clash = if options.plan && options.apply {
        Some("--plan only shows and --apply does it, so give one of them")
    } else if options.json && options.apply {
        Some("--json prints a plan, so it does not go with --apply")
    } else {
        None
    };
    if let Some(clash) = clash {
        eprintln!("{}: {clash} (see {} --help)", me(), typed());
        return Err(USAGE);
    }
    Ok(options)
}

/// What `--help` prints for a tool called `me` and typed as `typed`.
fn help(me: &str, typed: &str) -> String {
    let width = USAGE_LINES.iter().map(|(args, _)| args.len()).max().unwrap_or(0);
    let mut text = format!("{me}: keep this machine's dev toolchain up to date.\n\nUsage:\n");
    for (args, what) in USAGE_LINES {
        text += &format!("  {typed} {args:<width$}   {what}\n");
    }
    text + "\n" + HELP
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
    eprintln!("{}: unknown module '{}' (see {} --list)", me(), plain(name), typed());
    Some(USAGE)
}

/// The plan, which is what a command line without `--apply` asks for. It
/// leaves the checkout alone too.
fn show_plan(options: &Options, env: &Env, also: Option<&dyn Fn() -> String>) -> Result<i32> {
    let manifest = Manifest::load(env)?;
    if let Some(code) = unknown(&options.names, &manifest) {
        return Ok(code);
    }
    let names = (!options.names.is_empty()).then_some(options.names.as_slice());
    let items = plan::plan(&manifest, env, names)?;
    if options.json {
        engine::print(&format!("{}\n", serde_json::to_string_pretty(&items)?));
        return Ok(0);
    }
    let mut text = engine::plan_text(&items);
    text += &also.map(|also| plain(&also())).unwrap_or_default();
    if crate::mac() && !env.has_tool("brew") {
        text += &format!("\n{NO_BREW}\n");
    }
    text += &format!("\n{}\n", how_to_run(&items, &options.names, typed()));
    engine::print(&text);
    Ok(0)
}

/// Said on a Mac without Homebrew, which most tools there come from.
const NO_BREW: &str = "Homebrew is not installed. Most tools on a Mac come from it, and the brew \
                       module keeps them up to date: https://brew.sh";

/// The last line of a plan: that nothing happened, and what to type so that
/// it does.
fn how_to_run(items: &[PlanItem], names: &[String], typed: &str) -> String {
    if !names.is_empty() {
        let names = plain(&names.join(" "));
        return format!("Nothing was changed. To run this plan: {typed} --apply {names}");
    }
    if items.iter().any(|item| item.state == PlanState::Due) {
        format!("Nothing was changed. To run this plan: {typed} --apply")
    } else {
        format!(
            "Nothing is due and nothing was changed. To run a module anyway, name it: {typed} --apply NAME"
        )
    }
}

/// A real run, which `--apply` asks for.
fn update(options: &Options, env: &Env, also: Option<&dyn Fn() -> String>) -> Result<i32> {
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
    let manifest = Manifest::read(source)?.for_this_system(crate::mac());
    if let Some(code) = unknown(&options.names, &manifest) {
        return Ok(code);
    }
    let forced = !options.names.is_empty();
    let selected: Vec<&Module> = if forced {
        options.names.iter().filter_map(|name| manifest.get(name)).collect()
    } else {
        manifest.modules.iter().collect()
    };
    let Some(failures) = Engine::new(&manifest, env, &interrupt, forced)?.run(&selected) else {
        return Ok(interrupted());
    };
    if let Some(also) = also {
        engine::print(&plain(&also()));
    }
    Ok(if failures == 0 { 0 } else { FAILED })
}

/// Says that Ctrl-C stopped the run.
fn interrupted() -> i32 {
    eprintln!("\n{}: interrupted", me());
    interrupt::EXIT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, state: PlanState) -> PlanItem {
        PlanItem {
            name: name.into(),
            description: String::new(),
            state,
            age_seconds: None,
            cadence: None,
            due_in_seconds: None,
            sudo: false,
            needs: Vec::new(),
            skip: None,
            commands: Vec::new(),
            script: None,
        }
    }

    #[test]
    fn a_plan_ends_with_how_to_run_it() {
        let due = [item("go", PlanState::Fresh), item("node", PlanState::Due)];
        assert_eq!(
            how_to_run(&due, &[], "stockpot restock"),
            "Nothing was changed. To run this plan: stockpot restock --apply"
        );
        assert_eq!(
            how_to_run(&due, &["go".into(), "node".into()], "restock"),
            "Nothing was changed. To run this plan: restock --apply go node"
        );
        let idle = [item("go", PlanState::Fresh), item("helm", PlanState::Missing)];
        assert_eq!(
            how_to_run(&idle, &[], "devup"),
            "Nothing is due and nothing was changed. To run a module anyway, name it: devup --apply NAME"
        );
    }

    #[test]
    fn the_help_lines_up_under_any_name() {
        for typed in ["devup", "stockpot restock"] {
            let text = help("restock", typed);
            assert!(text.starts_with("restock: keep this machine's dev toolchain up to date.\n"));
            let usage: Vec<&str> =
                text.lines().skip_while(|line| *line != "Usage:").skip(1).take(8).collect();
            let columns: Vec<Option<usize>> =
                USAGE_LINES.iter().zip(&usage).map(|((_, what), line)| line.find(what)).collect();
            assert!(columns.iter().all(|column| column.is_some() && *column == columns[0]));
            assert!(usage.iter().all(|line| line.starts_with(&format!("  {typed} "))), "{text}");
            for flag in ["--apply", "--plan", "--clean", "--json", "--list", "--no-self-update"] {
                assert!(text.contains(flag), "{flag}");
            }
            assert!(!text.contains('\u{2014}') && !text.contains('\u{2013}'));
        }
    }

    #[test]
    fn flags_that_cannot_go_together() {
        let env = Env::default();
        let scan = |line: &str| {
            let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
            scan(&args, &env)
        };
        assert_eq!(scan("--plan --apply"), Err(USAGE));
        assert_eq!(scan("--apply go --json"), Err(USAGE));
        assert_eq!(scan("--clean --json --apply"), Err(USAGE));
        assert_eq!(scan("--bogus"), Err(USAGE));
        let plan = scan("go --plan node").unwrap();
        assert!(plan.plan && !plan.apply);
        assert_eq!(plan.names, ["go", "node"]);
        assert_eq!(scan(""), Ok(Options::default()), "a bare command line is a plan");
        let apply = scan("--apply --no-self-update").unwrap();
        assert!(apply.apply && apply.no_self_update && !apply.plan);
        let clean = scan("--clean --json uv").unwrap();
        assert!(clean.clean && clean.json && !clean.apply);
    }
}
