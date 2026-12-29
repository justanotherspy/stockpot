//! `stockpot setup`: one path to a working Claude Code.
//!
//! It looks first and prints a checklist: the binary on `PATH`, Claude
//! Code and its version, the plugin or the classic hooks (never both: both
//! count the time twice), the status line, the MCP server and a GitHub
//! token. Each line that is not in place says exactly what `--apply` would
//! do about it. Nothing is changed without `--apply`.
//!
//! A step that installs a plugin or registers a server runs the `claude`
//! program. A step that edits `settings.json` is planned and carried out
//! by the pantry: the file is read whole, refused when it does not parse,
//! changed only at the keys that are ours, backed up beside itself under a
//! name that is never reused, and replaced by a rename.

use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use color_eyre::{
    Result,
    eyre::{bail, eyre},
};
use pantry::{Change, Drafts, How, Inventory, McpState, Plan, Roots, Scope, Step, one_line};
use serde_json::{Map, Value, json};

use crate::{TOOLS, snapshot};

/// The plugin, as Claude Code names it.
pub(crate) const PLUGIN: &str = "stockpot@justanotherspy";

/// The marketplace the plugin comes from, and where Claude Code fetches it.
const MARKETPLACE: &str = "justanotherspy";
const MARKETPLACE_SOURCE: &str = "justanotherspy/claude-plugins";

/// The oldest Claude Code the plugin is for.
pub(crate) const PLUGIN_NEEDS: [u32; 3] = [2, 1, 347];

/// The name the MCP server is registered under.
const MCP_NAME: &str = "stockpot";

/// How long `claude --version` and `gh auth token` may take.
const ASK: Duration = Duration::from_secs(5);

/// Claude Code's event, its matcher, and the word `stockpot hook` takes.
const HOOKS: [(&str, &str, &str); 6] = [
    ("SessionStart", "startup", "session-start"),
    ("SessionStart", "startup", WATCH),
    ("UserPromptSubmit", "", "prompt"),
    ("Stop", "", "stop"),
    ("SessionEnd", "", "session-end"),
    ("PostToolUse", "", "post-tool-use"),
];

/// Starts the CI monitor only. `session-start` does that too, so this is for
/// a session whose time the garlic plugin already keeps.
const WATCH: &str = "watch";

/// What was asked for on the command line.
// One bool for each flag of `stockpot setup`: they are the command line, not a state.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Options {
    /// The settings file, when it is not Claude Code's own.
    pub settings: Option<PathBuf>,
    /// Take the wiring out instead of putting it in.
    pub remove: bool,
    /// Carry the plan out. Without it nothing is changed.
    pub apply: bool,
    /// Wire the classic hooks, whatever Claude Code could take.
    pub hooks: bool,
    /// Install the plugin, also where the classic hooks are in place.
    pub plugin: bool,
    /// Register the MCP server as well.
    pub mcp: bool,
}

impl Options {
    /// The command that carries this plan out, as it is typed.
    fn command(&self) -> String {
        let mut words = vec!["stockpot".to_owned(), "setup".to_owned()];
        let flags = [
            (self.remove, "--remove"),
            (self.hooks, "--hooks"),
            (self.plugin, "--plugin"),
            (self.mcp, "--mcp"),
        ];
        words.extend(flags.iter().filter(|(on, _)| *on).map(|(_, flag)| (*flag).to_owned()));
        if let Some(file) = &self.settings {
            words.extend(["--settings".to_owned(), quote(&file.display().to_string())]);
        }
        words.push("--apply".to_owned());
        words.join(" ")
    }
}

/// Everything setup looks at, handed in so that a test can make its own.
#[derive(Debug, Clone)]
pub(crate) struct Scene {
    /// Where Claude Code keeps its files, the project, `PATH` and `claude`.
    pub roots: Roots,
    /// The settings file the hooks and the status line go in.
    pub settings: PathBuf,
    /// This binary.
    pub exe: PathBuf,
    /// What `claude --version` said, when it could be asked.
    pub claude_version: Option<String>,
    /// Where a GitHub token was found: a variable's name, or `gh`. The
    /// token itself is never read into here.
    pub token: Option<&'static str>,
}

impl Scene {
    /// The scene this process is in. Asks `claude` for its version and
    /// `gh` whether it is signed in; reads nothing else and writes nothing.
    ///
    /// # Errors
    ///
    /// When there is no home directory to find Claude Code's files under,
    /// or this binary cannot say where it is.
    pub(crate) fn from_process(settings: Option<PathBuf>) -> Result<Self> {
        Self::of(Roots::from_env(None)?, settings)
    }

    /// The scene around these roots: the same questions to `claude` and
    /// `gh`, asked from the roots' project. For a screen that looks from
    /// another directory, or at more repositories than one.
    ///
    /// # Errors
    ///
    /// When this binary cannot say where it is, or no settings file is known.
    pub(crate) fn of(roots: Roots, settings: Option<PathBuf>) -> Result<Self> {
        let exe = std::env::current_exe()
            .and_then(|path| path.canonicalize())
            .map_err(|e| eyre!("cannot tell where this binary is: {e}"))?;
        let settings = match settings {
            Some(file) => file,
            None => roots
                .settings_file(Scope::User)
                .ok_or_else(|| eyre!("no settings file is known; name one with --settings"))?,
        };
        let claude_version = roots.claude.as_deref().and_then(|claude| {
            let mut ask = std::process::Command::new(claude);
            ask.arg("--version").current_dir(&roots.project);
            match snapshot::output_within(&mut ask, ASK) {
                Ok((0, said)) => said.lines().next().map(one_line).filter(|line| !line.is_empty()),
                _ => None,
            }
        });
        Ok(Self { settings: resolve(settings), token: token(), exe, claude_version, roots })
    }

    /// How settings should call this binary: by name when that finds it.
    fn program(&self) -> String {
        if self.on_path() { "stockpot".to_owned() } else { quote(&self.exe.display().to_string()) }
    }

    /// Whether `stockpot` on `PATH` is this binary.
    fn on_path(&self) -> bool {
        self.finds("stockpot")
    }

    /// Whether `name` on `PATH` is this binary.
    fn finds(&self, name: &str) -> bool {
        pantry::find_program(name, &self.roots.path)
            .and_then(|found| found.canonicalize().ok())
            .is_some_and(|found| found == self.exe)
    }

    /// Claude Code's version in numbers, when it said one.
    fn version(&self) -> Option<[u32; 3]> {
        self.claude_version.as_deref().and_then(version)
    }
}

/// Where a GitHub token is: the name of the variable, or `gh` when it is
/// signed in. The token is looked for and never kept.
fn token() -> Option<&'static str> {
    let named = ["GITHUB_TOKEN", "GH_TOKEN"]
        .into_iter()
        .find(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    named.or_else(|| {
        let mut gh = std::process::Command::new("gh");
        gh.args(["auth", "token", "--hostname", "github.com"]);
        matches!(snapshot::output_within(&mut gh, ASK), Ok((0, _))).then_some("gh")
    })
}

/// The three numbers a version starts with: `2.1.358 (Claude Code)`.
fn version(text: &str) -> Option<[u32; 3]> {
    let word =
        text.split_whitespace().find(|word| word.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = word.split('.').map(|part| {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    });
    Some([parts.next()??, parts.next()??, parts.next()??])
}

fn dotted(version: [u32; 3]) -> String {
    let [major, minor, patch] = version;
    format!("{major}.{minor}.{patch}")
}

/// The file itself when `path` is a link, one that dangles included.
fn resolve(path: PathBuf) -> PathBuf {
    if let Ok(file) = path.canonicalize() {
        return file;
    }
    match (path.parent(), path.read_link()) {
        (Some(dir), Ok(to)) => dir.join(to),
        _ => path,
    }
}

/// A path as it is said to a person: home as `~`, and nothing in it that
/// could draw on a terminal.
fn shown(path: &Path, roots: &Roots) -> String {
    pantry::tilde(path, roots)
}

/// Which of the two ways keeps the time and watches CI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// The stockpot plugin, installed and on.
    Plugin,
    /// The classic hooks, in the settings file.
    Hooks,
}

/// How one line of the checklist stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// In place.
    Done,
    /// Not in place, and `--apply` would do it.
    Missing,
    /// Not in place, and nothing needs it.
    Optional,
    /// Not in place, and only you can do it.
    ByHand,
}

/// One line of the checklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Item {
    /// A short name that stays the same: `binary`, `claude`, `time`,
    /// `line`, `mcp`, `token`.
    pub key: &'static str,
    /// What it is, in a few words.
    pub name: &'static str,
    /// How it stands.
    pub state: State,
    /// One sentence on how it stands.
    pub detail: String,
    /// Exactly what `--apply` would do, or what there is to do by hand.
    pub would: Vec<String>,
    /// What it is for.
    pub about: &'static str,
}

impl Item {
    const fn new(key: &'static str, name: &'static str, about: &'static str) -> Self {
        Self { key, name, state: State::Done, detail: String::new(), would: Vec::new(), about }
    }

    fn is(mut self, state: State, detail: impl Into<String>) -> Self {
        self.state = state;
        self.detail = detail.into();
        self
    }

    fn by_hand(mut self, lines: impl IntoIterator<Item = String>) -> Self {
        self.would.extend(lines);
        self
    }

    /// Takes these steps as what `--apply` would do for this line. A step
    /// that acts makes the line missing; a refused one makes it yours.
    fn with(mut self, steps: &[Step]) -> Self {
        for step in steps {
            match &step.how {
                How::Nothing { .. } => continue,
                How::Refused { why } => {
                    self.state = State::ByHand;
                    self.detail = one_line(why);
                }
                How::Command { .. } | How::Edit { .. } => {
                    if self.state != State::ByHand {
                        self.state = State::Missing;
                    }
                }
            }
            self.would.push(one_line(&step.title));
            self.would.extend(step.how_lines().iter().map(|line| format!("  {line}")));
            self.would.extend(step.notes.iter().map(|note| format!("  note: {}", one_line(note))));
        }
        self
    }
}

/// A line of a plan, cut where a long value would run off the screen. The
/// file and the key come first and are never cut.
fn clip(line: &str) -> String {
    const MOST: usize = 150;
    if line.chars().count() <= MOST {
        return line.to_owned();
    }
    let kept: String = line.chars().take(MOST).collect();
    format!("{kept} ...")
}

/// What a look found: the checklist, and the steps that would finish it.
#[derive(Debug, Clone)]
pub(crate) struct Survey {
    /// The way the time is kept, as found or as planned.
    pub way: Way,
    /// Why that way.
    pub why: String,
    /// The checklist.
    pub items: Vec<Item>,
    /// What `--apply` would do, in the order it would do it: what the
    /// `claude` program does first, then the edits.
    pub steps: Vec<Step>,
    /// What else there is to know.
    pub notes: Vec<String>,
}

impl Survey {
    /// The same, with home written as `~` in what each line would do and
    /// a long value cut short.
    fn tidied(mut self, roots: &Roots) -> Self {
        for line in self.items.iter_mut().flat_map(|item| item.would.iter_mut()) {
            *line = clip(&pantry::tilded(line, roots));
        }
        self
    }

    /// How many lines `--apply` would put in place.
    #[must_use]
    pub(crate) fn missing(&self) -> usize {
        self.items.iter().filter(|item| item.state == State::Missing).count()
    }

    /// How many lines only you can put in place.
    #[must_use]
    pub(crate) fn by_hand(&self) -> usize {
        self.items.iter().filter(|item| item.state == State::ByHand).count()
    }

    /// The steps as a plan the pantry can carry out.
    #[must_use]
    pub(crate) fn plan(&self) -> Plan {
        Plan { changes: Vec::new(), steps: self.steps.clone() }
    }
}

const ABOUT_BINARY: &str = "Hooks, the plugin and the status line all call `stockpot` by name, so the name has to find this binary. The short names (garlic, garnish, shuck, restock, devup) are for habits and old scripts: `stockpot link` makes them.";
const ABOUT_CLAUDE: &str = "stockpot wires itself into Claude Code. The `claude` program installs plugins and registers MCP servers, and its version decides whether the plugin can be used.";
const ABOUT_TIME: &str = "Something has to tell stockpot when a session starts, a prompt is sent and a turn ends: that is how the time is kept and CI is watched. The plugin does it where Claude Code takes it, and the classic hooks in settings.json do it everywhere else. Never both: with both, every minute is counted twice.";
const ABOUT_LINE: &str = "The status line under the prompt is drawn by a command Claude Code runs. Pointed at `stockpot line` it shows the time, the branch and CI.";
const ABOUT_MCP: &str = "`stockpot mcp` is an MCP server, so a session can ask stockpot for the time kept or what CI says. The plugin brings it. Without the plugin it is registered with `claude mcp add`, and only when asked for (--mcp).";
const ABOUT_TOKEN: &str = "shuck reads CI runs and reviews from GitHub, and needs a token for it: GITHUB_TOKEN or GH_TOKEN in the environment, or a signed-in gh. The token is looked for and never shown.";

/// Looks at the scene, and plans.
#[must_use]
pub(crate) fn look(scene: &Scene, options: &Options) -> Survey {
    survey(scene, &pantry::inventory(&scene.roots), options)
}

/// The checklist and the plan for what a look found.
// The checklist from top to bottom: each item's steps depend on the drafts the one before left.
#[allow(clippy::too_many_lines)]
#[must_use]
pub(crate) fn survey(scene: &Scene, inventory: &Inventory, options: &Options) -> Survey {
    if options.remove {
        return removal(scene, inventory);
    }
    let roots = &scene.roots;
    let mut drafts = Drafts::new(roots);
    let mut notes = Vec::new();
    let (way, why) = choose(scene, inventory, options);
    let file = shown(&scene.settings, roots);

    let own = inventory.plugin(PLUGIN);
    let installed = own.is_some_and(pantry::Plugin::installed);
    let own_on = own.is_some_and(|plugin| plugin.enabled);
    let others = |name: &str| -> Vec<&pantry::Plugin> {
        inventory.plugins.iter().filter(|p| p.name == name && p.enabled && p.id != PLUGIN).collect()
    };
    let (garlic, shuck) = (others("garlic"), others("shuck"));

    // What `claude` does, then what is edited: an install writes the
    // settings file too, so the edits are planned to come after it.
    let mut commands: Vec<Step> = Vec::new();
    let mut edits: Vec<Step> = Vec::new();
    match way {
        Way::Plugin => {
            if !installed {
                let known = inventory.marketplaces.iter().any(|m| m.known && m.name == MARKETPLACE);
                if !known {
                    let add = Change::AddMarketplace {
                        source: MARKETPLACE_SOURCE.to_owned(),
                        scope: Scope::User,
                    };
                    commands.extend(drafts.change(&add, inventory));
                }
                let install = Change::Install { id: PLUGIN.to_owned(), scope: Scope::User };
                commands.extend(drafts.change(&install, inventory).into_iter().map(|mut step| {
                    // The step before this one adds the marketplace.
                    step.notes.retain(|note| !note.contains("marketplace add"));
                    step
                }));
            } else if !own_on {
                edits.extend(switch(&mut drafts, inventory, own, true, &mut notes));
            }
            // The plugin keeps the time and watches CI. Another one doing
            // the same would count every minute twice.
            for other in garlic.iter().chain(&shuck) {
                edits.extend(switch(&mut drafts, inventory, Some(other), false, &mut notes));
            }
            edits.push(edit(
                &mut drafts,
                scene,
                "Take the classic hooks out of",
                |doc, notes| drop_hooks(doc, is_our_hook, notes).map(|envs| said_env(&envs, notes)),
                &mut notes,
            ));
        }
        Way::Hooks => {
            if own_on {
                edits.extend(switch(&mut drafts, inventory, own, false, &mut notes));
            }
            let program = scene.program();
            let covered = Covered { garlic: !garlic.is_empty(), shuck: !shuck.is_empty() };
            edits.push(edit(
                &mut drafts,
                scene,
                "Wire the classic hooks into",
                |doc, notes| wire_hooks(doc, &program, covered, notes),
                &mut notes,
            ));
        }
    }
    let time_steps: Vec<Step> = commands.iter().chain(&edits).cloned().collect();
    let hooks_now = drafts.doc(&scene.settings).ok().flatten().map_or(0, |doc| ours(&doc));
    let time = Item::new("time", "Time and CI", ABOUT_TIME)
        .is(
            State::Done,
            match way {
                Way::Plugin => format!("The plugin {PLUGIN} is installed and on."),
                Way::Hooks => format!("{hooks_now} classic hooks are wired in {file}."),
            },
        )
        .with(&time_steps);
    let time = if time.state == State::Missing {
        let detail = match way {
            Way::Plugin if !installed => format!("The plugin {PLUGIN} is not installed. {why}"),
            Way::Plugin => format!("The plugin {PLUGIN} is not all there is to do. {why}"),
            Way::Hooks => format!("The classic hooks are not all in place in {file}. {why}"),
        };
        time.is(State::Missing, detail)
    } else {
        time
    };

    let program = scene.program();
    let mut kept = None;
    let line_step = edit(
        &mut drafts,
        scene,
        "Point the status line at stockpot in",
        |doc, _| {
            kept = status_line(doc, &program)?;
            Ok(())
        },
        &mut notes,
    );
    let now = drafts.doc(&scene.settings).ok().flatten();
    let command = now
        .as_ref()
        .and_then(|doc| doc.pointer("/statusLine/command"))
        .and_then(Value::as_str)
        .map_or_default(one_line);
    let line = Item::new("line", "Status line", ABOUT_LINE);
    let line = match kept {
        Some(why) => line.is(State::Optional, why).by_hand([format!(
            "To switch it anyway: stockpot pantry statusline set '{program} line' --apply"
        )]),
        None => line
            .is(State::Done, format!("It runs `{command}`, from {file}."))
            .with(std::slice::from_ref(&line_step)),
    };
    let line = if line.state == State::Missing {
        line.is(State::Missing, format!("It is not pointed at stockpot in {file}."))
    } else {
        line
    };
    edits.push(line_step);

    let (mcp, mcp_steps) = mcp_item(scene, inventory, options, way, time.state);
    commands.extend(mcp_steps);

    let items = vec![binary_item(scene), claude_item(scene), time, line, mcp, token_item(scene)];
    let steps = commands.into_iter().chain(edits).collect();
    Survey { way, why, items, steps, notes }.tidied(roots)
}

/// Which way, and why.
fn choose(scene: &Scene, inventory: &Inventory, options: &Options) -> (Way, String) {
    let needs = dotted(PLUGIN_NEEDS);
    if options.hooks {
        return (Way::Hooks, "You asked for the classic hooks (--hooks).".to_owned());
    }
    if options.plugin {
        return (Way::Plugin, "You asked for the plugin (--plugin).".to_owned());
    }
    if inventory.plugin(PLUGIN).is_some_and(|plugin| plugin.enabled) {
        return (Way::Plugin, "The plugin is on, so it is the way.".to_owned());
    }
    let wired = pantry_doc(&scene.settings).is_some_and(|doc| ours(&doc) > 0);
    if wired {
        return (
            Way::Hooks,
            "The classic hooks are wired already, so they stay the way. `stockpot setup --plugin` plans the move to the plugin.".to_owned(),
        );
    }
    if !scene.on_path() {
        return (
            Way::Hooks,
            "The plugin calls `stockpot` by name, and that name does not find this binary, so the classic hooks are the way.".to_owned(),
        );
    }
    match (&scene.roots.claude, scene.version()) {
        (None, _) => (
            Way::Hooks,
            "Claude Code was not found, so the plugin cannot be installed: the classic hooks are the way.".to_owned(),
        ),
        (Some(_), Some(has)) if has >= PLUGIN_NEEDS => (
            Way::Plugin,
            format!("Claude Code {} takes the plugin, which is the recommended way.", dotted(has)),
        ),
        (Some(_), Some(has)) => (
            Way::Hooks,
            format!(
                "Claude Code {} is older than {needs}, which the plugin needs, so the classic hooks are the way.",
                dotted(has)
            ),
        ),
        (Some(_), None) => (
            Way::Hooks,
            format!(
                "Claude Code did not say its version, and the plugin needs {needs}, so the classic hooks are the way."
            ),
        ),
    }
}

/// The settings a file holds, when it is there and parses.
fn pantry_doc(file: &Path) -> Option<Value> {
    read(file).ok()
}

/// The steps that switch a plugin on or off where its switch is.
fn switch(
    drafts: &mut Drafts<'_>,
    inventory: &Inventory,
    plugin: Option<&pantry::Plugin>,
    on: bool,
    notes: &mut Vec<String>,
) -> Vec<Step> {
    let Some(plugin) = plugin else { return Vec::new() };
    let scope = match plugin.decided_by {
        Some(Scope::Managed) => {
            notes.push(format!(
                "{} is switched {} by managed settings, which only an administrator can change.",
                plugin.id,
                if plugin.enabled { "on" } else { "off" }
            ));
            return Vec::new();
        }
        Some(scope @ (Scope::User | Scope::Project | Scope::Local)) => scope,
        _ => Scope::User,
    };
    drafts.change(&Change::Plugin { id: plugin.id.clone(), on, scope }, inventory)
}

/// A step that never acts: it says why nothing can be done.
const fn refused(title: String, why: String) -> Step {
    Step {
        change: 0,
        title,
        how: How::Refused { why },
        risk: pantry::Risk::Reads,
        runs_code: None,
        notes: Vec::new(),
        undo: None,
    }
}

/// One edit of the settings file: `change` is handed what the file holds
/// once the steps before it are done, and what it leaves is the step.
fn edit(
    drafts: &mut Drafts<'_>,
    scene: &Scene,
    verb: &str,
    change: impl FnOnce(&mut Value, &mut Vec<String>) -> Result<()>,
    notes: &mut Vec<String>,
) -> Step {
    let title = format!("{verb} {}", shown(&scene.settings, &scene.roots));
    let mut doc = match drafts.doc(&scene.settings) {
        Ok(doc) => doc.unwrap_or_else(|| json!({})),
        Err(why) => return refused(title, why),
    };
    match change(&mut doc, notes) {
        Ok(()) => drafts.step(title, &scene.settings, &doc),
        Err(why) => refused(title, format!("{why}.")),
    }
}

fn binary_item(scene: &Scene) -> Item {
    let exe = shown(&scene.exe, &scene.roots);
    let (linked, loose): (Vec<&str>, Vec<&str>) = TOOLS.iter().partition(|tool| scene.finds(tool));
    let names = match (linked.is_empty(), loose.is_empty()) {
        (_, true) => "The short names all answer to it.".to_owned(),
        (true, false) => {
            "The short names are not linked (`stockpot link` plans them, if you want them)."
                .to_owned()
        }
        (false, false) => format!(
            "Of the short names {} answer to it and {} do not (`stockpot link` plans them).",
            linked.join(", "),
            loose.join(", ")
        ),
    };
    let item = Item::new("binary", "stockpot on PATH", ABOUT_BINARY);
    if scene.on_path() {
        item.is(State::Done, format!("`stockpot` finds this binary, {exe}. {names}"))
    } else {
        item.is(State::ByHand, format!("`stockpot` on PATH is not this binary, {exe}. {names}"))
            .by_hand([
                format!(
                    "Put it on PATH yourself, for example: ln -s {} ~/.local/bin/stockpot",
                    quote(&scene.exe.display().to_string())
                ),
                "Until then the settings call it by its full path, and the plugin cannot be used."
                    .to_owned(),
            ])
    }
}

fn claude_item(scene: &Scene) -> Item {
    let item = Item::new("claude", "Claude Code", ABOUT_CLAUDE);
    match (&scene.roots.claude, &scene.claude_version) {
        (None, _) => item
            .is(State::ByHand, "No `claude` program was found on PATH.")
            .by_hand(["Install Claude Code, then run `stockpot setup` again.".to_owned()]),
        (Some(claude), Some(said)) => {
            item.is(State::Done, format!("{} at {}.", one_line(said), shown(claude, &scene.roots)))
        }
        (Some(claude), None) => item.is(
            State::Done,
            format!("Found at {}. It did not say its version.", shown(claude, &scene.roots)),
        ),
    }
}

fn token_item(scene: &Scene) -> Item {
    let item = Item::new("token", "GitHub token", ABOUT_TOKEN);
    match scene.token {
        Some("gh") => item.is(State::Done, "gh is signed in, and shuck asks it."),
        Some(name) => item.is(State::Done, format!("One is set in {name}.")),
        None => item
            .is(State::ByHand, "None was found, so shuck cannot read CI or reviews.")
            .by_hand(["Set GITHUB_TOKEN in your shell, or sign in: gh auth login".to_owned()]),
    }
}

/// Whether an MCP server is stockpot's own.
fn is_our_server(server: &pantry::McpServer) -> bool {
    let mut words = server.target.split_whitespace();
    let program = words.next().unwrap_or_default().trim_matches(['\'', '"']);
    is_stockpot(program.rsplit('/').next().unwrap_or_default()) && words.next() == Some("mcp")
}

fn mcp_item(
    scene: &Scene,
    inventory: &Inventory,
    options: &Options,
    way: Way,
    time: State,
) -> (Item, Vec<Step>) {
    let item = Item::new("mcp", "MCP server", ABOUT_MCP);
    let there = inventory.mcp.iter().find(|server| is_our_server(server));
    let program =
        if scene.on_path() { "stockpot".to_owned() } else { scene.exe.display().to_string() };
    let by_hand = format!("claude mcp add --scope user {MCP_NAME} -- {} mcp", quote(&program));
    match (there, way) {
        (Some(server), _) if server.state == McpState::On => {
            let from = server.source.plugin.as_ref().map_or_else(
                || format!("registered in the {} scope", server.source.scope),
                |plugin| format!("the plugin {plugin} brings it"),
            );
            (item.is(State::Done, format!("`{}` is on: {from}.", server.target)), Vec::new())
        }
        (Some(server), _) => (
            item.is(
                State::Optional,
                format!("`{}` is registered and {}.", server.target, server.state.word()),
            )
            .by_hand([format!(
                "To turn it on here: stockpot pantry mcp enable {} --apply",
                server.name
            )]),
            Vec::new(),
        ),
        (None, Way::Plugin) => {
            let state = if time == State::Done { State::Optional } else { time };
            (
                item.is(state, "It comes with the plugin, and starts when the plugin is on."),
                Vec::new(),
            )
        }
        (None, Way::Hooks) if options.mcp => {
            let step = pantry::claude_step(
                format!("Register the MCP server {MCP_NAME} for you, in every project"),
                &["mcp", "add", "--scope", "user", MCP_NAME, "--", &program, "mcp"],
                &scene.roots,
            );
            let step = Step {
                runs_code: step.acts().then(|| {
                    "Claude Code starts `stockpot mcp` in every session from then on.".to_owned()
                }),
                undo: step
                    .acts()
                    .then(|| format!("stockpot pantry mcp remove {MCP_NAME} --scope user --apply")),
                ..step
            };
            let item =
                item.is(State::Missing, "It is not registered.").with(std::slice::from_ref(&step));
            (item, vec![step])
        }
        (None, Way::Hooks) => (
            item.is(State::Optional, "It is not registered, and nothing needs it.").by_hand([
                "If you want it: stockpot setup --mcp plans it, which is".to_owned(),
                format!("  {by_hand}"),
            ]),
            Vec::new(),
        ),
    }
}

/// The plan that takes the wiring out.
fn removal(scene: &Scene, inventory: &Inventory) -> Survey {
    let roots = &scene.roots;
    let mut drafts = Drafts::new(roots);
    let mut notes = Vec::new();
    let file = shown(&scene.settings, roots);

    let mut commands = Vec::new();
    let own = inventory.plugin(PLUGIN);
    if own.is_some_and(|plugin| !plugin.installs.is_empty()) {
        let gone = Change::Uninstall { id: PLUGIN.to_owned(), scope: None, keep_data: true };
        commands.extend(drafts.change(&gone, inventory));
    }
    let mut edits = vec![edit(
        &mut drafts,
        scene,
        "Take stockpot's hooks out of",
        |doc, notes| {
            drop_hooks(doc, |command| runs_us(command) && is_our_hook(command), notes).map(|_| ())
        },
        &mut notes,
    )];
    let time = Item::new("time", "Time and CI", ABOUT_TIME)
        .is(State::Done, format!("Neither the plugin nor a hook of stockpot's is in {file}."))
        .with(&commands.iter().chain(&edits).cloned().collect::<Vec<_>>());
    let time = if time.state == State::Missing {
        time.is(State::Missing, "The plugin, the hooks or both are wired, and would be taken out.")
    } else {
        time
    };

    let line_step = edit(
        &mut drafts,
        scene,
        "Take stockpot's status line out of",
        |doc, _| {
            let ours =
                doc.pointer("/statusLine/command").and_then(Value::as_str).is_some_and(runs_us);
            if ours && let Some(settings) = doc.as_object_mut() {
                settings.shift_remove("statusLine");
            }
            Ok(())
        },
        &mut notes,
    );
    let line = Item::new("line", "Status line", ABOUT_LINE)
        .is(State::Done, format!("No status line of stockpot's is in {file}."))
        .with(std::slice::from_ref(&line_step));
    let line = if line.state == State::Missing {
        line.is(State::Missing, "It runs stockpot, and would be taken out.")
    } else {
        line
    };
    edits.push(line_step);

    let server =
        inventory.mcp.iter().find(|server| is_our_server(server) && server.source.plugin.is_none());
    let mcp_steps = server.map_or_else(Vec::new, |server| {
        let gone =
            Change::RemoveMcp { name: server.name.clone(), scope: Some(server.source.scope) };
        drafts.change(&gone, inventory)
    });
    let mcp = Item::new("mcp", "MCP server", ABOUT_MCP)
        .is(State::Done, "No `stockpot mcp` is registered outside the plugin.")
        .with(&mcp_steps);
    let mcp = if mcp.state == State::Missing {
        mcp.is(State::Missing, "`stockpot mcp` is registered, and would be taken out.")
    } else {
        mcp
    };

    let backups = scene
        .settings
        .parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            entry.ok().map(|entry| entry.file_name().to_string_lossy().into_owned())
        })
        .any(|name| name.contains(".bak"));
    if backups && edits.iter().any(Step::acts) {
        notes.push(format!(
            "What setup took over from garlic or garnish is not put back. The backups beside {file} hold what was there."
        ));
    }
    // An edit of the state file is an edit, and comes after what claude does.
    let (run, written): (Vec<Step>, Vec<Step>) =
        mcp_steps.into_iter().partition(|step| matches!(step.how, How::Command { .. }));
    let steps = commands.into_iter().chain(run).chain(edits).chain(written).collect();
    Survey {
        way: Way::Hooks,
        why: "The wiring is taken out.".to_owned(),
        items: vec![time, line, mcp],
        steps,
        notes,
    }
    .tidied(roots)
}

/// `stockpot setup`: print the checklist and the plan, and with `--apply`
/// carry the plan out.
///
/// # Errors
///
/// When there is nowhere to look, the answer cannot be written, or a plan
/// that was to be carried out is refused or fails.
pub(crate) fn run(options: &Options) -> Result<()> {
    let scene = Scene::from_process(options.settings.clone())?;
    act(&scene, options, &mut std::io::stdout().lock())
}

/// [`run`] in a scene that is handed in.
///
/// # Errors
///
/// As [`run`].
pub(crate) fn act(scene: &Scene, options: &Options, out: &mut impl Write) -> Result<()> {
    let found = look(scene, options);
    print(&found, options, out)?;
    if !options.apply {
        return Ok(());
    }
    let plan = found.plan();
    if let Some(why) = plan.refused() {
        bail!("nothing was changed, because one step is refused: {why}");
    }
    writeln!(out)?;
    let (commands, edits): (Vec<Step>, Vec<Step>) = found
        .steps
        .clone()
        .into_iter()
        .filter(Step::acts)
        .partition(|step| matches!(step.how, How::Command { .. }));
    let done = commands.len().saturating_add(edits.len());
    // What claude does comes first. It writes the settings file too, so
    // the edits are planned again on what it left.
    let edits = if commands.is_empty() {
        edits
    } else {
        pantry::apply(&Plan { changes: Vec::new(), steps: commands }, &scene.roots, out)?;
        let inventory = pantry::inventory(&scene.roots);
        // The classic hooks go only once the plugin is there to keep the
        // time in their place: a `claude` that said yes and installed
        // nothing must not leave the machine with neither.
        let landed = inventory.plugin(PLUGIN).is_some_and(pantry::Plugin::installed);
        if found.way == Way::Plugin && !options.remove && !landed {
            bail!(
                "claude said it was done, but the plugin {PLUGIN} is still not installed, so the settings file was left as it is. Look with `stockpot pantry plugins`, then run `stockpot setup` again"
            );
        }
        let again = survey(scene, &inventory, options).plan();
        if let Some(why) = again.refused() {
            bail!("the rest was not done, because one step is refused: {why}");
        }
        again.steps.into_iter().filter(|step| matches!(step.how, How::Edit { .. })).collect()
    };
    if !edits.is_empty() {
        pantry::apply(&Plan { changes: Vec::new(), steps: edits }, &scene.roots, out)?;
    }
    if done == 0 {
        writeln!(out, "Nothing needed doing.")?;
    }
    if options.remove {
        writeln!(out, "Restart Claude Code, or run /reload-plugins in a session that is open.")?;
    } else {
        writeln!(
            out,
            "Next: restart Claude Code, or run /reload-plugins in a session that is open."
        )?;
        writeln!(out, "Then try /stockpot in a session.")?;
    }
    Ok(())
}

/// The checklist, the steps under the lines they are for, and what to do
/// about it.
fn print(found: &Survey, options: &Options, out: &mut impl Write) -> Result<()> {
    let command = options.command();
    match (options.apply, options.remove) {
        (false, false) => writeln!(out, "What `{command}` would do. Nothing is changed now.")?,
        (false, true) => writeln!(out, "What `{command}` would take out. Nothing is changed now.")?,
        (true, false) => writeln!(out, "Setting up Claude Code.")?,
        (true, true) => writeln!(out, "Taking stockpot out of Claude Code.")?,
    }
    writeln!(out)?;
    for (at, item) in found.items.iter().enumerate() {
        let mark = match (item.state, options.remove) {
            (State::Done, _) => "✓",
            (State::Missing, false) => "+",
            (State::Missing, true) => "-",
            (State::Optional, _) => "·",
            (State::ByHand, _) => "!",
        };
        writeln!(out, "{mark} {}. {:<17} {}", at.saturating_add(1), item.name, item.detail)?;
        let lead = match item.state {
            State::Missing if options.apply => "doing:",
            State::Missing => "--apply would:",
            State::ByHand => "yours to do:",
            State::Done | State::Optional => "",
        };
        if !item.would.is_empty() && !lead.is_empty() {
            writeln!(out, "       {lead}")?;
        }
        for line in &item.would {
            writeln!(out, "       {line}")?;
        }
    }
    for note in &found.notes {
        writeln!(out, "note: {}", one_line(note))?;
    }
    if options.apply {
        return Ok(());
    }
    writeln!(out)?;
    let plan = found.plan();
    let hand = match found.by_hand() {
        0 => String::new(),
        1 => "\nOne line is yours to do.".to_owned(),
        n => format!("\n{n} lines are yours to do."),
    };
    match (plan.refused(), plan.acts()) {
        (Some(why), _) => writeln!(
            out,
            "One step is refused, so --apply would change nothing: {}",
            one_line(why)
        )?,
        (None, 0) if options.remove => {
            writeln!(out, "Nothing of stockpot's is wired. Nothing to do.")?;
        }
        (None, 0) => writeln!(out, "Everything --apply does is in place. Nothing to do.{hand}")?,
        (None, 1) => writeln!(out, "1 step to do: {command}{hand}")?,
        (None, n) => writeln!(out, "{n} steps to do: {command}{hand}")?,
    }
    Ok(())
}

/// The settings, an absent or empty file being an empty object.
///
/// # Errors
///
/// When the file cannot be read, is not JSON, or is not an object.
pub(crate) fn read(path: &Path) -> Result<Value> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(eyre!("{}: {e}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| eyre!("{} is not valid JSON, so it is left alone: {e}", path.display()))?;
    if !value.is_object() {
        bail!("{} is not a JSON object, so it is left alone", path.display());
    }
    Ok(value)
}

fn quote(path: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    if path.chars().all(plain) {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// The words of a command as written, a quoted part kept whole.
fn words(command: &str) -> Vec<&str> {
    let mut quote = None;
    command
        .split(|c: char| {
            match quote {
                Some(q) if c == q => quote = None,
                None if c == '\'' || c == '"' => quote = Some(c),
                _ => {}
            }
            quote.is_none() && c.is_whitespace()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// A command without the `NAME=value` words (and `env`) in front, and those.
fn split_env(command: &str) -> (String, &str) {
    let mut rest = command.trim_start();
    let mut env = Vec::new();
    while let Some(word) = words(rest).first().copied() {
        let name = word.split_once('=').map(|(name, _)| name);
        let assigns = name.is_some_and(|n| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if !assigns && word != "env" {
            break;
        }
        env.push(word);
        rest = rest.strip_prefix(word).unwrap_or_default().trim_start();
    }
    (env.join(" "), rest)
}

/// The `--config` among a garnish command's arguments, or `None` when there
/// is anything `stockpot line` does not take.
fn config_only(rest: &str) -> Option<String> {
    let mut kept = Vec::new();
    let mut all = words(rest).into_iter();
    while let Some(word) = all.next() {
        match word {
            "render" | "line" | "garnish" => {}
            "--config" => kept.extend([word, all.next()?]),
            _ if word.starts_with("--config=") => kept.push(word),
            _ => return None,
        }
    }
    Some(kept.join(" "))
}

/// The program a command runs, without its directory, and the rest of the
/// command. A quoted path may hold spaces.
fn split_command(command: &str) -> (&str, &str) {
    let (_, command) = split_env(command);
    let (path, rest) = match command.chars().next() {
        Some(q @ ('\'' | '"')) => {
            command.trim_start_matches(q).split_once(q).unwrap_or((command, ""))
        }
        _ => command.split_once(char::is_whitespace).unwrap_or((command, "")),
    };
    (path.rsplit('/').next().unwrap_or_default(), rest.trim())
}

/// Whether this is stockpot's own name, as installed or as downloaded
/// (`stockpot-linux`).
fn is_stockpot(name: &str) -> bool {
    name.starts_with("stockpot")
}

/// Whether a command runs this program.
pub(crate) fn runs_us(command: &str) -> bool {
    is_stockpot(split_command(command).0)
}

/// Whether a hook command is stockpot's, or garlic's own that it replaces.
fn is_our_hook(command: &str) -> bool {
    let (name, rest) = split_command(command);
    (is_stockpot(name) || name == "garlic") && rest.split_whitespace().next() == Some("hook")
}

/// The first command of a line, and the ones after it: what follows a `;`, a
/// `&&` or a line's end. A `>&` is part of a command.
///
/// `None` when the two cannot be told apart for certain, and then the line
/// is left whole. That is so for a pipe or a `&`, and for anything before
/// the first separator that makes a `;` mean something else or nothing: a
/// comment (`#`), a substitution (`$(`, `${`, a backtick), a backslash, a
/// bracket or a here-document. Cutting such a line in two would turn text
/// that never ran into a command that does.
// One arm for each rule, in the order a shell reads a line: two merged would hide one.
#[allow(clippy::match_same_arms)]
fn split_first(line: &str) -> Option<(&str, &str)> {
    let mut quote = None;
    let mut before = ' ';
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, next)| *next);
        // Only single quotes make everything inside them plain text.
        if quote != Some('\'') {
            match (c, next) {
                ('`' | '\\', _) | ('$', Some('(' | '{')) => return None,
                _ => {}
            }
        }
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '#' | '(' | ')') => return None,
            (None, '<') if next == Some('<') => return None,
            (None, ';' | '\n') => return line.split_at_checked(at).map(|(a, b)| (a, after(b, 1))),
            (None, '&') if next == Some('&') => {
                return line.split_at_checked(at).map(|(a, b)| (a, after(b, 2)));
            }
            (None, '&') if before == '>' || next == Some('>') => {}
            (None, '&' | '|') => return None,
            _ => {}
        }
        before = c;
    }
    Some((line, ""))
}

fn after(text: &str, bytes: usize) -> &str {
    text.get(bytes..).unwrap_or_default().trim()
}

fn object<'a>(value: &'a mut Value, key: &str) -> Result<&'a mut Map<String, Value>> {
    value
        .as_object_mut()
        .ok_or_else(|| eyre!("the settings are not an object"))?
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| eyre!("`{key}` in the settings is not an object, so nothing is changed"))
}

/// Which hooks a plugin that is on already covers.
#[derive(Debug, Clone, Copy, Default)]
struct Covered {
    /// The garlic plugin keeps the time.
    garlic: bool,
    /// The shuck plugin watches CI.
    shuck: bool,
}

/// Says the variables a hook that is taken over ran with.
fn said_env(envs: &BTreeSet<String>, notes: &mut Vec<String>) {
    for env in envs {
        notes.push(format!(
            "A hook ran with {env}. Put that under `env` in the settings to keep it."
        ));
    }
}

/// Puts the classic hooks in: ours and garlic's go first, then one of each
/// that no plugin covers.
fn wire_hooks(
    settings: &mut Value,
    program: &str,
    covered: Covered,
    notes: &mut Vec<String>,
) -> Result<()> {
    let envs = drop_hooks(settings, is_our_hook, notes)?;
    said_env(&envs, notes);
    if covered.garlic {
        notes.push(
            "The garlic plugin is on and keeps the time already, so its hooks are not added (`stockpot link` lets it use this binary)."
                .to_owned(),
        );
    }
    if covered.shuck {
        notes.push("The shuck plugin is on, so its hook is not added.".to_owned());
    }
    for (event, matcher, word) in HOOKS {
        let skip = match word {
            WATCH => covered.shuck || !covered.garlic,
            "post-tool-use" => covered.shuck,
            _ => covered.garlic,
        };
        if skip {
            continue;
        }
        let hooks = object(settings, "hooks")?;
        let groups = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| eyre!("`hooks.{event}` is not a list, so nothing is changed"))?;
        groups.push(json!({
            "matcher": matcher,
            "hooks": [{
                "type": "command",
                "command": format!("{program} hook {word}"),
                "timeout": 10,
            }],
        }));
    }
    Ok(())
}

/// Points the status line at `stockpot line`, keeping a garnish `--config`.
/// Someone else's status line is left alone, and why is the answer.
fn status_line(settings: &mut Value, program: &str) -> Result<Option<String>> {
    let current = settings
        .pointer("/statusLine/command")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let rest = match split_command(&current) {
        ("" | "garlic", _) => Some(String::new()),
        ("garnish", rest) => config_only(rest),
        (name, rest) if is_stockpot(name) => config_only(rest),
        (other, _) => {
            return Ok(Some(format!(
                "It runs {}, which is not one of these tools, so it is kept.",
                one_line(other)
            )));
        }
    };
    let Some(rest) = rest else {
        return Ok(Some(format!(
            "It runs `{}`, which `stockpot line` cannot stand in for, so it is kept.",
            one_line(&current)
        )));
    };
    let (env, _) = split_env(&current);
    let line = object(settings, "statusLine")?;
    line.insert("type".into(), json!("command"));
    line.insert("command".into(), json!(format!("{env} {program} line {rest}").trim()));
    line.entry("refreshInterval").or_insert(json!(1));
    Ok(None)
}

/// Take the hook commands `ours` picks out, and the groups and events left
/// empty by that. Returns the environment words the commands had in front.
///
/// What else such a command did stays, and is noted.
fn drop_hooks(
    settings: &mut Value,
    ours: fn(&str) -> bool,
    notes: &mut Vec<String>,
) -> Result<BTreeSet<String>> {
    let mut envs = BTreeSet::new();
    let Some(hooks) = settings.get_mut("hooks") else { return Ok(envs) };
    let hooks = hooks
        .as_object_mut()
        .ok_or_else(|| eyre!("`hooks` in the settings is not an object, so nothing is changed"))?;
    let mut emptied = Vec::new();
    for (event, groups) in hooks.iter_mut() {
        let Some(groups) = groups.as_array_mut() else { continue };
        let before = groups.len();
        groups.retain_mut(|group| {
            let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let had = list.len();
            list.retain_mut(|h| {
                let Some(command) = h.get("command").and_then(Value::as_str) else { return true };
                if !ours(command) {
                    return true;
                }
                let Some((first, rest)) = split_first(command) else {
                    notes.push(format!(
                        "The hook `{}` does more than call stockpot, so it is kept whole. Take it apart yourself, or the time counts twice.",
                        one_line(command)
                    ));
                    return true;
                };
                envs.insert(split_env(first).0);
                if rest.is_empty() {
                    return false;
                }
                notes.push(format!(
                    "Of the hook `{}`, `{}` is kept.",
                    one_line(command),
                    one_line(rest)
                ));
                let rest = json!(rest);
                if let Some(command) = h.get_mut("command") {
                    *command = rest;
                }
                true
            });
            had == list.len() || !list.is_empty()
        });
        if groups.is_empty() && before > 0 {
            emptied.push(event.clone());
        }
    }
    for event in emptied {
        hooks.shift_remove(&event);
    }
    if hooks.is_empty()
        && let Some(settings) = settings.as_object_mut()
    {
        settings.shift_remove("hooks");
    }
    envs.remove("");
    Ok(envs)
}

/// How many hook commands in these settings run stockpot.
#[must_use]
pub(crate) fn ours(settings: &Value) -> usize {
    settings
        .get("hooks")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::values)
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|g| g.get("hooks").and_then(Value::as_array))
        .flatten()
        .filter_map(|h| h.get("command").and_then(Value::as_str))
        .filter(|c| runs_us(c))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine in a temporary folder: a config root, a project, and a
    /// `bin` on PATH with this binary in it.
    struct Kitchen {
        tmp: tempfile::TempDir,
        scene: Scene,
    }

    impl Kitchen {
        fn root(&self) -> PathBuf {
            self.tmp.path().canonicalize().unwrap()
        }

        /// What the stub `claude` was called with, a call a line.
        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.root().join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn settings(&self) -> Value {
            read(&self.scene.settings).unwrap()
        }

        fn put(&self, settings: &Value) {
            std::fs::write(&self.scene.settings, serde_json::to_string_pretty(settings).unwrap())
                .unwrap();
        }

        /// Runs setup and returns what it printed.
        fn setup(&self, options: &Options) -> String {
            let mut out = Vec::new();
            act(&self.scene, options, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        }

        /// The names of the files beside the settings file.
        fn beside(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(self.scene.settings.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("settings.json"))
                .collect();
            names.sort();
            names
        }
    }

    fn program(path: &Path, script: &str) {
        std::fs::write(path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn kitchen() -> Kitchen {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (bin, cfg, repo) = (root.join("bin"), root.join("cfg"), root.join("repo"));
        for dir in [&bin, &cfg, &repo] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let exe = bin.join("stockpot");
        program(&exe, "#!/bin/sh\n");
        let mut roots = Roots::at(&cfg, &repo);
        roots.path = vec![bin];
        roots.home = Some(root);
        let scene = Scene {
            settings: cfg.join("settings.json"),
            exe,
            claude_version: None,
            token: None,
            roots,
        };
        Kitchen { tmp, scene }
    }

    /// A `claude` that writes down what it was asked and does nothing else.
    fn with_claude(mut kitchen: Kitchen, version: &str) -> Kitchen {
        let root = kitchen.root();
        let claude = root.join("bin/claude");
        program(
            &claude,
            &format!("#!/bin/sh\necho \"$*\" >> '{}'\n", root.join("calls.log").display()),
        );
        kitchen.scene.roots.claude = Some(claude);
        kitchen.scene.claude_version = Some(version.to_owned());
        kitchen
    }

    /// A `claude` that writes down what it was asked, and for an install
    /// leaves the records Claude Code leaves.
    fn with_installing_claude(kitchen: Kitchen, version: &str) -> Kitchen {
        let kitchen = with_claude(kitchen, version);
        let root = kitchen.root();
        record_plugin(&root.join("staged"));
        program(
            &root.join("bin/claude"),
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{log}'\n[ \"$2\" = install ] && cp -R '{staged}/plugins' '{cfg}/'\nexit 0\n",
                log = root.join("calls.log").display(),
                staged = root.join("staged").display(),
                cfg = kitchen.scene.roots.config.display(),
            ),
        );
        kitchen
    }

    /// The plugin as Claude Code records an install of it, switched `on`.
    fn with_plugin(kitchen: &Kitchen, on: bool) {
        record_plugin(&kitchen.scene.roots.config);
        let mut settings = kitchen.settings();
        settings["enabledPlugins"] = json!({PLUGIN: on});
        kitchen.put(&settings);
    }

    /// The records of an install of the plugin, under the config root `cfg`.
    fn record_plugin(cfg: &Path) {
        let home = cfg.join("plugins/cache/justanotherspy/stockpot/0.1.0");
        let write = |path: &Path, doc: &Value| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, serde_json::to_string_pretty(doc).unwrap()).unwrap();
        };
        write(
            &cfg.join("plugins/installed_plugins.json"),
            &json!({"version": 2, "plugins": {PLUGIN: [
                {"scope": "user", "installPath": home, "version": "0.1.0"}
            ]}}),
        );
        write(
            &cfg.join("plugins/known_marketplaces.json"),
            &json!({"justanotherspy": {"source": {"source": "github", "repo": MARKETPLACE_SOURCE}}}),
        );
        write(
            &home.join(".claude-plugin/plugin.json"),
            &json!({"name": "stockpot", "version": "0.1.0"}),
        );
        write(
            &home.join(".mcp.json"),
            &json!({"mcpServers": {"stockpot": {"command": "stockpot", "args": ["mcp"]}}}),
        );
    }

    const HOOKS_WAY: Options = Options {
        settings: None,
        remove: false,
        apply: false,
        hooks: true,
        plugin: false,
        mcp: false,
    };

    fn applying(options: &Options) -> Options {
        Options { apply: true, ..options.clone() }
    }

    fn wired(mut settings: Value) -> (Value, Vec<String>) {
        let mut notes = Vec::new();
        wire_hooks(&mut settings, "stockpot", Covered::default(), &mut notes).unwrap();
        if let Some(kept) = status_line(&mut settings, "stockpot").unwrap() {
            notes.push(kept);
        }
        (settings, notes)
    }

    fn unwired(mut settings: Value) -> Value {
        drop_hooks(&mut settings, |c| runs_us(c) && is_our_hook(c), &mut Vec::new()).unwrap();
        settings
    }

    #[test]
    fn a_fresh_file_gets_the_line_and_every_hook() {
        let (s, notes) = wired(json!({}));
        assert_eq!(s["statusLine"]["command"], "stockpot line");
        assert_eq!(s["hooks"]["Stop"][0]["hooks"][0]["command"], "stockpot hook stop");
        assert_eq!(s["hooks"].as_object().unwrap().len(), 5);
        assert_eq!(notes, Vec::<String>::new());
    }

    #[test]
    fn your_own_part_of_a_hook_stays() {
        for (command, left) in [
            ("stockpot hook stop; notify-send done", Some("notify-send done")),
            ("garlic hook stop 2>&1 && ~/bin/log.sh 'a;b' | cat", Some("~/bin/log.sh 'a;b' | cat")),
            ("garlic hook stop\necho hi", Some("echo hi")),
            ("garlic hook stop | tee log", Some("garlic hook stop | tee log")),
            ("garlic hook stop & x", Some("garlic hook stop & x")),
            ("garlic hook stop >/dev/null 2>&1", None),
            ("'/a;b/garlic' hook stop &>/dev/null", None),
        ] {
            let group = json!([{"hooks": [{"type": "command", "command": command}]}]);
            let (s, notes) = wired(json!({"hooks": {"Stop": group}}));
            let all: Vec<_> = s["hooks"]["Stop"]
                .as_array()
                .unwrap()
                .iter()
                .map(|g| g["hooks"][0]["command"].as_str().unwrap())
                .collect();
            let want: Vec<_> = left.into_iter().chain(["stockpot hook stop"]).collect();
            assert_eq!(all, want, "{command}");
            assert_eq!(notes.len(), usize::from(left.is_some()), "{notes:?}");
        }
    }

    /// The review's finding: a `;` that is not a separator made text that
    /// never ran into a hook that does.
    #[test]
    fn a_hook_that_cannot_be_cut_for_certain_is_kept_whole() {
        for command in [
            "garlic hook stop # was: notify; rm -rf \"$HOME/scratch\"",
            "garlic hook prompt $(echo a; echo b)",
            "garlic hook prompt \"$(echo \"a; b\")\"",
            "garlic hook prompt `echo a; echo b`",
            "garlic hook session-end \\; echo kept",
            "garlic hook stop <<EOF; cat\nx\nEOF",
            "garlic hook stop ${X:-a;b}",
            "garlic hook stop < <(echo a; echo b)",
        ] {
            assert_eq!(split_first(command), None, "{command}");
            let group = json!([{"hooks": [{"type": "command", "command": command}]}]);
            let (s, notes) = wired(json!({"hooks": {"Stop": group}}));
            let all: Vec<&str> = s["hooks"]["Stop"]
                .as_array()
                .unwrap()
                .iter()
                .map(|g| g["hooks"][0]["command"].as_str().unwrap())
                .collect();
            assert_eq!(all, [command, "stockpot hook stop"], "kept as it was written");
            assert!(notes.iter().any(|n| n.contains("kept whole")), "{notes:?}");
        }
        // What comes after the first separator is never looked into: it stays as written.
        assert_eq!(
            split_first("garlic hook stop; echo $(date; id) # done"),
            Some(("garlic hook stop", "echo $(date; id) # done"))
        );
        assert_eq!(
            split_first("garlic hook stop '#;$(x)'"),
            Some(("garlic hook stop '#;$(x)'", ""))
        );
    }

    #[test]
    fn a_status_line_keeps_working_however_it_was_spelled() {
        for (before, after) in [
            ("garnish render", "stockpot line"),
            ("garnish --config ~/g.toml render", "stockpot line --config ~/g.toml"),
            ("garnish --config='/a b/g.toml'", "stockpot line --config='/a b/g.toml'"),
            ("stockpot garnish --config ~/g.toml", "stockpot line --config ~/g.toml"),
            ("GARNISH_CONFIG=/x/g.toml garnish", "GARNISH_CONFIG=/x/g.toml stockpot line"),
            ("garnish preview --all", "garnish preview --all"),
        ] {
            let (s, _) = wired(json!({"statusLine": {"type": "command", "command": before}}));
            assert_eq!(s["statusLine"]["command"], after, "{before}");
        }
    }

    #[test]
    fn unwiring_leaves_the_originals_own_hooks() {
        let before = json!({"hooks": {"Stop": [
            {"matcher": "", "hooks": [{"type": "command", "command": "garlic hook stop"}]}
        ]}});
        assert_eq!(unwired(before.clone()), before);
    }

    #[test]
    fn a_hook_with_a_variable_in_front_is_taken_over_and_said() {
        let command = "GARLIC_SYNC=blocking garlic hook stop";
        let (s, notes) = wired(json!({"hooks": {"Stop": [
            {"matcher": "", "hooks": [{"type": "command", "command": command}]}
        ]}}));
        assert_eq!(s["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert!(notes.iter().any(|n| n.contains("GARLIC_SYNC=blocking")), "{notes:?}");
    }

    #[test]
    fn wiring_twice_changes_nothing() {
        let (once, _) = wired(json!({"model": "opus"}));
        let (twice, _) = wired(once.clone());
        assert_eq!(once, twice);
    }

    #[test]
    fn garlics_hooks_and_garnishs_config_are_taken_over() {
        let (s, _) = wired(json!({
            "statusLine": {"type": "command", "command": "garnish --config ~/g.toml", "padding": 1},
            "hooks": {"Stop": [
                {"matcher": "", "hooks": [
                    {"type": "command", "command": "garlic hook stop"},
                    {"type": "command", "command": "say done"}
                ]}
            ]}
        }));
        assert_eq!(s["statusLine"]["command"], "stockpot line --config ~/g.toml");
        assert_eq!(s["statusLine"]["padding"], 1);
        let stop = s["hooks"]["Stop"].to_string();
        assert!(!stop.contains("garlic"), "{stop}");
        assert!(stop.contains("say done"), "{stop}");
    }

    #[test]
    fn the_plugins_are_not_doubled() {
        let mut s = json!({});
        let mut notes = Vec::new();
        wire_hooks(&mut s, "stockpot", Covered { garlic: true, shuck: false }, &mut notes).unwrap();
        assert!(s["hooks"].get("Stop").is_none());
        assert!(s["hooks"].get("PostToolUse").is_some());
        // Only the monitor starts here: garlic's plugin counts the session.
        assert_eq!(s["hooks"]["SessionStart"][0]["hooks"][0]["command"], "stockpot hook watch");
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn a_strangers_status_line_is_kept() {
        let (s, notes) = wired(json!({"statusLine": {"command": "~/bin/mine.sh"}}));
        assert_eq!(s["statusLine"]["command"], "~/bin/mine.sh");
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn unwiring_leaves_only_what_was_the_users() {
        let mine = json!({"hooks": {"Stop": [{"hooks": [{"command": "say done"}]}]}, "model": "x"});
        let (mut s, _) = wired(mine.clone());
        s.as_object_mut().unwrap().shift_remove("statusLine");
        assert_eq!(unwired(s), mine);
    }

    #[test]
    fn a_program_in_a_folder_with_a_space_is_still_recognised() {
        let mut settings = json!({});
        let program = "'/my tools/stockpot'";
        wire_hooks(&mut settings, program, Covered::default(), &mut Vec::new()).unwrap();
        status_line(&mut settings, program).unwrap();
        assert_eq!(
            settings.pointer("/statusLine/command"),
            Some(&json!("'/my tools/stockpot' line"))
        );
        let once = settings.clone();
        wire_hooks(&mut settings, program, Covered::default(), &mut Vec::new()).unwrap();
        status_line(&mut settings, program).unwrap();
        assert_eq!(settings, once);
        assert_eq!(ours(&settings), 5);
        assert_eq!(ours(&unwired(settings)), 0);
    }

    #[test]
    fn a_version_is_the_three_numbers_it_starts_with() {
        assert_eq!(version("2.1.358 (Claude Code)"), Some([2, 1, 358]));
        assert_eq!(version("claude 2.1.347-beta.1"), Some([2, 1, 347]));
        assert_eq!(version("no numbers here"), None);
        assert_eq!(version("2.1"), None);
        assert!(
            [2, 1, 358] >= PLUGIN_NEEDS && [2, 1, 346] < PLUGIN_NEEDS && [3, 0, 0] > PLUGIN_NEEDS
        );
    }

    #[test]
    fn the_plan_changes_nothing_and_says_exactly_what_apply_would_do() {
        let kitchen = kitchen();
        std::fs::write(&kitchen.scene.settings, r#"{"model":"x"}"#).unwrap();
        let said = kitchen.setup(&Options::default());
        assert_eq!(std::fs::read_to_string(&kitchen.scene.settings).unwrap(), r#"{"model":"x"}"#);
        assert_eq!(kitchen.beside(), ["settings.json"], "no backup, no temporary file");
        assert!(said.contains("Nothing is changed now"), "{said}");
        // The file and each key, and the command that does it.
        for part in [
            "edit  ~/cfg/settings.json",
            "/hooks: nothing ->",
            r#""command":"stockpot hook session-start""#,
            r#"/statusLine: nothing -> {"type":"command","command":"stockpot line","refreshInterval":1}"#,
        ] {
            assert!(said.contains(part), "{part} is not in:\n{said}");
        }
        assert!(said.contains("2 steps to do: stockpot setup --apply"), "{said}");
        // Without Claude Code the classic hooks are the way, and it is said.
        assert!(said.contains("Claude Code was not found"), "{said}");
        // --dry-run's old output, the whole file on stdout, is gone.
        assert!(!said.contains("\"model\""), "{said}");
    }

    /// The review's finding: wiring, unwiring and wiring again wrote the
    /// stripped file over the only backup.
    #[test]
    fn no_backup_is_ever_written_over() {
        let kitchen = kitchen();
        let original =
            r#"{"model":"x","hooks":{"Stop":[{"hooks":[{"command":"garlic hook stop"}]}]}}"#;
        std::fs::write(&kitchen.scene.settings, original).unwrap();
        kitchen.setup(&applying(&HOOKS_WAY));
        kitchen.setup(&Options { remove: true, apply: true, ..Options::default() });
        kitchen.setup(&applying(&HOOKS_WAY));
        let backups: Vec<String> = kitchen
            .beside()
            .into_iter()
            .filter(|name| name.starts_with("settings.json.bak-"))
            .collect();
        assert_eq!(backups.len(), 3, "one for each time the file was replaced: {backups:?}");
        let dir = kitchen.scene.settings.parent().unwrap();
        let held: Vec<String> =
            backups.iter().map(|name| std::fs::read_to_string(dir.join(name)).unwrap()).collect();
        assert!(held.iter().any(|text| text == original), "the file from before is still there");
        assert_eq!(ours(&kitchen.settings()), 5);
    }

    /// The review's finding: the temporary file was born readable by all
    /// and narrowed afterwards.
    #[cfg(unix)]
    #[test]
    fn a_private_settings_file_stays_private_all_the_way() {
        use std::os::unix::fs::PermissionsExt as _;
        let kitchen = kitchen();
        std::fs::write(&kitchen.scene.settings, r#"{"env":{"API_KEY":"s3cret"}}"#).unwrap();
        std::fs::set_permissions(&kitchen.scene.settings, std::fs::Permissions::from_mode(0o600))
            .unwrap();
        let said = kitchen.setup(&applying(&HOOKS_WAY));
        assert!(!said.contains("s3cret"), "{said}");
        let dir = kitchen.scene.settings.parent().unwrap();
        let names = kitchen.beside();
        assert_eq!(names.len(), 2, "the file and its backup, nothing temporary: {names:?}");
        for name in names {
            let mode = std::fs::metadata(dir.join(&name)).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{name}");
        }
        assert_eq!(
            kitchen.settings()["env"]["API_KEY"],
            "s3cret",
            "what was not ours is as it was"
        );
    }

    /// The review's finding: a file that something else wrote between the
    /// read and the rename was written over.
    #[test]
    fn a_file_that_changed_after_the_plan_was_made_is_left_alone() {
        let kitchen = kitchen();
        std::fs::write(&kitchen.scene.settings, r#"{"model":"x"}"#).unwrap();
        let plan = look(&kitchen.scene, &HOOKS_WAY).plan();
        let theirs = r#"{"model":"x","permissions":{"allow":["Bash(ls)"]}}"#;
        std::fs::write(&kitchen.scene.settings, theirs).unwrap();
        let mut out = Vec::new();
        let refused = pantry::apply(&plan, &kitchen.scene.roots, &mut out).unwrap_err();
        assert!(format!("{refused:#}").contains("not what it was"), "{refused:#}");
        assert_eq!(std::fs::read_to_string(&kitchen.scene.settings).unwrap(), theirs);
        assert_eq!(kitchen.beside(), ["settings.json"]);
    }

    /// The review's finding: with nothing to change, `--dry-run` printed
    /// `<path>: nothing to change` where the file was expected.
    #[test]
    fn with_everything_in_place_the_plan_says_so_and_plans_nothing() {
        let kitchen = kitchen();
        kitchen.setup(&applying(&HOOKS_WAY));
        let before = std::fs::read(&kitchen.scene.settings).unwrap();
        let found = look(&kitchen.scene, &Options::default());
        assert_eq!((found.way, found.plan().acts(), found.missing()), (Way::Hooks, 0, 0));
        let said = kitchen.setup(&Options::default());
        assert!(said.contains("Nothing to do."), "{said}");
        assert!(!said.contains("nothing to change"), "{said}");
        // Applying it again writes nothing: no new backup.
        let again = kitchen.setup(&applying(&Options::default()));
        assert!(again.contains("Nothing needed doing."), "{again}");
        assert_eq!(std::fs::read(&kitchen.scene.settings).unwrap(), before);
        assert_eq!(kitchen.beside(), ["settings.json"]);
    }

    #[test]
    fn a_file_that_does_not_parse_is_refused_and_untouched() {
        let kitchen = kitchen();
        std::fs::write(&kitchen.scene.settings, "{oops").unwrap();
        let said = kitchen.setup(&Options::default());
        assert!(said.contains("One step is refused"), "{said}");
        assert!(said.contains("is not valid JSON"), "{said}");
        let mut out = Vec::new();
        assert!(act(&kitchen.scene, &applying(&Options::default()), &mut out).is_err());
        assert_eq!(std::fs::read_to_string(&kitchen.scene.settings).unwrap(), "{oops");
        assert_eq!(kitchen.beside(), ["settings.json"]);
    }

    #[test]
    fn where_claude_code_takes_it_the_plugin_is_the_way_and_claude_installs_it() {
        let kitchen = with_installing_claude(kitchen(), "2.1.358 (Claude Code)");
        // A machine that had garlic's own hooks.
        kitchen.put(&json!({"hooks": {"Stop": [
            {"hooks": [{"type": "command", "command": "garlic hook stop"}, {"command": "say done"}]}
        ]}}));
        let found = look(&kitchen.scene, &Options::default());
        assert_eq!(found.way, Way::Plugin, "{}", found.why);
        let said = kitchen.setup(&Options::default());
        for part in [
            "claude plugin marketplace add justanotherspy/claude-plugins --scope user",
            "claude plugin install stockpot@justanotherspy --scope user",
            "in    ~/repo",
            "/hooks/Stop",
            "4 steps to do: stockpot setup --apply",
        ] {
            assert!(said.contains(part), "{part} is not in:\n{said}");
        }
        assert!(kitchen.calls().is_empty(), "a plan runs nothing");

        let done = kitchen.setup(&applying(&Options::default()));
        assert_eq!(
            kitchen.calls(),
            [
                "plugin marketplace add justanotherspy/claude-plugins --scope user",
                "plugin install stockpot@justanotherspy --scope user",
            ]
        );
        // Never both: the plugin keeps the time, so no classic hook is left to count it twice.
        let settings = kitchen.settings();
        assert_eq!(ours(&settings), 0);
        assert!(!settings["hooks"].to_string().contains("garlic"), "{settings}");
        assert!(settings["hooks"].to_string().contains("say done"), "{settings}");
        assert_eq!(settings["statusLine"]["command"], "stockpot line");
        let last: Vec<&str> = done.lines().rev().take(2).collect();
        assert_eq!(
            last,
            [
                "Then try /stockpot in a session.",
                "Next: restart Claude Code, or run /reload-plugins in a session that is open.",
            ]
        );
    }

    #[test]
    fn the_hooks_stay_when_claude_says_yes_and_installs_nothing() {
        let kitchen = with_claude(kitchen(), "2.1.358 (Claude Code)");
        let before = json!({"hooks": {"Stop": [
            {"hooks": [{"type": "command", "command": "garlic hook stop"}]}
        ]}});
        kitchen.put(&before);
        let mut out = Vec::new();
        let failed = act(&kitchen.scene, &applying(&Options::default()), &mut out).unwrap_err();
        assert!(failed.to_string().contains("still not installed"), "{failed}");
        assert_eq!(kitchen.calls().len(), 2, "claude was asked");
        assert_eq!(kitchen.settings(), before, "what counts the time now must stay");
        assert_eq!(kitchen.beside(), ["settings.json"]);
    }

    #[test]
    fn an_older_claude_code_gets_the_classic_hooks() {
        let kitchen = with_claude(kitchen(), "2.1.300 (Claude Code)");
        let found = look(&kitchen.scene, &Options::default());
        assert_eq!(found.way, Way::Hooks);
        assert!(found.why.contains("older than 2.1.347"), "{}", found.why);
        kitchen.setup(&applying(&Options::default()));
        assert!(kitchen.calls().is_empty(), "nothing was asked of claude");
        assert_eq!(ours(&kitchen.settings()), 5);
        // Wired hooks stay the way, also once Claude Code is newer.
        let kitchen = with_claude(kitchen, "2.1.400 (Claude Code)");
        let found = look(&kitchen.scene, &Options::default());
        assert_eq!((found.way, found.missing()), (Way::Hooks, 0), "{}", found.why);
        // And the move is one flag away.
        let moved = look(&kitchen.scene, &Options { plugin: true, ..Options::default() });
        assert_eq!(moved.way, Way::Plugin);
        assert!(moved.plan().acts() >= 3, "{:?}", moved.steps);
    }

    #[test]
    fn the_plugin_and_the_hooks_are_never_both_left_on() {
        // The plugin is on and the classic hooks are wired too: the plan takes the hooks out.
        let kitchen = with_claude(kitchen(), "2.1.358 (Claude Code)");
        kitchen.setup(&applying(&HOOKS_WAY));
        with_plugin(&kitchen, true);
        let found = look(&kitchen.scene, &Options::default());
        assert_eq!(found.way, Way::Plugin);
        let time = found.items.iter().find(|item| item.key == "time").unwrap();
        assert_eq!(time.state, State::Missing, "{time:?}");
        kitchen.setup(&applying(&Options::default()));
        assert_eq!(ours(&kitchen.settings()), 0);
        assert_eq!(kitchen.settings()["enabledPlugins"][PLUGIN], true);
        let mcp = look(&kitchen.scene, &Options::default());
        let mcp = mcp.items.iter().find(|item| item.key == "mcp").unwrap();
        assert_eq!(mcp.state, State::Done, "the plugin brings the server: {mcp:?}");

        // Asked for the hooks while the plugin is on: the plan switches the plugin off.
        let said = kitchen.setup(&HOOKS_WAY);
        assert!(said.contains("Turn off stockpot@justanotherspy"), "{said}");
        kitchen.setup(&applying(&HOOKS_WAY));
        let settings = kitchen.settings();
        assert_eq!(settings["enabledPlugins"][PLUGIN], false);
        assert_eq!(ours(&settings), 5);
        assert_eq!(look(&kitchen.scene, &Options::default()).missing(), 0);
    }

    #[test]
    fn the_mcp_server_is_registered_only_when_asked_for() {
        let kitchen = with_claude(kitchen(), "2.1.300 (Claude Code)");
        let found = look(&kitchen.scene, &Options::default());
        let mcp = found.items.iter().find(|item| item.key == "mcp").unwrap();
        assert_eq!(mcp.state, State::Optional);
        assert!(
            mcp.would.concat().contains("claude mcp add --scope user stockpot -- stockpot mcp")
        );
        let asked = Options { mcp: true, ..Options::default() };
        let said = kitchen.setup(&asked);
        assert!(said.contains("claude mcp add --scope user stockpot -- stockpot mcp"), "{said}");
        assert!(said.contains("stockpot setup --mcp --apply"), "{said}");
        kitchen.setup(&applying(&asked));
        assert_eq!(kitchen.calls(), ["mcp add --scope user stockpot -- stockpot mcp"]);
    }

    #[test]
    fn removing_plans_first_and_takes_out_only_what_is_stockpots() {
        let kitchen = with_claude(kitchen(), "2.1.358 (Claude Code)");
        let mine = json!({"model": "x", "hooks": {"Stop": [{"hooks": [{"command": "say done"}]}]}});
        kitchen.put(&mine);
        kitchen.setup(&applying(&HOOKS_WAY));
        with_plugin(&kitchen, true);
        let wired = std::fs::read(&kitchen.scene.settings).unwrap();
        let said = kitchen.setup(&Options { remove: true, ..Options::default() });
        assert_eq!(
            std::fs::read(&kitchen.scene.settings).unwrap(),
            wired,
            "a plan changes nothing"
        );
        for part in [
            "would take out",
            "claude plugin uninstall stockpot@justanotherspy",
            "/statusLine",
            "stockpot setup --remove --apply",
        ] {
            assert!(said.contains(part), "{part} is not in:\n{said}");
        }
        kitchen.setup(&Options { remove: true, apply: true, ..Options::default() });
        assert_eq!(kitchen.calls().len(), 1, "{:?}", kitchen.calls());
        let mut left = kitchen.settings();
        left.as_object_mut().unwrap().shift_remove("enabledPlugins");
        assert_eq!(left, mine);
    }

    #[test]
    fn every_line_of_the_checklist_is_there_and_no_token_is_shown() {
        let mut kitchen = with_claude(kitchen(), "2.1.358 (Claude Code)");
        kitchen.scene.token = Some("GITHUB_TOKEN");
        let found = look(&kitchen.scene, &Options::default());
        let keys: Vec<&str> = found.items.iter().map(|item| item.key).collect();
        assert_eq!(keys, ["binary", "claude", "time", "line", "mcp", "token"]);
        let said = kitchen.setup(&Options::default());
        assert!(said.contains("One is set in GITHUB_TOKEN."), "{said}");
        assert!(said.contains("2.1.358 (Claude Code) at ~/bin/claude."), "{said}");
        assert!(said.contains("`stockpot` finds this binary, ~/bin/stockpot."), "{said}");
        // Off PATH the settings call the binary by its full path, and the plugin is not the way.
        kitchen.scene.roots.path.clear();
        kitchen.scene.token = None;
        let found = look(&kitchen.scene, &Options::default());
        assert_eq!(found.way, Way::Hooks);
        assert_eq!(found.by_hand(), 2, "the binary and the token: {:?}", found.items);
        kitchen.setup(&applying(&Options::default()));
        let exe = kitchen.scene.exe.display().to_string();
        assert_eq!(kitchen.settings()["statusLine"]["command"], format!("{exe} line"));
    }
}
