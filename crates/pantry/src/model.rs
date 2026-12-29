//! What the pantry holds: the typed picture of Claude Code's setup. Every
//! string in here has been through `plain`, and no secret is in here at all:
//! the values of `env` blocks, headers and tokens inside URLs are masked
//! before they get this far. Paths are kept as they are on disk, so pass
//! them through `plain` before they are drawn.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use serde::{Serialize, Serializer};

use crate::roots::Roots;

/// Where a piece of setup applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Set by whoever administers the machine. Nobody else can change it.
    Managed,
    /// For this person, in every project.
    User,
    /// For one repository, shared with everyone who clones it.
    Project,
    /// For one repository, on this machine only.
    Local,
    /// Brought by a plugin.
    Plugin,
}

impl Scope {
    /// Every scope, in the order they are listed.
    pub const ALL: [Self; 5] =
        [Self::Managed, Self::User, Self::Project, Self::Local, Self::Plugin];

    /// Its name, as `--scope` takes it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Managed => "managed",
            Self::User => "user",
            Self::Project => "project",
            Self::Local => "local",
            Self::Plugin => "plugin",
        }
    }

    /// How much a settings file of this scope counts: the highest wins.
    #[must_use]
    pub const fn weight(self) -> u8 {
        match self {
            Self::Managed => 4,
            Self::Local => 3,
            Self::Project => 2,
            Self::User => 1,
            Self::Plugin => 0,
        }
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.word())
    }
}

/// Where one item came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Source {
    /// The scope it is set in.
    pub scope: Scope,
    /// The file (for a skill, the `SKILL.md`) it was read from.
    #[serde(serialize_with = "ser::path")]
    pub file: PathBuf,
    /// The repository, for what is set in a project or locally in one.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "ser::opt_path")]
    pub project: Option<PathBuf>,
    /// The plugin that brings it, by id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

impl Source {
    /// Something set for this person.
    #[must_use]
    pub fn user(file: impl Into<PathBuf>) -> Self {
        Self { scope: Scope::User, file: file.into(), project: None, plugin: None }
    }

    /// Something set by an administrator.
    #[must_use]
    pub fn managed(file: impl Into<PathBuf>) -> Self {
        Self { scope: Scope::Managed, file: file.into(), project: None, plugin: None }
    }

    /// Something set in a repository, shared (`Project`) or not (`Local`).
    #[must_use]
    pub fn of(scope: Scope, file: impl Into<PathBuf>, project: &Path) -> Self {
        Self { scope, file: file.into(), project: Some(project.to_path_buf()), plugin: None }
    }

    /// Something a plugin brings.
    #[must_use]
    pub fn plugin(file: impl Into<PathBuf>, id: &str) -> Self {
        Self { scope: Scope::Plugin, file: file.into(), project: None, plugin: Some(id.to_owned()) }
    }

    /// Whether it counts in this repository: everything but what another
    /// repository set for itself.
    #[must_use]
    pub fn applies_to(&self, project: &Path) -> bool {
        self.project.as_deref().is_none_or(|own| own == project)
    }
}

/// Where a plugin comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Installed from a marketplace.
    Marketplace,
    /// Part of Claude Code itself.
    Builtin,
    /// Synced from the claude.ai account.
    Synced,
    /// Loaded some other way: a folder of skills, a flag.
    Other,
}

/// One place a plugin is installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Install {
    /// The scope it was installed for.
    pub scope: Scope,
    /// The repository, for a project or local install.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "ser::opt_path")]
    pub project: Option<PathBuf>,
    /// The version installed.
    pub version: Option<String>,
    /// Where its files are.
    #[serde(serialize_with = "ser::opt_path")]
    pub path: Option<PathBuf>,
    /// When it was installed, as Claude Code wrote it.
    pub installed_at: Option<String>,
    /// When it was last updated.
    pub last_updated: Option<String>,
    /// Whether the files are gone although the record is there.
    pub missing: bool,
}

/// One settings file that turns a plugin on or off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Switch {
    /// The file that says so.
    pub source: Source,
    /// What it says.
    pub on: bool,
}

/// What a plugin brings, counted from its files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Brings {
    /// Skills.
    pub skills: usize,
    /// Slash commands.
    pub commands: usize,
    /// Subagents.
    pub agents: usize,
    /// Hooks.
    pub hooks: usize,
    /// Mods: modules that run inside Claude Code.
    pub modules: usize,
    /// MCP servers.
    pub mcp_servers: usize,
    /// Background monitors.
    pub monitors: usize,
    /// Output styles.
    pub output_styles: usize,
}

impl Brings {
    /// Whether turning the plugin on starts code: a hook, a mod, a server or a monitor.
    #[must_use]
    pub const fn runs_code(&self) -> bool {
        self.hooks
            .saturating_add(self.modules)
            .saturating_add(self.mcp_servers)
            .saturating_add(self.monitors)
            > 0
    }

    /// The parts that run code, in words: "2 hooks, 1 MCP server".
    #[must_use]
    pub fn code_in_words(&self) -> String {
        [
            (self.hooks, "hook", "hooks"),
            (self.modules, "mod", "mods"),
            (self.mcp_servers, "MCP server", "MCP servers"),
            (self.monitors, "monitor", "monitors"),
        ]
        .iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| format!("{n} {}", if *n == 1 { one } else { many }))
        .collect::<Vec<_>>()
        .join(", ")
    }
}

/// A plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plugin {
    /// `name@marketplace`, the way every command names it.
    pub id: String,
    /// The part before the `@`.
    pub name: String,
    /// The part after it: a marketplace, `builtin` or `synced`.
    pub marketplace: String,
    /// Where it comes from.
    pub origin: Origin,
    /// Its version, when a file says.
    pub version: Option<String>,
    /// What it says about itself.
    pub description: Option<String>,
    /// Where it is installed. Empty for a built-in one, and for one that is
    /// only named in a settings file.
    pub installs: Vec<Install>,
    /// Every settings file that turns it on or off.
    pub switches: Vec<Switch>,
    /// Whether it is on in the main project, after the scopes are weighed.
    pub enabled: bool,
    /// The scope whose word decided that. None: no file says, it is the default.
    pub decided_by: Option<Scope>,
    /// What it brings.
    pub brings: Brings,
}

impl Plugin {
    /// Whether its files are on this machine.
    #[must_use]
    pub fn installed(&self) -> bool {
        self.origin == Origin::Builtin || !self.installs.is_empty()
    }

    /// Whether it is on in this repository: the highest scope that says wins.
    #[must_use]
    pub fn enabled_in(&self, project: &Path) -> bool {
        decide(&self.switches, project, self.origin).0
    }
}

/// Whether a plugin is on in a repository, and the scope that decided.
pub(crate) fn decide(switches: &[Switch], project: &Path, origin: Origin) -> (bool, Option<Scope>) {
    switches
        .iter()
        .filter(|switch| switch.source.applies_to(project))
        .max_by_key(|switch| switch.source.scope.weight())
        .map_or(
            // With no word from any file a built-in or synced plugin is on,
            // and one from a marketplace is off.
            (matches!(origin, Origin::Builtin | Origin::Synced), None),
            |switch| (switch.on, Some(switch.source.scope)),
        )
}

/// A marketplace: a list of plugins somewhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Marketplace {
    /// What it calls itself.
    pub name: String,
    /// The kind of source: `github`, `git`, `directory`.
    pub kind: String,
    /// The repository, URL or folder, with any secret masked.
    pub location: String,
    /// The settings files that name it.
    pub declared: Vec<Source>,
    /// Whether Claude Code has fetched it.
    pub known: bool,
    /// When it was last fetched.
    pub last_updated: Option<String>,
    /// Whether it updates by itself, when a file says.
    pub auto_update: Option<bool>,
    /// The plugins installed from it, by id.
    pub plugins: Vec<String>,
    /// The plugins it lists, by name, when its list is on this machine.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<String>,
}

/// Which of the three kinds of Markdown file an [`Item`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// A skill: a folder with a `SKILL.md`.
    Skill,
    /// A slash command.
    Command,
    /// A subagent.
    Agent,
}

/// A skill, a command or an agent: a Markdown file with a name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Item {
    /// Which of the three.
    pub kind: ItemKind,
    /// Its name. A plugin's is `plugin:name`.
    pub name: String,
    /// What it says it is for.
    pub description: Option<String>,
    /// Where it is.
    pub source: Source,
    /// Where the link leads, when its folder or file is a link.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "ser::opt_path")]
    pub link: Option<PathBuf>,
    /// What `skillOverrides` says about it: `on`, `name-only`,
    /// `user-invocable-only` or `off`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setting: Option<String>,
    /// The scope with one of the same name that is used instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadowed_by: Option<Scope>,
    /// Whether Claude Code loads it: false when its plugin is off.
    pub active: bool,
}

/// One hook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hook {
    /// A short name for it, which `pantry hook remove` takes.
    pub id: String,
    /// The event it waits for: `SessionStart`, `PreToolUse`.
    pub event: String,
    /// What narrows it, when something does.
    pub matcher: Option<String>,
    /// Its type: `command`, `prompt`, `agent`, `http`, `mcp_tool`.
    pub kind: String,
    /// What it runs: the command, the URL, the start of the prompt. Secrets are masked.
    pub runs: String,
    /// Its time limit in seconds.
    pub timeout: Option<u64>,
    /// Where it is set.
    pub source: Source,
    /// Where in that file: a JSON pointer.
    pub pointer: String,
    /// Whether it runs.
    pub active: bool,
    /// Why not, when it does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off_because: Option<String>,
}

/// How an MCP server is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum McpKind {
    /// A program Claude Code starts.
    Stdio,
    /// A URL, over HTTP.
    Http,
    /// A URL, over server-sent events.
    Sse,
    /// Something this version does not know.
    Other,
}

impl McpKind {
    /// Its name.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
            Self::Other => "other",
        }
    }
}

/// Whether an MCP server is used in a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum McpState {
    /// Claude Code starts it or connects to it.
    On,
    /// Switched off for the project.
    Off,
    /// From a shared `.mcp.json`, and nobody has said yes to it here yet.
    Pending,
    /// Kept out by a managed setting.
    Blocked,
}

impl McpState {
    /// One word for it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Pending => "waiting",
            Self::Blocked => "blocked",
        }
    }
}

/// A name with a value that is not shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Masked {
    /// The variable or the header.
    pub name: String,
    /// The value with every secret part masked. A `${VAR}` stays readable.
    pub value: String,
}

/// An MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct McpServer {
    /// Its name. A plugin's is `plugin:<plugin>:<server>`.
    pub name: String,
    /// How it is reached.
    pub kind: McpKind,
    /// The command line or the URL, with secrets masked.
    pub target: String,
    /// The environment it is given: names, and masked values.
    pub env: Vec<Masked>,
    /// The headers it is sent: names, and masked values.
    pub headers: Vec<Masked>,
    /// Where it is defined.
    pub source: Source,
    /// Whether it is used: in its own project, or for a server that is not
    /// a project's, in the main one.
    pub state: McpState,
    /// A sentence about that state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The other repositories it is switched off in.
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "ser::paths")]
    pub off_in: Vec<PathBuf>,
    /// The scope with a server of the same name that is used instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadowed_by: Option<Scope>,
}

/// A status line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusLine {
    /// Its type: `command`.
    pub kind: String,
    /// The command, with secrets masked.
    pub command: String,
    /// Where it is set.
    pub source: Source,
    /// Whether this is the one that is drawn.
    pub active: bool,
    /// Why not, when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub off_because: Option<String>,
}

/// One setting worth seeing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Setting {
    /// The key in the file.
    pub name: String,
    /// What it is set to, in a few words.
    pub value: String,
}

/// What one settings file says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Settings {
    /// The file and its scope.
    pub source: Source,
    /// Whether the file is there.
    pub exists: bool,
    /// The switches it sets.
    pub switches: Vec<Setting>,
    /// How many permission rules allow.
    pub allow: usize,
    /// How many ask.
    pub ask: usize,
    /// How many deny.
    pub deny: usize,
    /// The names of the environment variables it sets. Never the values.
    pub env: Vec<String>,
}

/// A memory file: instructions Claude Code reads at the start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemoryFile {
    /// What it is called from where it applies: `CLAUDE.md`, `rules/rust.md`.
    pub name: String,
    /// Where it is.
    pub source: Source,
    /// How big it is.
    pub bytes: u64,
}

/// How much a problem matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Something is broken: a file is not read, a hook cannot run.
    Error,
    /// It works, though perhaps not as meant.
    Warning,
    /// Good to know.
    Note,
}

impl Level {
    /// One word for it.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Note => "note",
        }
    }
}

/// Something wrong with the setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    /// How much it matters.
    pub level: Level,
    /// What kind it is, for a script: `parse`, `plugin-not-installed`,
    /// `hook-program`, `hook-twice`, `mcp-twice`, `statusline-program`.
    pub kind: &'static str,
    /// What is wrong, in a sentence.
    pub what: String,
    /// Where.
    pub source: Option<Source>,
    /// What to do about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

/// Everything Claude Code is set up with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inventory {
    /// Where it was read from.
    pub roots: Roots,
    /// Plugins.
    pub plugins: Vec<Plugin>,
    /// Marketplaces.
    pub marketplaces: Vec<Marketplace>,
    /// Skills.
    pub skills: Vec<Item>,
    /// Slash commands.
    pub commands: Vec<Item>,
    /// Subagents.
    pub agents: Vec<Item>,
    /// Hooks.
    pub hooks: Vec<Hook>,
    /// MCP servers.
    pub mcp: Vec<McpServer>,
    /// Status lines, the one in use and the ones it hides.
    pub status_lines: Vec<StatusLine>,
    /// What each settings file says.
    pub settings: Vec<Settings>,
    /// Memory files.
    pub memory: Vec<MemoryFile>,
    /// Whether all hooks are switched off in the main project.
    pub hooks_off: bool,
    /// What could not be read. `doctor` finds the rest.
    pub problems: Vec<Problem>,
}

impl Inventory {
    /// The same picture with only what one scope holds.
    #[must_use]
    pub fn only(mut self, scope: Scope) -> Self {
        self.plugins.retain(|plugin| {
            plugin.installs.iter().any(|install| install.scope == scope)
                || plugin.switches.iter().any(|switch| switch.source.scope == scope)
                || (scope == Scope::User && plugin.origin != Origin::Marketplace)
        });
        self.marketplaces.retain(|market| {
            market.declared.iter().any(|source| source.scope == scope)
                || (scope == Scope::User && market.known)
        });
        self.skills.retain(|item| item.source.scope == scope);
        self.commands.retain(|item| item.source.scope == scope);
        self.agents.retain(|item| item.source.scope == scope);
        self.hooks.retain(|hook| hook.source.scope == scope);
        self.mcp.retain(|server| server.source.scope == scope);
        self.status_lines.retain(|line| line.source.scope == scope);
        self.settings.retain(|settings| settings.source.scope == scope);
        self.memory.retain(|file| file.source.scope == scope);
        self.problems
            .retain(|problem| problem.source.as_ref().is_none_or(|source| source.scope == scope));
        self
    }

    /// The plugin with this id.
    #[must_use]
    pub fn plugin(&self, id: &str) -> Option<&Plugin> {
        self.plugins.iter().find(|plugin| plugin.id == id)
    }

    /// The hook with this id.
    #[must_use]
    pub fn hook(&self, id: &str) -> Option<&Hook> {
        self.hooks.iter().find(|hook| hook.id == id)
    }
}

/// Paths as text in JSON, also the ones that are not UTF-8.
pub(crate) mod ser {
    use super::{Path, PathBuf, Serializer};

    pub(crate) fn path<S: Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&path.to_string_lossy())
    }

    // serde hands a field to `serialize_with` by reference, whatever its type.
    #[allow(clippy::ref_option, reason = "the signature serde calls")]
    pub(crate) fn opt_path<S: Serializer>(
        path: &Option<PathBuf>,
        to: S,
    ) -> Result<S::Ok, S::Error> {
        match path {
            Some(path) => to.serialize_str(&path.to_string_lossy()),
            None => to.serialize_none(),
        }
    }

    // serde hands a field to `serialize_with` by reference, whatever its type.
    #[allow(clippy::ptr_arg, reason = "the signature serde calls")]
    pub(crate) fn paths<S: Serializer>(paths: &Vec<PathBuf>, to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(paths.iter().map(|path| path.to_string_lossy()))
    }
}
