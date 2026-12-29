//! stockpot: garlic, garnish, shuck, restock and dead-drop in one binary.
//!
//! `main` only decides which tool a command line is for. Called through a
//! link named after one of the tools it is that tool, so plugins, hooks and
//! settings written for the originals keep working; called as `stockpot`,
//! the first word picks the tool or one of the shared commands.

mod board;
mod doctor;
mod hook;
mod line;
mod link;
mod mcp;
mod num;
mod setup;
mod snapshot;
mod summary;
mod theme;
mod ui;

use std::{
    ffi::OsString,
    io::{IsTerminal as _, Write as _},
    path::PathBuf,
    process::ExitCode,
};

use clap::{Parser, Subcommand};

/// The tools this binary answers to by name. `devup` is what restock was
/// called before, and still works.
pub(crate) const TOOLS: [&str; 5] = ["garlic", "garnish", "shuck", "restock", "devup"];

const ABOUT: &str = "garlic, garnish, shuck, restock and dead-drop in one pot";

const TOOL_HELP: &str = "\
Tools (each takes its own --help):
  garlic    time spent in Claude Code today, and break nudges
  garnish   the status line, its themes, presets and setup screen
  shuck     failing CI step logs, reviews, action pins, the background monitor
  restock   keep the dev toolchain of a Mac, Pop!_OS or Ubuntu up to date (devup works too)
  serve     the self-hosted half: dead-drop ingest and garlic's shared state
  drop      send a dead drop, or look at the queue

Run through a link named garlic, garnish, shuck or restock (stockpot link), it is that tool.";

/// The shared commands. The tools' own words never reach clap.
#[derive(Debug, Parser)]
#[command(name = "stockpot", version, about = ABOUT, after_help = TOOL_HELP)]
struct Cli {
    #[command(subcommand)]
    command: Option<Shared>,
}

#[derive(Debug, Subcommand)]
enum Shared {
    /// Everything at a glance: time, CI, pins, toolchain, mail, drops (the default in a pipe)
    Status {
        /// Print one JSON object
        #[arg(long)]
        json: bool,
        /// Only what is already known on this machine: no network
        #[arg(long)]
        offline: bool,
        /// The checkout to look at (default: this directory)
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
    },
    /// The same, live in the terminal
    Board {
        /// Only what is already known on this machine: no network
        #[arg(long)]
        offline: bool,
        /// The checkout to look at (default: this directory)
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Draw one frame of this size (COLUMNSxROWS) to stdout and exit
        // clap prints this as the flag's help, and a backtick would show there.
        #[allow(clippy::doc_markdown)]
        #[arg(long, value_name = "SIZE")]
        frame: Option<String>,
    },
    /// The whole of stockpot on one screen, a tab each (the default in a terminal)
    Ui {
        /// The tab to open: home, software, hardware, backups, station, claude, repos, time
        /// or drops, or a command that lives on one (restock, stove, freeze, shuck, garlic)
        tool: Option<String>,
        /// Only what is already known on this machine: no network
        #[arg(long)]
        offline: bool,
        /// The checkout to work in (default: this directory)
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
        /// List the commands and flags it offers
        #[arg(long, hide = true)]
        catalog: bool,
    },
    /// Claude Code's status line: garnish's rows, then time and CI
    Line {
        /// garnish's config file
        #[arg(long, value_name = "FILE")]
        config: Option<PathBuf>,
    },
    /// One Claude Code hook for every tool (payload on stdin)
    Hook {
        /// session-start, prompt, stop, session-end or post-tool-use
        event: String,
    },
    /// Serve the read-only tools to Claude over MCP (stdio)
    Mcp,
    /// Plan linking garlic, garnish, shuck, restock and devup to this binary (--apply does it)
    #[command(
        after_help = "Without --apply this prints the plan and changes nothing.\nAdd --apply to carry the plan out."
    )]
    Link {
        /// Where the links go (default: the directory this binary is in)
        #[arg(long, value_name = "DIR")]
        dir: Option<PathBuf>,
        /// Plan removing the links this command made
        #[arg(long)]
        remove: bool,
        /// Replace a file that is not a link to this binary (kept as NAME.bak)
        #[arg(long)]
        force: bool,
        /// Carry the plan out. Without this nothing is changed
        #[arg(long)]
        apply: bool,
        /// Only print the plan. This is the default, and it wins over --apply
        #[arg(long)]
        plan: bool,
    },
    /// Check how Claude Code is set up for stockpot, and plan what is missing (--apply does it)
    #[command(
        after_help = "Without --apply this prints the checklist and the plan and changes nothing.\nAdd --apply to carry the plan out."
    )]
    Setup {
        /// Settings file (default: ~/.claude/settings.json)
        #[arg(long, value_name = "FILE")]
        settings: Option<PathBuf>,
        /// Plan taking the wiring out again
        #[arg(long)]
        remove: bool,
        /// Carry the plan out. Without this nothing is changed
        #[arg(long)]
        apply: bool,
        /// Only print the plan. This is the default, and it wins over --apply
        #[arg(long)]
        plan: bool,
        /// The old name of the default
        #[arg(long, hide = true)]
        dry_run: bool,
        /// Wire the classic hooks into the settings file, not the plugin
        #[arg(long, conflicts_with_all = ["plugin", "remove"])]
        hooks: bool,
        /// Install the plugin, also where the classic hooks are in place
        #[arg(long, conflicts_with = "remove")]
        plugin: bool,
        /// Register the MCP server (`stockpot mcp`) too, where no plugin brings it
        #[arg(long, conflicts_with = "remove")]
        mcp: bool,
    },
    /// Back up what you choose into an encrypted folder, and check it
    Freeze(freezer::Freeze),
    /// Restore a backup, all of it or a part
    Thaw(freezer::Thaw),
    /// Firmware updates: show them, or --apply them after a backup check
    Stove(freezer::Stove),
    /// Check the wiring, tokens and tools, and say what to fix
    Doctor,
    /// What Claude Code is set up with in every scope, and a plan to change it
    Pantry(pantry::Cli),
    /// Your repositories: updates, pull requests, security, a review in the terminal
    Skim(skim::Cli),
    /// A small companion of your own, one to a machine
    Sous(sous::Cli),
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    match route(&args) {
        Route::Tool(tool, args) => run_tool(&tool, args),
        Route::Shared => match Cli::try_parse_from(&args) {
            Ok(cli) => shared(cli),
            Err(e) => refused(&e, args.get(1).and_then(|w| w.to_str())),
        },
    }
}

/// A command line clap refuses. The status line and the hooks still exit 0:
/// a failing status line is cleared, and a failing hook interrupts a session.
fn refused(e: &clap::Error, word: Option<&str>) -> ExitCode {
    let first = e.to_string().lines().next().unwrap_or_default().to_owned();
    let first = first.trim_start_matches("error: ");
    match word {
        Some("line") if e.use_stderr() => {
            let _ = writeln!(std::io::stdout(), "⚠ stockpot: {first}");
            ExitCode::SUCCESS
        }
        Some("hook") if e.use_stderr() => {
            let _ = writeln!(std::io::stderr(), "stockpot hook: {first}");
            ExitCode::SUCCESS
        }
        _ => e.exit(),
    }
}

/// Where a command line goes.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    /// A tool, with its own command line (its name first).
    Tool(String, Vec<OsString>),
    /// One of the shared commands.
    Shared,
}

/// Pick the tool from the name this binary was called by, then from the
/// first word.
fn route(args: &[OsString]) -> Route {
    let called = args
        .first()
        .map(PathBuf::from)
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_default();
    if TOOLS.contains(&called.as_str()) {
        return Route::Tool(called, args.to_vec());
    }
    let Some(word) = args.get(1).and_then(|w| w.to_str()) else { return Route::Shared };
    let rest = || args.iter().skip(1).cloned().collect::<Vec<_>>();
    match word {
        "garlic" | "garnish" | "shuck" | "restock" | "devup" | "serve" | "drop" => {
            Route::Tool(word.to_owned(), rest())
        }
        // garnish respawns its own binary as `<exe> [--config FILE] refresh ...`
        // to refresh a cached module, and that binary is this one. No shared
        // command takes a flag before its name.
        "refresh" | "--config" => Route::Tool("garnish".to_owned(), args.to_vec()),
        _ => Route::Shared,
    }
}

fn run_tool(tool: &str, args: Vec<OsString>) -> ExitCode {
    match tool {
        "garlic" => code(garlic::cli::run_from(args)),
        "shuck" => code(shuck::run(args)),
        "restock" | "devup" => restock(args),
        "serve" => code(serve::run(args)),
        "drop" => code(serve::drop_cli(args)),
        _ => garnish::cli::run_from(args).unwrap_or_else(|e| {
            complain(&format!("{e:?}"));
            ExitCode::FAILURE
        }),
    }
}

/// Writes one line to stderr, where a command says what went wrong.
///
/// A stderr that cannot be written to costs the line and nothing else: there
/// is nowhere left to say so, and the exit code is the same without it.
pub(crate) fn complain(line: &str) {
    let _ = writeln!(std::io::stderr().lock(), "{line}");
}

/// A run or a plan of everything says what restock leaves alone: firmware
/// and the backup. It only says so, and never does either. restock prints the
/// two lines under its own table, so that a plan still ends with how to run it.
fn restock(args: Vec<OsString>) -> ExitCode {
    let laptop = || {
        let laptop = freezer::laptop();
        let row = |name: &str, text: &str, hint: &str| format!("  {name:<9} {text}{hint}\n");
        let hint = |show: bool, text| if show { text } else { "" };
        let firmware = hint(!laptop.firmware.is_empty(), " (stockpot stove)");
        let backup = hint(!laptop.backup.recent, " (stockpot freeze)");
        row("firmware", &laptop.firmware_line(), firmware)
            + &row("backup", &laptop.backup.brief, backup)
    };
    let also: Option<&dyn Fn() -> String> = if whole_restock(&args) { Some(&laptop) } else { None };
    code(devup::run_with(args, also))
}

/// Whether a restock command line is about every module, for a person: a
/// plan or a run of all of them, and nothing else.
fn whole_restock(args: &[OsString]) -> bool {
    args.iter().skip(1).all(|arg| arg == "--plan" || arg == "--apply" || arg == "--no-self-update")
}

fn shared(cli: Cli) -> ExitCode {
    let command = cli.command.unwrap_or_else(|| {
        if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
            Shared::Ui { tool: None, offline: false, dir: None, catalog: false }
        } else {
            Shared::Status { json: false, offline: false, dir: None }
        }
    });
    let done = match command {
        Shared::Status { json, offline, dir } => summary::run(json, offline, dir),
        Shared::Board { offline, dir, frame } => board::run(offline, dir, frame.as_deref()),
        Shared::Ui { tool, offline, dir, catalog } => {
            if catalog {
                write!(std::io::stdout().lock(), "{}", ui::listing()).map_err(Into::into)
            } else {
                ui::run(tool.as_deref(), offline, dir)
            }
        }
        Shared::Line { config } => {
            line::run(config.as_deref());
            Ok(())
        }
        Shared::Hook { event } => {
            hook::run(&event);
            Ok(())
        }
        Shared::Mcp => mcp::run(),
        Shared::Link { dir, remove, force, apply, plan } => {
            link::run(dir, remove, force, applies(apply, plan, false))
        }
        Shared::Setup { settings, remove, apply, plan, dry_run, hooks, plugin, mcp } => {
            let apply = applies(apply, plan, dry_run);
            setup::run(&setup::Options { settings, remove, apply, hooks, plugin, mcp })
        }
        Shared::Freeze(args) => freezer::freeze(&args),
        Shared::Thaw(args) => freezer::thaw(&args),
        Shared::Stove(args) => freezer::stove(&args),
        Shared::Doctor => return doctor::run(),
        Shared::Pantry(cli) => pantry::run(&cli, &mut std::io::stdout().lock()),
        Shared::Skim(cli) => skim::run(&cli, &mut std::io::stdout().lock()),
        Shared::Sous(cli) => sous::run(&cli, &mut std::io::stdout().lock()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        // A reader that stopped reading (`stockpot | head`) is not a failure.
        Err(e) if broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => {
            // An error may quote a server or a file.
            complain(&format!("stockpot: {}", shuck_core::plain::plain(&format!("{e:#}"))));
            ExitCode::from(2)
        }
    }
}

/// Whether `setup` or `link` changes anything: only with `--apply`, and
/// never when the plan was asked for by either of its names.
const fn applies(apply: bool, plan: bool, dry_run: bool) -> bool {
    apply && !plan && !dry_run
}

fn broken_pipe(e: &color_eyre::Report) -> bool {
    e.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::BrokenPipe)
    })
}

fn code(n: i32) -> ExitCode {
    ExitCode::from(u8::try_from(n).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn words(line: &str) -> Vec<OsString> {
        line.split(' ').map(OsString::from).collect()
    }

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn a_link_named_after_a_tool_is_that_tool() {
        assert_eq!(
            route(&words("/usr/local/bin/shuck logs 42")),
            Route::Tool("shuck".into(), words("/usr/local/bin/shuck logs 42"))
        );
        assert_eq!(
            route(&words("garlic.exe status")),
            Route::Tool("garlic".into(), words("garlic.exe status"))
        );
    }

    #[test]
    fn the_first_word_picks_the_tool() {
        assert_eq!(
            route(&words("stockpot shuck logs 42")),
            Route::Tool("shuck".into(), words("shuck logs 42"))
        );
        for name in ["restock", "devup"] {
            assert_eq!(
                route(&words(&format!("stockpot {name} --plan"))),
                Route::Tool(name.into(), words(&format!("{name} --plan")))
            );
        }
        assert_eq!(route(&words("stockpot board")), Route::Shared);
        assert_eq!(route(&words("stockpot")), Route::Shared);
    }

    #[test]
    fn only_a_restock_of_everything_mentions_firmware() {
        for line in [
            "restock",
            "devup --plan",
            "restock --apply",
            "restock --apply --no-self-update",
            "restock --no-self-update",
        ] {
            assert!(whole_restock(&words(line)), "{line}");
        }
        for line in [
            "restock go",
            "restock --apply go",
            "restock --json",
            "restock --plan --json",
            "restock --clean",
            "restock --clean --apply",
            "restock --list",
            "restock -h",
        ] {
            assert!(!whole_restock(&words(line)), "{line}");
        }
    }

    #[test]
    fn a_garnish_worker_spawned_from_this_binary_reaches_garnish() {
        assert_eq!(
            route(&words("/opt/stockpot refresh --module diff")),
            Route::Tool("garnish".into(), words("/opt/stockpot refresh --module diff"))
        );
        assert_eq!(
            route(&words("/opt/stockpot --config /c.toml refresh --module branch")),
            Route::Tool(
                "garnish".into(),
                words("/opt/stockpot --config /c.toml refresh --module branch")
            )
        );
    }

    fn shared(line: &str) -> Result<Shared, clap::Error> {
        Cli::try_parse_from(words(line)).map(|cli| cli.command.expect("a command"))
    }

    #[test]
    fn setup_and_link_change_nothing_unless_told_to_apply() {
        assert!(!applies(false, false, false), "the plan is the default");
        assert!(applies(true, false, false));
        assert!(!applies(true, true, false), "--plan wins over --apply");
        assert!(!applies(true, false, true), "--dry-run is the plan's old name");

        match shared("stockpot setup").expect("parses") {
            Shared::Setup { apply, plan, dry_run, remove, hooks, plugin, mcp, settings } => {
                assert!(!(apply || plan || dry_run || remove || hooks || plugin || mcp));
                assert!(settings.is_none());
            }
            other => panic!("{other:?}"),
        }
        match shared("stockpot setup --apply --plan --settings /x/s.json").expect("parses") {
            Shared::Setup { apply, plan, dry_run, settings, .. } => {
                assert!(!applies(apply, plan, dry_run));
                assert_eq!(settings, Some(PathBuf::from("/x/s.json")));
            }
            other => panic!("{other:?}"),
        }
        match shared("stockpot setup --dry-run --apply").expect("the old flag still parses") {
            Shared::Setup { apply, plan, dry_run, .. } => assert!(!applies(apply, plan, dry_run)),
            other => panic!("{other:?}"),
        }
        match shared("stockpot link --remove --apply --dir /x").expect("parses") {
            Shared::Link { remove, apply, plan, force, dir } => {
                assert!(remove && !force && applies(apply, plan, false));
                assert_eq!(dir, Some(PathBuf::from("/x")));
            }
            other => panic!("{other:?}"),
        }
        match shared("stockpot link --apply --plan").expect("parses") {
            Shared::Link { apply, plan, .. } => assert!(!applies(apply, plan, false)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_ways_to_set_up_do_not_mix() {
        for line in [
            "stockpot setup --hooks --plugin",
            "stockpot setup --remove --hooks",
            "stockpot setup --remove --plugin",
            "stockpot setup --remove --mcp",
        ] {
            assert!(shared(line).is_err(), "{line}");
        }
        for line in ["stockpot setup --hooks --mcp", "stockpot setup --plugin --apply"] {
            assert!(shared(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn the_old_name_of_the_plan_is_not_in_the_help() {
        let mut command = Cli::command();
        let setup = command.find_subcommand_mut("setup").expect("setup");
        let help = setup.render_long_help().to_string();
        assert!(help.contains("--plan") && help.contains("--apply"), "{help}");
        assert!(!help.contains("--dry-run"), "{help}");
    }
}
