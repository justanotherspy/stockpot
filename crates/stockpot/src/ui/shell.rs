//! The screen itself: a row of tabs, one pane, and what lies over it.
//!
//! A key goes to whatever is on top. A sheet takes all of them. The terminal
//! of a running command takes them while it is in sight. A page that is
//! taking text takes them. Only then do the keys that work everywhere count,
//! then the page's own, and last the few a page may use for itself and that
//! otherwise mean back, look again or next theme.
//!
//! Nothing here changes the machine. A page hands over a [`Run`], and it is
//! run in the terminal inside the pane, one at a time.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use ratatui::{
    Frame,
    crossterm::event::{
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
    },
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Paragraph, Wrap},
};

use super::{
    art,
    catalog::ENTRIES,
    command::CommandPage,
    kit::{
        draw::{self, faint, key as key_span, muted, plain, spinner, strong, toned, top},
        text::{cells, clip, quoted, words},
    },
    sheet::{self, Confirm, Done, Palette, Picker, Prompter, Sheet, TextSheet},
    tabs::Tab,
    term::{State, Term},
    view::{Act, Ask, Cx, Hint, Prompt, Reply, Risk, Run, Tone, hint},
};
use crate::{snapshot::Snapshot, theme};

/// The smallest window the screen draws itself in.
const SMALLEST: (u16, u16) = (34, 8);

/// What every page is told, kept apart from the pages so that a page can be
/// changed while it reads this.
// Four facts that do not depend on one another, not the states of one thing.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug)]
pub(super) struct World {
    /// The last look at the machine.
    pub snapshot: Snapshot,
    /// Whether that look has happened yet.
    pub looked: bool,
    /// Whether a new one is under way.
    pub looking: bool,
    /// The directory the screen was started in.
    pub dir: PathBuf,
    /// This program, for the commands that are run.
    pub exe: PathBuf,
    /// Whether the network is off limits.
    pub offline: bool,
    /// When the screen started.
    pub started: Instant,
    /// Whether things may move.
    pub motion: bool,
    /// The title of the command that is running.
    pub running: Option<String>,
}

impl World {
    /// A world for `dir`, before the first look.
    pub(super) fn new(dir: PathBuf, exe: PathBuf, offline: bool, motion: bool) -> Self {
        Self {
            snapshot: Snapshot::default(),
            looked: false,
            looking: true,
            dir,
            exe,
            offline,
            started: Instant::now(),
            motion,
            running: None,
        }
    }

    /// What a page is handed.
    pub(super) fn cx(&self) -> Cx<'_> {
        Cx {
            snapshot: &self.snapshot,
            looked: self.looked,
            looking: self.looking,
            dir: &self.dir,
            offline: self.offline,
            clock: self.started.elapsed(),
            motion: self.motion,
            running: self.running.as_deref(),
        }
    }
}

/// What the screen wants done outside itself. The loop that owns the
/// terminal takes these and does them.
// Each is one request to the loop, and any of them may be made together.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Default)]
pub(super) struct Out {
    /// Leave.
    pub quit: bool,
    /// Text for the clipboard.
    pub copy: Option<String>,
    /// An address for the browser.
    pub open: Option<String>,
    /// Look at the machine again.
    pub refresh: bool,
    /// The theme or the motion changed and should be kept.
    pub look_changed: bool,
    /// The welcome was read.
    pub welcomed: bool,
}

/// Who asked for something, and so who gets the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The screen itself.
    Shell,
    /// A page: its tab, and how deep in the tab's stack it lies.
    View(usize, usize),
}

/// The command in the terminal inside the pane.
struct Job {
    term: Term,
    run: Run,
    /// The command line, as a person would type it.
    line: String,
    origin: Origin,
    /// Whether its end was taken in.
    told: bool,
}

/// What a line of the palette does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    /// A command of the page in sight, by its number there.
    Here(usize),
    /// A tab.
    Go(usize),
    /// A command of the catalogue.
    Entry(usize),
    Theme,
    Motion,
    Refresh,
    Help,
    Welcome,
    ShowJob,
    StopJob,
    Free,
    Quit,
}

/// The screen.
pub(super) struct Shell {
    /// What the pages are told.
    pub world: World,
    tabs: Vec<Tab>,
    at: usize,
    sheet: Option<(Sheet, Origin)>,
    /// What each line of the open palette does.
    palette: Vec<Command>,
    /// Whether the sheet that is open is the welcome.
    welcoming: bool,
    job: Option<Job>,
    job_shown: bool,
    toast: Option<(String, Tone, Instant)>,
    party: Option<Instant>,
    pane: Rect,
    /// Where each tab's name was drawn: from, to, which.
    spots: Vec<(u16, u16, usize)>,
    /// Where the running command's name was drawn.
    job_spot: (u16, u16),
    /// What the loop is to do.
    pub out: Out,
}

const fn ctrl(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL)
}

/// Minutes and seconds: `1:05`.
fn elapsed(took: Duration) -> String {
    let seconds = took.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Shell {
    /// The screen over these tabs, the first one in sight.
    pub(super) fn new(world: World, tabs: Vec<Tab>) -> Self {
        let mut shell = Self {
            world,
            tabs,
            at: 0,
            sheet: None,
            palette: Vec::new(),
            welcoming: false,
            job: None,
            job_shown: false,
            toast: None,
            party: None,
            pane: Rect::ZERO,
            spots: Vec::new(),
            job_spot: (0, 0),
            out: Out::default(),
        };
        theme::enter(0);
        shell.shown(0);
        shell
    }

    /// Takes in a new look at the machine.
    pub(super) fn saw(&mut self, snapshot: Snapshot) {
        self.world.snapshot = snapshot;
        self.world.looked = true;
        self.world.looking = false;
    }

    fn depth(&self, tab: usize) -> usize {
        self.tabs.get(tab).map_or(0, |tab| tab.stack.len().saturating_sub(1))
    }

    /// The page in sight, as the one that asks.
    fn here(&self) -> Origin {
        Origin::View(self.at, self.depth(self.at))
    }

    fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.toast = Some((text.into(), tone, Instant::now()));
    }

    const fn refresh(&mut self) {
        self.out.refresh = true;
        self.world.looking = true;
    }

    /// Tells the top page of `tab` that it is in sight.
    fn shown(&mut self, tab: usize) {
        let depth = self.depth(tab);
        let cx = self.world.cx();
        let act = self
            .tabs
            .get_mut(tab)
            .and_then(|tab| tab.stack.get_mut(depth))
            .map_or(Act::None, |view| view.shown(&cx));
        self.apply(act, Origin::View(tab, depth));
    }

    /// Goes to a tab. Its own number again leads back to its first page.
    pub(super) fn go(&mut self, at: usize) {
        if at >= self.tabs.len() {
            return;
        }
        self.job_shown = false;
        if at == self.at
            && let Some(tab) = self.tabs.get_mut(at)
        {
            tab.stack.truncate(1);
        }
        self.at = at;
        theme::enter(at);
        self.shown(at);
    }

    fn step(&mut self, forward: bool) {
        let count = self.tabs.len().max(1);
        let step = if forward { 1 } else { count.saturating_sub(1) };
        let at = self.at.saturating_add(step).checked_rem(count).unwrap_or(0);
        if at != self.at {
            self.go(at);
        }
    }

    /// Closes the page at `depth` of `tab`, and all that was opened from it.
    fn close(&mut self, tab: usize, depth: usize) {
        if depth == 0 {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(tab) {
            tab.stack.truncate(depth);
        }
        self.shown(tab);
    }

    /// Does what a page asked for.
    fn apply(&mut self, act: Act, origin: Origin) {
        match act {
            Act::None | Act::Pass | Act::Redraw => {}
            Act::Push(view) => {
                let tab = match origin {
                    Origin::View(tab, _) => tab,
                    Origin::Shell => self.at,
                };
                if let Some(tab) = self.tabs.get_mut(tab) {
                    tab.stack.push(view);
                }
                self.shown(tab);
            }
            Act::Pop => {
                if let Origin::View(tab, depth) = origin {
                    self.close(tab, depth);
                }
            }
            Act::Go(id) => {
                // Going to the tab one is on is not asking for its first page.
                match self.tabs.iter().position(|tab| tab.id == id) {
                    Some(at) if at == self.at => self.job_shown = false,
                    Some(at) => self.go(at),
                    None => {}
                }
            }
            Act::Ask(ask) => self.sheet = Some((Sheet::Confirm(Confirm::new(ask)), origin)),
            Act::Pick(pick) => self.sheet = Some((Sheet::Pick(Picker::new(pick)), origin)),
            Act::Prompt(prompt) => {
                self.sheet = Some((Sheet::Prompt(Prompter::new(prompt)), origin));
            }
            Act::Run(run) => self.start(run, origin),
            Act::Say(text, tone) => self.say(text, tone),
            Act::Copy(text) => self.out.copy = Some(text),
            Act::Open(address) => self.out.open = Some(address),
            Act::Refresh => self.refresh(),
            Act::Many(acts) => {
                for act in acts {
                    self.apply(act, origin);
                }
            }
        }
    }

    /// Hands an answer to whoever asked. A page's answer goes to every page
    /// of its tab, the top one first: each knows its own tags, and the one
    /// that asked may by now lie under another.
    fn answer(&mut self, reply: &Reply, origin: Origin) {
        let Origin::View(tab, _) = origin else { return self.own(reply) };
        let mut depth = self.tabs.get(tab).map_or(0, |tab| tab.stack.len());
        while depth > 0 {
            depth = depth.saturating_sub(1);
            let cx = self.world.cx();
            let Some(view) = self.tabs.get_mut(tab).and_then(|tab| tab.stack.get_mut(depth)) else {
                continue;
            };
            let act = view.reply(reply, &cx);
            self.apply(act, Origin::View(tab, depth));
        }
    }

    /// An answer to something the screen itself asked.
    fn own(&mut self, reply: &Reply) {
        match reply {
            Reply::Yes("shell.quit") => self.out.quit = true,
            Reply::Yes("shell.stop") => {
                if let Some(job) = &mut self.job {
                    let again = job.term.stopped;
                    job.term.stop();
                    let text = if again { "Ended it" } else { "Asked it to stop" };
                    self.say(text, Tone::Warn);
                }
            }
            Reply::Text("shell.run", line) => self.run_line(line),
            _ => {}
        }
    }

    /// Runs what was typed after "stockpot", as a shell would split it.
    fn run_line(&mut self, line: &str) {
        let mut args = words(line);
        if args.first().is_some_and(|word| word == "stockpot") {
            args.remove(0);
        }
        match args.first().map(String::as_str) {
            None => {}
            Some("ui" | "board") => {
                self.say("That would open a screen inside this one", Tone::Warn);
            }
            Some(_) => {
                let title = format!("stockpot {}", quoted(&args));
                let run = Run { title, args, tag: "shell.ran", ..Run::default() };
                self.start(run, Origin::Shell);
            }
        }
    }

    /// The size of the terminal a command gets: the pane, less its heading.
    const fn term_size(&self) -> (u16, u16) {
        if self.pane.height < 4 || self.pane.width < 10 {
            return (24, 80);
        }
        (self.pane.height.saturating_sub(2), self.pane.width)
    }

    /// Starts a command in the pane, unless one is running.
    fn start(&mut self, run: Run, origin: Origin) {
        if let Some(job) = &self.job
            && job.term.state == State::Running
        {
            let text =
                format!("{} is still running. Wait for it, or stop it with ctrl-x.", job.run.title);
            self.say(text, Tone::Warn);
            self.answer(&Reply::Ran(run.tag, None), origin);
            return;
        }
        let program = run.program.clone().unwrap_or_else(|| self.world.exe.clone());
        let dir = run.dir.clone().unwrap_or_else(|| self.world.dir.clone());
        let name = run.program.as_ref().map_or_else(
            || "stockpot".to_owned(),
            |program| {
                program
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
            },
        );
        let line = format!("{name} {}", quoted(&run.args));
        match Term::start(&program, &run.args, &dir, &run.env, self.term_size()) {
            Ok(term) => {
                self.world.running = Some(run.title.clone());
                self.job_shown = !run.quiet;
                self.job = Some(Job { term, run, line, origin, told: false });
            }
            Err(e) => {
                self.say(format!("Cannot start {}: {e}", program.display()), Tone::Bad);
                self.answer(&Reply::Ran(run.tag, None), origin);
            }
        }
    }

    /// Whether a command is running right now.
    fn running(&self) -> bool {
        self.job.as_ref().is_some_and(|job| job.term.state == State::Running)
    }

    fn ask_quit(&mut self) {
        let Some(title) = self.world.running.clone().filter(|_| self.running()) else {
            self.out.quit = true;
            return;
        };
        let ask = Ask {
            title: "Quit while a command runs?".to_owned(),
            lines: vec![format!("{title} is still running, and quitting stops it.")],
            risk: Risk::Changes,
            yes: "Quit".to_owned(),
            word: None,
            tag: "shell.quit",
        };
        self.sheet = Some((Sheet::Confirm(Confirm::new(ask)), Origin::Shell));
    }

    fn ask_stop(&mut self) {
        let Some(job) = self.job.as_ref().filter(|job| job.term.state == State::Running) else {
            return;
        };
        let (title, line) = if job.term.stopped {
            ("End it now?", "It was asked to stop and has not. This ends it at once.")
        } else {
            (
                "Stop this command?",
                "It is asked to end. What it was in the middle of may be left half done.",
            )
        };
        let ask = Ask {
            title: title.to_owned(),
            lines: vec![job.run.title.clone(), line.to_owned()],
            risk: Risk::Destroys,
            yes: "Stop it".to_owned(),
            word: None,
            tag: "shell.stop",
        };
        self.sheet = Some((Sheet::Confirm(Confirm::new(ask)), Origin::Shell));
    }

    /// The first-visit sheet.
    pub(super) fn welcome(&mut self) {
        let width = 64;
        let mut lines = Vec::new();
        lines.extend(sheet::prose(
            "One screen for the machine you work on",
            "Its software and firmware, your backups, how Claude Code is set up, your \
             repositories, and the hours you put in. Each has a tab along the top.",
            width,
        ));
        lines.extend(sheet::prose(
            "A plan first, always",
            "Every page that can change something shows what it would do, and does nothing. \
             Press a to run a plan. You are shown the list once more and asked for a yes.",
            width,
        ));
        lines.extend(sheet::prose(
            "Commands run in here",
            "When a command asks for a password or a yes, it asks inside this screen. ctrl-o \
             hides it while it runs, ctrl-x stops it.",
            width,
        ));
        let keys = [
            ("1-9", "go to a tab"),
            ("tab", "the next tab"),
            (":", "every command, to search"),
            ("?", "the keys of the page you are on"),
            ("q", "quit"),
        ];
        let keys: Vec<(String, String)> =
            keys.iter().map(|(name, does)| ((*name).to_owned(), (*does).to_owned())).collect();
        lines.extend(sheet::key_table("To get around", &keys));
        self.sheet =
            Some((Sheet::Text(TextSheet::new("Welcome to stockpot", lines)), Origin::Shell));
        self.welcoming = true;
    }

    /// The keys, for the page in sight and for everywhere.
    fn help(&mut self) {
        let own = |keys: &[(&str, &str)]| -> Vec<(String, String)> {
            keys.iter().map(|(name, does)| ((*name).to_owned(), (*does).to_owned())).collect()
        };
        let cx = self.world.cx();
        let mut lines = Vec::new();
        if let Some(tab) = self.tabs.get(self.at) {
            lines.extend(sheet::prose(tab.name, tab.about, 64));
        }
        if let Some(view) = self.tabs.get(self.at).and_then(|tab| tab.stack.last()) {
            let here: Vec<(String, String)> =
                view.hints(&cx).into_iter().map(|hint| (hint.keys.to_owned(), hint.does)).collect();
            if !here.is_empty() {
                lines.extend(sheet::key_table("On this page", &here));
            }
        }
        lines.extend(sheet::key_table(
            "Everywhere",
            &own(&[
                ("1-9", "go to a tab; its number again for its first page"),
                ("tab  shift-tab", "the next tab, the one before"),
                ("esc", "back"),
                (":  ctrl-k", "every command, to search"),
                ("?", "this"),
                ("r", "look at the machine again"),
                ("t", "the next theme"),
                ("ctrl-o", "show or hide the command that runs"),
                ("q", "quit"),
            ]),
        ));
        lines.extend(sheet::key_table(
            "In a list",
            &own(&[
                ("↑ ↓  j k", "move"),
                ("g  G", "the first, the last"),
                ("pgup  pgdn", "a page"),
                ("enter", "open"),
                ("space", "choose, or leave out"),
                ("*", "choose all, or none"),
                ("/", "find"),
                ("p", "plan again"),
                ("a", "run the plan, after a yes"),
            ]),
        ));
        lines.extend(sheet::key_table(
            "While a command runs",
            &own(&[
                ("any key", "goes to the command"),
                ("ctrl-o", "hide it; it keeps running"),
                ("ctrl-x", "stop it, after a yes"),
                ("shift-pgup  shift-pgdn", "scroll"),
            ]),
        ));
        lines.push(Line::from(muted("Nothing on this machine changes without a yes from you.")));
        self.sheet = Some((Sheet::Text(TextSheet::new("Keys", lines)), Origin::Shell));
    }

    /// Every command there is, to search.
    fn open_palette(&mut self) {
        let mut entries = Vec::new();
        let mut commands = Vec::new();
        let mut add = |group: &str, name: String, about: String, command| {
            entries.push(sheet::Entry { group: group.to_owned(), name, about });
            commands.push(command);
        };
        if let Some(view) = self.tabs.get(self.at).and_then(|tab| tab.stack.last()) {
            for (at, (name, about)) in view.commands().into_iter().enumerate() {
                add("Here", name, about, Command::Here(at));
            }
        }
        for (at, tab) in self.tabs.iter().enumerate() {
            add("Go to", tab.name.to_owned(), tab.brief.to_owned(), Command::Go(at));
        }
        if self.job.is_some() {
            let (name, about) = if self.job_shown {
                ("Hide the command", "back to the page; it keeps running")
            } else {
                ("Show the command", "the terminal of what runs, or last ran")
            };
            add("Screen", name.to_owned(), about.to_owned(), Command::ShowJob);
        }
        if self.running() {
            let about = "ask the running command to end";
            add("Screen", "Stop the command".to_owned(), about.to_owned(), Command::StopJob);
        }
        let motion = if self.world.motion { "Stop the motion" } else { "Let things move" };
        for (name, about, command) in [
            ("Run a stockpot command", "type it as you would in a shell", Command::Free),
            ("Look again", "time, CI, the laptop: all of it, now", Command::Refresh),
            ("Next theme", "other colours", Command::Theme),
            (motion, "pictures and confetti", Command::Motion),
            ("Keys", "what every key does", Command::Help),
            ("Welcome", "the first page again", Command::Welcome),
            ("Quit", "leave stockpot", Command::Quit),
        ] {
            add("Screen", name.to_owned(), about.to_owned(), command);
        }
        for (at, entry) in ENTRIES.iter().enumerate() {
            let tab =
                self.tabs.iter().find(|tab| tab.id == entry.tab).map_or("Run", |tab| tab.name);
            let about = format!("stockpot {}", entry.words.join(" "));
            add(tab, entry.name.to_owned(), about, Command::Entry(at));
        }
        self.palette = commands;
        self.sheet = Some((Sheet::Palette(Palette::new(entries)), Origin::Shell));
    }

    /// Does the line of the palette that was chosen.
    fn command(&mut self, index: usize) {
        let Some(command) = self.palette.get(index).copied() else { return };
        match command {
            Command::Here(at) => {
                let origin = self.here();
                let cx = self.world.cx();
                let act = self
                    .tabs
                    .get_mut(self.at)
                    .and_then(|tab| tab.stack.last_mut())
                    .map_or(Act::None, |view| view.command(at, &cx));
                self.job_shown = false;
                self.apply(act, origin);
            }
            Command::Go(at) => self.go(at),
            Command::Entry(at) => {
                let Some(entry) = ENTRIES.get(at) else { return };
                let tab = self.tabs.iter().position(|tab| tab.id == entry.tab).unwrap_or(self.at);
                if tab != self.at {
                    self.go(tab);
                }
                self.job_shown = false;
                self.apply(Act::Push(Box::new(CommandPage::new(entry))), Origin::View(tab, 0));
            }
            Command::Theme => self.next_theme(),
            Command::Motion => {
                self.world.motion = !self.world.motion;
                self.out.look_changed = true;
                let text =
                    if self.world.motion { "Things move again" } else { "Everything holds still" };
                self.say(text, Tone::Plain);
            }
            Command::Refresh => {
                self.refresh();
                self.say("Looking again", Tone::Plain);
            }
            Command::Help => self.help(),
            Command::Welcome => self.welcome(),
            Command::ShowJob => self.job_shown = !self.job_shown,
            Command::StopJob => self.ask_stop(),
            Command::Free => {
                let prompt = Prompt {
                    title: "Run a stockpot command".to_owned(),
                    help: "What comes after \"stockpot\", as you would type it in a shell: \
                           restock --plan, shuck logs, doctor. It runs here, inside the screen."
                        .to_owned(),
                    value: String::new(),
                    secret: false,
                    tag: "shell.run",
                };
                self.sheet = Some((Sheet::Prompt(Prompter::new(prompt)), Origin::Shell));
            }
            Command::Quit => self.ask_quit(),
        }
    }

    fn next_theme(&mut self) {
        let name = theme::next().name;
        self.out.look_changed = true;
        self.say(format!("Theme: {name}"), Tone::Plain);
    }

    /// Anything from the terminal. Whether to draw again.
    pub(super) fn event(&mut self, event: &Event) -> bool {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.key(*key),
            Event::Paste(text) => self.paste(text),
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => self.click(mouse.column, mouse.row),
                MouseEventKind::ScrollUp => self.wheel(false),
                MouseEventKind::ScrollDown => self.wheel(true),
                _ => return false,
            },
            Event::Resize(..) | Event::FocusGained | Event::FocusLost => {}
            Event::Key(_) => return false,
        }
        true
    }

    fn close_sheet(&mut self) {
        self.sheet = None;
        if std::mem::take(&mut self.welcoming) {
            self.out.welcomed = true;
        }
    }

    /// A key, to whatever is on top.
    pub(super) fn key(&mut self, key: KeyEvent) {
        if let Some((sheet, origin)) = &mut self.sheet {
            let origin = *origin;
            match sheet.key(key) {
                Done::Stay => {}
                Done::Close => self.close_sheet(),
                Done::Reply(reply) => {
                    self.close_sheet();
                    self.answer(&reply, origin);
                }
                Done::Command(index) => {
                    self.close_sheet();
                    self.command(index);
                }
            }
            return;
        }
        if self.job_shown && self.job_key(key) {
            return;
        }
        let typing = !self.job_shown
            && self
                .tabs
                .get(self.at)
                .and_then(|tab| tab.stack.last())
                .is_some_and(|view| view.typing());
        if typing && !(ctrl(key) && key.code == KeyCode::Char('c')) {
            self.view_key(key);
            return;
        }
        if self.global(key) || self.job_shown {
            return;
        }
        if self.view_key(key) {
            return;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => {
                let (tab, depth) = (self.at, self.depth(self.at));
                self.close(tab, depth);
            }
            KeyCode::Char('r') => {
                self.refresh();
                self.say("Looking again", Tone::Plain);
            }
            KeyCode::Char('t') => self.next_theme(),
            KeyCode::Char('[') => self.step(false),
            KeyCode::Char(']') => self.step(true),
            _ => {}
        }
    }

    /// A key for the page in sight. Whether the page used it.
    fn view_key(&mut self, key: KeyEvent) -> bool {
        let origin = self.here();
        let cx = self.world.cx();
        let act = self
            .tabs
            .get_mut(self.at)
            .and_then(|tab| tab.stack.last_mut())
            .map_or(Act::Pass, |view| view.key(key, &cx));
        let used = !matches!(act, Act::Pass);
        self.apply(act, origin);
        used
    }

    /// A key while the command's terminal is in sight. Whether it was used.
    fn job_key(&mut self, key: KeyEvent) -> bool {
        let page = isize::try_from(self.pane.height.saturating_sub(4).max(1)).unwrap_or(10);
        let Some(job) = &mut self.job else {
            self.job_shown = false;
            return false;
        };
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if job.term.state == State::Running {
            match key.code {
                KeyCode::Char('o') if ctrl(key) => self.job_shown = false,
                KeyCode::Char('x') if ctrl(key) => self.ask_stop(),
                KeyCode::PageUp if shift => job.term.scroll(page),
                KeyCode::PageDown if shift => job.term.scroll(page.saturating_neg()),
                _ => job.term.key(key),
            }
            return true;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('q') => {
                self.job_shown = false;
            }
            KeyCode::Char('o') if ctrl(key) => self.job_shown = false,
            KeyCode::Char('y') => {
                self.out.copy = Some(job.term.text());
                self.say("Copied what it wrote", Tone::Good);
            }
            KeyCode::Up | KeyCode::Char('k') => job.term.scroll(1),
            KeyCode::Down | KeyCode::Char('j') => job.term.scroll(-1),
            KeyCode::PageUp => job.term.scroll(page),
            KeyCode::PageDown | KeyCode::Char(' ') => job.term.scroll(page.saturating_neg()),
            KeyCode::Home | KeyCode::Char('g') => job.term.scroll(isize::MAX / 2),
            KeyCode::End | KeyCode::Char('G') => job.term.scroll(isize::MIN / 2),
            _ => return false,
        }
        true
    }

    /// The keys that mean the same on every page. Whether this was one.
    fn global(&mut self, key: KeyEvent) -> bool {
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char(digit @ '1'..='9') if !ctrl(key) && !alt => {
                let at = digit.to_digit(10).and_then(|n| usize::try_from(n).ok()).unwrap_or(1);
                self.go(at.saturating_sub(1));
            }
            KeyCode::Tab => self.step(true),
            KeyCode::BackTab => self.step(false),
            KeyCode::Char('?') => self.help(),
            KeyCode::Char(':') => self.open_palette(),
            KeyCode::Char('k' | 'p') if ctrl(key) => self.open_palette(),
            KeyCode::Char('q') if !ctrl(key) => self.ask_quit(),
            KeyCode::Char('c') if ctrl(key) => self.ask_quit(),
            KeyCode::Char('o') if ctrl(key) => {
                if self.job.is_some() {
                    self.job_shown = !self.job_shown;
                } else {
                    self.say("No command has run yet", Tone::Plain);
                }
            }
            KeyCode::Char('l') if ctrl(key) => {}
            _ => return false,
        }
        true
    }

    fn paste(&mut self, text: &str) {
        if let Some((sheet, _)) = &mut self.sheet {
            sheet.paste(text);
        } else if self.job_shown {
            if let Some(job) = self.job.as_mut().filter(|job| job.term.state == State::Running) {
                job.term.paste(text);
            }
        } else if let Some(view) = self.tabs.get_mut(self.at).and_then(|tab| tab.stack.last_mut())
            && view.typing()
        {
            view.paste(text);
        }
    }

    fn wheel(&mut self, down: bool) {
        if let Some((sheet, _)) = &mut self.sheet {
            sheet.wheel(down);
        } else if self.job_shown {
            if let Some(job) = &mut self.job {
                job.term.scroll(if down { -3 } else { 3 });
            }
        } else if let Some(view) = self.tabs.get_mut(self.at).and_then(|tab| tab.stack.last_mut()) {
            view.wheel(down);
        }
    }

    fn click(&mut self, x: u16, y: u16) {
        if self.sheet.is_some() {
            return;
        }
        if y == 0 {
            if let Some(&(_, _, at)) =
                self.spots.iter().find(|(from, to, _)| (*from..*to).contains(&x))
            {
                self.go(at);
            } else if (self.job_spot.0..self.job_spot.1).contains(&x) && self.job.is_some() {
                self.job_shown = !self.job_shown;
            }
            return;
        }
        if self.job_shown || !self.pane.contains((x, y).into()) {
            return;
        }
        let origin = self.here();
        let cx = self.world.cx();
        let act = self
            .tabs
            .get_mut(self.at)
            .and_then(|tab| tab.stack.last_mut())
            .map_or(Act::None, |view| view.click(x, y, &cx));
        self.apply(act, origin);
    }

    /// Takes in what happened off the screen: the command's output and end,
    /// and what the pages were waiting for. Whether there was any news.
    pub(super) fn tick(&mut self) -> bool {
        let mut news = false;
        let mut ended = None;
        if let Some(job) = &mut self.job {
            news |= job.term.pump();
            if let State::Ended(code) = job.term.state
                && !job.told
            {
                job.told = true;
                ended = Some((job.run.title.clone(), job.run.tag, job.run.party, job.origin, code));
            }
        }
        if let Some((title, tag, party, origin, code)) = ended {
            let stopped = self.job.as_ref().is_some_and(|job| job.term.stopped);
            self.world.running = None;
            match code {
                Some(0) => {
                    self.say(format!("{title}: done"), Tone::Good);
                    if party && self.world.motion {
                        self.party = Some(Instant::now());
                    }
                }
                _ if stopped => self.say(format!("{title}: stopped"), Tone::Warn),
                Some(code) => {
                    // Its last words usually say why.
                    let last = self.job.as_ref().map_or_default(|job| job.term.last_line());
                    let why = if last.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", clip(&last, 60))
                    };
                    self.say(format!("{title}: exit code {code}{why}"), Tone::Bad);
                }
                None => self.say(format!("{title}: ended by a signal"), Tone::Bad),
            }
            // A quiet command that failed has something to say after all.
            if code != Some(0) && !stopped && self.job.as_ref().is_some_and(|job| job.run.quiet) {
                self.job_shown = true;
            }
            // Whatever it did, the machine may look different now.
            self.refresh();
            self.answer(&Reply::Ran(tag, code), origin);
            news = true;
        }
        for tab in 0..self.tabs.len() {
            let mut depth = 0;
            while depth < self.tabs.get(tab).map_or(0, |tab| tab.stack.len()) {
                let cx = self.world.cx();
                let act = self
                    .tabs
                    .get_mut(tab)
                    .and_then(|tab| tab.stack.get_mut(depth))
                    .map_or(Act::None, |view| view.tick(&cx));
                if !matches!(act, Act::None | Act::Pass) {
                    news = true;
                    self.apply(act, Origin::View(tab, depth));
                }
                depth = depth.saturating_add(1);
            }
        }
        let lasts = |tone| if tone == Tone::Bad { 9 } else { 4 };
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, tone, since)| since.elapsed() > Duration::from_secs(lasts(*tone)))
        {
            self.toast = None;
            news = true;
        }
        if self.party.is_some_and(|since| since.elapsed() > art::PARTY) {
            self.party = None;
            news = true;
        }
        news
    }

    /// How long the loop may wait before it looks again.
    pub(super) fn pace(&self) -> Duration {
        let busy = self.tabs.iter().flat_map(|tab| &tab.stack).any(|view| view.busy());
        let millis = if self.party.is_some() || (self.running() && self.job_shown) {
            33
        } else if self.running() || busy || self.world.looking {
            90
        } else if self.toast.is_some() {
            250
        } else {
            500
        };
        Duration::from_millis(millis)
    }

    /// Draws all of it.
    pub(super) fn draw(&mut self, f: &mut Frame<'_>) {
        let area = f.area();
        f.render_widget(Block::new().style(Style::new().bg(theme::back()).fg(theme::text())), area);
        if area.width < SMALLEST.0 || area.height < SMALLEST.1 {
            let text = Paragraph::new("stockpot needs a bigger window")
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true });
            f.render_widget(text, area);
            return;
        }
        let rows = [
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ];
        let [bar, crumb, pane, foot] = Layout::vertical(rows).areas(area);
        self.pane = pane;
        self.draw_bar(f, bar);
        self.draw_crumb(f, crumb);
        if self.job_shown && self.job.is_some() {
            self.draw_job(f, pane);
        } else {
            let cx = self.world.cx();
            if let Some(view) = self.tabs.get_mut(self.at).and_then(|tab| tab.stack.last_mut()) {
                view.draw(f, pane, &cx);
            }
        }
        self.draw_foot(f, foot);
        if let Some(since) = self.party {
            art::confetti(f.buffer_mut(), pane, since.elapsed());
        }
        if let Some((sheet, _)) = &mut self.sheet {
            sheet.draw(f, area);
        }
    }

    /// The running command's name for the top row, and its colour.
    fn job_chip(&self) -> Vec<Span<'static>> {
        let Some(job) = &self.job else { return vec![faint("stockpot ")] };
        let title = clip(&job.run.title, 26);
        match job.term.state {
            State::Running => vec![
                toned(spinner(self.world.started.elapsed()), Tone::Warn),
                toned(format!(" {title} {}", elapsed(job.term.took())), Tone::Warn),
                faint(" ^o "),
            ],
            State::Ended(Some(0)) => vec![toned(format!("✓ {title}"), Tone::Good), faint(" ^o ")],
            State::Ended(_) => vec![toned(format!("✗ {title}"), Tone::Bad), faint(" ^o ")],
        }
    }

    fn draw_bar(&mut self, f: &mut Frame<'_>, area: Rect) {
        let cx = self.world.cx();
        let chip = self.job_chip();
        let chip_width: usize = chip.iter().map(|span| cells(&span.content)).sum();
        // A command's chip keeps its room. The name alone gives way to the tabs.
        let kept = if self.job.is_some() { chip_width.saturating_add(1) } else { 0 };
        let room = usize::from(area.width).saturating_sub(kept);
        let badges: Vec<Option<(String, Tone)>> =
            self.tabs.iter().map(|tab| tab.badge(&cx)).collect();
        // Numbers and names when they fit, else the names, else only the tab
        // in sight is spelled out, else numbers alone.
        let label = |at: usize, tab: &Tab, wide: u8| {
            let number = at.saturating_add(1);
            match wide {
                3 => format!(" {number} {} ", tab.name),
                2 => format!(" {} ", tab.name),
                1 if at == self.at => format!(" {number} {} ", tab.name),
                _ => format!(" {number} "),
            }
        };
        let needs = |wide: u8| -> usize {
            self.tabs
                .iter()
                .enumerate()
                .map(|(at, tab)| {
                    let badge = badges.get(at).and_then(Option::as_ref);
                    let badge = badge.map_or(0, |(text, _)| cells(text).saturating_add(1));
                    cells(&label(at, tab, wide)).saturating_add(badge)
                })
                .sum()
        };
        let wide = [3, 2, 1, 0].into_iter().find(|wide| needs(*wide) <= room).unwrap_or(0);
        let mut spans = Vec::new();
        let mut x = area.x;
        self.spots.clear();
        for (at, tab) in self.tabs.iter().enumerate() {
            let text = label(at, tab, wide);
            let width = u16::try_from(cells(&text)).unwrap_or(u16::MAX);
            self.spots.push((x, x.saturating_add(width), at));
            x = x.saturating_add(width);
            let style = if at == self.at {
                Style::new().fg(theme::back()).bg(theme::hue(at)).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(theme::muted())
            };
            spans.push(Span::styled(text, style));
            if let Some((text, tone)) = badges.get(at).and_then(Option::as_ref) {
                let text = format!("{text} ");
                x = x.saturating_add(u16::try_from(cells(&text)).unwrap_or(0));
                spans.push(Span::styled(text, Style::new().fg(draw::tone(*tone))));
            }
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
        let chip_width = u16::try_from(chip_width).unwrap_or(area.width).min(area.width);
        let right = Rect { x: area.right().saturating_sub(chip_width), width: chip_width, ..area };
        self.job_spot = (right.x, right.right());
        if right.x >= x {
            f.render_widget(Paragraph::new(Line::from(chip)), right);
        }
    }

    fn draw_crumb(&self, f: &mut Frame<'_>, area: Rect) {
        let mut spans = vec![Span::raw(" ")];
        let titles: Vec<String> = if self.job_shown && self.job.is_some() {
            let title = self.job.as_ref().map_or_else(String::new, |job| job.run.title.clone());
            vec!["Command".to_owned(), title]
        } else {
            self.tabs
                .get(self.at)
                .map_or_default(|tab| tab.stack.iter().map(|view| view.title()).collect())
        };
        let last = titles.len().saturating_sub(1);
        for (at, title) in titles.into_iter().enumerate() {
            if at > 0 {
                spans.push(faint(" › "));
            }
            spans.push(if at == last { strong(title) } else { muted(title) });
        }
        let mut right = Vec::new();
        if self.world.offline {
            right.push(draw::chip("offline", Tone::Warn));
            right.push(Span::raw(" "));
        }
        if self.world.looking {
            right.push(draw::accent(spinner(self.world.started.elapsed())));
            right.push(muted(" looking "));
        }
        let dir = self.world.dir.file_name().map_or_else(
            || self.world.dir.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        right.push(faint(format!("{} ", clip(&dir, 24))));
        let right_width: usize = right.iter().map(|span| cells(&span.content)).sum();
        let left_width: usize = spans.iter().map(|span| cells(&span.content)).sum();
        f.render_widget(Paragraph::new(Line::from(spans)), area);
        if left_width.saturating_add(right_width).saturating_add(2) <= usize::from(area.width) {
            f.render_widget(Paragraph::new(Line::from(right)).alignment(Alignment::Right), area);
        }
    }

    fn draw_job(&mut self, f: &mut Frame<'_>, pane: Rect) {
        let covered = self.sheet.is_some();
        let Some(job) = &mut self.job else { return };
        let (head, body) = top(pane, 2);
        job.term.resize(body.height, body.width);
        let took = elapsed(job.term.took());
        let mut status = match job.term.state {
            State::Running => vec![
                toned(spinner(self.world.started.elapsed()), Tone::Warn),
                toned(format!(" running {took} "), Tone::Warn),
            ],
            State::Ended(Some(0)) => vec![toned(format!("✓ done in {took} "), Tone::Good)],
            State::Ended(Some(code)) => {
                vec![toned(format!("✗ exit code {code} after {took} "), Tone::Bad)]
            }
            State::Ended(None) => vec![toned(format!("✗ stopped after {took} "), Tone::Bad)],
        };
        if job.term.scrolled() {
            status.insert(0, muted("scrolled back · "));
        }
        let status_width: usize = status.iter().map(|span| cells(&span.content)).sum();
        let room = usize::from(head.width).saturating_sub(status_width.saturating_add(4));
        let line = Line::from(vec![draw::accent(" $ "), plain(clip(&job.line, room))]);
        let rule = Line::from(faint("─".repeat(usize::from(head.width))));
        f.render_widget(Paragraph::new(vec![line, rule]), head);
        let (first, _) = top(head, 1);
        f.render_widget(Paragraph::new(Line::from(status)).alignment(Alignment::Right), first);
        let focus = job.term.state == State::Running && !covered;
        job.term.draw(f.buffer_mut(), body, focus);
    }

    /// The keys of what is in sight, for the bottom row.
    fn hints(&self) -> Vec<Hint> {
        if self.job_shown
            && let Some(job) = &self.job
        {
            return if job.term.state == State::Running {
                vec![
                    hint("keys", "go to the command"),
                    hint("ctrl-o", "hide"),
                    hint("ctrl-x", "stop"),
                    hint("shift-pgup", "scroll"),
                ]
            } else {
                vec![hint("enter", "back"), hint("y", "copy what it wrote"), hint("↑↓", "scroll")]
            };
        }
        let cx = self.world.cx();
        let mut hints = self
            .tabs
            .get(self.at)
            .and_then(|tab| tab.stack.last())
            .map_or_default(|view| view.hints(&cx));
        if self.depth(self.at) > 0 && !hints.iter().any(|hint| hint.keys == "esc") {
            hints.push(hint("esc", "back"));
        }
        hints
    }

    fn draw_foot(&self, f: &mut Frame<'_>, area: Rect) {
        if let Some((text, tone, _)) = &self.toast {
            let line = Line::from(vec![
                Span::raw(" "),
                toned(draw::mark(*tone), *tone),
                Span::raw(" "),
                toned(clip(text, usize::from(area.width).saturating_sub(4)), *tone),
            ]);
            f.render_widget(Paragraph::new(line), area);
            return;
        }
        let everywhere = [("?", "keys"), (":", "commands"), ("q", "quit")];
        let mut right = Vec::new();
        for (name, does) in everywhere {
            right.push(key_span(name));
            right.push(muted(format!(" {does}  ")));
        }
        let right_width: usize = right.iter().map(|span| cells(&span.content)).sum();
        let wide = usize::from(area.width);
        let room = if wide > right_width.saturating_add(24) {
            wide.saturating_sub(right_width).saturating_sub(2)
        } else {
            wide
        };
        let mut left = vec![Span::raw(" ")];
        let mut used = 1_usize;
        for hint in self.hints() {
            let width = cells(hint.keys).saturating_add(cells(&hint.does)).saturating_add(3);
            if used.saturating_add(width) > room {
                break;
            }
            used = used.saturating_add(width);
            left.push(key_span(hint.keys));
            left.push(muted(format!(" {}  ", hint.does)));
        }
        f.render_widget(Paragraph::new(Line::from(left)), area);
        if room < wide {
            f.render_widget(Paragraph::new(Line::from(right)).alignment(Alignment::Right), area);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, path::Path, rc::Rc};

    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::ui::{
        tabs,
        view::{Pick, View},
    };

    /// What a test page was told, to look at afterwards.
    #[derive(Default)]
    struct Seen {
        keys: Vec<KeyCode>,
        replies: Vec<Reply>,
        shown: usize,
    }

    /// A page that does as its keys say.
    struct Page {
        name: &'static str,
        seen: Rc<RefCell<Seen>>,
        typing: bool,
    }

    impl Page {
        fn boxed(name: &'static str) -> (Box<dyn View>, Rc<RefCell<Seen>>) {
            let seen = Rc::new(RefCell::new(Seen::default()));
            (Box::new(Self { name, seen: Rc::clone(&seen), typing: false }), seen)
        }
    }

    impl View for Page {
        fn title(&self) -> String {
            self.name.to_owned()
        }

        fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
            vec![hint("x", "open another")]
        }

        fn draw(&mut self, f: &mut Frame<'_>, area: Rect, _cx: &Cx<'_>) {
            f.render_widget(Paragraph::new(format!("page {}", self.name)), area);
        }

        fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
            self.seen.borrow_mut().keys.push(key.code);
            if self.typing {
                if key.code == KeyCode::Enter {
                    self.typing = false;
                }
                return Act::Redraw;
            }
            match key.code {
                KeyCode::Char('x') => Act::Push(Self::boxed("inner").0),
                KeyCode::Char('/') => {
                    self.typing = true;
                    Act::Redraw
                }
                KeyCode::Char('a') => Act::Ask(Ask {
                    title: "Go?".into(),
                    lines: vec!["one thing".into()],
                    risk: Risk::Changes,
                    yes: "Go".into(),
                    word: None,
                    tag: "page.go",
                }),
                KeyCode::Char('c') => Act::Pick(Pick {
                    title: "Which?".into(),
                    choices: vec!["one".into(), "two".into()],
                    at: 0,
                    tag: "page.which",
                }),
                KeyCode::Char('s') => Act::Run(Run {
                    title: "say hi".into(),
                    program: Some("/bin/sh".into()),
                    args: vec!["-c".into(), "echo hi from the pot".into()],
                    tag: "page.ran",
                    party: true,
                    ..Run::default()
                }),
                KeyCode::Char('w') => Act::Run(Run {
                    title: "wait".into(),
                    program: Some("/bin/sh".into()),
                    args: vec!["-c".into(), "read line; echo got $line".into()],
                    tag: "page.ran",
                    ..Run::default()
                }),
                KeyCode::Char('d') => Act::Go("two"),
                KeyCode::Char('z') => Act::Pop,
                _ => Act::Pass,
            }
        }

        fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
            self.seen.borrow_mut().replies.push(reply.clone());
            Act::None
        }

        fn shown(&mut self, _cx: &Cx<'_>) -> Act {
            let mut seen = self.seen.borrow_mut();
            seen.shown = seen.shown.saturating_add(1);
            Act::None
        }

        fn typing(&self) -> bool {
            self.typing
        }

        fn commands(&self) -> Vec<(String, String)> {
            vec![("Open another".into(), "a page on top of this one".into())]
        }

        fn command(&mut self, _index: usize, _cx: &Cx<'_>) -> Act {
            Act::Push(Self::boxed("from the palette").0)
        }
    }

    fn tab(id: &'static str, name: &'static str) -> (Tab, Rc<RefCell<Seen>>) {
        let (page, seen) = Page::boxed(name);
        let tab = Tab {
            id,
            name,
            brief: "a tab",
            about: "about it",
            also: &["alias"],
            stack: vec![page],
        };
        (tab, seen)
    }

    fn shell() -> (Shell, Rc<RefCell<Seen>>, Rc<RefCell<Seen>>) {
        let (one, first) = tab("one", "One");
        let (two, second) = tab("two", "Two");
        let (three, _) = tab("software", "Software");
        let world = World::new(Path::new("/tmp").into(), "/bin/false".into(), true, true);
        let mut shell = Shell::new(world, vec![one, two, three]);
        shell.world.looking = false;
        (shell, first, second)
    }

    fn press(shell: &mut Shell, code: KeyCode) {
        shell.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn chord(shell: &mut Shell, c: char) {
        shell.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    fn type_in(shell: &mut Shell, text: &str) {
        for c in text.chars() {
            press(shell, KeyCode::Char(c));
        }
    }

    fn drawn(shell: &mut Shell, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| shell.draw(f)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect::<String>())
            .map(|row| row.trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Waits for the command to end, as the loop would.
    fn finish(shell: &mut Shell) {
        for _ in 0..400 {
            shell.tick();
            if !shell.running() && shell.job.as_ref().is_none_or(|job| job.told) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the command never ended");
    }

    fn titles(shell: &Shell) -> Vec<String> {
        shell.tabs[shell.at].stack.iter().map(|view| view.title()).collect()
    }

    #[test]
    fn numbers_and_tab_go_between_tabs() {
        let (mut shell, first, second) = shell();
        assert_eq!((shell.at, first.borrow().shown), (0, 1));
        press(&mut shell, KeyCode::Char('2'));
        assert_eq!((shell.at, second.borrow().shown), (1, 1));
        press(&mut shell, KeyCode::Tab);
        assert_eq!(shell.at, 2);
        press(&mut shell, KeyCode::Tab);
        assert_eq!(shell.at, 0);
        press(&mut shell, KeyCode::BackTab);
        assert_eq!(shell.at, 2);
        press(&mut shell, KeyCode::Char('9'));
        assert_eq!(shell.at, 2, "there is no ninth tab here");
        // None of these reached a page.
        assert!(first.borrow().keys.is_empty() && second.borrow().keys.is_empty());
        let text = drawn(&mut shell, 80, 12);
        assert!(text.starts_with(" 1 One  2 Two  3 Software"), "{text}");
        assert!(text.contains("page Software"), "{text}");
    }

    #[test]
    fn a_tab_goes_by_its_names() {
        let (shell, ..) = shell();
        assert_eq!(tabs::named(&shell.tabs, "TWO"), Some(1));
        assert_eq!(tabs::named(&shell.tabs, "software"), Some(2));
        assert_eq!(tabs::named(&shell.tabs, "alias"), Some(0));
        assert_eq!(tabs::named(&shell.tabs, "nope"), None);
    }

    #[test]
    fn pages_stack_and_esc_leads_back() {
        let (mut shell, first, _) = shell();
        press(&mut shell, KeyCode::Char('x'));
        press(&mut shell, KeyCode::Char('x'));
        assert_eq!(titles(&shell), ["One", "inner", "inner"]);
        assert!(drawn(&mut shell, 80, 12).contains(" One › inner › inner"));
        press(&mut shell, KeyCode::Esc);
        assert_eq!(titles(&shell), ["One", "inner"]);
        // Its own number leads back to the tab's first page.
        press(&mut shell, KeyCode::Char('2'));
        press(&mut shell, KeyCode::Char('1'));
        assert_eq!(titles(&shell), ["One", "inner"], "coming back keeps the place");
        press(&mut shell, KeyCode::Char('1'));
        assert_eq!(titles(&shell), ["One"]);
        // Esc on a first page stays, and never quits.
        press(&mut shell, KeyCode::Esc);
        assert_eq!(titles(&shell), ["One"]);
        assert!(!shell.out.quit);
        assert_eq!(first.borrow().shown, 2, "told when it came back into sight");
    }

    #[test]
    fn a_page_closes_itself_and_what_lies_on_it() {
        let (mut shell, ..) = shell();
        press(&mut shell, KeyCode::Char('x'));
        press(&mut shell, KeyCode::Char('x'));
        shell.apply(Act::Pop, Origin::View(0, 1));
        assert_eq!(titles(&shell), ["One"]);
        shell.apply(Act::Pop, Origin::View(0, 0));
        assert_eq!(titles(&shell), ["One"], "a first page cannot close");
    }

    #[test]
    fn a_sheet_takes_every_key_and_answers_who_asked() {
        let (mut shell, first, second) = shell();
        press(&mut shell, KeyCode::Char('a'));
        assert!(drawn(&mut shell, 80, 20).contains("Go?"));
        press(&mut shell, KeyCode::Char('2'));
        assert_eq!(shell.at, 0, "a number is no way past a question");
        press(&mut shell, KeyCode::Char('y'));
        assert_eq!(first.borrow().replies, [Reply::Yes("page.go")]);
        assert_eq!(second.borrow().replies, []);
        press(&mut shell, KeyCode::Char('c'));
        press(&mut shell, KeyCode::Down);
        press(&mut shell, KeyCode::Enter);
        assert_eq!(first.borrow().replies.last(), Some(&Reply::Picked("page.which", 1)));
        press(&mut shell, KeyCode::Char('a'));
        press(&mut shell, KeyCode::Esc);
        assert_eq!(first.borrow().replies.last(), Some(&Reply::No("page.go")));
    }

    #[test]
    fn a_page_that_takes_text_gets_the_letters() {
        let (mut shell, first, _) = shell();
        press(&mut shell, KeyCode::Char('/'));
        type_in(&mut shell, "2q?:");
        press(&mut shell, KeyCode::Tab);
        assert_eq!(shell.at, 0);
        assert!(shell.sheet.is_none() && !shell.out.quit);
        assert_eq!(first.borrow().keys.len(), 6);
        press(&mut shell, KeyCode::Enter);
        press(&mut shell, KeyCode::Char('2'));
        assert_eq!(shell.at, 1);
    }

    #[test]
    fn what_a_page_passes_falls_through() {
        let (mut shell, first, _) = shell();
        press(&mut shell, KeyCode::Char('r'));
        assert!(shell.out.refresh && shell.world.looking);
        let before = theme::now().name;
        press(&mut shell, KeyCode::Char('t'));
        assert_ne!(theme::now().name, before);
        assert!(shell.out.look_changed);
        theme::pick(before);
        press(&mut shell, KeyCode::Char(']'));
        assert_eq!(shell.at, 1);
        press(&mut shell, KeyCode::Char('['));
        assert_eq!(shell.at, 0);
        assert_eq!(
            first.borrow().keys,
            [KeyCode::Char('r'), KeyCode::Char('t'), KeyCode::Char(']')]
        );
    }

    #[test]
    fn q_quits_and_asks_first_while_a_command_runs() {
        let (mut shell, ..) = shell();
        press(&mut shell, KeyCode::Char('w'));
        assert!(shell.running() && shell.job_shown);
        // In the command's terminal q is a letter for the command.
        press(&mut shell, KeyCode::Char('q'));
        assert!(!shell.out.quit && shell.sheet.is_none());
        chord(&mut shell, 'o');
        assert!(!shell.job_shown);
        press(&mut shell, KeyCode::Char('q'));
        assert!(drawn(&mut shell, 80, 20).contains("Quit while a command runs?"));
        press(&mut shell, KeyCode::Char('n'));
        assert!(!shell.out.quit);
        press(&mut shell, KeyCode::Char('q'));
        press(&mut shell, KeyCode::Char('y'));
        assert!(shell.out.quit);

        let (mut shell, ..) = self::shell();
        press(&mut shell, KeyCode::Char('q'));
        assert!(shell.out.quit, "with nothing running there is nothing to ask");
    }

    #[test]
    fn a_command_runs_inside_and_its_page_hears_the_end() {
        let (mut shell, first, _) = shell();
        drawn(&mut shell, 80, 20);
        press(&mut shell, KeyCode::Char('s'));
        assert_eq!(shell.world.running.as_deref(), Some("say hi"));
        finish(&mut shell);
        let text = drawn(&mut shell, 80, 20);
        assert!(text.contains(" Command › say hi"), "{text}");
        assert!(text.contains("$ sh -c 'echo hi from the pot'"), "{text}");
        assert!(text.contains("hi from the pot") && text.contains("✓ done in"), "{text}");
        assert!(text.contains("say hi: done"), "{text}");
        assert_eq!(first.borrow().replies, [Reply::Ran("page.ran", Some(0))]);
        assert!(shell.out.refresh && shell.party.is_some() && shell.world.running.is_none());
        // What it wrote can be copied, and the page closed and looked at again.
        press(&mut shell, KeyCode::Char('y'));
        assert!(shell.out.copy.as_deref().is_some_and(|text| text.contains("hi from the pot")));
        press(&mut shell, KeyCode::Enter);
        assert!(!shell.job_shown && drawn(&mut shell, 80, 20).contains("page One"));
        chord(&mut shell, 'o');
        assert!(shell.job_shown);
        press(&mut shell, KeyCode::Char('2'));
        assert!(!shell.job_shown && shell.at == 1);
    }

    #[test]
    fn a_command_is_answered_from_the_screen() {
        let (mut shell, first, _) = shell();
        press(&mut shell, KeyCode::Char('w'));
        type_in(&mut shell, "2 pots");
        assert_eq!(shell.at, 0, "the number went to the command");
        press(&mut shell, KeyCode::Enter);
        finish(&mut shell);
        assert!(drawn(&mut shell, 80, 20).contains("got 2 pots"));
        assert_eq!(first.borrow().replies, [Reply::Ran("page.ran", Some(0))]);
    }

    #[test]
    fn one_command_at_a_time_and_stopping_asks() {
        let (mut shell, first, _) = shell();
        press(&mut shell, KeyCode::Char('w'));
        chord(&mut shell, 'o');
        press(&mut shell, KeyCode::Char('s'));
        assert_eq!(first.borrow().replies, [Reply::Ran("page.ran", None)]);
        assert!(drawn(&mut shell, 100, 20).contains("wait is still running"));
        chord(&mut shell, 'o');
        chord(&mut shell, 'x');
        assert!(drawn(&mut shell, 100, 20).contains("Stop this command?"));
        // What cannot be undone starts on cancel.
        press(&mut shell, KeyCode::Enter);
        assert!(shell.running());
        chord(&mut shell, 'x');
        press(&mut shell, KeyCode::Char('y'));
        finish(&mut shell);
        assert!(drawn(&mut shell, 100, 20).contains("wait: stopped"));
        assert_eq!(first.borrow().replies.len(), 2);
    }

    #[test]
    fn a_command_that_cannot_start_says_so() {
        let (mut shell, first, _) = shell();
        let run =
            Run { program: Some("/no/such/program".into()), tag: "page.ran", ..Run::default() };
        shell.apply(Act::Run(run), Origin::View(0, 0));
        assert!(shell.job.is_none());
        assert!(drawn(&mut shell, 100, 20).contains("Cannot start /no/such/program"));
        assert_eq!(first.borrow().replies, [Reply::Ran("page.ran", None)]);
    }

    #[test]
    fn a_quiet_command_stays_out_of_sight_unless_it_fails() {
        let (mut shell, first, _) = shell();
        let quiet = |script: &str| Run {
            title: "tidy".into(),
            program: Some("/bin/sh".into()),
            args: vec!["-c".into(), script.into()],
            tag: "page.ran",
            quiet: true,
            ..Run::default()
        };
        shell.apply(Act::Run(quiet("echo fine")), Origin::View(0, 0));
        assert!(shell.running() && !shell.job_shown);
        finish(&mut shell);
        assert!(!shell.job_shown);
        assert!(drawn(&mut shell, 100, 20).contains("tidy: done"));

        shell.apply(Act::Run(quiet("echo it broke; exit 3")), Origin::View(0, 0));
        finish(&mut shell);
        assert!(shell.job_shown, "a failure is shown");
        let text = drawn(&mut shell, 100, 20);
        assert!(text.contains("it broke"), "{text}");
        assert_eq!(
            first.borrow().replies,
            [Reply::Ran("page.ran", Some(0)), Reply::Ran("page.ran", Some(3))]
        );
    }

    #[test]
    fn the_palette_goes_places_and_opens_commands() {
        let (mut shell, ..) = shell();
        press(&mut shell, KeyCode::Char(':'));
        let text = drawn(&mut shell, 100, 30);
        assert!(text.contains("Commands") && text.contains("Open another"), "{text}");
        type_in(&mut shell, "two");
        press(&mut shell, KeyCode::Enter);
        assert_eq!(shell.at, 1);
        chord(&mut shell, 'k');
        type_in(&mut shell, "open another");
        press(&mut shell, KeyCode::Enter);
        assert_eq!(titles(&shell), ["Two", "from the palette"]);
        // A command of the catalogue opens as a page on its own tab.
        press(&mut shell, KeyCode::Char(':'));
        type_in(&mut shell, "restock --plan");
        press(&mut shell, KeyCode::Enter);
        assert_eq!(shell.at, 2);
        assert_eq!(titles(&shell).len(), 2);
        assert!(drawn(&mut shell, 100, 30).contains("$ stockpot restock --plan"));
        press(&mut shell, KeyCode::Char(':'));
        press(&mut shell, KeyCode::Esc);
        assert!(shell.sheet.is_none());
    }

    #[test]
    fn a_typed_command_runs_and_a_screen_inside_the_screen_does_not() {
        let (mut shell, ..) = shell();
        shell.own(&Reply::Text("shell.run", "stockpot ui".into()));
        assert!(shell.job.is_none());
        shell.own(&Reply::Text("shell.run", "  ".into()));
        assert!(shell.job.is_none());
        shell.own(&Reply::Text("shell.run", "stockpot shuck logs 'a b'".into()));
        let job = shell.job.as_ref().unwrap();
        assert_eq!(job.run.args, ["shuck", "logs", "a b"]);
        assert_eq!(job.line, "stockpot shuck logs 'a b'");
        finish(&mut shell);
    }

    #[test]
    fn help_and_welcome_are_sheets() {
        let (mut shell, ..) = shell();
        press(&mut shell, KeyCode::Char('?'));
        let text = drawn(&mut shell, 100, 40);
        assert!(text.contains("ON THIS PAGE") && text.contains("open another"), "{text}");
        assert!(text.contains("EVERYWHERE"), "{text}");
        press(&mut shell, KeyCode::Esc);
        assert!(shell.sheet.is_none() && !shell.out.welcomed);
        shell.welcome();
        assert!(drawn(&mut shell, 100, 40).contains("Welcome to stockpot"));
        press(&mut shell, KeyCode::Enter);
        assert!(shell.out.welcomed);
    }

    #[test]
    fn a_narrow_window_shortens_the_tabs_and_a_tiny_one_says_so() {
        let names = [
            ("one", "Home"),
            ("two", "Software"),
            ("three", "Hardware"),
            ("four", "Backups"),
            ("five", "Station"),
            ("six", "Claude"),
            ("seven", "Repos"),
            ("eight", "Time"),
            ("nine", "Drops"),
        ];
        let tabs = names.map(|(id, name)| tab(id, name).0).into();
        let world = World::new(Path::new("/tmp").into(), "/bin/false".into(), true, true);
        let mut shell = Shell::new(world, tabs);
        let text = drawn(&mut shell, 110, 10);
        assert!(text.starts_with(" 1 Home  2 Software  3 Hardware "), "{text}");
        let bar = text.lines().next().unwrap();
        assert!(bar.contains(" 9 Drops ") && bar.ends_with("stockpot"), "{text}");
        let text = drawn(&mut shell, 80, 10);
        let all = " Home  Software  Hardware  Backups  Station  Claude  Repos  Time  Drops";
        assert_eq!(text.lines().next().unwrap(), all, "the names alone, and all of them");
        press(&mut shell, KeyCode::Char('3'));
        let text = drawn(&mut shell, 60, 10);
        assert!(text.starts_with(" 1  2  3 Hardware  4  5  6  7  8  9"), "{text}");
        let text = drawn(&mut shell, 34, 10);
        assert!(text.starts_with(" 1  2  3  4  5  6  7  8  9"), "{text}");
        let tiny = drawn(&mut shell, 20, 5);
        assert!(tiny.contains("stockpot needs a") && tiny.contains("bigger window"), "{tiny}");
        for (width, height) in [(34, 8), (60, 9), (200, 60)] {
            drawn(&mut shell, width, height);
        }
    }

    #[test]
    fn the_mouse_picks_a_tab() {
        let (mut shell, ..) = shell();
        drawn(&mut shell, 80, 12);
        let (from, _, at) = shell.spots[1];
        shell.click(from + 1, 0);
        assert_eq!((shell.at, at), (1, 1));
    }

    #[test]
    fn a_page_can_send_you_to_another_tab() {
        let (mut shell, ..) = shell();
        press(&mut shell, KeyCode::Char('x'));
        press(&mut shell, KeyCode::Char('d'));
        assert_eq!(shell.at, 1);
        press(&mut shell, KeyCode::Char('1'));
        assert_eq!(titles(&shell), ["One", "inner"]);
    }
}
