//! The pantry as text for a terminal: its lists, the doctor's findings and
//! a plan. Plain text, no colour. Every string printed here is safe
//! already: the inventory keeps nothing with a control character or a
//! secret in it, and a path goes through `shown`.

use std::{
    io::{self, Write},
    path::Path,
};

use crate::{
    change::Change,
    gather::settings::shown,
    mask,
    model::{
        Brings, Hook, Inventory, Item, Marketplace, McpServer, Origin, Plugin, Problem, Settings,
        Source,
    },
    plan::{How, Plan, Risk},
    read::clip,
    roots::Roots,
};

/// The longest description a list shows.
const MAX_DESCRIPTION: usize = 64;

/// The widest a column is made for its longest cell. A longer cell runs
/// over, and only its own line is out of step.
const MAX_COLUMN: usize = 36;

/// One part of the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// Plugins and marketplaces.
    Plugins,
    /// Skills, commands and agents.
    Items,
    /// Hooks.
    Hooks,
    /// MCP servers.
    Mcp,
    /// Settings files, the status line and memory files.
    Settings,
}

impl Part {
    /// Every part, in the order a full list shows them.
    pub(crate) const ALL: [Self; 5] =
        [Self::Plugins, Self::Items, Self::Hooks, Self::Mcp, Self::Settings];

    /// The keys of the inventory's JSON that are this part.
    pub(crate) const fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Plugins => &["plugins", "marketplaces"],
            Self::Items => &["skills", "commands", "agents"],
            Self::Hooks => &["hooks", "hooks_off"],
            Self::Mcp => &["mcp"],
            Self::Settings => &["settings", "status_lines", "memory"],
        }
    }
}

/// One line of a table, and the lines that hang under it.
struct Row {
    cells: Vec<String>,
    more: Vec<String>,
}

impl Row {
    fn of<const N: usize>(cells: [String; N]) -> Self {
        Self { cells: cells.into(), more: Vec::new() }
    }

    fn more(mut self, lines: impl IntoIterator<Item = String>) -> Self {
        self.more.extend(lines);
        self
    }
}

/// A page of titled tables with a blank line between them.
struct Page<'a, W: Write> {
    out: &'a mut W,
    started: bool,
}

impl<W: Write> Page<'_, W> {
    fn title(&mut self, title: &str) -> io::Result<()> {
        if self.started {
            writeln!(self.out)?;
        }
        self.started = true;
        writeln!(self.out, "{title}")
    }

    fn line(&mut self, line: &str) -> io::Result<()> {
        writeln!(self.out, "  {line}")
    }

    /// A titled table, or the title with `none` when it has no rows.
    fn table(&mut self, title: &str, none: &str, rows: &[Row]) -> io::Result<()> {
        self.folded(title, none, rows, 0, "")
    }

    /// A titled table with `hidden` more rows left out, and a line that
    /// says so and where to `see` them. Each column but the last is as
    /// wide as its widest cell, up to a limit that a longer cell runs
    /// over, and what hangs under a row starts below its second cell.
    fn folded(
        &mut self,
        title: &str,
        none: &str,
        rows: &[Row],
        hidden: usize,
        see: &str,
    ) -> io::Result<()> {
        let total = rows.len().saturating_add(hidden);
        if total == 0 {
            return self.title(&format!("{title}: {none}"));
        }
        self.title(&format!("{title} ({total})"))?;
        let columns = rows.iter().map(|row| row.cells.len()).max().unwrap_or(0);
        let widths: Vec<usize> = (0..columns)
            .map(|at| {
                let cells = rows.iter().filter_map(|row| row.cells.get(at));
                cells.map(|cell| cell.chars().count()).max().unwrap_or(0).min(MAX_COLUMN)
            })
            .collect();
        let hang = widths.first().map_or(2, |first| first.saturating_add(4));
        for row in rows {
            let cells = row.cells.iter().zip(&widths);
            let line: Vec<String> = cells.map(|(cell, width)| format!("{cell:<width$}")).collect();
            writeln!(self.out, "  {}", line.join("  ").trim_end())?;
            for more in &row.more {
                writeln!(self.out, "{:hang$}{more}", "")?;
            }
        }
        if hidden > 0 {
            let lead = if rows.is_empty() { "all" } else { "and" };
            writeln!(self.out, "  {lead} {hidden} that plugins bring: {see}")?;
        }
        Ok(())
    }
}

/// The rows of a table, and how many were left out because a plugin
/// brings them and the list is the short one.
fn kept<T>(
    all: &[T],
    fold: bool,
    source: impl Fn(&T) -> &Source,
    row: impl Fn(&T) -> Row,
) -> (Vec<Row>, usize) {
    let shown = |one: &&T| !(fold && source(one).plugin.is_some());
    let rows: Vec<Row> = all.iter().filter(shown).map(row).collect();
    let hidden = all.len().saturating_sub(rows.len());
    (rows, hidden)
}

const fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// A count with its noun: "1 hook", "2 hooks".
fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A path with the home directory written as `~`, safe to print.
#[must_use]
pub fn tilde(path: &Path, roots: &Roots) -> String {
    roots
        .home
        .as_deref()
        .and_then(|home| path.strip_prefix(home).ok())
        .map_or_else(|| shown(path), |rest| format!("~/{}", shown(rest)))
}

/// A sentence with the home directory in its paths written as `~`. Only
/// where a path starts: a longer path that has the home directory in its
/// middle is left as it is.
#[must_use]
pub fn tilded(text: &str, roots: &Roots) -> String {
    let Some(home) = roots.home.as_deref().map(shown).filter(|home| home.len() > 1) else {
        return text.to_owned();
    };
    let prefix = format!("{home}/");
    let mut out = String::with_capacity(text.len());
    for (nth, piece) in text.split(prefix.as_str()).enumerate() {
        if nth > 0 {
            // Only where a path starts, not in the middle of a longer one.
            let inside =
                out.chars().next_back().is_some_and(|c| c.is_alphanumeric() || "/._-~".contains(c));
            out.push_str(if inside { &prefix } else { "~/" });
        }
        out.push_str(piece);
    }
    out
}

/// Where something comes from, in a word or two: its scope, the plugin
/// that brings it, and the repository when it is not the main one.
fn whence(source: &Source, roots: &Roots) -> String {
    let scope = source.scope.word();
    match (&source.plugin, &source.project) {
        (Some(plugin), _) => format!("plugin {plugin}"),
        (None, Some(project)) if *project != roots.project => {
            let name =
                project.file_name().map_or_else(|| shown(project), |name| shown(name.as_ref()));
            format!("{scope}@{name}")
        }
        _ => scope.to_owned(),
    }
}

/// [`whence`] for a thing with a name. A plugin's skill or server carries
/// the plugin in its name already (`soup:stir`, `plugin:soup:ladle`), so
/// the word "plugin" is enough beside it.
fn whence_of(name: &str, source: &Source, roots: &Roots) -> String {
    let in_name = source.plugin.as_deref().is_some_and(|id| {
        let plugin = id.split('@').next().unwrap_or(id);
        let rest = name.strip_prefix("plugin:").unwrap_or(name);
        rest.strip_prefix(plugin).is_some_and(|after| after.starts_with(':'))
    });
    if in_name { "plugin".to_owned() } else { whence(source, roots) }
}

/// What a plugin brings, in words, or a dash when nothing was found.
fn brings(brings: &Brings) -> String {
    let parts: Vec<String> = [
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
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| count(*n, one, many))
    .collect();
    if parts.is_empty() { "-".to_owned() } else { parts.join(", ") }
}

fn plugin_row(plugin: &Plugin, roots: &Roots) -> Row {
    let mut scopes: Vec<&str> =
        plugin.installs.iter().map(|install| install.scope.word()).collect();
    scopes.dedup();
    let from = match plugin.origin {
        Origin::Marketplace if scopes.is_empty() => "not installed".to_owned(),
        Origin::Marketplace => scopes.join(","),
        Origin::Builtin => "built-in".to_owned(),
        Origin::Synced => "synced".to_owned(),
        Origin::Other => "other".to_owned(),
    };
    let says: Vec<String> = plugin
        .switches
        .iter()
        .map(|switch| format!("{}:{}", whence(&switch.source, roots), on_off(switch.on)))
        .collect();
    let says = if says.is_empty() { "-".to_owned() } else { says.join(" ") };
    let ghost = (plugin.enabled && plugin.origin == Origin::Marketplace && !plugin.installed())
        .then(|| "switched on, but not installed: Claude Code passes it by".to_owned());
    let gone = plugin
        .installs
        .iter()
        .filter(|install| install.missing)
        .filter_map(|install| install.path.as_deref())
        .map(|path| format!("its files are missing: {}", tilde(path, roots)));
    let decides = plugin
        .decided_by
        .filter(|_| plugin.switches.len() > 1)
        .map(|scope| format!("the {scope} settings decide"));
    Row::of([
        on_off(plugin.enabled).to_owned(),
        plugin.id.clone(),
        plugin.version.clone().unwrap_or_else(|| "-".to_owned()),
        from,
        says,
        brings(&plugin.brings),
    ])
    .more(ghost)
    .more(gone)
    .more(decides)
}

fn market_row(market: &Marketplace, roots: &Roots) -> Row {
    let named: Vec<String> = market.declared.iter().map(|source| whence(source, roots)).collect();
    let state = match (market.known, named.is_empty()) {
        (true, true) => "fetched".to_owned(),
        (true, false) => format!("fetched, named in {}", named.join(", ")),
        (false, _) => format!("named in {}, not fetched yet", named.join(", ")),
    };
    Row::of([
        market.name.clone(),
        market.kind.clone(),
        market.location.clone(),
        count(market.plugins.len(), "plugin installed", "plugins installed"),
        state,
    ])
}

fn item_row(item: &Item, roots: &Roots) -> Row {
    let about = item.description.as_deref().map_or_else(String::new, |d| clip(d, MAX_DESCRIPTION));
    let link = item.link.as_deref().map(|to| format!("a link to {}", tilde(to, roots)));
    let hidden =
        item.shadowed_by.map(|scope| format!("hidden by the {scope} one of the same name"));
    let setting = item.setting.as_deref().map(|setting| format!("skillOverrides says {setting}"));
    let asleep = (!item.active && item.source.plugin.is_some())
        .then(|| "not in use: its plugin is off".to_owned());
    Row::of([item.name.clone(), whence_of(&item.name, &item.source, roots), about])
        .more(link)
        .more(hidden)
        .more(setting)
        .more(asleep)
}

fn hook_row(hook: &Hook, roots: &Roots) -> Row {
    let event = hook.matcher.as_deref().map_or_else(
        || hook.event.clone(),
        |matcher| format!("{} [{}]", hook.event, clip(matcher, 40)),
    );
    let state = hook.off_because.as_deref().map_or_else(
        || if hook.active { "runs".to_owned() } else { "asleep".to_owned() },
        |why| format!("asleep: {}", tilded(why, roots)),
    );
    let runs = if hook.kind == "command" {
        hook.runs.clone()
    } else {
        format!("{}: {}", hook.kind, hook.runs)
    };
    Row::of([hook.id.clone(), event, whence(&hook.source, roots), state]).more([runs])
}

fn server_row(server: &McpServer, roots: &Roots) -> Row {
    let named = |what: &str, list: &[crate::model::Masked]| {
        (!list.is_empty()).then(|| {
            let pairs: Vec<String> =
                list.iter().map(|pair| format!("{}={}", pair.name, pair.value)).collect();
            format!("{what}: {}", pairs.join(", "))
        })
    };
    let hidden =
        server.shadowed_by.map(|scope| format!("hidden by the {scope} one of the same name"));
    let off_in = (!server.off_in.is_empty()).then(|| {
        let repos: Vec<String> = server.off_in.iter().map(|repo| tilde(repo, roots)).collect();
        format!("switched off in {}", repos.join(", "))
    });
    Row::of([
        server.state.word().to_owned(),
        server.name.clone(),
        server.kind.word().to_owned(),
        whence_of(&server.name, &server.source, roots),
        server.target.clone(),
    ])
    .more(server.why.as_deref().map(|why| tilded(why, roots)))
    .more(named("env", &server.env))
    .more(named("headers", &server.headers))
    .more(hidden)
    .more(off_in)
}

fn settings_row(settings: &Settings, roots: &Roots) -> Row {
    // The path comes last: it is the long one.
    let file = tilde(&settings.source.file, roots);
    if !settings.exists {
        return Row::of([whence(&settings.source, roots), "not there".to_owned(), file]);
    }
    let rules = format!("allow {}, ask {}, deny {}", settings.allow, settings.ask, settings.deny);
    let switches: Vec<String> = settings
        .switches
        .iter()
        .map(|switch| format!("{}={}", switch.name, switch.value))
        .collect();
    let env = (!settings.env.is_empty()).then(|| format!("env: {}", settings.env.join(", ")));
    Row::of([whence(&settings.source, roots), rules, file])
        .more((!switches.is_empty()).then(|| switches.join(", ")))
        .more(env)
}

/// A size a person can read.
fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let tenths = bytes.saturating_mul(10) / 1024;
    format!("{}.{} kB", tenths / 10, tenths % 10)
}

/// A problem in a sentence, and under it what to do. The fix keeps its
/// paths whole: it may hold a command to copy.
fn problem_row(problem: &Problem, roots: &Roots) -> Row {
    Row::of([problem.level.word().to_owned(), tilded(&problem.what, roots)])
        .more(problem.fix.as_ref().map(|fix| format!("fix: {fix}")))
}

/// Where the pantry looked.
fn head<W: Write>(page: &mut Page<'_, W>, roots: &Roots) -> io::Result<()> {
    page.title("What Claude Code is set up with")?;
    page.line(&format!("config   {}", tilde(&roots.config, roots)))?;
    page.line(&format!("project  {}", tilde(&roots.project, roots)))?;
    if !roots.repos.is_empty() {
        let repos: Vec<String> = roots.repos.iter().map(|repo| tilde(repo, roots)).collect();
        page.line(&format!("also     {}", repos.join(", ")))?;
    }
    page.line(&format!("managed  {}", tilde(&roots.managed, roots)))?;
    let claude = roots.claude.as_deref().map_or_else(
        || "not on PATH (a change that needs it is refused)".to_owned(),
        |program| tilde(program, roots),
    );
    page.line(&format!("claude   {claude}"))
}

fn part<W: Write>(
    page: &mut Page<'_, W>,
    part: Part,
    found: &Inventory,
    fold: bool,
) -> io::Result<()> {
    let roots = &found.roots;
    match part {
        Part::Plugins => {
            let plugins: Vec<Row> = found.plugins.iter().map(|p| plugin_row(p, roots)).collect();
            page.table("Plugins", "none", &plugins)?;
            let markets: Vec<Row> =
                found.marketplaces.iter().map(|m| market_row(m, roots)).collect();
            page.table("Marketplaces", "none", &markets)
        }
        Part::Items => {
            let see = "stockpot pantry skills";
            for (title, items) in [
                ("Skills", &found.skills),
                ("Commands", &found.commands),
                ("Agents", &found.agents),
            ] {
                let (rows, hidden) =
                    kept(items, fold, |item| &item.source, |item| item_row(item, roots));
                page.folded(title, "none", &rows, hidden, see)?;
            }
            Ok(())
        }
        Part::Hooks => {
            let (rows, hidden) =
                kept(&found.hooks, fold, |hook| &hook.source, |hook| hook_row(hook, roots));
            page.folded("Hooks", "none", &rows, hidden, "stockpot pantry hooks")?;
            if found.hooks_off {
                page.line("All hooks are switched off here (disableAllHooks), and the status line with them.")?;
            }
            Ok(())
        }
        Part::Mcp => {
            let (rows, hidden) =
                kept(&found.mcp, fold, |server| &server.source, |server| server_row(server, roots));
            page.folded("MCP servers", "none", &rows, hidden, "stockpot pantry mcp")
        }
        Part::Settings => {
            let lines: Vec<Row> = found
                .status_lines
                .iter()
                .map(|line| {
                    let state = if line.active { "drawn" } else { "not drawn" };
                    Row::of([whence(&line.source, roots), state.to_owned(), line.command.clone()])
                        .more(line.off_because.clone())
                })
                .collect();
            page.table("Status line", "none", &lines)?;
            let files: Vec<Row> =
                found.settings.iter().map(|settings| settings_row(settings, roots)).collect();
            page.table("Settings files", "none", &files)?;
            let memory: Vec<Row> = found
                .memory
                .iter()
                .map(|file| {
                    Row::of([
                        whence(&file.source, roots),
                        size(file.bytes),
                        tilde(&file.source.file, roots),
                    ])
                })
                .collect();
            page.table("Memory files", "none", &memory)
        }
    }
}

/// The parts asked for, as text, and what could not be read. All the
/// parts together are the overview: it says where it looked first, and
/// with `fold` it counts what plugins bring instead of listing it, since
/// a plugin's line says that already.
///
/// # Errors
///
/// When the text cannot be written.
pub(crate) fn list(
    found: &Inventory,
    parts: &[Part],
    fold: bool,
    out: &mut impl Write,
) -> io::Result<()> {
    let mut page = Page { out, started: false };
    let whole = parts.len() == Part::ALL.len();
    if whole {
        head(&mut page, &found.roots)?;
    }
    for one in parts {
        part(&mut page, *one, found, fold)?;
    }
    if !found.problems.is_empty() {
        let rows: Vec<Row> =
            found.problems.iter().map(|problem| problem_row(problem, &found.roots)).collect();
        page.table("Could not be read", "nothing", &rows)?;
    }
    if whole {
        page.title(
            "Look closer: stockpot pantry plugins | skills | hooks | mcp | settings | doctor",
        )?;
    }
    Ok(())
}

/// What the doctor found, as text.
///
/// # Errors
///
/// When the text cannot be written.
pub(crate) fn findings(
    found: &Inventory,
    problems: &[Problem],
    out: &mut impl Write,
) -> io::Result<()> {
    let mut page = Page { out, started: false };
    if problems.is_empty() {
        return page.title(&format!(
            "Nothing looks wrong: {}, {}, {} and {} checked.",
            count(found.plugins.len(), "plugin", "plugins"),
            count(found.hooks.len(), "hook", "hooks"),
            count(found.mcp.len(), "MCP server", "MCP servers"),
            count(found.status_lines.len(), "status line", "status lines"),
        ));
    }
    let rows: Vec<Row> =
        problems.iter().map(|problem| problem_row(problem, &found.roots)).collect();
    page.table("To look at", "nothing", &rows)
}

/// The command that carries these changes out, safe to print. `None` when
/// they are not one command, or when a secret had to be masked in it: a
/// copy of that line would write the mask and not what was asked for.
pub(crate) fn run_it(changes: &[Change], roots: &Roots) -> Option<String> {
    let [one] = changes else { return None };
    let line = mask::command_line("stockpot", &one.words(roots));
    (!line.contains(mask::MASK)).then(|| format!("{line} --apply"))
}

/// A plan as text: every step with exactly how it is done, and a last
/// line that says how to run it, or why it cannot be run.
///
/// # Errors
///
/// When the text cannot be written.
pub(crate) fn plan(
    made: &Plan,
    changes: &[Change],
    roots: &Roots,
    applying: bool,
    out: &mut impl Write,
) -> io::Result<()> {
    let steps = count(made.steps.len(), "step", "steps");
    let risk = match made.risk() {
        Risk::Reads => "changes nothing",
        Risk::Changes => "changes things, with a way back",
        Risk::Destroys => "loses something for good",
    };
    writeln!(out, "The plan: {steps}. It {risk}.")?;
    for (at, step) in made.steps.iter().enumerate() {
        let mark = match step.how {
            How::Refused { .. } => "refused",
            How::Nothing { .. } => "as it is",
            How::Command { .. } | How::Edit { .. } => step.risk.word(),
        };
        writeln!(out, "\n{}. {}  [{mark}]", at.saturating_add(1), step.title)?;
        for line in step.how_lines() {
            writeln!(out, "     {line}")?;
        }
        if let Some(runs) = &step.runs_code {
            writeln!(out, "     runs  {runs}")?;
        }
        for note in &step.notes {
            writeln!(out, "     note  {note}")?;
        }
        if step.acts() {
            match &step.undo {
                Some(undo) => writeln!(out, "     undo  {undo}")?,
                None => writeln!(out, "     undo  There is no way back.")?,
            }
        }
    }
    writeln!(out)?;
    let refused = made.steps.iter().position(|step| matches!(step.how, How::Refused { .. }));
    if let Some(at) = refused {
        return writeln!(out, "It cannot be run: step {} is refused.", at.saturating_add(1));
    }
    if made.acts() == 0 {
        return writeln!(out, "Nothing to run: it is all as asked already.");
    }
    if applying {
        return writeln!(out, "Carrying it out:");
    }
    match run_it(changes, roots) {
        Some(command) => writeln!(out, "Nothing was changed. Run it: {command}"),
        None => writeln!(out, "Nothing was changed. Run it: the same command with --apply"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        doctor::doctor,
        gather::{inventory, tests::kitchen},
        model::Scope,
    };

    fn text(write: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> String {
        let mut out = Vec::new();
        write(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn the_full_list_names_every_kind_of_thing_and_where_it_is_from() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let said = text(|out| list(&found, &Part::ALL, false, out));
        for title in [
            "What Claude Code is set up with",
            "Plugins (",
            "Marketplaces",
            "Skills (",
            "Commands",
            "Agents",
            "Hooks (",
            "MCP servers (",
            "Status line (",
            "Settings files (",
            "Memory files",
            "Look closer: stockpot pantry plugins",
        ] {
            assert!(said.contains(title), "no {title} in:\n{said}");
        }
        // A plugin with its switches and what it brings; a ghost says so.
        let soup = said.lines().find(|line| line.contains("soup@mk")).unwrap();
        assert!(soup.trim_start().starts_with("on "), "{soup}");
        assert!(soup.contains("user:on") && soup.contains("1 hook, 1 MCP server"), "{soup}");
        assert!(said.contains("switched on, but not installed"), "{said}");
        // A hook has its name, its event, its scope, and what it runs below it.
        let stop = found.hooks.iter().find(|hook| hook.event == "Stop").unwrap();
        let at = said.lines().position(|line| line.contains(&stop.id)).unwrap();
        let lines: Vec<&str> = said.lines().collect();
        assert!(lines[at].contains("Stop") && lines[at].contains("user"), "{}", lines[at]);
        assert!(lines[at + 1].contains("Authorization: Bearer ••••"), "{}", lines[at + 1]);
        // A server says its state and why.
        assert!(
            said.lines().any(|l| l.trim_start().starts_with("off") && l.contains("linear")),
            "{said}"
        );
        // What comes from another repository says which.
        assert!(said.contains("project@other"), "{said}");
        // No secret, and nothing that could steer a terminal.
        assert!(!said.contains("s3cret") && !said.contains('\u{1b}'), "{said}");
    }

    #[test]
    fn one_part_is_only_that_part_and_starts_at_the_top() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let said = text(|out| list(&found, &[Part::Hooks], false, out));
        assert!(said.starts_with("Hooks ("), "{said}");
        assert!(!said.contains("Plugins") && !said.contains("Look closer"), "{said}");
        // One scope's share of it.
        let only = inventory(&roots).only(Scope::Plugin);
        let said = text(|out| list(&only, &[Part::Hooks, Part::Mcp], false, out));
        assert!(said.contains("plugin soup@mk") && !said.contains("Bearer"), "{said}");
        // Nothing of a kind is said in a line, not left out.
        let empty = inventory(&Roots::at("/nowhere/cfg", "/nowhere/repo"));
        let said = text(|out| list(&empty, &[Part::Mcp], false, out));
        assert_eq!(said, "MCP servers: none\n");
    }

    #[test]
    fn the_overview_counts_what_plugins_bring_instead_of_listing_it() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let short = text(|out| list(&found, &Part::ALL, true, out));
        let long = text(|out| list(&found, &Part::ALL, false, out));
        // The plugin's own line still says what it brings.
        assert!(short.contains("soup@mk") && short.contains("1 hook, 1 MCP server"), "{short}");
        // Its hook, its server and its skill are counted, with where to see them.
        assert!(long.contains("${CLAUDE_PLUGIN_ROOT}/check.sh") && long.contains("soup:stir"));
        assert!(!short.contains("${CLAUDE_PLUGIN_ROOT}/check.sh") && !short.contains("soup:stir"));
        assert!(short.contains("and 1 that plugins bring: stockpot pantry hooks"), "{short}");
        assert!(short.contains("and 1 that plugins bring: stockpot pantry mcp"), "{short}");
        assert!(short.contains("that plugins bring: stockpot pantry skills"), "{short}");
        // The totals are the same either way.
        let title =
            |text: &str| text.lines().find(|l| l.starts_with("Hooks (")).unwrap().to_owned();
        assert_eq!(title(&short), title(&long));
    }

    #[test]
    fn a_long_name_runs_over_without_pushing_every_line_out() {
        let rows = [
            Row::of(["short".to_owned(), "x".to_owned()]),
            Row::of(["n".repeat(60), "y".to_owned()]),
        ];
        let said = text(|out| Page { out, started: false }.table("T", "none", &rows));
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(lines[1].find('x'), Some(2 + MAX_COLUMN + 2), "{said}");
        assert!(lines[2].ends_with("  y"), "{said}");
    }

    #[test]
    fn a_path_inside_a_sentence_is_shortened_like_any_other() {
        let mut roots = Roots::at("/home/cook/.claude", "/home/cook/repo");
        roots.home = Some("/home/cook".into());
        assert_eq!(
            tilded("rejected in /home/cook/repo/.claude/settings.local.json", &roots),
            "rejected in ~/repo/.claude/settings.local.json"
        );
        assert_eq!(tilded("rejected in /srv/repo/x.json", &roots), "rejected in /srv/repo/x.json");
        // Home as the tail of another folder is not home.
        assert_eq!(
            tilded("runs `/srv/home/cook/x`, not `/home/cook/x`", &roots),
            "runs `/srv/home/cook/x`, not `~/x`"
        );
        roots.home = Some("/".into());
        assert_eq!(tilded("rejected in /srv/x.json", &roots), "rejected in /srv/x.json");
        roots.home = None;
        assert_eq!(tilded("rejected in /home/cook/x", &roots), "rejected in /home/cook/x");
    }

    #[test]
    fn the_doctor_says_what_is_wrong_and_how_to_mend_it_or_that_all_is_well() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let said = text(|out| findings(&found, &doctor(&found), out));
        assert!(said.starts_with("To look at ("), "{said}");
        assert!(said.contains("ghost@mk") && said.contains("fix: "), "{said}");
        let empty = inventory(&Roots::at("/nowhere/cfg", "/nowhere/repo"));
        let said = text(|out| findings(&empty, &doctor(&empty), out));
        assert!(said.starts_with("Nothing looks wrong: 0 plugins, 0 hooks"), "{said}");
    }

    #[test]
    fn a_plan_says_how_and_ends_with_how_to_run_it() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let changes = [Change::Plugin { id: "soup@mk".to_owned(), on: false, scope: Scope::User }];
        let made = crate::plan(&changes, &found);
        let said = text(|out| plan(&made, &changes, &roots, false, out));
        assert!(
            said.starts_with("The plan: 1 step. It changes things, with a way back.\n"),
            "{said}"
        );
        assert!(said.contains("1. Turn off soup@mk in your user settings  [changes]"), "{said}");
        assert!(said.contains("/enabledPlugins/soup@mk: true -> false"), "{said}");
        assert!(
            said.contains("undo  stockpot pantry enable soup@mk --scope user --apply"),
            "{said}"
        );
        assert!(
            said.ends_with("Nothing was changed. Run it: stockpot pantry disable soup@mk --scope user --apply\n"),
            "{said}"
        );
        // While it is carried out the last line hands over.
        let said = text(|out| plan(&made, &changes, &roots, true, out));
        assert!(said.ends_with("Carrying it out:\n"), "{said}");
    }

    #[test]
    fn a_plan_that_cannot_or_need_not_run_says_so_in_its_last_line() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let changes = [Change::Hooks { on: false, scope: Scope::Managed }];
        let said = text(|out| plan(&crate::plan(&changes, &found), &changes, &roots, false, out));
        assert!(said.contains("[refused]"), "{said}");
        assert!(said.contains("refused: Managed settings are read-only here."), "{said}");
        assert!(said.ends_with("It cannot be run: step 1 is refused.\n"), "{said}");
        let changes = [Change::Plugin { id: "soup@mk".to_owned(), on: true, scope: Scope::User }];
        let said = text(|out| plan(&crate::plan(&changes, &found), &changes, &roots, true, out));
        assert!(said.contains("[as it is]"), "{said}");
        assert!(said.ends_with("Nothing to run: it is all as asked already.\n"), "{said}");
    }

    #[test]
    fn a_secret_in_a_command_never_reaches_the_plan_or_its_last_line() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let command = "line --token s3cret-flag".to_owned();
        let changes = [Change::StatusLine { command: Some(command), scope: Scope::Local }];
        let made = crate::plan(&changes, &found);
        let said = text(|out| plan(&made, &changes, &roots, false, out));
        assert!(!said.contains("s3cret"), "{said}");
        assert!(said.contains("line --token ••••"), "{said}");
        assert!(said.contains("would hold it in plain text"), "{said}");
        // A masked line is not offered to copy: it would write the mask.
        assert_eq!(
            said.lines().last().unwrap(),
            "Nothing was changed. Run it: the same command with --apply"
        );
        assert_eq!(run_it(&changes, &roots), None);
    }

    #[test]
    fn sizes_and_counts_read_like_words() {
        assert_eq!(
            (size(0), size(1023), size(1536), size(10 * 1024)),
            ("0 B".into(), "1023 B".into(), "1.5 kB".into(), "10.0 kB".into())
        );
        assert_eq!(
            (count(1, "hook", "hooks"), count(0, "hook", "hooks")),
            ("1 hook".into(), "0 hooks".into())
        );
    }
}
