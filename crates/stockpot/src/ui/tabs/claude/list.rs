//! The lists of the Claude tab: plugins, skills, hooks and MCP servers.
//!
//! A row is one thing Claude Code is set up with, and where it comes from.
//! A key on a row makes a [`pantry::Change`], never the change itself: the
//! plugins collect theirs in a plan under the list, the hooks and the
//! servers ask at once, and a yes runs `stockpot pantry ... --apply`, one
//! command a change.

use std::{collections::VecDeque, path::PathBuf};

use pantry::{Brings, Change, How, ItemKind, McpState, Origin, Scope};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::Line,
    widgets::Paragraph,
};

use super::{
    reader::Reader,
    stock::{self, Filter, Handle, Stock},
};
use crate::ui::{
    kit::{
        draw::{Row, bottom, empty, faint, heading, muted, panel, toned, top, waiting},
        plan::{PlanList, Step},
        rows::Rows,
        text::{fold, plain},
    },
    view::{Act, Cx, Hint, Pick, Prompt, Reply, Risk, Tone, View, hint},
};

/// The tag of the pick of a marketplace to install from.
const MARKET: &str = "claude.plugins.market";
/// The tag of the pick of one of a marketplace's plugins.
const OFFER: &str = "claude.plugins.offer";
/// The tag of the prompt for a plugin's name.
const NAME: &str = "claude.plugins.name";
/// The tag of the prompt for a marketplace's address.
const SOURCE: &str = "claude.plugins.source";
/// The last choice of the marketplaces: one that is not known yet.
const ANOTHER: &str = "Add a marketplace";

/// What is said to an address that carries a secret.
const SECRET_IN_ADDRESS: &str = "That address carries a password, a token or a query, and a \
                                 secret never goes on a command line. Give the plain address \
                                 and let a git credential helper hold the secret.";

/// What a list is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Plugins: installed, on or off.
    Plugins,
    /// Skills, slash commands and agents.
    Skills,
    /// Hooks: what runs at which event.
    Hooks,
    /// MCP servers.
    Mcp,
}

impl Kind {
    const fn title(self) -> &'static str {
        match self {
            Self::Plugins => "Plugins",
            Self::Skills => "Skills",
            Self::Hooks => "Hooks",
            Self::Mcp => "MCP",
        }
    }

    /// What the heading counts.
    const fn things(self) -> &'static str {
        match self {
            Self::Plugins => "plugins",
            Self::Skills => "skills, commands and agents",
            Self::Hooks => "hooks",
            Self::Mcp => "mcp servers",
        }
    }

    /// The tag of this list's question before a change.
    const fn ask(self) -> &'static str {
        match self {
            Self::Plugins => "claude.plugins.ask",
            Self::Skills => "claude.skills.ask",
            Self::Hooks => "claude.hooks.ask",
            Self::Mcp => "claude.mcp.ask",
        }
    }

    /// The tag of the commands this list runs.
    const fn run(self) -> &'static str {
        match self {
            Self::Plugins => "claude.plugins.run",
            Self::Skills => "claude.skills.run",
            Self::Hooks => "claude.hooks.run",
            Self::Mcp => "claude.mcp.run",
        }
    }

    /// What an empty list says.
    const fn none(self) -> (&'static str, &'static str) {
        match self {
            Self::Plugins => (
                "No plugins here",
                "Nothing is installed in the scopes in sight. i installs one from a marketplace, f shows other scopes.",
            ),
            Self::Skills => (
                "No skills, commands or agents here",
                "None are set up in the scopes in sight. f shows other scopes.",
            ),
            Self::Hooks => (
                "No hooks here",
                "Nothing runs at any event in the scopes in sight. f shows other scopes.",
            ),
            Self::Mcp => (
                "No MCP servers here",
                "None are set up in the scopes in sight. f shows other scopes.",
            ),
        }
    }
}

/// What a row is about, for the keys.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Subject {
    /// A plugin: whether it is on, whether its files are here, and the
    /// settings file a switch would be written to.
    Plugin { id: String, on: bool, installed: bool, scope: Scope },
    /// A skill, a command or an agent: the file with its text.
    Text { file: PathBuf },
    /// A hook, by the short name the pantry gives it.
    Hook { id: String },
    /// An MCP server.
    Server { name: String, on: bool, scope: Scope },
}

/// One row.
#[derive(Debug, Clone)]
struct Entry {
    mark: &'static str,
    tone: Tone,
    name: String,
    detail: String,
    right: String,
    /// What Enter says about it.
    more: Vec<String>,
    subject: Subject,
}

/// `a · b · c` of the parts that say something.
fn dotted<const N: usize>(parts: [String; N]) -> String {
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// What a plugin brings, in words: "1 skill, 2 hooks".
fn brings(brings: &Brings) -> String {
    [
        (brings.skills, "skill", "skills"),
        (brings.commands, "command", "commands"),
        (brings.agents, "agent", "agents"),
        (brings.hooks, "hook", "hooks"),
        (brings.modules, "mod", "mods"),
        (brings.mcp_servers, "MCP server", "MCP servers"),
        (brings.monitors, "monitor", "monitors"),
        (brings.output_styles, "output style", "output styles"),
    ]
    .iter()
    .filter(|(count, ..)| *count > 0)
    .map(|(count, one, many)| format!("{count} {}", if *count == 1 { one } else { many }))
    .collect::<Vec<_>>()
    .join(", ")
}

/// The settings file a plugin's switch is written to: the one that decides
/// now, unless the filter says which scope is meant.
const fn switch_scope(decided: Option<Scope>, filter: Filter) -> Scope {
    match (filter, decided) {
        (Filter::Project, Some(Scope::Local)) => Scope::Local,
        (Filter::Project, _) => Scope::Project,
        (Filter::All, Some(scope @ (Scope::Project | Scope::Local))) => scope,
        (Filter::User | Filter::All, _) => Scope::User,
    }
}

fn plugins(stock: &Stock, filter: Filter) -> Vec<Entry> {
    let in_sight = |plugin: &&pantry::Plugin| {
        filter == Filter::All
            || plugin.installs.iter().any(|install| filter.takes(install.scope))
            || plugin.switches.iter().any(|switch| filter.takes(switch.source.scope))
    };
    stock
        .inventory
        .plugins
        .iter()
        .filter(in_sight)
        .map(|plugin| {
            let installed = plugin.installed();
            let missing = plugin.installs.iter().any(|install| install.missing);
            let (mark, tone, right) = match (installed, plugin.enabled) {
                (false, _) => ("?", Tone::Warn, "not installed"),
                (true, true) if missing => ("!", Tone::Warn, "on"),
                (true, true) => ("●", Tone::Good, "on"),
                (true, false) => ("○", Tone::Plain, "off"),
            };
            let mut scopes: Vec<&str> =
                plugin.installs.iter().map(|install| install.scope.word()).collect();
            scopes.dedup();
            let whence = match plugin.origin {
                Origin::Builtin => "built in".to_owned(),
                Origin::Synced => "from claude.ai".to_owned(),
                Origin::Marketplace | Origin::Other => scopes.join(", "),
            };
            let version = plugin.version.as_deref().map_or_default(plain);
            let what = brings(&plugin.brings);

            let mut more = Vec::new();
            if let Some(about) = &plugin.description {
                more.push(plain(about));
                more.push(String::new());
            }
            more.push("How it stands:".to_owned());
            more.push(match (plugin.enabled, plugin.decided_by) {
                (on, Some(scope)) => {
                    format!("{}: the {scope} settings say so.", if on { "On" } else { "Off" })
                }
                (true, None) => "On: no settings file says otherwise.".to_owned(),
                (false, None) => "Off: no settings file turns it on.".to_owned(),
            });
            if !plugin.installs.is_empty() {
                more.push(String::new());
                more.push("Installed:".to_owned());
                more.extend(plugin.installs.iter().map(|install| {
                    let place = install.path.as_deref().map(|path| stock.tilde(path));
                    let gone = if install.missing { "the files are missing" } else { "" };
                    dotted([
                        install.scope.word().to_owned(),
                        install.version.as_deref().map_or_default(plain),
                        place.unwrap_or_default(),
                        gone.to_owned(),
                    ])
                }));
            }
            if !plugin.switches.is_empty() {
                more.push(String::new());
                more.push("Switched:".to_owned());
                more.extend(plugin.switches.iter().map(|switch| {
                    format!(
                        "{} in {} ({})",
                        if switch.on { "on" } else { "off" },
                        stock.tilde(&switch.source.file),
                        stock.whence(&switch.source)
                    )
                }));
            }
            more.push(String::new());
            more.push("Brings:".to_owned());
            more.push(if what.is_empty() {
                "Nothing a file names.".to_owned()
            } else {
                what.clone()
            });
            if plugin.brings.runs_code() {
                more.push(format!(
                    "Turning it on lets it run code: {}.",
                    plugin.brings.code_in_words()
                ));
            }
            Entry {
                mark,
                tone,
                name: plain(&plugin.id),
                detail: dotted([whence, version, what]),
                right: right.to_owned(),
                more,
                subject: Subject::Plugin {
                    id: plugin.id.clone(),
                    on: plugin.enabled,
                    installed,
                    scope: switch_scope(plugin.decided_by, filter),
                },
            }
        })
        .collect()
}

fn items(stock: &Stock, filter: Filter) -> Vec<Entry> {
    let inventory = &stock.inventory;
    inventory
        .skills
        .iter()
        .chain(&inventory.commands)
        .chain(&inventory.agents)
        .filter(|item| filter.takes(item.source.scope))
        .map(|item| {
            let (word, name) = match item.kind {
                ItemKind::Skill => ("skill", plain(&item.name)),
                ItemKind::Command => ("command", format!("/{}", plain(&item.name))),
                ItemKind::Agent => ("agent", plain(&item.name)),
            };
            let about = item.description.as_deref().map_or_default(plain);
            let whence = stock.whence(&item.source);
            let mut more = Vec::new();
            if !about.is_empty() {
                more.push(about.clone());
                more.push(String::new());
            }
            more.push("Where it comes from:".to_owned());
            more.push(format!("A {word}, {whence}: {}", stock.tilde(&item.source.file)));
            if let Some(link) = &item.link {
                more.push(format!("It is a link to {}.", stock.tilde(link)));
            }
            if let Some(setting) = &item.setting {
                more.push(plain(setting));
            }
            if let Some(scope) = item.shadowed_by {
                more.push(format!("A {scope} one of the same name is used instead of it."));
            } else if !item.active {
                more.push("It is not in use.".to_owned());
            }
            Entry {
                mark: if item.active { "●" } else { "○" },
                tone: if item.active { Tone::Good } else { Tone::Plain },
                name,
                detail: dotted([word.to_owned(), about]),
                right: whence,
                more,
                subject: Subject::Text { file: item.source.file.clone() },
            }
        })
        .collect()
}

fn hooks(stock: &Stock, filter: Filter) -> Vec<Entry> {
    stock
        .inventory
        .hooks
        .iter()
        .filter(|hook| filter.takes(hook.source.scope))
        .map(|hook| {
            let matcher = hook.matcher.as_deref().map_or_default(plain);
            let whence = stock.whence(&hook.source);
            let runs = plain(&hook.runs);
            let mut more = vec![
                "When:".to_owned(),
                dotted([plain(&hook.event), matcher.clone()]),
                String::new(),
                "What it runs:".to_owned(),
                dotted([plain(&hook.kind), runs.clone()]),
            ];
            if let Some(seconds) = hook.timeout {
                more.push(format!("It is given {seconds} seconds."));
            }
            more.push(String::new());
            more.push("Where it is set:".to_owned());
            more.push(format!(
                "{whence}: {} at {}",
                stock.tilde(&hook.source.file),
                plain(&hook.pointer)
            ));
            if let Some(why) = &hook.off_because {
                more.push(String::new());
                more.push("Why it does not run:".to_owned());
                more.push(stock.tilded(why));
            }
            Entry {
                mark: if hook.active { "●" } else { "○" },
                tone: if hook.active { Tone::Good } else { Tone::Plain },
                name: dotted([plain(&hook.event), matcher]),
                detail: runs,
                right: whence,
                more,
                subject: Subject::Hook { id: hook.id.clone() },
            }
        })
        .collect()
}

fn servers(stock: &Stock, filter: Filter) -> Vec<Entry> {
    stock
        .inventory
        .mcp
        .iter()
        .filter(|server| filter.takes(server.source.scope))
        .map(|server| {
            let (mark, tone) = match server.state {
                McpState::On => ("●", Tone::Good),
                McpState::Off => ("○", Tone::Plain),
                McpState::Pending => ("?", Tone::Warn),
                McpState::Blocked => ("✗", Tone::Bad),
            };
            let whence = stock.whence(&server.source);
            // The pantry hands these over masked: a name, and dots for
            // whatever the value holds that is a secret.
            let masked = |pairs: &[pantry::Masked]| -> Vec<String> {
                pairs
                    .iter()
                    .map(|pair| format!("{}={}", plain(&pair.name), plain(&pair.value)))
                    .collect()
            };
            let mut more = vec![
                "How it is reached:".to_owned(),
                format!("{}: {}", server.kind.word(), plain(&server.target)),
            ];
            if !server.env.is_empty() {
                more.push(String::new());
                more.push("Its environment, values hidden:".to_owned());
                more.extend(masked(&server.env));
            }
            if !server.headers.is_empty() {
                more.push(String::new());
                more.push("Its headers, values hidden:".to_owned());
                more.extend(masked(&server.headers));
            }
            more.push(String::new());
            more.push("Where it is set:".to_owned());
            more.push(format!("{whence}: {}", stock.tilde(&server.source.file)));
            more.push(String::new());
            more.push("How it stands:".to_owned());
            more.push(server.why.as_ref().map_or_else(
                || server.state.word().to_owned(),
                |why| format!("{}: {}", server.state.word(), stock.tilded(why)),
            ));
            more.extend(server.off_in.iter().map(|repo| format!("Off in {}.", stock.tilde(repo))));
            if let Some(scope) = server.shadowed_by {
                more.push(format!("A {scope} server of the same name is used instead of it."));
            }
            Entry {
                mark,
                tone,
                name: plain(&server.name),
                detail: dotted([server.kind.word().to_owned(), plain(&server.target)]),
                right: dotted([server.state.word().to_owned(), whence]),
                more,
                subject: Subject::Server {
                    name: server.name.clone(),
                    on: server.state == McpState::On,
                    scope: server.source.scope,
                },
            }
        })
        .collect()
}

/// The change that switches all hooks: on again in the file that switched
/// them off, or off in the scope the filter means.
fn hooks_switch(stock: &Stock, filter: Filter) -> Change {
    let inventory = &stock.inventory;
    if !inventory.hooks_off {
        return Change::Hooks { on: false, scope: filter.scope() };
    }
    let scope = inventory
        .settings
        .iter()
        .filter(|settings| settings.source.applies_to(&inventory.roots.project))
        .filter(|settings| {
            settings
                .switches
                .iter()
                .any(|switch| switch.name == "disableAllHooks" && switch.value == "true")
        })
        .map(|settings| settings.source.scope)
        .max_by_key(|scope| scope.weight())
        .unwrap_or(Scope::User);
    Change::Hooks { on: true, scope }
}

/// The plugin a change is about, when it is about one.
fn plugin_of(change: &Change) -> Option<&str> {
    match change {
        Change::Plugin { id, .. }
        | Change::Install { id, .. }
        | Change::Update { id, .. }
        | Change::Uninstall { id, .. } => Some(id),
        _ => None,
    }
}

/// One step of the pantry's plan as a line of the plan under the list.
fn planned_step(step: &pantry::Step, stock: &Stock) -> Step {
    let name = stock.tilded(&step.title);
    match &step.how {
        How::Refused { why } => Step::shown(name, stock.tilded(why), Tone::Bad),
        How::Nothing { why } => Step::shown(name, stock.tilded(why), Tone::Plain),
        How::Command { .. } | How::Edit { .. } => {
            let how = step.how_lines().first().map(|line| stock.tilded(line.trim()));
            let risk = match step.risk {
                pantry::Risk::Reads => Risk::Reads,
                pantry::Risk::Changes => Risk::Changes,
                pantry::Risk::Destroys => Risk::Destroys,
            };
            Step::open(step.change.to_string(), name, how.unwrap_or_default()).risking(risk)
        }
    }
}

/// One of the tab's lists.
pub(super) struct List {
    kind: Kind,
    shared: Handle,
    entries: Vec<Entry>,
    /// The turn of the shared look the entries were made from.
    seen: Option<u64>,
    rows: Rows,
    /// Where the rows were drawn, for the mouse.
    area: Rect,
    /// The changes that are planned, in the order they were asked for.
    planned: Vec<Change>,
    plan: PlanList,
    /// What was asked about and waits for a yes.
    pending: Vec<Change>,
    /// What is left to run after the command that runs now.
    queue: VecDeque<Change>,
    /// The marketplaces last offered, and the one that was picked.
    markets: Vec<String>,
    market: String,
    /// The plugins of that marketplace last offered.
    offers: Vec<String>,
}

impl List {
    /// A list of `kind`, on the tab's shared look.
    pub(super) fn new(kind: Kind, shared: Handle) -> Self {
        Self {
            kind,
            shared,
            entries: Vec::new(),
            seen: None,
            rows: Rows::default(),
            area: Rect::ZERO,
            planned: Vec::new(),
            plan: PlanList::default(),
            pending: Vec::new(),
            queue: VecDeque::new(),
            markets: Vec::new(),
            market: String::new(),
            offers: Vec::new(),
        }
    }

    /// Makes the rows again when the look or the filter has changed.
    fn sync(&mut self) {
        {
            let shared = self.shared.borrow();
            if self.seen == Some(shared.turn) {
                return;
            }
            self.seen = Some(shared.turn);
            self.entries = shared.stock().map_or_else(Vec::new, |stock| match self.kind {
                Kind::Plugins => plugins(stock, shared.filter),
                Kind::Skills => items(stock, shared.filter),
                Kind::Hooks => hooks(stock, shared.filter),
                Kind::Mcp => servers(stock, shared.filter),
            });
        }
        self.rows.fit(self.entries.len());
        self.replan();
    }

    /// Whether a change for this row is waiting in the plan.
    fn waits(&self, entry: &Entry) -> bool {
        match &entry.subject {
            Subject::Plugin { id, .. } => {
                self.planned.iter().any(|change| plugin_of(change) == Some(id.as_str()))
            }
            _ => false,
        }
    }

    /// Works the planned changes out again against what is on disk.
    fn replan(&mut self) {
        let shared = self.shared.borrow();
        let steps = match shared.stock() {
            Some(stock) if !self.planned.is_empty() => {
                pantry::plan(&self.planned, &stock.inventory)
                    .steps
                    .iter()
                    .map(|step| planned_step(step, stock))
                    .collect()
            }
            _ => Vec::new(),
        };
        self.plan.set(steps);
    }

    fn subject(&self) -> Option<&Subject> {
        self.entries.get(self.rows.at).map(|entry| &entry.subject)
    }

    /// Plans a change, or takes it back when it is planned already. A new
    /// change for a plugin takes the place of the one planned for it.
    fn toggle(&mut self, change: Change) -> Act {
        if let Some(at) = self.planned.iter().position(|planned| *planned == change) {
            self.planned.remove(at);
        } else {
            if let Some(id) = plugin_of(&change).map(str::to_owned) {
                self.planned.retain(|planned| plugin_of(planned) != Some(id.as_str()));
            }
            self.planned.push(change);
        }
        self.replan();
        Act::Redraw
    }

    /// Asks about `changes` now. They wait in `pending` for the yes.
    fn ask(&mut self, title: &str, yes: &str, changes: Vec<Change>) -> Act {
        let act = {
            let shared = self.shared.borrow();
            let Some(stock) = shared.stock() else { return Act::None };
            stock::question(title, yes, &changes, stock, self.kind.ask())
        };
        self.pending = if matches!(&act, Act::Ask(ask) if ask.tag == self.kind.ask()) {
            changes
        } else {
            Vec::new()
        };
        act
    }

    /// The next command of the queue, or what there is to say at its end.
    fn next(&mut self, cx: &Cx<'_>) -> Act {
        let Some(change) = self.queue.pop_front() else {
            self.shared.borrow_mut().start(cx.dir);
            return match self.kind {
                Kind::Hooks => Act::Redraw,
                Kind::Plugins | Kind::Skills | Kind::Mcp => Act::Say(
                    "Restart Claude Code, or run /reload-plugins in a session, to see it there"
                        .to_owned(),
                    Tone::Good,
                ),
            };
        };
        self.planned.retain(|planned| *planned != change);
        let shared = self.shared.borrow();
        shared
            .stock()
            .map_or(Act::None, |stock| Act::Run(stock::run_of(&change, stock, self.kind.run())))
    }

    /// The page that says everything about the row under the cursor, or for
    /// a skill, a command or an agent, its text.
    fn open(&self) -> Act {
        let Some(entry) = self.entries.get(self.rows.at) else { return Act::None };
        if let Subject::Text { file } = &entry.subject {
            return match Reader::file(entry.name.clone(), file) {
                Ok(page) => Act::Push(Box::new(page)),
                Err(why) => Act::Say(format!("{} {why}", entry.name), Tone::Bad),
            };
        }
        Act::Push(Box::new(Reader::of(entry.name.clone(), &entry.more)))
    }

    fn plugin_key(&mut self, code: char) -> Option<Act> {
        if code == 'i' {
            return Some(self.install());
        }
        if code == 'c' {
            self.planned.clear();
            self.replan();
            return Some(Act::Redraw);
        }
        if code == 'a' {
            if self.planned.is_empty() {
                let said = "Nothing is planned yet: space, u, x and i plan a change";
                return Some(Act::Say(said.to_owned(), Tone::Plain));
            }
            let planned = self.planned.clone();
            return Some(self.ask("Carry out the plan?", "Carry out", planned));
        }
        let Subject::Plugin { id, on, installed, scope } = self.subject()?.clone() else {
            return None;
        };
        let change = match code {
            ' ' if installed => Change::Plugin { id, on: !on, scope },
            ' ' => Change::Install { id, scope: self.shared.borrow().filter.scope() },
            'u' => Change::Update { id, scope: None },
            'x' => Change::Uninstall { id, scope: None, keep_data: false },
            _ => return None,
        };
        Some(self.toggle(change))
    }

    /// The first question of an install: from which marketplace.
    fn install(&mut self) -> Act {
        let shared = self.shared.borrow();
        let Some(stock) = shared.stock() else { return Act::None };
        self.markets =
            stock.inventory.marketplaces.iter().map(|market| plain(&market.name)).collect();
        if self.markets.is_empty() {
            return source_prompt();
        }
        let mut choices = self.markets.clone();
        choices.push(ANOTHER.to_owned());
        Act::Pick(Pick {
            title: "Install from which marketplace?".to_owned(),
            choices,
            at: 0,
            tag: MARKET,
        })
    }

    /// The second: which of its plugins. A marketplace that was never
    /// fetched lists none, so the name is typed.
    fn offer(&mut self, at: usize) -> Act {
        let Some(market) = self.markets.get(at).cloned() else { return source_prompt() };
        let shared = self.shared.borrow();
        let Some(stock) = shared.stock() else { return Act::None };
        let inventory = &stock.inventory;
        self.offers = inventory
            .marketplaces
            .iter()
            .find(|known| plain(&known.name) == market)
            .map_or_default(|known| {
                known
                    .offers
                    .iter()
                    .filter(|name| {
                        !inventory
                            .plugin(&format!("{name}@{}", known.name))
                            .is_some_and(pantry::Plugin::installed)
                    })
                    .map(|name| plain(name))
                    .collect()
            });
        self.market = market;
        if self.offers.is_empty() {
            return Act::Prompt(Prompt {
                title: format!("Install which plugin from {}?", self.market),
                help: "Its name, as the marketplace lists it. Everything it offers that is known here is installed already."
                    .to_owned(),
                value: String::new(),
                secret: false,
                tag: NAME,
            });
        }
        Act::Pick(Pick {
            title: format!("Install which plugin from {}?", self.market),
            choices: self.offers.clone(),
            at: 0,
            tag: OFFER,
        })
    }

    fn plan_install(&mut self, name: &str) -> Act {
        let name = name.trim();
        if name.is_empty() || self.market.is_empty() {
            return Act::None;
        }
        let scope = self.shared.borrow().filter.scope();
        let id = format!("{name}@{}", self.market);
        if self.planned.contains(&Change::Install { id: id.clone(), scope }) {
            return Act::Redraw;
        }
        self.toggle(Change::Install { id, scope })
    }

    fn hook_key(&mut self, code: char) -> Option<Act> {
        match code {
            'o' => {
                let change = {
                    let shared = self.shared.borrow();
                    hooks_switch(shared.stock()?, shared.filter)
                };
                let on = matches!(change, Change::Hooks { on: true, .. });
                let (title, yes) = if on {
                    ("Switch all hooks on again?", "Switch on")
                } else {
                    ("Switch all hooks off?", "Switch off")
                };
                Some(self.ask(title, yes, vec![change]))
            }
            'x' => {
                let Subject::Hook { id } = self.subject()?.clone() else { return None };
                Some(self.ask("Remove this hook?", "Remove", vec![Change::RemoveHook { id }]))
            }
            _ => None,
        }
    }

    fn server_key(&mut self, code: char) -> Option<Act> {
        let Subject::Server { name, on, scope } = self.subject()?.clone() else { return None };
        match code {
            ' ' => {
                let (title, yes) = if on {
                    ("Turn this server off for this project?", "Turn off")
                } else {
                    ("Turn this server on for this project?", "Turn on")
                };
                Some(self.ask(title, yes, vec![Change::Mcp { name, on: !on }]))
            }
            'x' => {
                let change = Change::RemoveMcp { name, scope: Some(scope) };
                Some(self.ask("Remove this server?", "Remove", vec![change]))
            }
            _ => None,
        }
    }

    fn look_again(&self, cx: &Cx<'_>) -> Act {
        self.shared.borrow_mut().start(cx.dir);
        Act::Refresh
    }
}

/// The prompt for a marketplace that is not known here yet.
fn source_prompt() -> Act {
    Act::Prompt(Prompt {
        title: "Add which marketplace?".to_owned(),
        help: "A GitHub owner/repo, a git URL or a folder. Claude Code fetches it; nothing from it runs until a plugin is installed."
            .to_owned(),
        value: String::new(),
        secret: false,
        tag: SOURCE,
    })
}

impl View for List {
    fn title(&self) -> String {
        self.kind.title().to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = match self.kind {
            Kind::Plugins => vec![
                hint("space", "on or off"),
                hint("u", "update"),
                hint("x", "uninstall"),
                hint("i", "install"),
            ],
            Kind::Skills => vec![hint("enter", "read it")],
            Kind::Hooks => {
                let off =
                    self.shared.borrow().stock().is_some_and(|stock| stock.inventory.hooks_off);
                vec![hint("o", if off { "all on again" } else { "all off" }), hint("x", "remove")]
            }
            Kind::Mcp => vec![hint("space", "on or off here"), hint("x", "remove")],
        };
        if !self.planned.is_empty() {
            hints.insert(0, hint("a", "carry out the plan"));
            hints.push(hint("c", "clear the plan"));
        }
        if self.kind != Kind::Skills {
            hints.push(hint("enter", "details"));
        }
        hints.push(hint("f", "scope"));
        hints.push(hint("F", "a folder of repos"));
        hints.push(hint("r", "look again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.sync();
        let shared = self.shared.borrow();
        let Some(stock) = shared.stock() else {
            match shared.error() {
                Some(why) => empty(f, area, "Claude Code could not be looked at", &plain(why)),
                None => waiting(f, area, "Looking at how Claude Code is set up", cx.clock),
            }
            return;
        };
        let (name, rest) = top(area, 2);
        let mut title = heading(&format!("  {}", self.kind.things()));
        title.spans.push(faint(format!("  {} · {}", self.entries.len(), shared.scope_words())));
        if self.kind == Kind::Hooks && stock.inventory.hooks_off {
            title.spans.push(toned("  all hooks are switched off", Tone::Warn));
        }
        if shared.running() {
            title.spans.push(faint("  looking again"));
        }
        f.render_widget(Paragraph::new(vec![Line::default(), title]), name);
        if self.entries.is_empty() && self.planned.is_empty() {
            let (what, why) = self.kind.none();
            empty(f, rest, what, why);
            self.area = Rect::ZERO;
            return;
        }

        // Under the rows: the plan, when there is one, and the whole of
        // what the row under the cursor says.
        let least = u16::try_from(self.entries.len().min(3)).unwrap_or(3);
        let (rest, foot) = bottom(rest, 3.min(rest.height.saturating_sub(least)));
        let steps = u16::try_from(self.plan.steps().len()).unwrap_or(u16::MAX);
        let wanted = if steps == 0 { 0 } else { steps.saturating_add(2) };
        let half = (rest.height / 2).saturating_add(1);
        let (list, planned) = bottom(rest, wanted.min(rest.height.saturating_sub(least)).min(half));
        self.area = list;
        let width = usize::from(list.width);
        let longest = self.entries.iter().map(|entry| entry.name.chars().count()).max();
        let name_width = longest.unwrap_or(0).min(width / 3).max(8);
        let window = self.rows.window(usize::from(list.height));
        let lines: Vec<Line<'static>> = window
            .filter_map(|at| self.entries.get(at).map(|entry| (at, entry)))
            .map(|(at, entry)| {
                // A row with a change waiting in the plan says so, because
                // the row itself still shows how things are now.
                let waiting = self.waits(entry);
                let right = if waiting {
                    dotted(["planned".to_owned(), entry.right.clone()])
                } else {
                    entry.right.clone()
                };
                Row {
                    mark: if waiting {
                        toned("◉", Tone::Warn)
                    } else {
                        toned(entry.mark, entry.tone)
                    },
                    name: &entry.name,
                    detail: &entry.detail,
                    right: muted(stock::aside(&right, width >= 60)),
                    picked: at == self.rows.at,
                    name_width,
                }
                .line(width)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);

        if planned.height >= 3 {
            let block = panel("planned · a carries it out · c clears it");
            let inner = block.inner(planned);
            f.render_widget(block, planned);
            self.plan.draw(f, inner, false);
        }

        if let Some(entry) = self.entries.get(self.rows.at) {
            let words = usize::from(foot.width).saturating_sub(4);
            let said = dotted([entry.name.clone(), entry.detail.clone(), entry.right.clone()]);
            let mut lines = vec![Line::default()];
            lines.extend(
                fold(&said, words)
                    .into_iter()
                    .take(usize::from(foot.height.saturating_sub(1)))
                    .map(|line| Line::from(vec![faint("  "), muted(line)])),
            );
            f.render_widget(Paragraph::new(lines), foot);
        }
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        self.sync();
        if self.rows.key(key) {
            return Act::Redraw;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return Act::Pass;
        }
        let code = match key.code {
            KeyCode::Enter => return self.open(),
            KeyCode::Char(code) => code,
            _ => return Act::Pass,
        };
        if code == 'r' {
            return self.look_again(cx);
        }
        if let Some(act) = stock::scope_key(&self.shared, code) {
            return act;
        }
        let act = match self.kind {
            Kind::Plugins => self.plugin_key(code),
            Kind::Skills => None,
            Kind::Hooks => self.hook_key(code),
            Kind::Mcp => self.server_key(code),
        };
        act.unwrap_or(Act::Pass)
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.shared.borrow_mut().poll() { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(tag) if *tag == self.kind.ask() => {
                // Only what would do something is run, in the order it was planned.
                let acting: Vec<usize> = {
                    let shared = self.shared.borrow();
                    shared.stock().map_or_else(Vec::new, |stock| {
                        pantry::plan(&self.pending, &stock.inventory)
                            .steps
                            .iter()
                            .filter(|step| step.acts())
                            .map(|step| step.change)
                            .collect()
                    })
                };
                self.queue = std::mem::take(&mut self.pending)
                    .into_iter()
                    .enumerate()
                    .filter(|(at, _)| acting.contains(at))
                    .map(|(_, change)| change)
                    .collect();
                self.next(cx)
            }
            Reply::No(tag) if *tag == self.kind.ask() => {
                self.pending.clear();
                Act::None
            }
            Reply::Ran(tag, code) if *tag == self.kind.run() => {
                if *code == Some(0) {
                    return self.next(cx);
                }
                // What did not run stays planned, to look at and try again.
                let left = self.queue.len();
                self.queue.clear();
                self.shared.borrow_mut().start(cx.dir);
                if left == 0 {
                    Act::Redraw
                } else {
                    Act::Say(
                        format!("{left} more planned, not run because that one failed"),
                        Tone::Warn,
                    )
                }
            }
            Reply::Picked(MARKET, at) if self.kind == Kind::Plugins => self.offer(*at),
            Reply::Picked(OFFER, at) if self.kind == Kind::Plugins => {
                let name = self.offers.get(*at).cloned().unwrap_or_default();
                self.plan_install(&name)
            }
            Reply::Text(NAME, name) if self.kind == Kind::Plugins => self.plan_install(name),
            Reply::Text(SOURCE, source) if self.kind == Kind::Plugins => {
                let source = source.trim();
                if source.is_empty() {
                    return Act::None;
                }
                // The address ends up on a command line, so one with a
                // secret in it is not even kept in the plan.
                if pantry::mask::url(source) != source {
                    return Act::Say(SECRET_IN_ADDRESS.to_owned(), Tone::Warn);
                }
                self.toggle(Change::AddMarketplace {
                    source: source.to_owned(),
                    scope: Scope::User,
                })
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, cx: &Cx<'_>) -> Act {
        self.shared.borrow_mut().refresh(cx.dir);
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if !self.area.contains((x, y).into()) {
            return Act::None;
        }
        let before = self.rows.at;
        if !self.rows.click(usize::from(y.saturating_sub(self.area.y))) {
            return Act::None;
        }
        if self.rows.at == before { self.open() } else { Act::Redraw }
    }

    fn busy(&self) -> bool {
        !self.queue.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::tabs::{self, claude::stock::testing::Kitchen},
    };

    fn press(page: &mut List, code: KeyCode, cx: &Cx<'_>) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    fn drawn(page: &mut List, width: u16, height: u16, cx: &Cx<'_>) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Puts the cursor on the row called `name`.
    fn go_to(page: &mut List, name: &str, cx: &Cx<'_>) {
        page.sync();
        let at = page.entries.iter().position(|entry| entry.name == name);
        let at = at.unwrap_or_else(|| {
            panic!(
                "no row {name} among {:?}",
                page.entries.iter().map(|e| &e.name).collect::<Vec<_>>()
            )
        });
        press(page, KeyCode::Home, cx);
        for _ in 0..at {
            press(page, KeyCode::Down, cx);
        }
    }

    #[test]
    fn plugins_are_listed_with_scope_version_and_what_they_bring() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = List::new(Kind::Plugins, kitchen.shared());
        let text = drawn(&mut page, 120, 24, &cx);
        assert!(text.contains("PLUGINS") && text.contains("2 · all scopes"), "{text}");
        let soup = text.lines().find(|line| line.contains("soup@mk")).unwrap();
        assert!(soup.contains('●') && soup.contains("user") && soup.contains("1.2.0"), "{soup}");
        assert!(soup.contains("1 skill, 1 hook") && soup.trim_end().ends_with("on"), "{soup}");
        let bread = text.lines().find(|line| line.contains("bread@mk")).unwrap();
        assert!(bread.contains('○') && bread.trim_end().ends_with("off"), "{bread}");

        go_to(&mut page, "soup@mk", &cx);
        let Act::Push(about) = press(&mut page, KeyCode::Enter, &cx) else { panic!("enter opens") };
        assert_eq!(about.title(), "soup@mk");
        let entry = page.entries.iter().find(|entry| entry.name == "soup@mk").unwrap();
        let more = entry.more.join("\n");
        assert!(
            more.contains("A pot of soup") && more.contains("On: the user settings say so."),
            "{more}"
        );
        assert!(more.contains("~/cfg/plugins/cache/mk/soup/1.2.0"), "{more}");
        assert!(more.contains("Turning it on lets it run code: 1 hook."), "{more}");
    }

    #[test]
    fn plugin_changes_collect_in_a_plan_and_one_command_each_runs_on_a_yes() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        cx.dir = &kitchen.repo;
        let mut page = List::new(Kind::Plugins, kitchen.shared());
        // Nothing planned: a has nothing to ask.
        assert!(matches!(press(&mut page, KeyCode::Char('a'), &cx), Act::Say(_, Tone::Plain)));

        go_to(&mut page, "soup@mk", &cx);
        assert!(matches!(press(&mut page, KeyCode::Char(' '), &cx), Act::Redraw));
        go_to(&mut page, "bread@mk", &cx);
        assert!(matches!(press(&mut page, KeyCode::Char(' '), &cx), Act::Redraw));
        assert_eq!(
            page.planned,
            [
                Change::Plugin { id: "soup@mk".into(), on: false, scope: Scope::User },
                Change::Plugin { id: "bread@mk".into(), on: true, scope: Scope::User },
            ]
        );
        let text = drawn(&mut page, 120, 30, &cx);
        assert!(text.contains("Turn off soup@mk"), "{text}");
        // The rows still say how things are, and that a change is waiting.
        assert!(text.contains("planned · on") && text.contains("planned · off"), "{text}");
        assert_eq!(text.matches('◉').count(), 4, "two rows and two steps: {text}");
        assert!(text.contains("edit  ~/cfg/settings.json"), "{text}");
        assert!(page.hints(&cx).iter().any(|hint| hint.keys == "a"));

        // The same key again takes a change back; another key for the same
        // plugin takes its place.
        press(&mut page, KeyCode::Char(' '), &cx);
        assert_eq!(page.planned.len(), 1);
        press(&mut page, KeyCode::Char(' '), &cx);
        go_to(&mut page, "soup@mk", &cx);
        press(&mut page, KeyCode::Char('x'), &cx);
        assert_eq!(
            page.planned,
            [
                Change::Plugin { id: "bread@mk".into(), on: true, scope: Scope::User },
                Change::Uninstall { id: "soup@mk".into(), scope: None, keep_data: false },
            ]
        );
        // Uninstalling needs `claude`, and this kitchen has none: the plan
        // says so and is not asked about.
        let Act::Ask(no) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!() };
        assert_eq!(no.tag, stock::NOTHING);
        assert_eq!(page.pending, Vec::<Change>::new());
        press(&mut page, KeyCode::Char('x'), &cx);
        press(&mut page, KeyCode::Char(' '), &cx);

        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!("a asks") };
        assert_eq!((ask.tag, ask.risk), (Kind::Plugins.ask(), Risk::Changes));
        let lines = ask.lines.join("\n");
        assert!(lines.contains("bread@mk") && lines.contains("soup@mk"), "{lines}");
        assert!(lines.contains("/enabledPlugins/bread@mk: false -> true"), "{lines}");
        let before = std::fs::read_to_string(kitchen.config.join("settings.json")).unwrap();

        let Act::Run(first) = page.reply(&Reply::Yes(Kind::Plugins.ask()), &cx) else { panic!() };
        assert_eq!(first.args, ["pantry", "enable", "bread@mk", "--scope", "user", "--apply"]);
        assert_eq!(first.tag, Kind::Plugins.run());
        assert!(page.busy());
        let Act::Run(second) = page.reply(&Reply::Ran(Kind::Plugins.run(), Some(0)), &cx) else {
            panic!("the next change runs when the first has ended well")
        };
        assert_eq!(second.args, ["pantry", "disable", "soup@mk", "--scope", "user", "--apply"]);
        let Act::Say(next, Tone::Good) = page.reply(&Reply::Ran(Kind::Plugins.run(), Some(0)), &cx)
        else {
            panic!("the end says what is next")
        };
        assert!(next.contains("/reload-plugins"), "{next}");
        assert!(page.planned.is_empty() && !page.busy());
        // The page itself wrote nothing.
        assert_eq!(std::fs::read_to_string(kitchen.config.join("settings.json")).unwrap(), before);
    }

    #[test]
    fn a_command_that_fails_stops_the_rest_and_keeps_it_planned() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = List::new(Kind::Plugins, kitchen.shared());
        go_to(&mut page, "soup@mk", &cx);
        press(&mut page, KeyCode::Char(' '), &cx);
        go_to(&mut page, "bread@mk", &cx);
        press(&mut page, KeyCode::Char(' '), &cx);
        assert!(matches!(press(&mut page, KeyCode::Char('a'), &cx), Act::Ask(_)));
        assert!(matches!(page.reply(&Reply::No(Kind::Plugins.ask()), &cx), Act::None));
        assert!(page.pending.is_empty() && page.planned.len() == 2, "a no keeps the plan");
        press(&mut page, KeyCode::Char('a'), &cx);
        assert!(matches!(page.reply(&Reply::Yes(Kind::Plugins.ask()), &cx), Act::Run(_)));
        let Act::Say(said, Tone::Warn) = page.reply(&Reply::Ran(Kind::Plugins.run(), Some(1)), &cx)
        else {
            panic!("a failure is said")
        };
        assert!(said.starts_with("1 more planned"), "{said}");
        assert!(!page.busy());
        assert_eq!(page.planned.len(), 1, "what did not run is still planned");
        // Another list's command is none of this one's business.
        assert!(matches!(page.reply(&Reply::Ran(Kind::Mcp.run(), Some(0)), &cx), Act::None));
        press(&mut page, KeyCode::Char('c'), &cx);
        assert_eq!(page.planned, Vec::<Change>::new());
    }

    #[test]
    fn i_installs_from_a_marketplace_by_a_pick_of_what_it_offers() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = List::new(Kind::Plugins, kitchen.shared());
        let Act::Pick(markets) = press(&mut page, KeyCode::Char('i'), &cx) else {
            panic!("i picks")
        };
        assert_eq!(
            (markets.tag, markets.choices.as_slice()),
            (MARKET, &["mk".to_owned(), ANOTHER.to_owned()][..])
        );
        let Act::Pick(offers) = page.reply(&Reply::Picked(MARKET, 0), &cx) else { panic!() };
        assert_eq!(
            (offers.tag, offers.choices.as_slice()),
            (OFFER, &["salt".to_owned()][..]),
            "what is installed is not offered again"
        );
        assert!(matches!(page.reply(&Reply::Picked(OFFER, 0), &cx), Act::Redraw));
        assert_eq!(page.planned, [Change::Install { id: "salt@mk".into(), scope: Scope::User }]);
        // The same pick again plans it once.
        page.reply(&Reply::Picked(OFFER, 0), &cx);
        assert_eq!(page.planned.len(), 1);

        // A marketplace that is not known yet is added by its address.
        let Act::Prompt(prompt) = page.reply(&Reply::Picked(MARKET, 1), &cx) else { panic!() };
        assert_eq!((prompt.tag, prompt.secret), (SOURCE, false));
        assert!(matches!(page.reply(&Reply::Text(SOURCE, "  ".into()), &cx), Act::None));
        page.reply(&Reply::Text(SOURCE, " cook/more ".into()), &cx);
        assert_eq!(
            page.planned.last(),
            Some(&Change::AddMarketplace { source: "cook/more".into(), scope: Scope::User })
        );
        // An address with a secret in it is refused before it is kept anywhere.
        let planned = page.planned.len();
        for secret in
            ["https://cook:hunter2@example.com/more.git", "https://example.com/m?key=hunter2"]
        {
            let Act::Say(why, Tone::Warn) = page.reply(&Reply::Text(SOURCE, secret.into()), &cx)
            else {
                panic!("{secret} was taken")
            };
            assert!(why.contains("command line") && !why.contains("hunter2"), "{why}");
        }
        assert_eq!(page.planned.len(), planned);
        assert!(!drawn(&mut page, 120, 30, &cx).contains("hunter2"));
        // The other lists leave these answers alone.
        let mut hooks = List::new(Kind::Hooks, kitchen.shared());
        assert!(matches!(hooks.reply(&Reply::Picked(MARKET, 0), &cx), Act::None));
    }

    #[test]
    fn skills_commands_and_agents_say_where_they_come_from_and_open_as_text() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = List::new(Kind::Skills, kitchen.shared());
        let text = drawn(&mut page, 120, 24, &cx);
        let whisk = text.lines().find(|line| line.contains("whisk")).unwrap();
        assert!(
            whisk.contains("skill · Beat the eggs") && whisk.trim_end().ends_with("user"),
            "{whisk}"
        );
        let ladle = text.lines().find(|line| line.contains("ladle")).unwrap();
        assert!(ladle.trim_end().ends_with("plugin soup@mk"), "{ladle}");
        assert!(text.contains("/taste"), "{text}");

        go_to(&mut page, "whisk", &cx);
        let Act::Push(text) = press(&mut page, KeyCode::Enter, &cx) else { panic!("enter reads") };
        assert_eq!(text.title(), "whisk");
        // It is read-only: no key plans or asks anything.
        for code in [' ', 'x', 'u', 'i', 'a', 'o', 'c'] {
            assert!(matches!(press(&mut page, KeyCode::Char(code), &cx), Act::Pass), "{code}");
        }
        // A file that has gone is said, not a crash.
        std::fs::remove_file(kitchen.config.join("skills/whisk/SKILL.md")).unwrap();
        assert!(matches!(press(&mut page, KeyCode::Enter, &cx), Act::Say(_, Tone::Bad)));
    }

    #[test]
    fn hooks_are_switched_all_at_once_or_removed_one_by_one_after_a_question() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        cx.dir = &kitchen.repo;
        let mut page = List::new(Kind::Hooks, kitchen.shared());
        let text = drawn(&mut page, 120, 24, &cx);
        assert!(text.contains("echo done") && text.contains("soup stir"), "{text}");
        let careful = text.lines().find(|line| line.contains("echo careful")).unwrap();
        assert!(
            careful.contains("PreToolUse · Bash") && careful.trim_end().ends_with("project"),
            "{careful}"
        );

        let Act::Ask(ask) = press(&mut page, KeyCode::Char('o'), &cx) else { panic!("o asks") };
        assert_eq!((ask.tag, ask.title.as_str()), (Kind::Hooks.ask(), "Switch all hooks off?"));
        assert!(
            ask.lines.join("\n").contains("/disableAllHooks: nothing -> true"),
            "{:?}",
            ask.lines
        );
        let Act::Run(run) = page.reply(&Reply::Yes(Kind::Hooks.ask()), &cx) else { panic!() };
        assert_eq!(run.args, ["pantry", "hooks", "off", "--scope", "user", "--apply"]);
        assert!(matches!(page.reply(&Reply::Ran(Kind::Hooks.run(), Some(0)), &cx), Act::Redraw));

        let mut page = List::new(Kind::Hooks, kitchen.shared());
        page.sync();
        let at = page.entries.iter().position(|entry| entry.detail == "echo done").unwrap();
        for _ in 0..at {
            press(&mut page, KeyCode::Down, &cx);
        }
        let Subject::Hook { id } = page.subject().unwrap().clone() else { panic!() };
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('x'), &cx) else { panic!("x asks") };
        assert_eq!(ask.title, "Remove this hook?");
        assert_eq!(ask.word.is_some(), ask.risk == Risk::Destroys);
        let Act::Run(run) = page.reply(&Reply::Yes(Kind::Hooks.ask()), &cx) else { panic!() };
        assert_eq!(run.args.get(..4).unwrap(), ["pantry", "hook", "remove", id.as_str()]);
        assert_eq!(run.args.last().map(String::as_str), Some("--apply"));
        // A plugin's hook is not this file's to take out: the pantry says why.
        let at = page.entries.iter().position(|entry| entry.detail == "soup stir").unwrap();
        press(&mut page, KeyCode::Home, &cx);
        for _ in 0..at {
            press(&mut page, KeyCode::Down, &cx);
        }
        let Act::Ask(no) = press(&mut page, KeyCode::Char('x'), &cx) else { panic!() };
        assert_eq!(no.tag, stock::NOTHING);
    }

    #[test]
    fn hooks_that_are_off_are_switched_on_again_where_they_were_switched_off() {
        let kitchen = Kitchen::stocked();
        stock::testing::write(
            &kitchen.repo.join(".claude/settings.local.json"),
            &serde_json::json!({"disableAllHooks": true}),
        );
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = List::new(Kind::Hooks, kitchen.shared());
        let text = drawn(&mut page, 120, 24, &cx);
        assert!(text.contains("all hooks are switched off"), "{text}");
        assert!(page.hints(&cx).iter().any(|hint| hint.does == "all on again"));
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('o'), &cx) else { panic!() };
        assert_eq!(ask.title, "Switch all hooks on again?");
        let Act::Run(run) = page.reply(&Reply::Yes(Kind::Hooks.ask()), &cx) else { panic!() };
        assert_eq!(run.args.get(..5).unwrap(), ["pantry", "hooks", "on", "--scope", "local"]);
    }

    #[test]
    fn mcp_servers_never_show_a_secret_and_are_switched_for_this_project() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        cx.dir = &kitchen.repo;
        let mut page = List::new(Kind::Mcp, kitchen.shared());
        let text = drawn(&mut page, 132, 30, &cx);
        let oven = text.lines().find(|line| line.contains("oven")).unwrap();
        assert!(oven.contains("stdio · oven serve") && oven.contains("project"), "{oven}");
        assert!(!text.contains("s3cret"), "{text}");
        let entry = page.entries.iter().find(|entry| entry.name == "oven").unwrap();
        let all = format!("{entry:?}");
        assert!(!all.contains("s3cret"), "a secret is in no row and in no detail: {all}");
        assert!(
            entry.more.iter().any(|line| line.starts_with("OVEN_KEY=") && line.contains('•')),
            "{:?}",
            entry.more
        );
        let Act::Push(_) = press(&mut page, KeyCode::Enter, &cx) else { panic!("enter opens") };

        let on = matches!(page.subject(), Some(Subject::Server { on: true, .. }));
        let Act::Ask(ask) = press(&mut page, KeyCode::Char(' '), &cx) else { panic!("space asks") };
        assert_eq!(ask.tag, Kind::Mcp.ask());
        assert!(!ask.lines.join("\n").contains("s3cret"), "{:?}", ask.lines);
        let Act::Run(run) = page.reply(&Reply::Yes(Kind::Mcp.ask()), &cx) else { panic!() };
        let word = if on { "disable" } else { "enable" };
        assert_eq!(run.args.get(..4).unwrap(), ["pantry", "mcp", word, "oven"]);
        assert!(!run.args.iter().any(|arg| arg.contains("s3cret")));

        let Act::Ask(ask) = press(&mut page, KeyCode::Char('x'), &cx) else { panic!("x asks") };
        assert_eq!(ask.title, "Remove this server?");
        assert_eq!(ask.word.is_some(), ask.risk == Risk::Destroys);
        let Act::Run(run) = page.reply(&Reply::Yes(Kind::Mcp.ask()), &cx) else { panic!() };
        assert_eq!(
            run.args.get(..6).unwrap(),
            ["pantry", "mcp", "remove", "oven", "--scope", "project"]
        );
    }

    #[test]
    fn the_scope_filter_narrows_every_list_and_says_so() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let shared = kitchen.shared();
        let mut hooks = List::new(Kind::Hooks, Rc::clone(&shared));
        let mut servers = List::new(Kind::Mcp, Rc::clone(&shared));
        hooks.sync();
        assert_eq!(hooks.entries.len(), 3);
        // f in one list is the filter of all of them.
        assert!(matches!(press(&mut hooks, KeyCode::Char('f'), &cx), Act::Redraw));
        let text = drawn(&mut hooks, 100, 20, &cx);
        assert!(text.contains("1 · this project") && text.contains("echo careful"), "{text}");
        assert!(!text.contains("echo done"), "{text}");
        assert!(drawn(&mut servers, 100, 20, &cx).contains("1 · this project"));
        press(&mut servers, KeyCode::Char('f'), &cx);
        let text = drawn(&mut hooks, 100, 20, &cx);
        assert!(text.contains("1 · user") && text.contains("echo done"), "{text}");
        let text = drawn(&mut servers, 100, 20, &cx);
        assert!(text.contains("No MCP servers here"), "{text}");
        assert!(
            matches!(press(&mut hooks, KeyCode::Char('F'), &cx), Act::Prompt(prompt) if prompt.tag == stock::UNDER)
        );
    }

    #[test]
    fn every_list_draws_at_any_size_and_leaves_the_screen_s_keys_alone() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let shared = kitchen.shared();
        for kind in [Kind::Plugins, Kind::Skills, Kind::Hooks, Kind::Mcp] {
            let mut page = List::new(kind, Rc::clone(&shared));
            for (width, height) in [(34, 4), (50, 10), (70, 14), (132, 40), (220, 66)] {
                drawn(&mut page, width, height, &cx);
            }
            if kind == Kind::Plugins {
                press(&mut page, KeyCode::Char(' '), &cx);
                for (width, height) in [(34, 4), (50, 10), (70, 14), (132, 40)] {
                    drawn(&mut page, width, height, &cx);
                }
            }
            for code in [
                KeyCode::Char('1'),
                KeyCode::Tab,
                KeyCode::BackTab,
                KeyCode::Char('?'),
                KeyCode::Char(':'),
                KeyCode::Char('q'),
                KeyCode::Char('t'),
                KeyCode::Char('['),
                KeyCode::Char(']'),
                KeyCode::Esc,
                KeyCode::Left,
                KeyCode::Right,
                KeyCode::Char('h'),
                KeyCode::Char('l'),
            ] {
                assert!(matches!(press(&mut page, code, &cx), Act::Pass), "{kind:?} {code:?}");
            }
            assert!(!page.typing());
        }
        // Before the look has arrived, and when it failed.
        let waiting = stock::Shared::new(|_, _| Err("no".to_owned()));
        let mut page = List::new(Kind::Plugins, waiting);
        assert!(drawn(&mut page, 80, 12, &cx).contains("Looking at how Claude Code is set up"));
        assert!(matches!(press(&mut page, KeyCode::Char(' '), &cx), Act::Pass));
        assert!(matches!(press(&mut page, KeyCode::Char('i'), &cx), Act::None));
    }

    use std::rc::Rc;
}
