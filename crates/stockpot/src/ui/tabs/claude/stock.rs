//! What the Claude tab knows: one look at how Claude Code is set up, shared
//! by every part of the tab, the scope the parts are narrowed to, and the
//! question that is asked before a change is carried out.
//!
//! Nothing in here changes anything. A change is a [`pantry::Change`]; it is
//! shown as the steps of its plan, and on a yes it is run as the command
//! `stockpot pantry ... --apply`.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use pantry::{Change, Inventory, Level, Problem, Roots, Scope, Source};

use crate::{
    setup::{self, Options, Scene, Survey},
    ui::{
        kit::{
            task::Task,
            text::{cells, clip, fold, plain},
        },
        view::{Act, Ask, Cx, Prompt, Reply, Risk, Run, Tone},
    },
};

/// How long a look stays good enough.
const FRESH: Duration = Duration::from_secs(20);

/// How wide a line of a question may be before the sheet cuts it.
const ASK_WIDTH: usize = 54;

/// The tag of the prompt for a folder of repositories.
pub(super) const UNDER: &str = "claude.under";

/// The tag of a question that only says why something cannot be done.
pub(super) const NOTHING: &str = "claude.nothing";

/// One look at Claude Code's setup.
pub(super) struct Stock {
    /// Where it was read from, with what `claude` and `gh` said.
    pub scene: Scene,
    /// Everything Claude Code is set up with.
    pub inventory: Inventory,
    /// The setup checklist and its plan.
    pub survey: Survey,
    /// What the pantry's doctor finds.
    pub problems: Vec<Problem>,
}

impl Stock {
    /// What there is to know around `scene`. Only reads.
    pub(super) fn of(scene: Scene) -> Self {
        let inventory = pantry::inventory(&scene.roots);
        let survey = setup::survey(&scene, &inventory, &Options::default());
        let problems = pantry::doctor(&inventory);
        Self { scene, inventory, survey, problems }
    }

    /// The roots it was read from.
    pub(super) const fn roots(&self) -> &Roots {
        &self.scene.roots
    }

    /// A path with home written as `~`, safe to draw.
    pub(super) fn tilde(&self, path: &Path) -> String {
        pantry::tilde(path, self.roots())
    }

    /// A sentence with home written as `~` in its paths, safe to draw.
    pub(super) fn tilded(&self, text: &str) -> String {
        plain(&pantry::tilded(text, self.roots()))
    }

    /// Where something comes from, in a word or two: its scope or the plugin
    /// that brings it, and the repository when it is not the main one.
    pub(super) fn whence(&self, source: &Source) -> String {
        let mut words = source
            .plugin
            .as_deref()
            .map_or_else(|| source.scope.word().to_owned(), |id| format!("plugin {}", plain(id)));
        if let Some(project) = source.project.as_deref().filter(|own| *own != self.roots().project)
        {
            let name = project
                .file_name()
                .map_or_else(|| self.tilde(project), |name| plain(&name.to_string_lossy()));
            words.push_str(" · ");
            words.push_str(&name);
        }
        words
    }

    /// How many of the doctor's findings want attention, and how badly.
    pub(super) fn trouble(&self) -> Option<(usize, Tone)> {
        let count = self.problems.iter().filter(|problem| problem.level <= Level::Warning).count();
        let broken = self.problems.iter().any(|problem| problem.level == Level::Error);
        (count > 0).then_some((count, if broken { Tone::Bad } else { Tone::Warn }))
    }
}

/// The look itself: where from, and every repository under which folder.
pub(super) type Look = fn(&Path, Option<&Path>) -> Result<Stock, String>;

/// Looks at this machine from `dir`. Asks `claude` for its version and `gh`
/// whether it is signed in, and reads; slow enough to keep off the screen's
/// thread.
pub(super) fn look(dir: &Path, under: Option<&Path>) -> Result<Stock, String> {
    let mut roots = Roots::from_env(Some(dir)).map_err(|e| format!("{e:#}"))?;
    if let Some(under) = under {
        roots = roots.with_repos(pantry::repos_under(under, pantry::REPO_DEPTH));
    }
    Scene::of(roots, None).map(Stock::of).map_err(|e| format!("{e:#}"))
}

/// Which scopes a part shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Filter {
    /// Everything, wherever it is set.
    #[default]
    All,
    /// What is set in a repository, shared or local.
    Project,
    /// What is set for you, in every project.
    User,
}

impl Filter {
    /// The one after this.
    pub(super) const fn next(self) -> Self {
        match self {
            Self::All => Self::Project,
            Self::Project => Self::User,
            Self::User => Self::All,
        }
    }

    /// What it is called.
    pub(super) const fn word(self) -> &'static str {
        match self {
            Self::All => "all scopes",
            Self::Project => "this project",
            Self::User => "user",
        }
    }

    /// Whether it shows something that is set in `scope`.
    pub(super) const fn takes(self, scope: Scope) -> bool {
        match self {
            Self::All => true,
            Self::Project => matches!(scope, Scope::Project | Scope::Local),
            Self::User => matches!(scope, Scope::User),
        }
    }

    /// The scope a new thing goes to while this is the filter.
    pub(super) const fn scope(self) -> Scope {
        match self {
            Self::Project => Scope::Project,
            Self::All | Self::User => Scope::User,
        }
    }
}

/// What every part of the tab shares.
pub(super) struct Shared {
    task: Task<Result<Stock, String>>,
    look: Look,
    /// The scopes in sight.
    pub filter: Filter,
    /// The folder whose repositories are all looked at, when one was named.
    pub under: Option<PathBuf>,
    /// Goes up whenever what the parts show may have changed.
    pub turn: u64,
}

/// The shared state, one for the whole tab.
pub(super) type Handle = Rc<RefCell<Shared>>;

impl Shared {
    /// Nothing known yet; `look` is how to find out.
    pub(super) fn new(look: Look) -> Handle {
        Rc::new(RefCell::new(Self {
            task: Task::default(),
            look,
            filter: Filter::All,
            under: None,
            turn: 0,
        }))
    }

    /// What is known.
    pub(super) fn stock(&self) -> Option<&Stock> {
        self.task.get()?.as_ref().ok()
    }

    /// Why nothing is known, when the look failed.
    pub(super) fn error(&self) -> Option<&str> {
        self.task.get()?.as_ref().err().map(String::as_str)
    }

    /// Whether a look is under way.
    pub(super) const fn running(&self) -> bool {
        self.task.running()
    }

    /// Whether anybody ever looked.
    pub(super) const fn started(&self) -> bool {
        !self.task.idle()
    }

    /// Looks again, now.
    pub(super) fn start(&mut self, dir: &Path) {
        let (look, dir, under) = (self.look, dir.to_path_buf(), self.under.clone());
        self.task.start(move || look(&dir, under.as_deref()));
    }

    /// Looks again unless the last look is fresh or one is under way.
    pub(super) fn refresh(&mut self, dir: &Path) {
        let (look, dir, under) = (self.look, dir.to_path_buf(), self.under.clone());
        self.task.refresh(FRESH, move || look(&dir, under.as_deref()));
    }

    /// Takes a finished look in. Whether one just arrived.
    pub(super) fn poll(&mut self) -> bool {
        let arrived = self.task.poll();
        if arrived {
            self.turn = self.turn.saturating_add(1);
        }
        arrived
    }

    /// On to the next filter.
    pub(super) const fn cycle(&mut self) {
        self.filter = self.filter.next();
        self.turn = self.turn.saturating_add(1);
    }

    /// The filter in words, with the folder when one is looked under.
    pub(super) fn scope_words(&self) -> String {
        match (&self.under, self.stock()) {
            (Some(under), Some(stock)) => {
                format!("{}, every repository under {}", self.filter.word(), stock.tilde(under))
            }
            (Some(under), None) => {
                format!(
                    "{}, every repository under {}",
                    self.filter.word(),
                    plain(&under.display().to_string())
                )
            }
            (None, _) => self.filter.word().to_owned(),
        }
    }

    /// A look that has arrived, for a test.
    #[cfg(test)]
    pub(super) fn holding(stock: Stock) -> Handle {
        let shared = Self::new(|_, _| Err("no look in a test".to_owned()));
        shared.borrow_mut().task.start(move || Ok(stock));
        while !shared.borrow_mut().poll() {
            std::thread::yield_now();
        }
        shared
    }
}

/// The keys every list of the tab takes for the scope: `f` for the next
/// filter, `F` to name a folder of repositories. `None` for any other key.
pub(super) fn scope_key(shared: &Handle, code: char) -> Option<Act> {
    match code {
        'f' => {
            shared.borrow_mut().cycle();
            Some(Act::Redraw)
        }
        'F' => {
            let value =
                shared.borrow().under.as_ref().map_or_default(|under| under.display().to_string());
            Some(Act::Prompt(Prompt {
                title: "Look at every repository under which folder?".to_owned(),
                help: "A folder, such as ~/repos. Leave it empty for this repository alone."
                    .to_owned(),
                value,
                secret: false,
                tag: UNDER,
            }))
        }
        _ => None,
    }
}

/// Takes the folder that was typed for [`UNDER`]. Every part is told of the
/// answer, so the second to hear it finds nothing left to do.
pub(super) fn scope_reply(shared: &Handle, reply: &Reply, cx: &Cx<'_>) -> Option<Act> {
    let Reply::Text(UNDER, text) = reply else { return None };
    let typed = text.trim();
    let folder = if typed.is_empty() {
        None
    } else {
        let home = shared.borrow().stock().and_then(|stock| stock.roots().home.clone());
        Some(match (typed.strip_prefix("~/"), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ if typed == "~" => shared
                .borrow()
                .stock()
                .and_then(|stock| stock.roots().home.clone())
                .unwrap_or_else(|| PathBuf::from(typed)),
            _ => cx.dir.join(typed),
        })
    };
    let mut shared = shared.borrow_mut();
    if shared.under == folder {
        return Some(Act::None);
    }
    if let Some(folder) = folder.as_deref().filter(|folder| !folder.is_dir()) {
        let said = format!("{} is not a folder", plain(&folder.display().to_string()));
        return Some(Act::Say(said, Tone::Bad));
    }
    shared.under = folder;
    shared.turn = shared.turn.saturating_add(1);
    shared.start(cx.dir);
    Some(Act::Redraw)
}

/// The question before `changes` are carried out: every step by name with
/// exactly how, and what is at stake. A plan that cannot be carried out is
/// not asked about: why not is said instead.
pub(super) fn question(
    title: &str,
    yes: &str,
    changes: &[Change],
    stock: &Stock,
    tag: &'static str,
) -> Act {
    let plan = pantry::plan(changes, &stock.inventory);
    if let Some(why) = plan.refused() {
        return Act::Ask(Ask {
            title: "That cannot be done".to_owned(),
            lines: head(&stock.tilded(why)),
            risk: Risk::Reads,
            yes: "All right".to_owned(),
            word: None,
            tag: NOTHING,
        });
    }
    if plan.acts() == 0 {
        return Act::Say("Nothing to do: it is so already".to_owned(), Tone::Plain);
    }
    let risk = match plan.risk() {
        pantry::Risk::Reads => Risk::Reads,
        pantry::Risk::Changes => Risk::Changes,
        pantry::Risk::Destroys => Risk::Destroys,
    };
    let lines = plan.steps.iter().filter(|step| step.acts()).flat_map(|step| lines_of(step, stock));
    Act::Ask(Ask {
        title: title.to_owned(),
        lines: lines.collect(),
        risk,
        yes: yes.to_owned(),
        // What cannot be put back wants a typed word.
        word: (risk == Risk::Destroys).then(|| "remove".to_owned()),
        tag,
    })
}

/// Text for a question as rows the sheet does not cut: broken at spaces,
/// and a word longer than a row broken where the row ends.
fn rows_of(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    for row in fold(text, width) {
        let mut part = String::new();
        for c in row.chars() {
            if cells(&part).saturating_add(cells(c.encode_utf8(&mut [0; 4]))) > width {
                rows.push(std::mem::take(&mut part));
            }
            part.push(c);
        }
        rows.push(part);
    }
    rows
}

/// Words for the right edge of a row, with the room in front of them that
/// a row does not leave when what stands before them had to be cut.
pub(super) fn aside(text: &str, shown: bool) -> String {
    if shown && !text.is_empty() { format!("  {text}") } else { String::new() }
}

/// The first line of a step: what does not fit in one row goes on set in
/// by two, because the sheet starts every row with a mark of its own and a
/// row that begins at the edge reads as the next step.
pub(super) fn head(text: &str) -> Vec<String> {
    rows_of(text, ASK_WIDTH.saturating_sub(2))
        .into_iter()
        .enumerate()
        .map(|(at, row)| if at == 0 { row } else { format!("  {row}") })
        .collect()
}

/// A line under the first of a step, set in by two.
pub(super) fn under(text: &str) -> impl Iterator<Item = String> {
    rows_of(text, ASK_WIDTH.saturating_sub(2)).into_iter().map(|row| format!("  {row}"))
}

/// One step for a question: what it does, exactly how, what it starts, and
/// what else there is to know about it.
pub(super) fn lines_of(step: &pantry::Step, stock: &Stock) -> Vec<String> {
    let mut lines = head(&stock.tilded(&step.title));
    // How is exact, and a whole file's worth of JSON is too exact for a
    // question: three rows of it, and `stockpot ... --plan` prints the rest.
    for line in step.how_lines() {
        let line = clip(&stock.tilded(line.trim()), ASK_WIDTH.saturating_mul(3));
        lines.extend(under(&line));
    }
    let runs = step.runs_code.as_ref().map(|code| format!("starts: {code}"));
    for line in runs.iter().chain(&step.notes) {
        lines.extend(under(&stock.tilded(line.trim())));
    }
    lines
}

/// The command that carries one change out: `stockpot pantry ... --apply`.
/// It asks nothing and takes a moment, so it runs out of sight: the screen
/// says how it went, shows it when it fails, and ctrl-o shows it anyway.
pub(super) fn run_of(change: &Change, stock: &Stock, tag: &'static str) -> Run {
    let plan = pantry::plan(std::slice::from_ref(change), &stock.inventory);
    let title = plan
        .steps
        .iter()
        .find(|step| step.acts())
        .map_or_else(|| "Change the setup".to_owned(), |step| stock.tilded(&step.title));
    // A hook in another repository of the look is named by that repository,
    // or the command would look for it in this one and not find it.
    let there = match change {
        Change::RemoveHook { id } => {
            stock.inventory.hook(id).and_then(|hook| hook.source.project.clone())
        }
        _ => None,
    };
    let mut args = there.map_or_else(
        || change.words(stock.roots()),
        |project| change.words(&stock.roots().clone().with_project(project)),
    );
    args.push("--apply".to_owned());
    Run { title, args, tag, quiet: true, ..Run::default() }
}

/// A stock on a temporary directory, for the tests of every part.
#[cfg(test)]
pub(super) mod testing {
    use serde_json::{Value, json};

    use super::*;

    /// A config folder and a repository under one temporary directory.
    pub(crate) struct Kitchen {
        /// Keeps the directory for as long as the test runs.
        pub tmp: tempfile::TempDir,
        /// Claude Code's folder.
        pub config: PathBuf,
        /// The repository.
        pub repo: PathBuf,
    }

    /// Writes `value` as JSON, with the folders it needs.
    pub(crate) fn write(path: &Path, value: &Value) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
    }

    impl Kitchen {
        /// An empty one: no plugin, no hook, no server.
        pub(crate) fn empty() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().canonicalize().unwrap();
            let (config, repo) = (root.join("cfg"), root.join("repo"));
            std::fs::create_dir_all(&config).unwrap();
            std::fs::create_dir_all(repo.join(".git")).unwrap();
            Self { tmp, config, repo }
        }

        /// One with a plugin that is on, one that is off, a marketplace
        /// that offers a third, a skill, a command, two hooks, two MCP
        /// servers (one with a secret) and a status line.
        pub(crate) fn stocked() -> Self {
            let kitchen = Self::empty();
            let cfg = &kitchen.config;
            let soup = cfg.join("plugins/cache/mk/soup/1.2.0");
            write(
                &soup.join(".claude-plugin/plugin.json"),
                &json!({"name": "soup", "version": "1.2.0", "description": "A pot of soup"}),
            );
            write(
                &soup.join("hooks/hooks.json"),
                &json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "soup stir"}]}]}}),
            );
            std::fs::create_dir_all(soup.join("skills/ladle")).unwrap();
            std::fs::write(
                soup.join("skills/ladle/SKILL.md"),
                "---\nname: ladle\ndescription: Serve the soup\n---\nUse the ladle.\n",
            )
            .unwrap();
            let bread = cfg.join("plugins/cache/mk/bread/0.3.0");
            write(&bread.join(".claude-plugin/plugin.json"), &json!({"name": "bread"}));
            write(
                &cfg.join("plugins/installed_plugins.json"),
                &json!({"version": 2, "plugins": {
                    "soup@mk": [{"scope": "user", "installPath": soup, "version": "1.2.0"}],
                    "bread@mk": [{"scope": "user", "installPath": bread, "version": "0.3.0"}],
                }}),
            );
            write(
                &cfg.join("plugins/known_marketplaces.json"),
                &json!({"mk": {"source": {"source": "github", "repo": "cook/mk"}}}),
            );
            write(
                &cfg.join("plugins/marketplaces/mk/.claude-plugin/marketplace.json"),
                &json!({"name": "mk", "plugins": [{"name": "soup"}, {"name": "bread"}, {"name": "salt"}]}),
            );
            write(
                &cfg.join("settings.json"),
                &json!({
                    "enabledPlugins": {"soup@mk": true, "bread@mk": false},
                    "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo done"}]}]},
                    "statusLine": {"type": "command", "command": "stockpot line"},
                }),
            );
            std::fs::create_dir_all(cfg.join("skills/whisk")).unwrap();
            std::fs::write(
                cfg.join("skills/whisk/SKILL.md"),
                "---\nname: whisk\ndescription: Beat the eggs\n---\nWhisk \u{1b}[31mbriskly\u{1b}[0m.\n",
            )
            .unwrap();
            std::fs::create_dir_all(cfg.join("commands")).unwrap();
            std::fs::write(cfg.join("commands/taste.md"), "Taste it.\n").unwrap();
            write(
                &kitchen.repo.join(".mcp.json"),
                &json!({"mcpServers": {
                    "oven": {"command": "oven", "args": ["serve"], "env": {"OVEN_KEY": "s3cret-value"}},
                }}),
            );
            write(
                &kitchen.repo.join(".claude/settings.json"),
                &json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "echo careful"}]}]}}),
            );
            kitchen
        }

        /// The scene: nothing on `PATH`, no `claude`, no token.
        pub(crate) fn scene(&self) -> Scene {
            let mut roots = Roots::at(&self.config, &self.repo);
            roots.home = Some(self.tmp.path().canonicalize().unwrap());
            Scene {
                settings: self.config.join("settings.json"),
                exe: self.tmp.path().join("stockpot"),
                claude_version: None,
                token: None,
                roots,
            }
        }

        /// What a look at it finds.
        pub(crate) fn stock(&self) -> Stock {
            Stock::of(self.scene())
        }

        /// The same, already arrived in the tab's shared state.
        pub(crate) fn shared(&self) -> Handle {
            Shared::holding(self.stock())
        }
    }
}

#[cfg(test)]
mod tests {
    use pantry::Change;

    use super::{testing::Kitchen, *};
    use crate::{snapshot::Snapshot, ui::tabs};

    #[test]
    fn a_long_first_line_goes_on_set_in_and_nothing_is_wider_than_the_sheet() {
        let long = "Add the marketplace justanotherspy/claude-plugins to the settings of \
                    this machine, which is where Claude Code looks for it";
        let rows = head(long);
        assert!(rows.len() > 1, "{rows:?}");
        assert!(!rows[0].starts_with(' '), "{rows:?}");
        assert!(rows[1..].iter().all(|row| row.starts_with("  ")), "{rows:?}");
        assert!(rows.iter().all(|row| cells(row) <= ASK_WIDTH), "{rows:?}");
        let words: Vec<&str> = rows.iter().flat_map(|row| row.split_whitespace()).collect();
        assert_eq!(words, long.split_whitespace().collect::<Vec<_>>());
        // A word longer than a row is broken where the row ends, not cut off.
        let token = "x".repeat(ASK_WIDTH * 2);
        let rows: Vec<String> = under(&token).collect();
        assert!(rows.iter().all(|row| cells(row) <= ASK_WIDTH), "{rows:?}");
        assert_eq!(rows.iter().map(|row| row.trim().len()).sum::<usize>(), token.len());
        assert_eq!(aside("yours to do", true), "  yours to do");
        assert_eq!(aside("yours to do", false), "");
        assert_eq!(aside("", true), "");
    }

    #[test]
    fn the_filter_goes_round_and_says_which_scopes_it_takes() {
        let mut filter = Filter::default();
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.push((filter.word(), filter.takes(Scope::User), filter.takes(Scope::Local)));
            filter = filter.next();
        }
        assert_eq!(
            seen,
            [("all scopes", true, true), ("this project", false, true), ("user", true, false)]
        );
        assert_eq!(filter, Filter::All);
        assert!(Filter::All.takes(Scope::Plugin) && !Filter::User.takes(Scope::Plugin));
        assert_eq!((Filter::Project.scope(), Filter::All.scope()), (Scope::Project, Scope::User));
    }

    #[test]
    fn a_question_lists_every_step_with_how_and_runs_the_pantry_on_yes() {
        let kitchen = Kitchen::stocked();
        let stock = kitchen.stock();
        let off = Change::Plugin { id: "soup@mk".into(), on: false, scope: Scope::User };
        let changes = std::slice::from_ref(&off);
        let Act::Ask(ask) = question("Switch it off?", "Switch off", changes, &stock, "t") else {
            panic!("a change is asked about")
        };
        assert_eq!(
            (ask.title.as_str(), ask.yes.as_str(), ask.tag),
            ("Switch it off?", "Switch off", "t")
        );
        assert_eq!(ask.risk, Risk::Changes);
        assert!(ask.word.is_none());
        let text = ask.lines.join("\n");
        assert!(text.contains("soup@mk"), "{text}");
        assert!(
            text.contains("edit ~/cfg/settings.json"),
            "home is ~, and the file is named: {text}"
        );
        assert!(text.contains("/enabledPlugins/soup@mk: true -> false"), "{text}");
        assert!(ask.lines.iter().all(|line| line.chars().count() <= ASK_WIDTH), "{text}");

        let run = run_of(&off, &stock, "r");
        assert_eq!(run.args, ["pantry", "disable", "soup@mk", "--scope", "user", "--apply"]);
        assert_eq!((run.tag, run.program.is_none()), ("r", true));
        assert!(run.quiet, "a switch does not take the screen over");
        assert!(run.title.contains("soup@mk"), "{}", run.title);
        // Asking changed nothing.
        let after = std::fs::read_to_string(kitchen.config.join("settings.json")).unwrap();
        assert!(after.contains(r#""soup@mk": true"#), "{after}");
    }

    #[test]
    fn a_hook_in_another_repository_is_removed_there() {
        let kitchen = Kitchen::stocked();
        let other = kitchen.tmp.path().canonicalize().unwrap().join("work/other");
        std::fs::create_dir_all(other.join(".git")).unwrap();
        testing::write(
            &other.join(".claude/settings.json"),
            &serde_json::json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "echo other"}]}]}}),
        );
        let mut scene = kitchen.scene();
        scene.roots = scene.roots.with_repos([other.clone()]);
        let stock = Stock::of(scene);
        let hook = stock.inventory.hooks.iter().find(|hook| hook.runs == "echo other").unwrap();
        let gone = Change::RemoveHook { id: hook.id.clone() };
        let run = run_of(&gone, &stock, "r");
        let dir = other.to_string_lossy().into_owned();
        assert_eq!(run.args, ["pantry", "hook", "remove", &hook.id, "--dir", &dir, "--apply"]);
        // And from there the command finds it under the same name.
        let there = pantry::inventory(&stock.roots().clone().with_project(&other));
        assert!(there.hook(&hook.id).is_some(), "the name holds in its own repository");
        // One in this repository is named by this one.
        let here = stock.inventory.hooks.iter().find(|hook| hook.runs == "echo careful").unwrap();
        let run = run_of(&Change::RemoveHook { id: here.id.clone() }, &stock, "r");
        assert!(run.args.contains(&kitchen.repo.to_string_lossy().into_owned()), "{:?}", run.args);
    }

    #[test]
    fn what_is_so_already_is_not_asked_about_and_what_cannot_be_done_says_why() {
        let kitchen = Kitchen::stocked();
        let stock = kitchen.stock();
        let same = Change::Plugin { id: "soup@mk".into(), on: true, scope: Scope::User };
        assert!(matches!(question("?", "Yes", &[same], &stock, "t"), Act::Say(..)));
        // Installing needs the `claude` program, and there is none here.
        let install = Change::Install { id: "salt@mk".into(), scope: Scope::User };
        let Act::Ask(ask) = question("?", "Yes", &[install], &stock, "t") else { panic!() };
        assert_eq!((ask.tag, ask.risk), (NOTHING, Risk::Reads));
        assert_ne!(ask.lines, Vec::<String>::new());
    }

    #[test]
    fn a_change_that_cannot_be_undone_wants_a_typed_word() {
        let kitchen = Kitchen::stocked();
        let stock = kitchen.stock();
        let hook = stock.inventory.hooks.iter().find(|hook| hook.runs == "echo done").unwrap();
        let gone = Change::RemoveHook { id: hook.id.clone() };
        let Act::Ask(ask) = question("Remove it?", "Remove", &[gone], &stock, "t") else {
            panic!()
        };
        // Whatever the pantry says is at stake decides, and a typed word goes with the worst.
        assert_eq!(ask.word.is_some(), ask.risk == Risk::Destroys);
        assert!(ask.risk >= Risk::Changes);
    }

    #[test]
    fn a_folder_of_repositories_is_named_once_and_looked_under() {
        let kitchen = Kitchen::stocked();
        let shared = kitchen.shared();
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        cx.dir = &kitchen.repo;
        assert!(
            matches!(scope_key(&shared, 'F'), Some(Act::Prompt(prompt)) if prompt.tag == UNDER)
        );
        assert!(scope_key(&shared, 'z').is_none());
        assert!(matches!(scope_key(&shared, 'f'), Some(Act::Redraw)));
        assert_eq!(shared.borrow().filter, Filter::Project);

        let missing = Reply::Text(UNDER, "no-such-folder".to_owned());
        assert!(matches!(scope_reply(&shared, &missing, &cx), Some(Act::Say(_, Tone::Bad))));
        assert!(shared.borrow().under.is_none());

        let folder = kitchen.tmp.path().canonicalize().unwrap();
        let named = Reply::Text(UNDER, folder.display().to_string());
        assert!(matches!(scope_reply(&shared, &named, &cx), Some(Act::Redraw)));
        assert_eq!(shared.borrow().under.as_deref(), Some(folder.as_path()));
        assert!(shared.borrow().scope_words().starts_with("this project, every repository under "));
        // The next part to hear the same answer has nothing left to do.
        assert!(matches!(scope_reply(&shared, &named, &cx), Some(Act::None)));
        assert!(scope_reply(&shared, &Reply::Yes(UNDER), &cx).is_none());
    }

    #[test]
    fn where_something_comes_from_is_a_scope_or_a_plugin() {
        let kitchen = Kitchen::stocked();
        let stock = kitchen.stock();
        let whisk = stock.inventory.skills.iter().find(|skill| skill.name == "whisk").unwrap();
        assert_eq!(stock.whence(&whisk.source), "user");
        let ladle =
            stock.inventory.skills.iter().find(|skill| skill.name.ends_with("ladle")).unwrap();
        assert_eq!(stock.whence(&ladle.source), "plugin soup@mk");
        let elsewhere = Source::of(Scope::Project, "/x/.mcp.json", Path::new("/x/other"));
        assert_eq!(stock.whence(&elsewhere), "project · other");
    }
}
