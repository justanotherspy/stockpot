//! Making a plan: for every change, the exact command or the exact place
//! in a file, what it risks, and whether it can be taken back. Planning
//! reads files and nothing else. Changes to one file are worked out one
//! after the other on a copy in memory, so each step knows what the file
//! will hold when its turn comes.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    change::{Change, place, unusable},
    doctor::missing_program,
    edit::{self, Op, Style},
    gather::{hooks_in, settings::shown},
    mask,
    model::{
        Install, Inventory, McpKind, McpServer, McpState, Origin, Plugin, Scope, Switch, decide,
    },
    read,
    roots::{Roots, local_settings, project_settings},
};

/// How much a step can cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    /// Nothing changes.
    Reads,
    /// Something changes, and there is a way back.
    Changes,
    /// Something is lost for good.
    Destroys,
}

impl Risk {
    /// One word for it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Reads => "reads",
            Self::Changes => "changes",
            Self::Destroys => "destroys",
        }
    }
}

/// How a step is carried out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "how", rename_all = "lowercase")]
pub enum How {
    /// By running `claude`.
    Command {
        /// The program, by its full path.
        program: PathBuf,
        /// What it is given.
        args: Vec<String>,
        /// The folder it is run in.
        dir: PathBuf,
    },
    /// By changing a JSON file.
    Edit {
        /// The file.
        file: PathBuf,
        /// The sha256 the file must have when the step's turn comes.
        /// `None`: it must not be there.
        hash: Option<String>,
        /// The places that change, in order.
        ops: Vec<Op>,
    },
    /// Not at all: it is so already.
    Nothing {
        /// What is so already.
        why: String,
    },
    /// Not at all: it cannot or must not be done.
    Refused {
        /// Why not, and who or what could.
        why: String,
    },
}

/// One step of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Step {
    /// Which of the plan's changes it belongs to.
    pub change: usize,
    /// What it does, in a few words.
    pub title: String,
    /// How.
    pub how: How,
    /// What it can cost.
    pub risk: Risk,
    /// What code would run afterwards that does not run now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runs_code: Option<String>,
    /// What else there is to know.
    pub notes: Vec<String>,
    /// How to take it back. `None`: there is no way back.
    pub undo: Option<String>,
}

impl Step {
    const fn new(title: String, how: How) -> Self {
        let risk = match how {
            How::Command { .. } | How::Edit { .. } => Risk::Changes,
            How::Nothing { .. } | How::Refused { .. } => Risk::Reads,
        };
        Self { change: 0, title, how, risk, runs_code: None, notes: Vec::new(), undo: None }
    }

    fn refused(title: String, why: impl Into<String>) -> Vec<Self> {
        vec![Self::new(title, How::Refused { why: why.into() })]
    }

    fn nothing(title: String, why: impl Into<String>) -> Self {
        Self::new(title, How::Nothing { why: why.into() })
    }

    fn note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    fn notes(mut self, notes: impl IntoIterator<Item = String>) -> Self {
        self.notes.extend(notes);
        self
    }

    fn undo(mut self, undo: impl Into<String>) -> Self {
        // Only a step that does something has something to take back.
        if matches!(self.how, How::Command { .. } | How::Edit { .. }) {
            self.undo = Some(undo.into());
        }
        self
    }

    fn runs(mut self, what: Option<String>) -> Self {
        if matches!(self.how, How::Command { .. } | How::Edit { .. }) {
            self.runs_code = what;
        }
        self
    }

    const fn risk(mut self, risk: Risk) -> Self {
        if matches!(self.how, How::Command { .. } | How::Edit { .. }) {
            self.risk = risk;
        }
        self
    }

    /// Whether carrying the plan out would do anything for this step.
    #[must_use]
    pub const fn acts(&self) -> bool {
        matches!(self.how, How::Command { .. } | How::Edit { .. })
    }

    /// The lines that say exactly how: the command, or the file and each
    /// place in it with what is there and what will be. Safe to print.
    #[must_use]
    pub fn how_lines(&self) -> Vec<String> {
        match &self.how {
            How::Command { program, args, dir } => vec![
                format!("run   {}", mask::command_line(&shown(program), args)),
                format!("in    {}", shown(dir)),
            ],
            How::Edit { file, hash, ops } => {
                let verb = if hash.is_some() { "edit  " } else { "make  " };
                std::iter::once(format!("{verb}{}", shown(file)))
                    .chain(ops.iter().map(|op| {
                        let value = |value: &Option<Value>| {
                            value
                                .as_ref()
                                .map_or_else(|| "nothing".to_owned(), |v| mask::json(v).to_string())
                        };
                        let at = if op.pointer.is_empty() {
                            "the whole file"
                        } else {
                            op.pointer.as_str()
                        };
                        format!(
                            "      {}: {} -> {}",
                            shuck_core::plain::one_line(at),
                            value(&op.before),
                            value(&op.after)
                        )
                    }))
                    .collect()
            }
            How::Nothing { why } => vec![format!("as it is: {why}")],
            How::Refused { why } => vec![format!("refused: {why}")],
        }
    }
}

/// What a set of changes would do. Making one changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    /// The changes that were asked for, as they may be shown: a secret
    /// in a command or an address is masked.
    pub changes: Vec<Change>,
    /// What would be done, in order.
    pub steps: Vec<Step>,
}

impl Plan {
    /// The most any step can cost.
    #[must_use]
    pub fn risk(&self) -> Risk {
        self.steps.iter().map(|step| step.risk).max().unwrap_or(Risk::Reads)
    }

    /// Why the plan cannot be carried out, when a step is refused. A plan
    /// with a refused step is not carried out at all.
    #[must_use]
    pub fn refused(&self) -> Option<&str> {
        self.steps.iter().find_map(|step| match &step.how {
            How::Refused { why } => Some(why.as_str()),
            _ => None,
        })
    }

    /// How many steps would do something.
    #[must_use]
    pub fn acts(&self) -> usize {
        self.steps.iter().filter(|step| step.acts()).count()
    }
}

/// What these changes would do to the setup the inventory describes. Only
/// reads: the files a change would touch are read again, so the plan is
/// about what is on disk now.
#[must_use]
pub fn plan(changes: &[Change], inventory: &Inventory) -> Plan {
    let mut sim = Sim { roots: &inventory.roots, files: HashMap::new() };
    let steps = changes
        .iter()
        .enumerate()
        .flat_map(|(at, change)| {
            let mut steps = steps(change, inventory, &mut sim);
            for step in &mut steps {
                step.change = at;
            }
            steps
        })
        .collect();
    Plan { changes: changes.iter().map(Change::shown).collect(), steps }
}

/// Files as they will be once the steps planned so far are done.
struct Sim<'a> {
    roots: &'a Roots,
    files: HashMap<PathBuf, Draft>,
}

/// One file's copy in memory.
struct Draft {
    /// What it holds. `None`: there is no such file.
    doc: Option<Value>,
    /// The hash of its bytes, as they are or as the last step leaves them.
    hash: Option<String>,
    /// How it is laid out.
    style: Style,
    /// Why it cannot be changed.
    broken: Option<String>,
}

impl Sim<'_> {
    fn copy(&mut self, file: &Path) -> &mut Draft {
        let roots = self.roots;
        self.files.entry(file.to_path_buf()).or_insert_with(|| {
            let mut copy = Draft {
                doc: None,
                hash: None,
                style: Style::default(),
                broken: off_limits(file, roots),
            };
            match read::bytes(file) {
                Ok(Some(bytes)) => {
                    copy.hash = Some(edit::hash(&bytes));
                    copy.style = Style::of(&bytes);
                    match read::parse(&bytes) {
                        Ok(doc) if doc.is_object() => copy.doc = Some(doc),
                        Ok(_) => copy.broken = Some(broken(file, "is not a JSON object")),
                        Err(why) => copy.broken = Some(broken(file, &why)),
                    }
                }
                Ok(None) => {}
                Err(why) => copy.broken = Some(broken(file, &why)),
            }
            copy
        })
    }

    /// What a file holds now, or why it cannot be changed.
    fn doc(&mut self, file: &Path) -> Result<Option<Value>, String> {
        let copy = self.copy(file);
        copy.broken.clone().map_or_else(|| Ok(copy.doc.clone()), Err)
    }

    /// Plans these changes to a file and makes them on the copy.
    fn edit(&mut self, file: &Path, ops: Vec<Op>) -> How {
        let copy = self.copy(file);
        if let Some(why) = &copy.broken {
            return How::Refused { why: why.clone() };
        }
        let hash = copy.hash.clone();
        let done =
            ops.iter().try_for_each(|op| edit::carry_out(&mut copy.doc, op)).and_then(|()| {
                let doc = copy.doc.as_ref().ok_or_else(|| "the file would be empty".to_owned())?;
                copy.style.render(doc)
            });
        match done {
            Ok(bytes) => {
                copy.hash = Some(edit::hash(&bytes));
                How::Edit { file: file.to_path_buf(), hash, ops }
            }
            Err(why) => How::Refused { why: format!("{} cannot be changed: {why}.", shown(file)) },
        }
    }
}

/// Steps a caller plans for itself, for a change the pantry has no
/// [`Change`] for (stockpot's own wiring is one).
///
/// They are planned the way the pantry's own are: against the file as it is
/// on disk, one after the other on a copy in memory, refused when the file
/// does not parse or is not the pantry's to write. Put them in a [`Plan`] and
/// [`crate::apply`] carries them out with the same care.
pub struct Drafts<'a> {
    sim: Sim<'a>,
}

impl<'a> Drafts<'a> {
    /// Nothing planned yet.
    #[must_use]
    pub fn new(roots: &'a Roots) -> Self {
        Self { sim: Sim { roots, files: HashMap::new() } }
    }

    /// What a file holds once the steps planned so far are done. `None`:
    /// there is no such file.
    ///
    /// # Errors
    ///
    /// The sentence that says why the file cannot be changed.
    pub fn doc(&mut self, file: &Path) -> Result<Option<Value>, String> {
        self.sim.doc(file)
    }

    /// The pantry's own steps for one change, planned on the same copies:
    /// a step that follows sees what these leave behind. `inventory` is
    /// the stock taken under the roots these drafts were made for.
    pub fn change(&mut self, change: &Change, inventory: &Inventory) -> Vec<Step> {
        steps(change, inventory, &mut self.sim)
    }

    /// The step that makes `file` hold `after`. Only the keys that differ
    /// are named and changed (a map under a top-level key is compared key
    /// by key), so what else the file holds stays as it is written.
    pub fn step(&mut self, title: impl Into<String>, file: &Path, after: &Value) -> Step {
        let title = title.into();
        let before = match self.sim.doc(file) {
            Ok(before) => before,
            Err(why) => return Step::new(title, How::Refused { why }),
        };
        let ops = edit::diff(before.as_ref(), after);
        // A file that is not there and one that holds nothing say the same.
        let empty = before.is_none() && after.as_object().is_some_and(serde_json::Map::is_empty);
        if ops.is_empty() || empty {
            return Step::nothing(title, "It is so already.");
        }
        let made = before.is_none();
        let step = Step::new(title, self.sim.edit(file, ops));
        if made { step.undo(format!("Delete {}.", shown(file))) } else { step.undo(BACKUP) }
    }
}

/// A step that runs the `claude` program in the main project with these
/// arguments, or a refused one when there is no `claude` to run.
#[must_use]
pub fn claude_step(title: impl Into<String>, args: &[&str], roots: &Roots) -> Step {
    command(title.into(), args, roots)
}

/// A file that is there and cannot be rewritten.
fn broken(file: &Path, why: &str) -> String {
    format!("{} {why}. Mend it first: nothing is rewritten until it parses.", shown(file))
}

/// Why a file is never written by the pantry, or `None` when it may be.
/// Claude Code's own records and caches, its credentials, and whatever an
/// administrator manages are off limits whatever the plan says.
pub(crate) fn off_limits(file: &Path, roots: &Roots) -> Option<String> {
    let name = file.file_name().map_or_default(|name| name.to_string_lossy().into_owned());
    let records = ["installed_plugins.json", "known_marketplaces.json", ".credentials.json"];
    let plugins = roots.config.join("plugins");
    let kept = ["cache", "marketplaces", "synced"]
        .iter()
        .any(|folder| file.starts_with(plugins.join(folder)));
    if file.starts_with(&roots.managed)
        || name.starts_with("managed-")
        || name == "remote-settings.json"
    {
        Some(managed(roots))
    } else if records.contains(&name.as_str()) || kept {
        Some(format!("{} is Claude Code's own record. Only Claude Code writes it.", shown(file)))
    } else {
        None
    }
}

/// Who can change what an administrator manages.
fn managed(roots: &Roots) -> String {
    format!(
        "Managed settings are read-only here. Only whoever administers this machine can change them, in {} or from the organisation's console.",
        shown(&roots.managed)
    )
}

/// The settings file a scope's change goes to, or why there is none.
fn target(scope: Scope, roots: &Roots) -> Result<PathBuf, String> {
    match scope {
        Scope::Managed => Err(managed(roots)),
        Scope::Plugin => {
            Err("A plugin is not a place to keep a setting. Use user, project or local.".to_owned())
        }
        _ => {
            roots.settings_file(scope).ok_or_else(|| "That scope has no settings file.".to_owned())
        }
    }
}

/// The steps one change takes.
fn steps(change: &Change, inventory: &Inventory, sim: &mut Sim<'_>) -> Vec<Step> {
    match change {
        Change::Plugin { id, on, scope } => plugin_switch(id, *on, *scope, inventory, sim),
        Change::Install { id, scope } => install(id, *scope, inventory),
        Change::Update { id, scope } => update(id, *scope, inventory),
        Change::Uninstall { id, scope, keep_data } => uninstall(id, *scope, *keep_data, inventory),
        Change::AddMarketplace { source, scope } => add_marketplace(source, *scope, inventory),
        Change::RemoveMarketplace { name } => remove_marketplace(name, inventory),
        Change::Mcp { name, on } => mcp_switch(name, *on, inventory, sim),
        Change::RemoveMcp { name, scope } => remove_mcp(name, *scope, inventory, sim),
        Change::Hooks { on, scope } => hooks_switch(*on, *scope, inventory, sim),
        Change::RemoveHook { id } => remove_hook(id, inventory, sim),
        Change::StatusLine { command, scope } => {
            status_line(command.as_deref(), *scope, inventory, sim)
        }
    }
}

/// The words that take a change back, as a command.
fn back(change: &Change, roots: &Roots) -> String {
    format!("{} --apply", mask::command_line("stockpot", &change.words(roots)))
}

const BACKUP: &str = "Copy the backup that is left beside the file back over it.";

fn plugin_switch(
    id: &str,
    on: bool,
    scope: Scope,
    inventory: &Inventory,
    sim: &mut Sim<'_>,
) -> Vec<Step> {
    let roots = &inventory.roots;
    let word = if on { "on" } else { "off" };
    let title = format!("Turn {word} {id} in {}", place(scope, &roots.project));
    if let Some(why) = unusable("plugin's name", id) {
        return Step::refused(title, why);
    }
    let file = match target(scope, roots) {
        Ok(file) => file,
        Err(why) => return Step::refused(title, why),
    };
    let plugin = inventory.plugin(id);
    let builtin = id.ends_with("@builtin");
    match plugin {
        None if !builtin => {
            return Step::refused(
                title,
                format!(
                    "No plugin called {id} is known here. `stockpot pantry plugins` lists them; `stockpot pantry install {id}` plans an install."
                ),
            );
        }
        Some(plugin) if on && plugin.origin == Origin::Marketplace && !plugin.installed() => {
            return Step::refused(
                title,
                format!(
                    "{id} is not installed, so switching it on would do nothing. Install it: stockpot pantry install {id} --apply"
                ),
            );
        }
        _ => {}
    }
    let doc = match sim.doc(&file) {
        Ok(doc) => doc,
        Err(why) => return Step::refused(title, why),
    };
    // What the other files say, with this one's new word among them.
    let mut switches: Vec<Switch> = plugin.map_or_default(|plugin| plugin.switches.clone());
    switches.retain(|switch| switch.source.file != file);
    let origin = plugin.map_or(Origin::Builtin, |plugin| plugin.origin);
    let outweighed = decide(&switches, &roots.project, origin);
    let outweighed = (outweighed.0 != on)
        .then_some(outweighed.1)
        .flatten()
        .filter(|decider| decider.weight() > scope.weight())
        .map(|decider| {
            format!(
                "The {decider} settings say {} and outweigh this file: in {} it stays {}.",
                if on { "off" } else { "on" },
                shown(&roots.project),
                if on { "off" } else { "on" }
            )
        });
    let Some(op) = edit::set(doc.as_ref(), &["enabledPlugins", id], json!(on)) else {
        return vec![
            Step::nothing(title, format!("{id} is already {word} there.")).notes(outweighed),
        ];
    };
    let brings = plugin.map(|plugin| plugin.brings);
    let runs = on
        .then(|| match brings {
            Some(brings) if brings.runs_code() => Some(format!(
                "Turning it on lets it run code that does not run now: {}.",
                brings.code_in_words()
            )),
            Some(_) if !builtin => None,
            _ => Some("A plugin can bring hooks, MCP servers and monitors, and they run once it is on. What a built-in one brings is not written in any file.".to_owned()),
        })
        .flatten();
    // Nothing here could try it: a synced plugin cannot be made in a test.
    let synced = (origin == Origin::Synced).then(|| {
        "It comes with your claude.ai account. Whether a settings file switches such a plugin was not tried: if it stays as it is, switch it in claude.ai.".to_owned()
    });
    let undo = back(&Change::Plugin { id: id.to_owned(), on: !on, scope }, roots);
    vec![
        Step::new(title, sim.edit(&file, vec![op]))
            .notes(outweighed)
            .notes(synced)
            .runs(runs)
            .undo(undo),
    ]
}

/// The `claude` program, or the sentence that says it is missing.
fn claude(roots: &Roots) -> Result<PathBuf, String> {
    roots.claude.clone().ok_or_else(|| {
        "This is done by the `claude` program, and there is none on PATH.".to_owned()
    })
}

/// A step that runs `claude` in the main project.
fn command(title: String, args: &[&str], roots: &Roots) -> Step {
    match claude(roots) {
        Ok(program) => Step::new(
            title,
            How::Command {
                program,
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                dir: roots.project.clone(),
            },
        ),
        Err(why) => Step::new(title, How::Refused { why }),
    }
}

/// A scope a plugin can be installed for, as `claude` takes it.
fn install_scope(scope: Scope, roots: &Roots) -> Result<&'static str, String> {
    target(scope, roots).map(|_| scope.word())
}

fn install(id: &str, scope: Scope, inventory: &Inventory) -> Vec<Step> {
    let roots = &inventory.roots;
    let title = format!("Install {id} for {}", whom(scope, roots));
    if let Some(why) = unusable("plugin's name", id) {
        return Step::refused(title, why);
    }
    let scope_word = match install_scope(scope, roots) {
        Ok(word) => word,
        Err(why) => return Step::refused(title, why),
    };
    let there = inventory.plugin(id).is_some_and(|plugin| {
        plugin.installs.iter().any(|install| {
            install.scope == scope && install.project.as_deref().is_none_or(|p| p == roots.project)
        })
    });
    if there {
        return vec![Step::nothing(title, format!("{id} is already installed there."))];
    }
    let unknown = id.rsplit_once('@').map(|(_, market)| market).filter(|market| {
        !inventory.marketplaces.iter().any(|known| known.name == *market) && *market != "builtin"
    });
    let undo =
        back(&Change::Uninstall { id: id.to_owned(), scope: Some(scope), keep_data: false }, roots);
    vec![
        command(title, &["plugin", "install", id, "--scope", scope_word], roots)
            .notes(unknown.map(|market| {
                format!("The marketplace {market} is not known here, so Claude Code will say no. Add it first: stockpot pantry marketplace add <source> --apply")
            }))
            .note("Claude Code asks before it runs a command a marketplace declares for a plugin. Nobody is there to answer when the pantry runs it, so such an install stops, and nothing is accepted for you.")
            .runs(Some("Installing fetches the plugin's code and turns it on. The hooks, MCP servers and monitors it brings run from the next session.".to_owned()))
            .undo(undo),
    ]
}

/// Who a scope's install is for, in words.
fn whom(scope: Scope, roots: &Roots) -> String {
    match scope {
        Scope::User => "you, in every project".to_owned(),
        Scope::Project => format!("everyone who works in {}", shown(&roots.project)),
        Scope::Local => format!("you, in {}", shown(&roots.project)),
        Scope::Managed | Scope::Plugin => format!("the {scope} scope"),
    }
}

/// The words that name one install to `claude`, when a scope is given.
fn scoped(args: &mut Vec<&str>, scope: Option<Scope>, roots: &Roots) -> Result<(), String> {
    let Some(scope) = scope else { return Ok(()) };
    args.extend(["--scope", install_scope(scope, roots)?]);
    Ok(())
}

fn update(id: &str, scope: Option<Scope>, inventory: &Inventory) -> Vec<Step> {
    let title = format!("Update {id}");
    if let Some(why) = unusable("plugin's name", id) {
        return Step::refused(title, why);
    }
    if inventory.plugin(id).is_none_or(|plugin| plugin.installs.is_empty()) {
        return Step::refused(
            title,
            format!("{id} is not installed from a marketplace, so there is nothing to update."),
        );
    }
    let mut args = vec!["plugin", "update", id];
    if let Err(why) = scoped(&mut args, scope, &inventory.roots) {
        return Step::refused(title, why);
    }
    vec![
        command(title, &args, &inventory.roots)
            .note("The version it replaces is not kept, so there is no way back to it from here.")
            .runs(Some("An update brings new code from the marketplace, and it runs from the next session.".to_owned())),
    ]
}

fn uninstall(id: &str, scope: Option<Scope>, keep_data: bool, inventory: &Inventory) -> Vec<Step> {
    let roots = &inventory.roots;
    let title = format!("Uninstall {id}");
    if let Some(why) = unusable("plugin's name", id) {
        return Step::refused(title, why);
    }
    let plugin = inventory.plugin(id);
    let installs = plugin.map_or_default(|plugin| plugin.installs.as_slice());
    // The installs `claude` would find from this repository.
    let here: Vec<&Install> = installs
        .iter()
        .filter(|install| install.project.as_deref().is_none_or(|own| own == roots.project))
        .filter(|install| scope.is_none_or(|scope| scope == install.scope))
        .collect();
    // `claude plugin uninstall` means the user scope unless it is told, so
    // the one install there is gets named.
    let scope = match (scope, here.as_slice()) {
        (_, []) => return vec![Step::nothing(title, absent(id, scope, plugin, roots))],
        (Some(scope), _) => scope,
        (None, [one]) => one.scope,
        (None, several) => {
            let scopes: Vec<&str> = several.iter().map(|install| install.scope.word()).collect();
            return Step::refused(
                title,
                format!(
                    "{id} is installed more than once here ({}). Say which with --scope.",
                    scopes.join(", ")
                ),
            );
        }
    };
    let mut args = vec!["plugin", "uninstall", id];
    if let Err(why) = scoped(&mut args, Some(scope), roots) {
        return Step::refused(title, why);
    }
    if keep_data {
        args.push("--keep-data");
    }
    let data = if keep_data {
        "Its files go. Its data folder stays."
    } else {
        "Its files go, and its data folder with them. With --keep-data the data stays."
    };
    let again = back(&Change::Install { id: id.to_owned(), scope }, roots);
    vec![
        command(title, &args, roots)
            .risk(if keep_data { Risk::Changes } else { Risk::Destroys })
            .note(data)
            .undo(format!(
                "Install it again: {again}. What was in its data folder does not come back."
            )),
    ]
}

/// Why there is nothing of a plugin to uninstall from this repository.
fn absent(id: &str, scope: Option<Scope>, plugin: Option<&Plugin>, roots: &Roots) -> String {
    let installs = plugin.map_or_default(|plugin| plugin.installs.as_slice());
    let elsewhere = installs
        .iter()
        .filter(|install| scope.is_none_or(|scope| scope == install.scope))
        .find_map(|install| install.project.as_deref().filter(|own| *own != roots.project));
    match (plugin.map(|plugin| plugin.origin), elsewhere) {
        (_, Some(other)) => format!(
            "{id} is not installed for {}. It is for {}: add --dir {} to mean that one.",
            shown(&roots.project),
            shown(other),
            shown(other)
        ),
        (Some(Origin::Synced), _) => format!(
            "{id} comes with your claude.ai account and is not installed on this machine. `stockpot pantry disable {id}` plans turning it off."
        ),
        (Some(Origin::Builtin), _) => format!(
            "{id} is part of Claude Code and cannot be uninstalled. `stockpot pantry disable {id}` plans turning it off."
        ),
        _ => format!(
            "{id} is not installed{}.",
            scope.map_or_else(String::new, |s| format!(" in the {s} scope"))
        ),
    }
}

fn add_marketplace(source: &str, scope: Scope, inventory: &Inventory) -> Vec<Step> {
    let roots = &inventory.roots;
    let safe = mask::url(source);
    let title = format!(
        "Add the marketplace {} to {}",
        shuck_core::plain::one_line(&safe),
        place(scope, &roots.project)
    );
    if let Some(why) = unusable("marketplace's address", source) {
        return Step::refused(title, why);
    }
    if safe != source {
        return Step::refused(
            title,
            "That address carries a password, a token or a query, and a secret must never be put on a command line. Give the plain address and let a git credential helper hold the secret, or add it inside Claude Code with /plugin.",
        );
    }
    let scope_word = match install_scope(scope, roots) {
        Ok(word) => word,
        Err(why) => return Step::refused(title, why),
    };
    if inventory
        .marketplaces
        .iter()
        .any(|known| known.known && (known.location == source || known.name == source))
    {
        return vec![Step::nothing(title, "Claude Code knows that marketplace already.")];
    }
    vec![
        command(title, &["plugin", "marketplace", "add", source, "--scope", scope_word], roots)
            .note("Claude Code fetches it: a git clone for a repository.")
            .note("Nothing from it runs until a plugin is installed from it.")
            .undo("stockpot pantry marketplace remove <the name it gets> --apply"),
    ]
}

fn remove_marketplace(name: &str, inventory: &Inventory) -> Vec<Step> {
    let title = format!("Remove the marketplace {name}");
    if let Some(why) = unusable("marketplace's name", name) {
        return Step::refused(title, why);
    }
    let Some(market) = inventory.marketplaces.iter().find(|market| market.name == name) else {
        return vec![Step::nothing(title, format!("No marketplace called {name} is known here."))];
    };
    let step = command(title, &["plugin", "marketplace", "remove", name], &inventory.roots);
    let step = if market.plugins.is_empty() {
        step
    } else {
        step.risk(Risk::Destroys).note(format!(
            "Claude Code uninstalls what was installed from it: {}. It also takes them out of enabledPlugins in your user settings and in this project's.",
            market.plugins.join(", ")
        ))
    };
    vec![
        step.undo(
            "Add it again (stockpot pantry marketplace add), then install its plugins again.",
        ),
    ]
}

/// The servers called `name` that count in the main project, the one in use first.
fn servers<'a>(inventory: &'a Inventory, name: &str, scope: Option<Scope>) -> Vec<&'a McpServer> {
    let mut found: Vec<&McpServer> = inventory
        .mcp
        .iter()
        .filter(|server| server.name == name && server.source.applies_to(&inventory.roots.project))
        .filter(|server| scope.is_none_or(|scope| scope == server.source.scope))
        .collect();
    found.sort_by_key(|server| server.shadowed_by.is_some());
    found
}

/// The key the state file keeps a repository under.
fn state_key(state: Option<&Value>, project: &Path) -> String {
    let plain = project.to_string_lossy().into_owned();
    let has = |key: &str| state.and_then(|state| state.get("projects")?.get(key)).is_some();
    if has(&plain) {
        return plain;
    }
    std::fs::canonicalize(project)
        .ok()
        .map(|real| real.to_string_lossy().into_owned())
        .filter(|real| has(real))
        .unwrap_or(plain)
}

/// What starting a server means, for the plan.
fn starts(server: &McpServer) -> String {
    match server.kind {
        McpKind::Stdio => format!(
            "Turning it on lets Claude Code start this program in the project: {}",
            server.target
        ),
        _ => {
            format!("Turning it on lets Claude Code connect to {} from the project.", server.target)
        }
    }
}

const STATE_NOTE: &str = "This is Claude Code's own state file, and a session that is running writes it too. Close Claude Code in this project first, or the change may be written over.";

// The refusals in order, then one block for each file that can switch a server, on shared locals.
#[allow(clippy::too_many_lines)]
fn mcp_switch(name: &str, on: bool, inventory: &Inventory, sim: &mut Sim<'_>) -> Vec<Step> {
    let roots = &inventory.roots;
    let word = if on { "on" } else { "off" };
    let title = format!("Turn {word} the MCP server {name} in {}", shown(&roots.project));
    let Some(server) = servers(inventory, name, None).first().copied() else {
        return Step::refused(
            title,
            format!(
                "No MCP server called {name} is set up for {}. `stockpot pantry mcp` lists them.",
                shown(&roots.project)
            ),
        );
    };
    let undo = back(&Change::Mcp { name: name.to_owned(), on: !on }, roots);
    match (server.source.scope, server.state) {
        (Scope::Managed, _) => return Step::refused(title, managed(roots)),
        (Scope::Plugin, _) => {
            let plugin = server.source.plugin.as_deref().unwrap_or_default();
            return Step::refused(
                title,
                format!(
                    "{name} comes with the plugin {plugin}. Turn the plugin off (stockpot pantry disable {plugin} --apply), or switch this one server off inside Claude Code with /mcp."
                ),
            );
        }
        (_, McpState::Blocked) => {
            let why = server.why.clone().unwrap_or_default();
            return Step::refused(
                title,
                format!("{name} is kept out by an administrator ({why}). {}", managed(roots)),
            );
        }
        (_, McpState::On) if on => {
            return vec![Step::nothing(title, format!("{name} is already on here."))];
        }
        (_, McpState::Off) if !on => {
            let why = server.why.clone().unwrap_or_default();
            return vec![Step::nothing(title, format!("{name} is already off here: {why}."))];
        }
        _ => {}
    }
    let state_doc = match sim.doc(&roots.state) {
        Ok(doc) => doc,
        Err(why) => return Step::refused(title, why),
    };
    let key = state_key(state_doc.as_ref(), &roots.project);
    if server.source.scope != Scope::Project {
        // A server of one's own is switched per project in the state file.
        let list = ["projects", key.as_str(), "disabledMcpServers"];
        let op = if on {
            edit::pull(state_doc.as_ref(), &list, name)
        } else {
            edit::push(state_doc.as_ref(), &list, name)
        };
        let Some(op) = op else {
            return Step::refused(
                title,
                format!(
                    "{name} is {} for a reason no file the pantry may change explains.",
                    server.state.word()
                ),
            );
        };
        return vec![
            Step::new(title, sim.edit(&roots.state, vec![op]))
                .note(STATE_NOTE)
                .runs(on.then(|| starts(server)))
                .undo(undo),
        ];
    }
    // A server from the shared .mcp.json is rejected or approved by name.
    let local = local_settings(&roots.project);
    if !on {
        let doc = match sim.doc(&local) {
            Ok(doc) => doc,
            Err(why) => return Step::refused(title, why),
        };
        let Some(op) = edit::push(doc.as_ref(), &["disabledMcpjsonServers"], name) else {
            return vec![Step::nothing(
                title,
                format!("{name} is already on the rejected list there."),
            )];
        };
        return vec![
            Step::new(title, sim.edit(&local, vec![op]))
                .note("The server stays in the shared .mcp.json for everyone else. Only this machine stops using it.")
                .undo(undo),
        ];
    }
    // On: off every rejected list, and onto an approved one when it is on none.
    let files =
        [local.clone(), project_settings(&roots.project), roots.config.join("settings.json")];
    let mut docs = Vec::new();
    for file in &files {
        match sim.doc(file) {
            Ok(doc) => docs.push((file, doc)),
            Err(why) => return Step::refused(title, why),
        }
    }
    let state_lists = |list: &str| ["projects".to_owned(), key.clone(), list.to_owned()];
    let in_state = |list: &str| {
        let keys = state_lists(list);
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        edit::pull(state_doc.as_ref(), &keys, name)
    };
    let said = |doc: &Option<Value>, key: &str| {
        doc.as_ref()
            .and_then(|doc| doc.get(key)?.as_array())
            .is_some_and(|list| list.iter().any(|item| item.as_str() == Some(name)))
    };
    let approved = docs.iter().any(|(_, doc)| {
        said(doc, "enabledMcpjsonServers")
            || doc.as_ref().and_then(|doc| doc.get("enableAllProjectMcpServers")?.as_bool())
                == Some(true)
    }) || in_state("enabledMcpjsonServers").is_some();
    let mut steps = Vec::new();
    for (file, doc) in &docs {
        let mut ops: Vec<Op> =
            edit::pull(doc.as_ref(), &["disabledMcpjsonServers"], name).into_iter().collect();
        if **file == local && !approved {
            ops.extend(edit::push(doc.as_ref(), &["enabledMcpjsonServers"], name));
        }
        if !ops.is_empty() {
            let title = format!("{title}: {}", shown(file));
            steps.push(Step::new(title, sim.edit(file, ops)).undo(undo.clone()));
        }
    }
    // The state file is changed one place at a time: taking a name out of
    // one list does not move the other.
    let state_ops: Vec<Op> = ["disabledMcpjsonServers", "disabledMcpServers"]
        .iter()
        .filter_map(|list| in_state(list))
        .collect();
    if !state_ops.is_empty() {
        let title = format!("{title}: {}", shown(&roots.state));
        steps.push(Step::new(title, sim.edit(&roots.state, state_ops)).note(STATE_NOTE).undo(undo));
    }
    if let Some(first) = steps.first_mut() {
        first.runs_code = first.acts().then(|| starts(server));
        first.notes.push(
            "Claude Code may still ask once before it uses a server from a shared .mcp.json."
                .to_owned(),
        );
    } else {
        let why = server.why.clone().unwrap_or_default();
        return Step::refused(
            title,
            format!(
                "{name} is {} ({why}), and no file the pantry may change says so.",
                server.state.word()
            ),
        );
    }
    steps
}

fn remove_mcp(
    name: &str,
    scope: Option<Scope>,
    inventory: &Inventory,
    sim: &mut Sim<'_>,
) -> Vec<Step> {
    let roots = &inventory.roots;
    let title = format!("Remove the MCP server {name}");
    if let Some(why) = unusable("server's name", name) {
        return Step::refused(title, why);
    }
    let found = servers(inventory, name, scope);
    let Some(server) = found.first().copied() else {
        let wider = if scope.is_some() { " in that scope" } else { "" };
        return Step::refused(
            title,
            format!(
                "No MCP server called {name} is defined{wider} for {}. `stockpot pantry mcp` lists them.",
                shown(&roots.project)
            ),
        );
    };
    let title = format!("{title} from {}", shown(&server.source.file));
    let others: Vec<String> = servers(inventory, name, None)
        .iter()
        .filter(|other| other.source != server.source)
        .map(|other| {
            format!(
                "Another {name} stays defined in the {} scope ({}).",
                other.source.scope,
                shown(&other.source.file)
            )
        })
        .collect();
    match server.source.scope {
        Scope::Managed => Step::refused(title, managed(roots)),
        Scope::Plugin => {
            let plugin = server.source.plugin.as_deref().unwrap_or_default();
            Step::refused(title, format!("{name} comes with the plugin {plugin}, and goes when the plugin does: stockpot pantry disable {plugin} --apply"))
        }
        Scope::Project => {
            let file = server.source.file.clone();
            let doc = match sim.doc(&file) {
                Ok(doc) => doc,
                Err(why) => return Step::refused(title, why),
            };
            let Some(op) = edit::remove(doc.as_ref(), &["mcpServers", name]) else {
                return vec![Step::nothing(title, format!("{name} is not in that file any more."))];
            };
            let secrets = !server.env.is_empty() || !server.headers.is_empty();
            vec![
                Step::new(title, sim.edit(&file, vec![op]))
                    .note("This is the shared file: once it is committed, everyone who works in the repository loses the server.")
                    .notes(secrets.then(|| "The backup beside the file keeps the definition, env values and headers included. Do not commit it.".to_owned()))
                    .notes(others)
                    .undo(BACKUP),
            ]
        }
        Scope::User | Scope::Local => vec![
            command(title, &["mcp", "remove", name, "--scope", server.source.scope.word()], roots)
                .risk(Risk::Destroys)
                .note("Claude Code deletes the definition, with whatever env values and headers it holds. No backup is made, and there is no undo.")
                .notes(others),
        ],
    }
}

/// What the settings files that count in the main project say about a
/// switch, the weightiest last: scope, file, value.
fn said(inventory: &Inventory, name: &str) -> Vec<(Scope, PathBuf, String)> {
    let mut all: Vec<(Scope, PathBuf, String)> = inventory
        .settings
        .iter()
        .filter(|settings| settings.source.applies_to(&inventory.roots.project))
        .filter_map(|settings| {
            let value = settings.switches.iter().find(|switch| switch.name == name)?.value.clone();
            Some((settings.source.scope, settings.source.file.clone(), value))
        })
        .collect();
    all.sort_by_key(|(scope, ..)| scope.weight());
    all
}

fn hooks_switch(on: bool, scope: Scope, inventory: &Inventory, sim: &mut Sim<'_>) -> Vec<Step> {
    let roots = &inventory.roots;
    let title = format!(
        "Switch all hooks {} in {}",
        if on { "on again" } else { "off" },
        place(scope, &roots.project)
    );
    let file = match target(scope, roots) {
        Ok(file) => file,
        Err(why) => return Step::refused(title, why),
    };
    let doc = match sim.doc(&file) {
        Ok(doc) => doc,
        Err(why) => return Step::refused(title, why),
    };
    // A weightier file that says otherwise has the last word.
    let others = said(inventory, "disableAllHooks");
    let outweighed = others
        .iter()
        .rev()
        .find(|(theirs, other, _)| theirs.weight() > scope.weight() && *other != file)
        .filter(|(.., value)| (value == "true") == on)
        .map(|(theirs, other, value)| {
            format!(
                "The {theirs} settings ({}) say disableAllHooks is {value}, and they outweigh this file.",
                shown(other)
            )
        });
    let undo = back(&Change::Hooks { on: !on, scope }, roots);
    if !on {
        let Some(op) = edit::set(doc.as_ref(), &["disableAllHooks"], json!(true)) else {
            return vec![
                Step::nothing(title, "Hooks are already switched off there.").notes(outweighed),
            ];
        };
        return vec![
            Step::new(title, sim.edit(&file, vec![op]))
                .note("The status line and plugins' mods stop with the hooks. An administrator's hooks keep running.")
                .notes(outweighed)
                .undo(undo),
        ];
    }
    let off_here = doc.as_ref().and_then(|doc| doc.get("disableAllHooks")?.as_bool()) == Some(true);
    let op = off_here.then(|| edit::remove(doc.as_ref(), &["disableAllHooks"])).flatten();
    let Some(op) = op else {
        let elsewhere =
            others.iter().rev().find(|(_, other, value)| value == "true" && *other != file).map(
                |(theirs, other, _)| {
                    format!(
                        "They are switched off in {}: stockpot pantry hooks on --scope {theirs}",
                        shown(other)
                    )
                },
            );
        return vec![Step::nothing(title, "Hooks are not switched off there.").notes(elsewhere)];
    };
    let asleep = inventory
        .hooks
        .iter()
        .filter(|hook| !hook.active && hook.source.applies_to(&roots.project))
        .count();
    vec![
        Step::new(title, sim.edit(&file, vec![op]))
            .notes(outweighed)
            .runs(Some(format!(
                "Hooks run commands on this machine. {} now may run again from the next session, and the status line with them.",
                match asleep {
                    1 => "The 1 hook that is asleep".to_owned(),
                    n => format!("The {n} hooks that are asleep"),
                }
            )))
            .undo(undo),
    ]
}

/// How many of a hook's keys (`hooks`, the event, the group, `hooks`, the
/// hook) name what goes when it is taken out. A group left with no hook
/// goes whole, its matcher too, then an event left with no group, then a
/// `hooks` block left with no event: Claude Code has no use for the husks.
fn going(doc: Option<&Value>, keys: &[&str]) -> usize {
    let alone = |upto: usize| {
        let at = edit::pointer(keys.get(..upto).unwrap_or_default());
        match doc.and_then(|doc| doc.pointer(&at)) {
            Some(Value::Array(list)) => list.len() == 1,
            Some(Value::Object(map)) => map.len() == 1,
            _ => false,
        }
    };
    // The group's hooks, the event's groups, the block's events.
    match keys.len() {
        5 if !alone(4) => 5,
        5 if !alone(2) => 3,
        5 if !alone(1) => 2,
        5 => 1,
        other => other,
    }
}

fn remove_hook(id: &str, inventory: &Inventory, sim: &mut Sim<'_>) -> Vec<Step> {
    let roots = &inventory.roots;
    let Some(hook) = inventory.hook(id) else {
        return Step::refused(
            format!("Remove the hook {}", shuck_core::plain::one_line(id)),
            "No hook has that name. `stockpot pantry hooks` lists every hook with its name.",
        );
    };
    let file = hook.source.file.clone();
    let title = format!("Take the {} hook {id} out of {}", hook.event, shown(&file));
    match hook.source.scope {
        Scope::Managed => return Step::refused(title, managed(roots)),
        Scope::Plugin => {
            let plugin = hook.source.plugin.as_deref().unwrap_or_default();
            return Step::refused(
                title,
                format!(
                    "That hook comes with the plugin {plugin}. Turn the plugin off (stockpot pantry disable {plugin} --apply), or all hooks (stockpot pantry hooks off --apply)."
                ),
            );
        }
        _ => {}
    }
    let doc = match sim.doc(&file) {
        Ok(doc) => doc,
        Err(why) => return Step::refused(title, why),
    };
    // An earlier step may have moved it: look for it by name in the file as it will be.
    let now = doc
        .as_ref()
        .and_then(|doc| doc.get("hooks"))
        .map_or_default(|hooks| hooks_in(hooks, &hook.source, "/hooks"));
    let Some(pointer) = now.iter().find(|found| found.id == id).map(|found| found.pointer.clone())
    else {
        return Step::refused(
            title,
            "That hook is no longer in its file. Look again: stockpot pantry hooks",
        );
    };
    let keys = edit::parts(&pointer);
    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
    let keys = keys.get(..going(doc.as_ref(), &keys)).unwrap_or_default();
    let Some(op) = edit::remove(doc.as_ref(), keys) else {
        return Step::refused(
            title,
            "That hook is no longer in its file. Look again: stockpot pantry hooks",
        );
    };
    vec![
        Step::new(title, sim.edit(&file, vec![op]))
            .note(format!("It runs: {}", hook.runs))
            .note("Claude Code has no switch for a single hook, so it is taken out of the file. A matcher, an event or a `hooks` block left empty goes with it.")
            .undo(BACKUP),
    ]
}

fn status_line(
    command: Option<&str>,
    scope: Scope,
    inventory: &Inventory,
    sim: &mut Sim<'_>,
) -> Vec<Step> {
    let roots = &inventory.roots;
    let title = match command {
        Some(_) => format!("Set the status line in {}", place(scope, &roots.project)),
        None => format!("Clear the status line in {}", place(scope, &roots.project)),
    };
    let file = match target(scope, roots) {
        Ok(file) => file,
        Err(why) => return Step::refused(title, why),
    };
    let doc = match sim.doc(&file) {
        Ok(doc) => doc,
        Err(why) => return Step::refused(title, why),
    };
    let hidden = inventory
        .status_lines
        .iter()
        .filter(|line| line.source.applies_to(&roots.project) && line.source.file != file)
        .find(|line| line.source.scope.weight() > scope.weight())
        .map(|line| format!("The {} settings set a status line of their own, and theirs is the one that is drawn.", line.source.scope));
    let asleep = inventory.hooks_off.then(|| "All hooks are switched off here, and the status line with them: nothing is drawn until they are on again.".to_owned());
    let Some(command) = command else {
        let Some(op) = edit::remove(doc.as_ref(), &["statusLine"]) else {
            return vec![Step::nothing(title, "No status line is set there.")];
        };
        return vec![Step::new(title, sim.edit(&file, vec![op])).notes(hidden).undo(BACKUP)];
    };
    if let Some(why) = unusable("status line's command", command) {
        return Step::refused(title, why);
    }
    // A status line that is there keeps its other keys: only its command changes.
    let there = doc.as_ref().and_then(|doc| doc.get("statusLine")).is_some_and(Value::is_object);
    let ops: Vec<Op> = if there {
        [
            edit::set(doc.as_ref(), &["statusLine", "type"], json!("command")),
            edit::set(doc.as_ref(), &["statusLine", "command"], json!(command)),
        ]
        .into_iter()
        .flatten()
        .collect()
    } else {
        edit::set(doc.as_ref(), &["statusLine"], json!({"type": "command", "command": command}))
            .into_iter()
            .collect()
    };
    if ops.is_empty() {
        return vec![
            Step::nothing(title, "The status line is already that command there.")
                .notes(hidden)
                .notes(asleep),
        ];
    }
    let safe = mask::command(&shuck_core::plain::one_line(command));
    // The file keeps the command as it is, which a plan must not hide.
    let secret = safe.contains(mask::MASK).then(|| {
        "The command holds what looks like a secret, and the settings file would hold it in plain text. A variable (\"$NAME\") keeps it out of the file.".to_owned()
    });
    let missing = missing_program(command, roots, &roots.project, None)
        .map(|missing| format!("It runs {missing}: the status line would stay empty."));
    let undo = if there {
        BACKUP.to_owned()
    } else {
        back(&Change::StatusLine { command: None, scope }, roots)
    };
    vec![
        Step::new(title, sim.edit(&file, ops))
            .notes(secret)
            .notes(missing)
            .notes(hidden)
            .notes(asleep)
            .runs(Some(format!(
                "Claude Code runs this command every time it draws its status line: {safe}"
            )))
            .undo(undo),
    ]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_hook_takes_along_only_what_it_leaves_empty() {
        let doc = json!({"hooks": {
            "Stop": [{"matcher": "x", "hooks": [{"command": "a"}]}],
            "Start": [{"hooks": [{"command": "b"}, {"command": "c"}]}, {"matcher": "y", "hooks": [{"command": "d"}]}],
        }});
        let goes = |keys: [&str; 5], doc: &Value| {
            edit::pointer(keys.get(..going(Some(doc), &keys)).unwrap())
        };
        // One of two in its group: the hook alone.
        assert_eq!(goes(["hooks", "Start", "0", "hooks", "1"], &doc), "/hooks/Start/0/hooks/1");
        // The last of its group: the group, matcher and all, never a matcher with no hooks.
        assert_eq!(goes(["hooks", "Start", "1", "hooks", "0"], &doc), "/hooks/Start/1");
        // The last of its event: the event.
        assert_eq!(goes(["hooks", "Stop", "0", "hooks", "0"], &doc), "/hooks/Stop");
        // The last hook there is: the whole block, and nothing above it.
        let single = json!({"model": "opus", "hooks": {"Stop": [{"matcher": "x", "hooks": [{"command": "a"}]}]}});
        assert_eq!(goes(["hooks", "Stop", "0", "hooks", "0"], &single), "/hooks");
    }

    #[test]
    fn drafts_follow_on_from_each_other_and_name_only_what_differs() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("cfg");
        std::fs::create_dir_all(&config).unwrap();
        let roots = Roots::at(&config, tmp.path());
        let file = config.join("settings.json");
        let mut drafts = Drafts::new(&roots);

        // No file, and nothing to put in one: no step that does anything.
        assert_eq!(drafts.doc(&file), Ok(None));
        let none = drafts.step("Nothing", &file, &json!({}));
        assert!(matches!(none.how, How::Nothing { .. }), "{none:?}");

        // The first step makes the file, whole.
        let first = drafts.step("Model", &file, &json!({"model": "opus"}));
        let How::Edit { hash, ops, .. } = &first.how else { panic!("{first:?}") };
        assert!(hash.is_none(), "there was no file to hash");
        assert_eq!(ops.len(), 1);
        assert_eq!(ops.first().unwrap().pointer, "");
        assert!(first.undo.as_deref().is_some_and(|undo| undo.starts_with("Delete ")));

        // The second sees what the first leaves, and names its own key only.
        assert_eq!(drafts.doc(&file), Ok(Some(json!({"model": "opus"}))));
        let wanted = json!({"model": "opus", "statusLine": {"type": "command", "command": "x"}});
        let second = drafts.step("Line", &file, &wanted);
        let How::Edit { ops, .. } = &second.how else { panic!("{second:?}") };
        assert_eq!(ops.iter().map(|op| op.pointer.as_str()).collect::<Vec<_>>(), ["/statusLine"]);
        assert!(std::fs::read_dir(&config).unwrap().next().is_none(), "planning writes nothing");

        // Asking for what is there already is no step.
        let same = drafts.step("Again", &file, &wanted);
        assert!(matches!(same.how, How::Nothing { .. }), "{same:?}");
    }

    #[test]
    fn a_draft_of_a_file_that_does_not_parse_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = Roots::at(tmp.path(), tmp.path());
        let file = tmp.path().join("settings.json");
        std::fs::write(&file, "{ not json").unwrap();
        let mut drafts = Drafts::new(&roots);
        let step = drafts.step("Model", &file, &json!({"model": "opus"}));
        assert!(matches!(step.how, How::Refused { .. }), "{step:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
    }

    #[test]
    fn a_claude_step_without_claude_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = Roots::at(tmp.path(), tmp.path());
        let step = claude_step("List", &["plugin", "list"], &roots);
        assert!(matches!(step.how, How::Refused { .. }), "{step:?}");
    }
}
