//! The command line: `stockpot pantry ...`. Looking prints what is there.
//! A change prints its plan and changes nothing, unless `--apply` is given.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use clap::{Args, Subcommand};
use color_eyre::{Result, eyre::eyre};
use serde_json::{Map, Value, json};
use shuck_core::plain::one_line;

use crate::{
    apply::apply,
    change::Change,
    doctor::doctor,
    gather::inventory,
    model::{Inventory, Scope},
    plan::plan,
    render::{self, Part},
    roots::{Env, REPO_DEPTH, Roots, repo_root, repos_under},
};

/// What `stockpot pantry` takes.
#[derive(Debug, Args)]
#[command(
    args_conflicts_with_subcommands = true,
    after_help = "A command that changes something prints its plan and changes nothing.\nAdd --apply to carry the plan out."
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    look: Look,
}

/// How to look.
#[derive(Debug, Clone, Default, Args)]
struct Look {
    /// Print one JSON object
    #[arg(long)]
    json: bool,
    /// The repository to look at (default: the one you are in)
    #[arg(long, value_name = "DIR")]
    dir: Option<PathBuf>,
    /// More repositories to look at
    #[arg(long, value_name = "DIR", num_args = 1..)]
    repos: Vec<PathBuf>,
    /// Look at every repository below this folder as well
    #[arg(long, value_name = "DIR")]
    under: Option<PathBuf>,
    /// Only what one scope holds: managed, user, project, local or plugin
    #[arg(long, value_name = "NAME", value_enum, hide_possible_values = true)]
    scope: Option<Scope>,
}

/// How to go about a change.
#[derive(Debug, Clone, Default, Args)]
struct Go {
    /// Carry the plan out. Without this nothing is changed
    #[arg(long)]
    apply: bool,
    /// Only print the plan. This is the default, and it wins over --apply
    #[arg(long)]
    plan: bool,
    /// Print the plan as one JSON object
    #[arg(long)]
    json: bool,
    /// The repository the change is for (default: the one you are in)
    #[arg(long, value_name = "DIR")]
    dir: Option<PathBuf>,
}

const SCOPE_HELP: &str =
    "The settings it is said in: user, project or local. Managed settings are read-only";

/// A plugin, and the scope to change it in.
#[derive(Debug, Args)]
struct Switched {
    /// The plugin, as name@marketplace
    plugin: String,
    #[arg(long, value_name = "NAME", value_enum, default_value_t = Scope::User, hide_possible_values = true, help = SCOPE_HELP)]
    scope: Scope,
    #[command(flatten)]
    go: Go,
}

/// A plugin, and maybe which of its installs.
#[derive(Debug, Args)]
struct Updated {
    /// The plugin, as name@marketplace
    plugin: String,
    /// Which install, when there are several: user, project or local
    #[arg(long, value_name = "NAME", value_enum, hide_possible_values = true)]
    scope: Option<Scope>,
    #[command(flatten)]
    go: Go,
}

/// A plugin to uninstall.
#[derive(Debug, Args)]
struct Uninstalled {
    /// The plugin, as name@marketplace
    plugin: String,
    /// Which install, when there are several: user, project or local
    #[arg(long, value_name = "NAME", value_enum, hide_possible_values = true)]
    scope: Option<Scope>,
    /// Keep the plugin's data folder
    #[arg(long)]
    keep_data: bool,
    #[command(flatten)]
    go: Go,
}

/// A scope, for a change that is about nothing else.
#[derive(Debug, Args)]
struct InScope {
    #[arg(long, value_name = "NAME", value_enum, default_value_t = Scope::User, hide_possible_values = true, help = SCOPE_HELP)]
    scope: Scope,
    #[command(flatten)]
    go: Go,
}

/// An MCP server, by name.
#[derive(Debug, Args)]
struct Named {
    /// The server's name
    name: String,
    #[command(flatten)]
    go: Go,
}

/// `pantry hooks`, with or without a switch.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
struct HooksCli {
    #[command(subcommand)]
    change: Option<HooksChange>,
    #[command(flatten)]
    look: Look,
}

#[derive(Debug, Subcommand)]
enum HooksChange {
    /// Plan switching all hooks off (--apply does it)
    Off(InScope),
    /// Plan switching all hooks on again (--apply does it)
    On(InScope),
}

/// `pantry mcp`, with or without a change.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
struct McpCli {
    #[command(subcommand)]
    change: Option<McpChange>,
    #[command(flatten)]
    look: Look,
}

#[derive(Debug, Subcommand)]
enum McpChange {
    /// Plan turning a server on for this repository (--apply does it)
    Enable(Named),
    /// Plan turning a server off for this repository (--apply does it)
    Disable(Named),
    /// Plan removing a server's definition (--apply does it)
    Remove {
        /// The server's name
        name: String,
        /// The scope it is defined in, when it is defined in several: local, project or user
        #[arg(long, value_name = "NAME", value_enum, hide_possible_values = true)]
        scope: Option<Scope>,
        #[command(flatten)]
        go: Go,
    },
}

#[derive(Debug, Subcommand)]
enum MarketChange {
    /// Plan adding a marketplace (--apply does it)
    Add {
        /// A GitHub owner/repo, a git URL or a folder
        source: String,
        #[arg(long, value_name = "NAME", value_enum, default_value_t = Scope::User, hide_possible_values = true, help = SCOPE_HELP)]
        scope: Scope,
        #[command(flatten)]
        go: Go,
    },
    /// Plan removing a marketplace and what was installed from it (--apply does it)
    Remove {
        /// The marketplace's name
        name: String,
        #[command(flatten)]
        go: Go,
    },
}

#[derive(Debug, Subcommand)]
enum HookChange {
    /// Plan taking one hook out of the file it is in (--apply does it)
    Remove {
        /// The hook's name, as `pantry hooks` shows it
        id: String,
        #[command(flatten)]
        go: Go,
    },
}

#[derive(Debug, Subcommand)]
enum LineChange {
    /// Plan setting the status line's command (--apply does it)
    Set {
        /// The command Claude Code runs to draw its status line
        command: String,
        #[arg(long, value_name = "NAME", value_enum, default_value_t = Scope::User, hide_possible_values = true, help = SCOPE_HELP)]
        scope: Scope,
        #[command(flatten)]
        go: Go,
    },
    /// Plan clearing the status line (--apply does it)
    Clear(InScope),
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Everything Claude Code is set up with, scope by scope
    List(Look),
    /// Plugins and marketplaces: what is installed, where it is on, what it brings
    Plugins(Look),
    /// Skills, commands and agents, and where each comes from
    Skills(Look),
    /// Hooks by event. `hooks off` and `hooks on` plan switching them all
    Hooks(HooksCli),
    /// MCP servers. `mcp enable`, `mcp disable` and `mcp remove` plan a change
    Mcp(McpCli),
    /// Settings files, the status line and memory files
    Settings(Look),
    /// Problems only: files that do not parse, plugins and programs that are missing
    Doctor(Look),
    /// Plan turning a plugin on (--apply does it)
    Enable(Switched),
    /// Plan turning a plugin off (--apply does it)
    Disable(Switched),
    /// Plan installing a plugin (--apply does it)
    Install(Switched),
    /// Plan updating a plugin (--apply does it)
    Update(Updated),
    /// Plan uninstalling a plugin (--apply does it)
    Uninstall(Uninstalled),
    /// Plan adding or removing a marketplace
    Marketplace {
        #[command(subcommand)]
        change: MarketChange,
    },
    /// Plan taking one hook out of its file
    Hook {
        #[command(subcommand)]
        change: HookChange,
    },
    /// Plan setting or clearing the status line
    Statusline {
        #[command(subcommand)]
        change: LineChange,
    },
}

impl Command {
    /// The change this command asks for and how to go about it, or `None`
    /// for a command that only looks.
    fn asked(&self) -> Option<(Change, &Go)> {
        let id = |plugin: &String| plugin.clone();
        Some(match self {
            Self::Enable(s) => {
                (Change::Plugin { id: id(&s.plugin), on: true, scope: s.scope }, &s.go)
            }
            Self::Disable(s) => {
                (Change::Plugin { id: id(&s.plugin), on: false, scope: s.scope }, &s.go)
            }
            Self::Install(s) => (Change::Install { id: id(&s.plugin), scope: s.scope }, &s.go),
            Self::Update(u) => (Change::Update { id: id(&u.plugin), scope: u.scope }, &u.go),
            Self::Uninstall(u) => (
                Change::Uninstall { id: id(&u.plugin), scope: u.scope, keep_data: u.keep_data },
                &u.go,
            ),
            Self::Marketplace { change: MarketChange::Add { source, scope, go } } => {
                (Change::AddMarketplace { source: source.clone(), scope: *scope }, go)
            }
            Self::Marketplace { change: MarketChange::Remove { name, go } } => {
                (Change::RemoveMarketplace { name: name.clone() }, go)
            }
            Self::Mcp(McpCli { change: Some(change), .. }) => match change {
                McpChange::Enable(n) => (Change::Mcp { name: n.name.clone(), on: true }, &n.go),
                McpChange::Disable(n) => (Change::Mcp { name: n.name.clone(), on: false }, &n.go),
                McpChange::Remove { name, scope, go } => {
                    (Change::RemoveMcp { name: name.clone(), scope: *scope }, go)
                }
            },
            Self::Hooks(HooksCli { change: Some(change), .. }) => match change {
                HooksChange::Off(s) => (Change::Hooks { on: false, scope: s.scope }, &s.go),
                HooksChange::On(s) => (Change::Hooks { on: true, scope: s.scope }, &s.go),
            },
            Self::Hook { change: HookChange::Remove { id, go } } => {
                (Change::RemoveHook { id: id.clone() }, go)
            }
            Self::Statusline { change: LineChange::Set { command, scope, go } } => {
                (Change::StatusLine { command: Some(command.clone()), scope: *scope }, go)
            }
            Self::Statusline { change: LineChange::Clear(s) } => {
                (Change::StatusLine { command: None, scope: s.scope }, &s.go)
            }
            Self::List(_)
            | Self::Plugins(_)
            | Self::Skills(_)
            | Self::Settings(_)
            | Self::Doctor(_)
            | Self::Hooks(_)
            | Self::Mcp(_) => return None,
        })
    }
}

/// Where to look, for the repository around a folder (or around here).
type Finder<'a> = &'a dyn Fn(Option<&Path>) -> Result<Roots>;

/// Runs `stockpot pantry`.
///
/// # Errors
///
/// When there is nowhere to look (no home directory and no
/// `CLAUDE_CONFIG_DIR`), the answer cannot be written, or a change that
/// was to be carried out was refused or failed.
pub fn run(cli: &Cli, out: &mut impl Write) -> Result<()> {
    let env = Env::from_process();
    act(cli, &|dir| Roots::resolve(&env, dir), out)
}

/// [`run`] with the place to look handed in.
fn act(cli: &Cli, roots: Finder<'_>, out: &mut impl Write) -> Result<()> {
    let Some(command) = &cli.command else {
        return look(&cli.look, &Part::ALL, roots, out);
    };
    match command {
        Command::List(how) => look(how, &Part::ALL, roots, out),
        Command::Plugins(how) => look(how, &[Part::Plugins], roots, out),
        Command::Skills(how) => look(how, &[Part::Items], roots, out),
        Command::Settings(how) => look(how, &[Part::Settings], roots, out),
        Command::Hooks(HooksCli { change: None, look: how }) => {
            look(how, &[Part::Hooks], roots, out)
        }
        Command::Mcp(McpCli { change: None, look: how }) => look(how, &[Part::Mcp], roots, out),
        Command::Doctor(how) => check(how, roots, out),
        other => match other.asked() {
            Some((change, go)) => change_it(&[change], go, roots, out),
            None => Ok(()),
        },
    }
}

/// Takes stock the way a command asked.
fn looked(how: &Look, roots: Finder<'_>) -> Result<Inventory> {
    // A folder that was mistyped would otherwise read as "nothing there".
    if let Some(lost) = how.repos.iter().chain(&how.under).find(|dir| !dir.is_dir()) {
        return Err(eyre!("{} is not a folder", one_line(&lost.display().to_string())));
    }
    let named = how.repos.iter().map(|dir| repo_root(dir));
    let below = how.under.iter().flat_map(|dir| repos_under(dir, REPO_DEPTH));
    let roots = roots(how.dir.as_deref())?.with_repos(named.chain(below).collect::<Vec<_>>());
    let found = inventory(&roots);
    Ok(match how.scope {
        Some(scope) => found.only(scope),
        None => found,
    })
}

/// One JSON object, on lines a person can read.
fn print(doc: &Value, out: &mut impl Write) -> Result<()> {
    writeln!(out, "{}", serde_json::to_string_pretty(doc)?)?;
    Ok(())
}

fn look(how: &Look, parts: &[Part], roots: Finder<'_>, out: &mut impl Write) -> Result<()> {
    let found = looked(how, roots)?;
    if !how.json {
        // The overview counts what plugins bring, unless that is what was asked for.
        let fold = parts.len() == Part::ALL.len() && how.scope != Some(Scope::Plugin);
        return Ok(render::list(&found, parts, fold, out)?);
    }
    let whole = serde_json::to_value(&found)?;
    if parts.len() == Part::ALL.len() {
        return print(&whole, out);
    }
    // One part: only its keys, in the order the whole has them.
    let keys: Vec<&str> = parts.iter().flat_map(|part| part.keys().iter().copied()).collect();
    let kept: Map<String, Value> = whole
        .as_object()
        .map(|all| all.iter().filter(|(key, _)| keys.contains(&key.as_str())))
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    print(&Value::Object(kept), out)
}

fn check(how: &Look, roots: Finder<'_>, out: &mut impl Write) -> Result<()> {
    let found = looked(how, roots)?;
    let problems = doctor(&found);
    if how.json {
        return print(&json!({ "problems": problems }), out);
    }
    Ok(render::findings(&found, &problems, out)?)
}

fn change_it(changes: &[Change], go: &Go, roots: Finder<'_>, out: &mut impl Write) -> Result<()> {
    let roots = roots(go.dir.as_deref())?;
    let found = inventory(&roots);
    let made = plan(changes, &found);
    let applying = go.apply && !go.plan;
    let refused = || eyre!("nothing was changed: a step of the plan is refused");
    if !go.json {
        render::plan(&made, changes, &roots, applying, out)?;
        return match (applying, made.refused().is_some(), made.acts()) {
            (false, ..) | (true, false, 0) => Ok(()),
            (true, true, _) => Err(refused()),
            (true, false, _) => apply(&made, &roots, out),
        };
    }
    let mut doc = serde_json::to_value(&made)?;
    let mut done = Ok(());
    if let Some(doc) = doc.as_object_mut() {
        doc.insert("risk".to_owned(), json!(made.risk()));
        doc.insert("refused".to_owned(), json!(made.refused()));
        doc.insert("run".to_owned(), json!(render::run_it(changes, &roots)));
        let mut log = Vec::new();
        if applying {
            done = if made.refused().is_some() {
                Err(refused())
            } else {
                apply(&made, &roots, &mut log)
            };
        }
        let lines: Vec<&str> = std::str::from_utf8(&log).unwrap_or_default().lines().collect();
        doc.insert("applied".to_owned(), json!(applying && done.is_ok()));
        doc.insert("log".to_owned(), json!(lines));
        doc.insert("error".to_owned(), json!(done.as_ref().err().map(|why| format!("{why:#}"))));
    }
    print(&doc, out)?;
    done
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory as _, Parser};

    use super::*;
    use crate::gather::tests::{kitchen, put};

    /// `Cli` the way the `stockpot` binary holds it: as a command of its own.
    #[derive(Debug, Parser)]
    #[command(name = "pantry")]
    struct Top {
        #[command(flatten)]
        cli: Cli,
    }

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Top::try_parse_from(std::iter::once("pantry").chain(args.iter().copied()))
            .map(|top| top.cli)
    }

    /// Runs the words against these roots. `--dir` moves the project.
    fn cook(roots: &Roots, args: &[&str]) -> (Result<()>, String) {
        let cli = parse(args).unwrap_or_else(|why| panic!("{why}"));
        let find = |dir: Option<&Path>| {
            Ok(dir.map_or_else(|| roots.clone(), |dir| roots.clone().with_project(repo_root(dir))))
        };
        let mut out = Vec::new();
        let done = act(&cli, &find, &mut out);
        (done, String::from_utf8(out).unwrap())
    }

    fn said(roots: &Roots, args: &[&str]) -> String {
        let (done, said) = cook(roots, args);
        done.unwrap_or_else(|why| panic!("{args:?}: {why:#}\n{said}"));
        said
    }

    fn json(roots: &Roots, args: &[&str]) -> Value {
        serde_json::from_str(&said(roots, args)).unwrap()
    }

    #[test]
    fn the_command_line_holds_together() {
        Top::command().debug_assert();
        // Options of the bare command do not mix with a command's own.
        assert!(parse(&["--json", "list"]).is_err());
        assert!(parse(&["hooks", "--json", "off"]).is_err());
        assert!(parse(&["enable"]).is_err(), "a plugin has to be named");
        assert!(parse(&["nope"]).is_err());
        assert!(parse(&["list", "--scope", "everywhere"]).is_err());
    }

    #[test]
    fn with_no_words_it_lists_and_each_part_has_a_command() {
        let (_dir, roots) = kitchen();
        let whole = said(&roots, &[]);
        assert_eq!(whole, said(&roots, &["list"]));
        assert!(whole.starts_with("What Claude Code is set up with\n"), "{whole}");
        for (words, title, absent) in [
            ("plugins", "Plugins (", "Hooks"),
            ("skills", "Skills (", "Plugins"),
            ("hooks", "Hooks (", "MCP servers"),
            ("mcp", "MCP servers (", "Hooks"),
            ("settings", "Status line (", "Plugins"),
        ] {
            let part = said(&roots, &[words]);
            assert!(part.starts_with(title), "{words}: {part}");
            assert!(!part.contains(absent), "{words}: {part}");
        }
    }

    #[test]
    fn json_is_the_whole_inventory_or_one_part_of_it() {
        let (_dir, roots) = kitchen();
        let whole = json(&roots, &["--json"]);
        for key in [
            "roots",
            "plugins",
            "marketplaces",
            "skills",
            "commands",
            "agents",
            "hooks",
            "mcp",
            "status_lines",
            "settings",
            "memory",
            "hooks_off",
            "problems",
        ] {
            assert!(whole.get(key).is_some(), "no {key}");
        }
        assert_eq!(whole, json(&roots, &["list", "--json"]));
        let keys = |doc: &Value| doc.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&json(&roots, &["plugins", "--json"])), ["plugins", "marketplaces"]);
        assert_eq!(keys(&json(&roots, &["skills", "--json"])), ["skills", "commands", "agents"]);
        assert_eq!(keys(&json(&roots, &["hooks", "--json"])), ["hooks", "hooks_off"]);
        assert_eq!(keys(&json(&roots, &["mcp", "--json"])), ["mcp"]);
        assert_eq!(
            keys(&json(&roots, &["settings", "--json"])),
            ["status_lines", "settings", "memory"]
        );
        // Every item says its scope and its file, and no secret is in any of it.
        let text = whole.to_string();
        assert!(!text.contains("s3cret"), "{text}");
        for hook in whole["hooks"].as_array().unwrap() {
            assert!(
                hook["source"]["scope"].is_string() && hook["source"]["file"].is_string(),
                "{hook}"
            );
        }
    }

    #[test]
    fn a_scope_and_more_repositories_can_be_asked_for() {
        let (dir, roots) = kitchen();
        let only = json(&roots, &["hooks", "--json", "--scope", "plugin"]);
        let scopes: Vec<&str> = only["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["source"]["scope"].as_str().unwrap())
            .collect();
        assert_eq!(scopes, ["plugin"]);
        // A repository named with --repos, and every one below a folder.
        let third = dir.path().join("many/third");
        put(&third.join(".git/HEAD"), "ref: refs/heads/main\n");
        put(&third.join(".mcp.json"), r#"{"mcpServers": {"third-only": {"command": "x"}}}"#);
        let lone = Roots::at(roots.config.clone(), roots.project.clone());
        assert!(!said(&lone, &["mcp"]).contains("third-only"));
        let named = said(&lone, &["mcp", "--repos", third.to_str().unwrap()]);
        assert!(named.contains("third-only") && named.contains("project@third"), "{named}");
        let below = said(&lone, &["mcp", "--under", dir.path().join("many").to_str().unwrap()]);
        assert!(below.contains("third-only"), "{below}");
        // --dir makes another repository the one that is looked at.
        let moved = json(&lone, &["--json", "--dir", third.to_str().unwrap()]);
        assert_eq!(moved["roots"]["project"], third.to_str().unwrap());
    }

    #[test]
    fn a_folder_that_is_not_there_is_said_and_not_read_as_empty() {
        let (dir, roots) = kitchen();
        let lost = dir.path().join("no-such-folder");
        let lost = lost.to_str().unwrap();
        for args in [["list", "--under", lost], ["doctor", "--repos", lost]] {
            let (result, said) = cook(&roots, &args);
            let why = result.unwrap_err().to_string();
            assert!(why.contains("no-such-folder is not a folder"), "{why}");
            assert!(said.is_empty(), "{said}");
        }
    }

    #[test]
    fn the_doctor_prints_problems_and_does_not_fail_for_them() {
        let (_dir, roots) = kitchen();
        put(&roots.config.join("settings.json"), "{ not json");
        let (done, text) = cook(&roots, &["doctor"]);
        assert!(done.is_ok(), "problems are an answer, not a failure");
        assert!(text.contains("settings.json is not valid JSON"), "{text}");
        let found = json(&roots, &["doctor", "--json"]);
        let problems = found["problems"].as_array().unwrap();
        assert_eq!(problems[0]["level"], "error");
        assert_eq!(problems[0]["kind"], "parse");
    }

    #[test]
    fn a_change_prints_its_plan_and_changes_nothing_until_apply() {
        let (_dir, roots) = kitchen();
        let file = roots.config.join("settings.json");
        let before = std::fs::read(&file).unwrap();
        let text = said(&roots, &["disable", "soup@mk"]);
        assert!(text.contains("/enabledPlugins/soup@mk: true -> false"), "{text}");
        assert!(
            text.ends_with("Run it: stockpot pantry disable soup@mk --scope user --apply\n"),
            "{text}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), before, "a plan changes nothing");
        // --plan is the name of the default, and it wins over --apply.
        let text = said(&roots, &["disable", "soup@mk", "--apply", "--plan"]);
        assert!(text.contains("Nothing was changed."), "{text}");
        assert_eq!(std::fs::read(&file).unwrap(), before);
        // --apply does it, and says what it did after the plan.
        let text = said(&roots, &["disable", "soup@mk", "--apply"]);
        assert!(text.contains("Carrying it out:\ndone      Turn off soup@mk"), "{text}");
        assert!(text.ends_with("1 step done.\n"), "{text}");
        let after: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(after["enabledPlugins"]["soup@mk"], false);
        // Asked again, there is nothing to do, and that is not a failure.
        let text = said(&roots, &["disable", "soup@mk", "--apply"]);
        assert!(text.ends_with("Nothing to run: it is all as asked already.\n"), "{text}");
    }

    #[test]
    fn a_refused_plan_is_an_answer_until_it_is_to_be_carried_out() {
        let (_dir, roots) = kitchen();
        let (done, text) = cook(&roots, &["hooks", "off", "--scope", "managed"]);
        assert!(done.is_ok());
        assert!(text.contains("Only whoever administers this machine can change them"), "{text}");
        let (done, text) = cook(&roots, &["hooks", "off", "--scope", "managed", "--apply"]);
        assert!(text.contains("It cannot be run:"), "{text}");
        assert!(done.unwrap_err().to_string().contains("nothing was changed"));
        // No `claude` here: an install cannot be carried out, and says so.
        let (done, text) = cook(&roots, &["install", "new@mk", "--apply"]);
        assert!(text.contains("there is none on PATH"), "{text}");
        assert!(done.is_err());
    }

    #[test]
    fn a_plan_as_json_says_how_to_run_it_and_whether_it_was() {
        let (_dir, roots) = kitchen();
        let made = json(&roots, &["hooks", "off", "--json"]);
        assert_eq!(made["changes"][0]["change"], "hooks");
        assert_eq!(made["steps"][0]["how"]["how"], "edit");
        assert_eq!(made["risk"], "changes");
        assert_eq!(made["refused"], Value::Null);
        assert_eq!(made["run"], "stockpot pantry hooks off --scope user --apply");
        assert_eq!(made["applied"], false);
        let done = json(&roots, &["hooks", "off", "--json", "--apply"]);
        assert_eq!(done["applied"], true);
        assert!(
            done["log"].as_array().unwrap().iter().any(|line| line == "1 step done."),
            "{done}"
        );
        let (failed, text) =
            cook(&roots, &["hooks", "off", "--scope", "plugin", "--json", "--apply"]);
        let doc: Value = serde_json::from_str(&text).unwrap();
        assert!(failed.is_err() && doc["applied"] == false && doc["error"].is_string(), "{doc}");
    }

    #[test]
    fn every_change_is_spelled_the_way_it_is_read_back() {
        let (_dir, roots) = kitchen();
        let id = || "soup@mk".to_owned();
        let changes = [
            Change::Plugin { id: id(), on: true, scope: Scope::User },
            Change::Plugin { id: id(), on: false, scope: Scope::Local },
            Change::Install { id: id(), scope: Scope::Project },
            Change::Update { id: id(), scope: None },
            Change::Update { id: id(), scope: Some(Scope::User) },
            Change::Uninstall { id: id(), scope: Some(Scope::User), keep_data: true },
            Change::Uninstall { id: id(), scope: None, keep_data: false },
            Change::AddMarketplace { source: "owner/repo".to_owned(), scope: Scope::User },
            Change::RemoveMarketplace { name: "mk".to_owned() },
            Change::Mcp { name: "linear".to_owned(), on: true },
            Change::Mcp { name: "linear".to_owned(), on: false },
            Change::RemoveMcp { name: "docs".to_owned(), scope: Some(Scope::Project) },
            Change::RemoveMcp { name: "docs".to_owned(), scope: None },
            Change::Hooks { on: false, scope: Scope::Project },
            Change::Hooks { on: true, scope: Scope::User },
            Change::RemoveHook { id: "a1b2c3d4".to_owned() },
            Change::StatusLine {
                command: Some("stockpot garnish --width 80".to_owned()),
                scope: Scope::User,
            },
            Change::StatusLine { command: None, scope: Scope::Local },
        ];
        for change in changes {
            let words = change.words(&roots);
            let (first, rest) = words.split_first().unwrap();
            assert_eq!(first, "pantry");
            let mut args: Vec<&str> = rest.iter().map(String::as_str).collect();
            args.push("--apply");
            let cli = parse(&args).unwrap_or_else(|why| panic!("{args:?}: {why}"));
            let (read, go) = cli.command.as_ref().unwrap().asked().unwrap();
            assert_eq!(read, change, "{args:?}");
            assert!(go.apply);
            // A change about a repository names it, so it means the same from anywhere.
            let about_repo = !matches!(
                change,
                Change::Plugin { scope: Scope::User, .. }
                    | Change::Update { .. }
                    | Change::Uninstall { .. }
                    | Change::AddMarketplace { .. }
                    | Change::Hooks { scope: Scope::User, .. }
                    | Change::StatusLine { scope: Scope::User, .. }
            );
            assert_eq!(
                go.dir.as_deref(),
                about_repo.then_some(roots.project.as_path()),
                "{args:?}"
            );
        }
    }
}
