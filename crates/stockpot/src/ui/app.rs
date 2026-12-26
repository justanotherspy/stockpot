//! What the screen shows and what a key or a click does to it. Nothing here
//! touches the terminal, so every path can be tested.

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

use garnish::setup::fuzzy;
use ratatui::{
    crossterm::event::{
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
    },
    layout::{Position, Rect},
};

use super::{
    art,
    catalog::{ENTRIES, Entry, How, Kind},
    facts::{self, Step},
    job::{Job, State},
    screen::quoted,
    tools::{HOME, LAPTOP, LINE, SETUP, TOOLS},
};
use crate::{snapshot::Snapshot, theme};

/// How long a message at the bottom stays.
const TOAST: Duration = Duration::from_secs(4);

/// Between frames: sixty a second.
const FRAME: Duration = Duration::from_millis(16);
/// Between frames when nobody has touched a key for a while.
const CALM_FRAME: Duration = Duration::from_millis(66);
/// That while.
const CALM: Duration = Duration::from_secs(30);
/// Between looks at the clock when nothing moves.
const IDLE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Menu,
    /// The options, or what to do next on a tab's own page.
    Form,
    Output,
}

/// A line of text being typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub text: String,
    /// In characters.
    pub cursor: usize,
}

impl Edit {
    fn byte(&self, at: usize) -> usize {
        self.text.char_indices().nth(at).map_or(self.text.len(), |(byte, _)| byte)
    }

    fn insert(&mut self, text: &str) {
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.text.insert_str(self.byte(self.cursor), &text);
        self.cursor += text.chars().count();
    }

    /// Whether the key was one for a line of text.
    fn key(&mut self, key: KeyEvent) -> bool {
        let end = self.text.chars().count();
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('u') if ctrl => *self = Self::default(),
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = end,
            KeyCode::Char('w') if ctrl => {
                let head: String = self.text.chars().take(self.cursor).collect();
                let kept = head.trim_end();
                let kept = kept.rfind(' ').map_or(0, |at| kept.split_at(at).0.chars().count() + 1);
                self.text.replace_range(self.byte(kept)..self.byte(self.cursor), "");
                self.cursor = kept;
            }
            KeyCode::Char(c) if !ctrl => self.insert(&c.to_string()),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.byte(self.cursor));
            }
            KeyCode::Delete if self.cursor < end => {
                self.text.remove(self.byte(self.cursor));
            }
            KeyCode::Backspace | KeyCode::Delete => {}
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(end),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = end,
            _ => return false,
        }
        true
    }
}

/// What an option is set to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    On(bool),
    At(usize),
    Text(Edit),
    Picked(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct Form {
    pub at: usize,
    pub values: Vec<Value>,
}

impl Form {
    fn new(entry: &Entry) -> Self {
        let value = |kind: &Kind| match kind {
            Kind::Switch(_) => Value::On(false),
            Kind::Choice(..) => Value::At(0),
            Kind::Text(_) | Kind::Words | Kind::Message => Value::Text(Edit::default()),
            Kind::Many(..) => Value::Picked(Vec::new()),
        };
        Self { at: 0, values: entry.fields.iter().map(|field| value(&field.kind)).collect() }
    }

    /// The command line these options make, without the program.
    pub fn args(&self, entry: &Entry) -> Vec<String> {
        let mut args: Vec<String> = entry.words.iter().map(ToString::to_string).collect();
        let mut last = Vec::new();
        for (field, value) in entry.fields.iter().zip(&self.values) {
            match (field.kind, value) {
                (Kind::Switch(flag), Value::On(true)) => args.push(flag.to_owned()),
                (Kind::Choice(flag, options), Value::At(at)) if *at > 0 => {
                    args.extend(options.get(*at).map(|option| format!("{flag}={option}")));
                }
                (Kind::Text(flag), Value::Text(edit)) if !edit.text.trim().is_empty() => {
                    args.push(format!("{flag}={}", edit.text.trim()));
                }
                (Kind::Words, Value::Text(edit)) => {
                    last.extend(edit.text.split_whitespace().map(str::to_owned));
                }
                // After `--`, so that no message is taken for a flag or a
                // command of its own.
                (Kind::Message, Value::Text(edit)) if !edit.text.trim().is_empty() => {
                    last.extend(["--".to_owned(), edit.text.trim().to_owned()]);
                }
                (Kind::Many(Some(flag), _), Value::Picked(names)) if !names.is_empty() => {
                    args.push(format!("{flag}={}", names.join(",")));
                }
                (Kind::Many(None, _), Value::Picked(names)) => last.extend(names.iter().cloned()),
                _ => {}
            }
        }
        args.extend(last);
        args
    }

    /// The first option that has to be filled in and is not.
    fn missing(&self, entry: &Entry) -> Option<usize> {
        entry.fields.iter().zip(&self.values).position(|(field, value)| {
            field.required && matches!(value, Value::Text(edit) if edit.text.trim().is_empty())
        })
    }
}

/// Something in front of everything else.
#[derive(Debug)]
pub enum Popup {
    Palette {
        query: Edit,
        at: usize,
    },
    /// `run` is the entry to start on a yes; `None` quits.
    Confirm {
        title: String,
        question: String,
        yes: &'static str,
        run: Option<usize>,
        on_yes: bool,
    },
    Pick {
        names: Vec<String>,
        chosen: Vec<bool>,
        at: usize,
    },
    /// The first visit, page by page.
    Welcome {
        page: usize,
    },
    Help,
}

/// What is under the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Tab(usize),
    Menu,
    /// A row of the menu.
    Row(usize),
    Field(usize),
    Next(usize),
    Run,
    Output,
    Answer(bool),
    Pick(usize),
    Found(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
    Plain,
}

/// Something a page suggests doing.
#[derive(Debug, PartialEq, Eq)]
pub struct Next {
    pub text: String,
    /// The entry that does it, if one can.
    pub entry: Option<usize>,
    pub mark: Tone,
    pub note: String,
}

pub struct App {
    /// What to run: this binary.
    pub exe: PathBuf,
    pub dir: PathBuf,
    /// Which of `TOOLS` is open.
    pub tab: usize,
    /// For each tab the selected row: 0 is its own page, then its commands.
    pub rows: [usize; TOOLS.len()],
    pub focus: Focus,
    pub forms: Vec<Form>,
    pub jobs: HashMap<usize, Job>,
    pub popup: Option<Popup>,
    pub toast: Option<(String, Tone, Instant)>,
    pub snapshot: Option<(Snapshot, Instant)>,
    /// The snapshot is being taken again.
    pub looking: bool,
    /// The plan, why there is none, or nothing yet.
    pub plan: Option<Result<Vec<devup::PlanItem>, String>>,
    pub space: Option<Vec<devup::Space>>,
    /// Disk space is being measured.
    pub sizing: bool,
    /// Which measurement counts: one from before a change is old news.
    pub measure: u64,
    pub steps: Option<Vec<Step>>,
    /// garnish's config, for the status line's own page.
    pub line: Option<Box<garnish::config::Config>>,
    /// Which gallery preset that page shows.
    pub preset: usize,
    /// Which suggestion is selected.
    pub next: usize,
    pub find: Edit,
    pub finding: bool,
    /// An entry to run with the whole terminal, for the loop to pick up.
    pub launch: Option<usize>,
    /// Text for the clipboard, likewise.
    pub copy: Option<String>,
    /// Ask for a new look, likewise.
    pub look: bool,
    /// A command may have changed what the pages show.
    pub changed: bool,
    pub quit: bool,
    /// Kept by the drawing side: where things are, and how far down the menu is.
    pub hits: Vec<(Rect, Hit)>,
    pub menu_top: usize,
    pub output: Rect,
    pub born: Instant,
    /// When the open tab came up.
    pub entered: Instant,
    /// The last key or click.
    pub touched: Instant,
    /// Whether this window has the keyboard.
    pub focused: bool,
    /// Whether things move.
    pub motion: bool,
    /// When confetti was thrown.
    pub party: Option<Instant>,
    /// The theme or the motion was changed, for the loop to keep.
    pub look_changed: bool,
    /// The welcome was seen, likewise.
    pub welcome_seen: bool,
    /// What the status line's page drew last.
    pub gallery: Option<Gallery>,
}

/// The previews on the status line's page. Rendering them reads a config
/// each, too much for every frame.
#[derive(Debug)]
pub struct Gallery {
    /// The moment, the size and the preset it was made for.
    pub key: (u128, u16, u16, usize),
    pub yours: Vec<ratatui::text::Line<'static>>,
    pub presets: Vec<facts::Preset>,
}

impl App {
    pub fn new(exe: PathBuf, dir: PathBuf) -> Self {
        Self {
            exe,
            dir,
            tab: HOME,
            rows: [0; TOOLS.len()],
            focus: Focus::Form,
            forms: ENTRIES.iter().map(Form::new).collect(),
            jobs: HashMap::new(),
            popup: None,
            toast: None,
            snapshot: None,
            looking: true,
            plan: None,
            space: None,
            sizing: false,
            measure: 0,
            steps: None,
            line: None,
            preset: 0,
            next: 0,
            find: Edit::default(),
            finding: false,
            launch: None,
            copy: None,
            look: false,
            changed: false,
            quit: false,
            hits: Vec::new(),
            menu_top: 0,
            output: Rect::default(),
            born: Instant::now(),
            entered: Instant::now(),
            touched: Instant::now(),
            focused: true,
            motion: true,
            party: None,
            look_changed: false,
            welcome_seen: false,
            gallery: None,
        }
    }

    /// The commands on the open tab.
    pub fn commands(&self) -> impl DoubleEndedIterator<Item = (usize, &'static Entry)> + use<> {
        let tab = self.tab;
        ENTRIES.iter().enumerate().filter(move |(_, entry)| entry.section == tab)
    }

    pub fn row(&self) -> usize {
        self.rows.get(self.tab).copied().unwrap_or(0)
    }

    /// The selected command, or `None` on a tab's own page.
    pub fn at(&self) -> Option<usize> {
        self.commands().nth(self.row().checked_sub(1)?).map(|(at, _)| at)
    }

    pub fn entry(&self) -> Option<(usize, &'static Entry)> {
        let at = self.at()?;
        Some((at, ENTRIES.get(at)?))
    }

    pub fn form(&self) -> Option<&Form> {
        self.forms.get(self.at()?)
    }

    fn job(&mut self) -> Option<&mut Job> {
        self.jobs.get_mut(&self.at()?)
    }

    /// Whether disk space has to be measured, which only the laptop's page
    /// needs.
    pub fn wants_space(&self) -> bool {
        self.tab == LAPTOP && self.space.is_none() && !self.sizing && devup::supported()
    }

    pub fn running(&self) -> usize {
        self.jobs.values().filter(|job| job.state == State::Running).count()
    }

    /// Whether something on the screen moves by itself.
    fn busy(&self) -> bool {
        self.looking || self.sizing || self.toast.is_some() || self.running() > 0
    }

    /// How long a frame may stay. Smooth while somebody is here, calmer when
    /// they only look on, and still when they are in another window.
    pub fn pace(&self) -> Duration {
        if self.motion && self.focused {
            let calm = self.touched.elapsed() > CALM && self.party.is_none();
            if calm { CALM_FRAME } else { FRAME }
        } else if self.busy() {
            CALM_FRAME
        } else {
            IDLE
        }
    }

    /// The time animations go by.
    pub fn clock(&self) -> Duration {
        if self.motion { self.born.elapsed() } else { Duration::ZERO }
    }

    /// How far bars have grown since they came up, from 0 to 1.
    pub fn grown(&self) -> f32 {
        if !self.motion {
            return 1.0;
        }
        let left = 1.0 - (self.entered.elapsed().as_secs_f32() / 0.6).min(1.0);
        1.0 - left.powi(3)
    }

    pub fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.toast = Some((text.into(), tone, Instant::now()));
    }

    pub fn saw(&mut self, snapshot: Snapshot) {
        self.snapshot = Some((snapshot, Instant::now()));
        self.next = self.next.min(self.nexts().len().saturating_sub(1));
    }

    /// Lets time pass. Whether anything came of it.
    pub fn tick(&mut self) -> bool {
        let mut news = false;
        let mut done = Vec::new();
        for (&at, job) in &mut self.jobs {
            let before = job.state;
            news |= job.pump();
            if let (State::Running, State::Ended(code)) = (before, job.state) {
                done.push((at, code, job.stopped));
                // A report is read from its start, a failure from its end.
                if job.follow && code == Some(0) {
                    job.follow = false;
                    job.top = 0;
                }
            }
        }
        for (at, code, stopped) in done {
            news = true;
            if ENTRIES.get(at).is_some_and(|entry| entry.confirm.is_some()) {
                self.changed = true;
                if code == Some(0) && !stopped {
                    self.celebrate();
                }
            }
            let name = ENTRIES.get(at).map_or("", |entry| entry.name);
            match (code, stopped) {
                (_, true) => self.say(format!("{name} stopped"), Tone::Plain),
                (Some(0), _) => self.say(format!("{name} finished"), Tone::Good),
                _ => self.say(format!("{name} failed"), Tone::Bad),
            }
        }
        if self.toast.as_ref().is_some_and(|(_, _, since)| since.elapsed() > TOAST) {
            self.toast = None;
            news = true;
        }
        self.party = self.party.filter(|since| since.elapsed() < art::PARTY);
        news
    }

    /// Something was done: confetti.
    pub fn celebrate(&mut self) {
        if self.motion {
            self.party = Some(Instant::now());
        }
    }

    /// What the open page offers to do.
    pub fn nexts(&self) -> Vec<Next> {
        match (self.tab, TOOLS.get(self.tab)) {
            _ if self.row() > 0 => Vec::new(),
            (HOME, _) => self.suggestions(),
            (SETUP, _) => {
                let steps = self.steps.iter().flatten();
                steps
                    .map(|step| Next {
                        text: step.name.to_owned(),
                        entry: step.fix.and_then(place),
                        mark: if step.ready { Tone::Good } else { Tone::Plain },
                        note: step.detail.clone(),
                    })
                    .collect()
            }
            (_, Some(tool)) => tool
                .start
                .iter()
                .map(|(text, words)| Next {
                    text: (*text).to_owned(),
                    entry: place(words),
                    mark: Tone::Plain,
                    note: words.join(" "),
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// What needs somebody, most pressing first.
    pub fn suggestions(&self) -> Vec<Next> {
        let Some((s, _)) = &self.snapshot else { return Vec::new() };
        let mut found = Vec::new();
        let mut add = |urgent: bool, words: &[&str], text: String| {
            let mark = if urgent { Tone::Bad } else { Tone::Plain };
            found.push(Next { text, entry: place(words), mark, note: words.join(" ") });
        };
        let count = |n: usize, one: &str, many: &str| {
            if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
        };
        if s.ci.verdict == "failing" {
            let jobs = count(s.ci.failed.len(), "CI job is failing", "CI jobs are failing");
            add(true, &["shuck", "logs"], jobs);
        }
        let unwired = |step: &&Step| step.name == facts::CLAUDE_CODE && step.fix.is_some();
        if self.steps.iter().flatten().any(|step| unwired(&step)) {
            add(false, &["setup"], "Claude Code is not connected yet".to_owned());
        }
        if s.drops.dead > 0 {
            let drops = count(s.drops.dead, "drop was not delivered", "drops were not delivered");
            add(true, &["drop", "queue"], drops);
        }
        if !s.laptop.firmware.is_empty() {
            let waiting = s.laptop.firmware.len();
            add(
                false,
                &["stove"],
                count(waiting, "firmware update waits", "firmware updates wait"),
            );
        }
        if !s.laptop.backup.recent {
            add(false, &["freeze"], format!("No recent backup: {}", s.laptop.backup.brief));
        }
        if !s.toolchain.due.is_empty() {
            let due = s.toolchain.due.len();
            add(
                false,
                &["restock"],
                count(due, "module is due an update", "modules are due an update"),
            );
        }
        if s.pins.unpinned > 0 {
            let loose = count(s.pins.unpinned, "action is not pinned", "actions are not pinned");
            add(false, &["shuck", "pins"], loose);
        }
        found
    }

    /// What the palette shows for its query: the tabs by number, then the
    /// commands.
    pub fn found(&self) -> Vec<usize> {
        let Some(Popup::Palette { query, .. }) = &self.popup else { return Vec::new() };
        let names: Vec<String> = TOOLS
            .iter()
            .map(|tool| format!("{} {}", tool.name, tool.commands))
            .chain(ENTRIES.iter().map(|entry| format!("{} {}", entry.name, entry.words.join(" "))))
            .collect();
        fuzzy::rank(&query.text, names.iter().map(String::as_str))
    }

    pub fn event(&mut self, event: &Event) -> bool {
        match event {
            Event::FocusGained | Event::FocusLost => {
                self.focused = matches!(event, Event::FocusGained);
                self.touched = Instant::now();
                return true;
            }
            Event::Key(_) | Event::Paste(_) => self.touched = Instant::now(),
            Event::Mouse(mouse) if mouse.kind != MouseEventKind::Moved => {
                self.touched = Instant::now();
            }
            _ => {}
        }
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.key(*key),
            Event::Mouse(mouse) => {
                let at = Position::new(mouse.column, mouse.row);
                let hit = self.hits.iter().rev().find(|(area, _)| area.contains(at));
                let hit = hit.map(|(_, hit)| *hit);
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => self.click(hit),
                    MouseEventKind::ScrollUp => self.wheel(hit, -1),
                    MouseEventKind::ScrollDown => self.wheel(hit, 1),
                    _ => return false,
                }
            }
            Event::Paste(text) => match self.typing() {
                Some(edit) => edit.insert(text),
                None => return false,
            },
            Event::Resize(..) => {}
            _ => return false,
        }
        true
    }

    /// The line of text the keys go to, if any.
    fn typing(&mut self) -> Option<&mut Edit> {
        match &mut self.popup {
            Some(Popup::Palette { query, .. }) => return Some(query),
            Some(_) => return None,
            None => {}
        }
        if self.finding {
            return Some(&mut self.find);
        }
        if self.focus != Focus::Form {
            return None;
        }
        let form = {
            let at = self.at()?;
            self.forms.get_mut(at)?
        };
        match form.values.get_mut(form.at)? {
            Value::Text(edit) => Some(edit),
            _ => None,
        }
    }

    fn key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('c') if ctrl => return self.quit = true,
            KeyCode::Char('k' | 'p') if ctrl => return self.palette(),
            _ => {}
        }
        if self.popup.is_some() {
            return self.popup_key(key);
        }
        if self.finding {
            return self.find_key(key);
        }
        // Up, down, Enter, Tab and Esc never belong to a line of text.
        if self.typing().is_some_and(|edit| edit.key(key)) {
            return;
        }
        match key.code {
            KeyCode::Char('q') => self.leave(),
            KeyCode::Char('?') => self.popup = Some(Popup::Help),
            KeyCode::Char('/') if self.focus == Focus::Output => {
                self.finding = true;
                self.find = Edit::default();
            }
            KeyCode::Char('/') => self.palette(),
            KeyCode::Char('x') => self.stop(),
            KeyCode::Char('r') if self.at().is_none() => self.look_again(),
            KeyCode::Char(c @ '1'..='9') => {
                let tab = usize::try_from(u32::from(c) - u32::from('1')).unwrap_or(0);
                if tab < TOOLS.len() {
                    self.tab(tab);
                }
            }
            KeyCode::Char(']') => self.tab((self.tab + 1) % TOOLS.len()),
            KeyCode::Char('[') => self.tab((self.tab + TOOLS.len() - 1) % TOOLS.len()),
            KeyCode::Char('w') => self.popup = Some(Popup::Welcome { page: 0 }),
            KeyCode::Char('t') => {
                self.look_changed = true;
                self.say(format!("theme: {}", theme::next().name), Tone::Plain);
            }
            KeyCode::Char('a') => {
                self.motion = !self.motion;
                self.look_changed = true;
                self.party = None;
                self.say(if self.motion { "animations on" } else { "animations off" }, Tone::Plain);
            }
            KeyCode::Tab => self.turn(true),
            KeyCode::BackTab => self.turn(false),
            KeyCode::Esc if self.focus == Focus::Menu => self.go(0),
            KeyCode::Esc => self.focus = self.rest(),
            _ => match self.focus {
                Focus::Menu => self.menu_key(key.code),
                Focus::Form if self.at().is_none() => self.next_key(key.code),
                Focus::Form => self.form_key(key.code),
                Focus::Output => self.output_key(key.code),
            },
        }
    }

    fn palette(&mut self) {
        self.popup = Some(Popup::Palette { query: Edit::default(), at: 0 });
    }

    fn look_again(&mut self) {
        self.look = true;
        self.looking = true;
    }

    fn leave(&mut self) {
        match self.running() {
            0 => self.quit = true,
            n => {
                let what = if n == 1 { "a command is" } else { "commands are" };
                self.popup = Some(Popup::Confirm {
                    title: "quit".into(),
                    question: format!("{n} still running: {what} stopped when you quit."),
                    yes: "stop and quit",
                    run: None,
                    on_yes: false,
                });
            }
        }
    }

    fn stop(&mut self) {
        match self.job() {
            Some(job) if job.state == State::Running => job.stop(),
            _ => self.say("nothing is running here", Tone::Plain),
        }
    }

    /// Whether a part of the screen has anything to go to.
    fn has(&self, focus: Focus) -> bool {
        match focus {
            Focus::Menu => self.tab != HOME,
            Focus::Form if self.at().is_none() => self.tab == HOME || !self.nexts().is_empty(),
            Focus::Form => self.form().is_some_and(|form| !form.values.is_empty()),
            Focus::Output => self.at().is_some_and(|at| self.jobs.contains_key(&at)),
        }
    }

    fn turn(&mut self, forward: bool) {
        let order = [Focus::Menu, Focus::Form, Focus::Output];
        let from = order.iter().position(|focus| *focus == self.focus).unwrap_or(0);
        let steps = if forward { [1, 2, 3] } else { [2, 1, 3] };
        let to = steps.iter().filter_map(|step| order.get((from + step) % 3));
        if let Some(focus) = to.copied().find(|focus| self.has(*focus)) {
            self.focus = focus;
        }
    }

    /// Where Esc leads: the menu, on every tab that has one.
    fn rest(&self) -> Focus {
        if self.tab == HOME { Focus::Form } else { Focus::Menu }
    }

    pub fn tab(&mut self, tab: usize) {
        self.tab = tab.min(TOOLS.len() - 1);
        self.entered = Instant::now();
        self.focus = self.rest();
        self.next = 0;
        self.menu_top = 0;
        self.forget();
    }

    fn forget(&mut self) {
        self.find = Edit::default();
        self.finding = false;
    }

    /// To a row of the menu.
    pub fn go(&mut self, row: usize) {
        let last = self.commands().count();
        if let Some(now) = self.rows.get_mut(self.tab)
            && *now != row
        {
            *now = row.min(last);
            self.next = 0;
            self.forget();
        }
    }

    /// To a command, on whichever tab it is.
    fn go_to(&mut self, entry: usize) {
        let Some(tab) = ENTRIES.get(entry).map(|entry| entry.section) else { return };
        if tab != self.tab {
            self.tab(tab);
        }
        if let Some(row) = self.commands().position(|(at, _)| at == entry) {
            self.go(row + 1);
        }
    }

    fn menu_key(&mut self, code: KeyCode) {
        let (row, last) = (self.row(), self.commands().count());
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.go(row.checked_sub(1).unwrap_or(last)),
            KeyCode::Down | KeyCode::Char('j') => self.go(if row == last { 0 } else { row + 1 }),
            KeyCode::PageUp | KeyCode::Home | KeyCode::Char('g') => self.go(0),
            KeyCode::PageDown | KeyCode::End | KeyCode::Char('G') => self.go(last),
            KeyCode::Right | KeyCode::Char('l' | ' ') => self.turn(true),
            KeyCode::Enter if row == 0 => self.turn(true),
            KeyCode::Enter => self.run(),
            _ => self.page_key(code),
        }
    }

    /// Keys of one tab's own page.
    fn page_key(&mut self, code: KeyCode) {
        if self.tab == LINE && self.row() == 0 {
            let count = facts::presets().max(1);
            match code {
                KeyCode::Char('n') => self.preset = (self.preset + 1) % count,
                KeyCode::Char('p') => self.preset = (self.preset + count - 1) % count,
                _ => {}
            }
        }
    }

    fn next_key(&mut self, code: KeyCode) {
        let last = self.nexts().len().saturating_sub(1);
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.next = self.next.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.next = (self.next + 1).min(last),
            KeyCode::Left | KeyCode::Char('h') => self.focus = self.rest(),
            KeyCode::Enter => self.follow(self.next),
            _ => self.page_key(code),
        }
    }

    /// Does what the page suggests.
    fn follow(&mut self, next: usize) {
        match self.nexts().get(next).map(|next| (next.entry, next.mark)) {
            Some((Some(entry), _)) => {
                self.go_to(entry);
                // What was set there on an earlier visit is not what this
                // line offers.
                if let (Some(form), Some(entry)) = (self.forms.get_mut(entry), ENTRIES.get(entry)) {
                    *form = Form::new(entry);
                }
                self.run();
            }
            Some((None, Tone::Good)) => self.say("that one is ready", Tone::Good),
            Some((None, _)) => self.say("that one is yours to do, outside stockpot", Tone::Plain),
            None => {}
        }
    }

    fn form_key(&mut self, code: KeyCode) {
        let Some(form) = self.at().and_then(|at| self.forms.get_mut(at)) else {
            return;
        };
        let last = form.values.len().saturating_sub(1);
        match code {
            KeyCode::Up | KeyCode::Char('k') => form.at = form.at.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') if form.at < last => form.at += 1,
            KeyCode::Down | KeyCode::Char('j') if self.has(Focus::Output) => {
                self.focus = Focus::Output;
            }
            KeyCode::Char(' ') | KeyCode::Right | KeyCode::Char('l') => self.change(1),
            KeyCode::Left | KeyCode::Char('h') => self.change(-1),
            KeyCode::Enter => self.run(),
            _ => {}
        }
    }

    /// Moves the selected option one on, or one back.
    fn change(&mut self, by: isize) {
        let Some((entry, form)) =
            self.at().and_then(|at| Some((ENTRIES.get(at)?, self.forms.get_mut(at)?)))
        else {
            return;
        };
        let Some(field) = entry.fields.get(form.at) else { return };
        match (form.values.get_mut(form.at), field.kind) {
            (Some(Value::On(on)), _) => *on = !*on,
            (Some(Value::At(at)), Kind::Choice(_, options)) => {
                let count = isize::try_from(options.len().max(1)).unwrap_or(1);
                let now = isize::try_from(*at).unwrap_or(0);
                *at = usize::try_from((now + by).rem_euclid(count)).unwrap_or(0);
            }
            (Some(Value::Picked(picked)), Kind::Many(_, names)) => {
                let names = names();
                let chosen = names.iter().map(|name| picked.contains(name)).collect();
                self.popup = Some(Popup::Pick { names, chosen, at: 0 });
            }
            _ => {}
        }
    }

    fn output_key(&mut self, code: KeyCode) {
        let page = isize::try_from(self.output.height.saturating_sub(1).max(1)).unwrap_or(1);
        match code {
            KeyCode::Up | KeyCode::Char('k') if self.job().is_some_and(|job| job.top == 0) => {
                if self.has(Focus::Form) {
                    self.focus = Focus::Form;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.scroll(-1),
            KeyCode::Down | KeyCode::Char('j') => self.scroll(1),
            KeyCode::PageUp | KeyCode::Char('b') => self.scroll(-page),
            KeyCode::PageDown | KeyCode::Char(' ' | 'f') => self.scroll(page),
            KeyCode::Home | KeyCode::Char('g') => self.scroll(isize::MIN),
            KeyCode::End | KeyCode::Char('G') => self.scroll(isize::MAX),
            KeyCode::Left | KeyCode::Char('h') => self.focus = Focus::Menu,
            KeyCode::Char('n') => self.jump(true),
            KeyCode::Char('N') => self.jump(false),
            KeyCode::Char('y') => {
                let text = self.job().map(|job| job.text()).unwrap_or_default();
                let lines = text.lines().count();
                self.copy = Some(text);
                self.say(format!("copied {lines} lines"), Tone::Good);
            }
            KeyCode::Enter => self.run(),
            _ => {}
        }
    }

    fn scroll(&mut self, by: isize) {
        let (width, height) = (usize::from(self.output.width), usize::from(self.output.height));
        let Some(job) = self.job() else { return };
        let last = job.rows(width).len().saturating_sub(height);
        job.top = job.top.min(last).saturating_add_signed(by).min(last);
        // At the end of a running command, stay with it.
        job.follow = job.top == last && job.state == State::Running;
    }

    /// To the next row that has what was searched for, around the end.
    fn jump(&mut self, forward: bool) {
        // From the last match while it is in sight. The first row in sight may
        // be above it: the last page cannot scroll any further.
        let height = usize::from(self.output.height).max(1);
        let from = self.job().map_or(0, |job| {
            job.found.filter(|at| (job.top..job.top + height).contains(at)).unwrap_or(job.top)
        });
        self.seek(from, forward, false);
    }

    /// To the first row with a match from `from` on, itself included if `here`.
    fn seek(&mut self, from: usize, forward: bool, here: bool) {
        let needle = self.find.text.to_lowercase();
        let (width, height) = (usize::from(self.output.width), usize::from(self.output.height));
        let Some(job) = self.job() else { return };
        if needle.is_empty() {
            return;
        }
        let rows = job.rows(width);
        let last = rows.len().saturating_sub(height);
        let has = |at: &usize| {
            rows.get(*at).is_some_and(|row| row.to_string().to_lowercase().contains(&needle))
        };
        let found = if forward {
            (from + usize::from(!here)..rows.len()).chain(0..=from).find(has)
        } else {
            (0..from).rev().chain((from..rows.len()).rev()).find(has)
        };
        match found {
            Some(at) => {
                job.top = at.min(last);
                job.found = Some(at);
                job.follow = false;
            }
            None => self.say(format!("no {}", self.find.text), Tone::Plain),
        }
    }

    fn find_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.finding = false;
                self.find = Edit::default();
            }
            KeyCode::Enter => {
                self.finding = false;
                let top = self.job().map_or(0, |job| job.top);
                self.seek(top, true, true);
            }
            _ => {
                self.find.key(key);
            }
        }
    }

    fn popup_key(&mut self, key: KeyEvent) {
        let found = self.found();
        let Some(popup) = &mut self.popup else { return };
        let (up, down) = (key.code == KeyCode::Up, key.code == KeyCode::Down);
        match popup {
            Popup::Help => self.popup = None,
            Popup::Welcome { page } => match key.code {
                KeyCode::Left | KeyCode::Up | KeyCode::Backspace | KeyCode::Char('h' | 'k') => {
                    *page = page.saturating_sub(1);
                }
                KeyCode::Esc | KeyCode::Char('q') => self.welcomed(false),
                _ if *page < TOOLS.len() => *page += 1,
                _ => self.welcomed(true),
            },
            Popup::Palette { query, at } => match key.code {
                KeyCode::Esc => self.popup = None,
                KeyCode::Enter => {
                    let at = *at;
                    self.open(at);
                }
                _ if up => *at = at.saturating_sub(1),
                _ if down => *at = (*at + 1).min(found.len().saturating_sub(1)),
                _ => {
                    query.key(key);
                    *at = 0;
                }
            },
            Popup::Confirm { on_yes, .. } => match key.code {
                KeyCode::Char('y') => self.answer(true),
                KeyCode::Char('n' | 'q') | KeyCode::Esc => self.answer(false),
                KeyCode::Enter => {
                    let yes = *on_yes;
                    self.answer(yes);
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                    *on_yes = !*on_yes;
                }
                _ => {}
            },
            Popup::Pick { chosen, at, .. } => match key.code {
                KeyCode::Esc => self.popup = None,
                KeyCode::Enter => self.picked(),
                KeyCode::Up | KeyCode::Char('k') => *at = at.saturating_sub(1),
                KeyCode::Down | KeyCode::Char('j') => {
                    *at = (*at + 1).min(chosen.len().saturating_sub(1));
                }
                KeyCode::Char(' ') => {
                    if let Some(on) = chosen.get_mut(*at) {
                        *on = !*on;
                    }
                }
                KeyCode::Char('a') => {
                    let all = chosen.iter().all(|on| *on);
                    chosen.fill(!all);
                }
                _ => {}
            },
        }
    }

    /// Goes to the palette's choice.
    fn open(&mut self, at: usize) {
        let Some(to) = self.found().get(at).copied() else { return };
        self.popup = None;
        let Some(entry) = to.checked_sub(TOOLS.len()) else { return self.tab(to) };
        self.go_to(entry);
        self.focus = if self.has(Focus::Form) { Focus::Form } else { Focus::Menu };
    }

    /// Ends the welcome: at the setup page when something is left to do.
    fn welcomed(&mut self, finished: bool) {
        self.popup = None;
        self.welcome_seen = true;
        if finished {
            self.celebrate();
        }
        let ready = self.steps.iter().flatten().all(|step| step.ready || step.fix.is_none());
        if finished && !ready {
            self.tab(SETUP);
            self.focus = Focus::Form;
        }
    }

    /// Keeps what was ticked in the list.
    fn picked(&mut self) {
        let Some(Popup::Pick { names, chosen, .. }) = self.popup.take() else { return };
        let kept = names.into_iter().zip(chosen).filter(|(_, on)| *on).map(|(name, _)| name);
        if let Some(form) = self.at().and_then(|at| self.forms.get_mut(at))
            && let Some(Value::Picked(picked)) = form.values.get_mut(form.at)
        {
            *picked = kept.collect();
        }
    }

    fn answer(&mut self, yes: bool) {
        let Some(Popup::Confirm { run, .. }) = self.popup.take() else { return };
        match (yes, run) {
            (true, Some(at)) => self.start(at),
            (true, None) => self.quit = true,
            _ => {}
        }
    }

    /// Runs the selected command, after a question when it needs one.
    pub fn run(&mut self) {
        let Some((at, entry)) = self.entry() else { return };
        let Some(form) = self.forms.get_mut(at) else { return };
        if let Some(missing) = form.missing(entry) {
            form.at = missing;
            self.focus = Focus::Form;
            let label = entry.fields.get(missing).map_or("", |field| field.label);
            return self.say(format!("fill in the {label} first"), Tone::Plain);
        }
        if self.jobs.get(&at).is_some_and(|job| job.state == State::Running) {
            return self.say("still running, x stops it", Tone::Plain);
        }
        let args = form.args(entry);
        let ask = |question: &str, yes, on_yes| Popup::Confirm {
            title: entry.name.to_lowercase(),
            question: format!("{question} This runs: stockpot {}", quoted(&args)),
            yes,
            run: Some(at),
            on_yes,
        };
        match (&entry.confirm, entry.how) {
            (Some(confirm), _)
                if !confirm.unless.is_some_and(|flag| args.iter().any(|arg| arg == flag)) =>
            {
                self.popup = Some(ask(confirm.question, "yes", false));
            }
            (_, How::Terminal) => {
                let question = "This one takes over the terminal, and brings you back here after.";
                self.popup = Some(ask(question, "run", true));
            }
            _ => self.start(at),
        }
    }

    fn start(&mut self, at: usize) {
        let (Some(entry), Some(form)) = (ENTRIES.get(at), self.forms.get(at)) else { return };
        if entry.how == How::Terminal {
            self.launch = Some(at);
            return;
        }
        let width = usize::from(self.output.width.max(40));
        match Job::start(self.exe.as_os_str(), &form.args(entry), &self.dir, width) {
            Ok(mut job) => {
                job.follow = true;
                self.jobs.insert(at, job);
                self.focus = Focus::Output;
                self.find = Edit::default();
            }
            Err(e) => self.say(format!("cannot start {}: {e}", self.exe.display()), Tone::Bad),
        }
    }

    fn click(&mut self, hit: Option<Hit>) {
        if let Some(Popup::Welcome { .. }) = self.popup {
            return self.popup_key(KeyEvent::from(KeyCode::Enter));
        }
        // Beside a popup is a way out of it.
        if self.popup.is_some() && hit.is_none() {
            self.popup = None;
            return;
        }
        match hit {
            Some(Hit::Tab(tab)) => self.tab(tab),
            Some(Hit::Row(row)) => {
                self.go(row);
                self.focus = Focus::Menu;
            }
            Some(Hit::Field(field)) => {
                self.focus = Focus::Form;
                if let Some(form) = self.at().and_then(|at| self.forms.get_mut(at)) {
                    form.at = field;
                }
                self.change(1);
            }
            Some(Hit::Next(next)) => {
                self.focus = Focus::Form;
                self.next = next;
                self.follow(next);
            }
            Some(Hit::Run) => self.run(),
            Some(Hit::Output) if self.has(Focus::Output) => self.focus = Focus::Output,
            Some(Hit::Answer(yes)) => self.answer(yes),
            Some(Hit::Found(at)) => self.open(at),
            Some(Hit::Pick(row)) => {
                if let Some(Popup::Pick { chosen, at, .. }) = &mut self.popup {
                    *at = row;
                    if let Some(on) = chosen.get_mut(row) {
                        *on = !*on;
                    }
                }
            }
            _ => {}
        }
    }

    fn wheel(&mut self, hit: Option<Hit>, by: isize) {
        match hit {
            Some(Hit::Output) => self.scroll(by * 3),
            Some(Hit::Menu | Hit::Row(_)) => {
                self.go(self.row().saturating_add_signed(by));
            }
            _ => {}
        }
    }
}

/// The entry with exactly these words.
fn place(words: &[&str]) -> Option<usize> {
    ENTRIES.iter().position(|entry| entry.words == words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        App::new("/bin/echo".into(), "/".into())
    }

    fn press(app: &mut App, codes: &[KeyCode]) {
        for code in codes {
            app.event(&Event::Key(KeyEvent::new(*code, KeyModifiers::NONE)));
        }
    }

    fn write(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, &[KeyCode::Char(c)]);
        }
    }

    fn to(app: &mut App, words: &[&str]) -> usize {
        let at = place(words).unwrap();
        app.go_to(at);
        app.focus = Focus::Menu;
        at
    }

    fn args(app: &App) -> String {
        let (at, entry) = app.entry().unwrap();
        app.forms[at].args(entry).join(" ")
    }

    fn finish(app: &mut App) {
        let start = Instant::now();
        while app.running() > 0 && start.elapsed() < Duration::from_secs(10) {
            app.tick();
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        app.tick();
    }

    #[test]
    fn options_make_the_command_line() {
        let mut app = app();
        to(&mut app, &["shuck", "security"]);
        press(&mut app, &[KeyCode::Tab]);
        write(&mut app, "a/q k");
        press(&mut app, &[KeyCode::Down, KeyCode::Right, KeyCode::Down, KeyCode::Char(' ')]);
        assert_eq!(args(&app), "shuck security --state=all --refresh a/q k");
        press(&mut app, &[KeyCode::Char(' '), KeyCode::Up, KeyCode::Left]);
        assert_eq!(args(&app), "shuck security a/q k");
    }

    #[test]
    fn a_message_is_never_a_flag() {
        let mut app = app();
        to(&mut app, &["drop"]);
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.focus, Focus::Form, "the message is needed first");
        write(&mut app, "--help me");
        press(&mut app, &[KeyCode::Down]);
        write(&mut app, "-x");
        assert_eq!(args(&app), "drop --alias=-x -- --help me");
    }

    #[test]
    fn a_change_waits_for_a_yes() {
        let mut app = app();
        let at = to(&mut app, &["garlic", "reset", "--yes"]);
        press(&mut app, &[KeyCode::Enter, KeyCode::Enter]);
        assert!(app.popup.is_none() && app.jobs.is_empty(), "Enter alone is a no");
        press(&mut app, &[KeyCode::Enter, KeyCode::Esc]);
        assert!(app.jobs.is_empty());
        press(&mut app, &[KeyCode::Enter, KeyCode::Char('y')]);
        assert!(app.jobs.contains_key(&at));
        finish(&mut app);
        assert_eq!(app.jobs[&at].state, State::Ended(Some(0)));
    }

    #[test]
    fn a_dry_run_needs_no_yes() {
        let mut app = app();
        let at = to(&mut app, &["setup"]);
        press(&mut app, &[KeyCode::Tab, KeyCode::Char(' '), KeyCode::Enter]);
        assert!(app.popup.is_none());
        assert!(app.jobs.contains_key(&at));
        finish(&mut app);
        assert_eq!(app.jobs.get_mut(&at).unwrap().text(), "setup --dry-run\n");
    }

    #[test]
    fn the_terminal_is_asked_for_and_not_taken() {
        let mut app = app();
        let at = to(&mut app, &["restock"]);
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.launch, None);
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.launch, Some(at));
        assert!(app.jobs.is_empty());
    }

    #[test]
    fn the_list_keeps_what_is_ticked() {
        let mut app = app();
        to(&mut app, &["restock", "--clean", "--plan"]);
        press(&mut app, &[KeyCode::Tab, KeyCode::Char(' '), KeyCode::Char(' ')]);
        press(&mut app, &[KeyCode::Down, KeyCode::Down, KeyCode::Char(' '), KeyCode::Enter]);
        assert_eq!(args(&app), "restock --clean --plan apt uv");
        press(&mut app, &[KeyCode::Char(' '), KeyCode::Char('a'), KeyCode::Esc]);
        assert_eq!(args(&app), "restock --clean --plan apt uv", "Esc keeps the old choice");
    }

    #[test]
    fn the_palette_finds_a_command_and_goes_there() {
        let mut app = app();
        write(&mut app, "/firmw");
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.entry().unwrap().1.words, ["stove"]);
        write(&mut app, "/zzzzzz");
        press(&mut app, &[KeyCode::Enter, KeyCode::Esc]);
        assert_eq!(app.entry().unwrap().1.words, ["stove"]);
    }

    #[test]
    fn output_can_be_searched_and_scrolled() {
        let mut app = App::new("/bin/sh".into(), "/".into());
        let at = to(&mut app, &["doctor"]);
        let mut job = Job::ended(Some(0), Duration::ZERO);
        for n in 0..100 {
            job.push(format!("row {n}").as_bytes());
        }
        app.jobs.insert(at, job);
        app.output = Rect::new(0, 0, 20, 10);
        app.focus = Focus::Output;
        write(&mut app, "/ROW 42");
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.jobs[&at].top, 42);
        press(&mut app, &[KeyCode::End]);
        assert_eq!(app.jobs[&at].top, 90);
        press(&mut app, &[KeyCode::Char('n'), KeyCode::PageUp]);
        assert_eq!(app.jobs[&at].top, 33);
        press(&mut app, &[KeyCode::Home, KeyCode::Char('y')]);
        assert_eq!(app.copy.as_deref().map(|text| text.lines().count()), Some(100));
    }

    #[test]
    fn quitting_asks_only_when_something_runs() {
        let mut idle = app();
        press(&mut idle, &[KeyCode::Char('q')]);
        assert!(idle.quit);
        let mut busy = app();
        let job = Job::start("sleep".as_ref(), &["60".into()], "/".as_ref(), 40).unwrap();
        busy.jobs.insert(0, job);
        press(&mut busy, &[KeyCode::Char('q'), KeyCode::Enter]);
        assert!(!busy.quit);
        press(&mut busy, &[KeyCode::Char('q'), KeyCode::Char('y')]);
        assert!(busy.quit);
    }

    #[test]
    fn suggestions_lead_to_their_command() {
        let mut app = app();
        let mut snapshot = Snapshot::default();
        snapshot.ci.verdict = "failing".into();
        snapshot.ci.failed = vec![Default::default()];
        snapshot.laptop.backup.recent = true;
        snapshot.toolchain.due = vec!["go".into(), "uv".into()];
        app.saw(snapshot);
        let texts: Vec<String> = app.suggestions().into_iter().map(|next| next.text).collect();
        assert_eq!(texts, ["1 CI job is failing", "2 modules are due an update"]);
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.entry().unwrap().1.words, ["shuck", "logs"]);
        finish(&mut app);
    }

    #[test]
    fn a_line_of_text_edits_as_expected() {
        let mut edit = Edit::default();
        edit.insert("één twee\ndrie");
        assert_eq!(edit.text, "één tweedrie");
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        edit.key(ctrl('w'));
        assert_eq!((edit.text.as_str(), edit.cursor), ("één ", 4));
        edit.key(KeyEvent::from(KeyCode::Home));
        edit.key(KeyEvent::from(KeyCode::Delete));
        edit.key(KeyEvent::from(KeyCode::Char('E')));
        assert_eq!((edit.text.as_str(), edit.cursor), ("Eén ", 1));
        edit.key(ctrl('u'));
        assert_eq!(edit, Edit::default());
    }

    #[test]
    fn every_page_starts_with_commands_that_exist() {
        for tool in &TOOLS {
            for (text, words) in tool.start {
                assert!(place(words).is_some(), "{text}: {words:?}");
            }
        }
        for words in [["shuck", "logs"].as_slice(), &["stove"], &["freeze"], &["setup"], &["link"]]
        {
            assert!(place(words).is_some(), "{words:?}");
        }
    }

    #[test]
    fn a_tab_remembers_its_row() {
        let mut app = app();
        press(&mut app, &[KeyCode::Char('3'), KeyCode::Down, KeyCode::Down]);
        let words = app.entry().unwrap().1.words;
        press(&mut app, &[KeyCode::Char(']'), KeyCode::Char('1')]);
        assert!(app.entry().is_none());
        press(&mut app, &[KeyCode::Char('3')]);
        assert_eq!(app.entry().unwrap().1.words, words);
        press(&mut app, &[KeyCode::Esc]);
        assert!(app.entry().is_none(), "Esc leads back to the tab's page");
    }

    #[test]
    fn a_missing_step_is_done_from_its_line() {
        let mut app = app();
        let step = |name, ready, fix| Step { ready, name, detail: String::new(), fix };
        app.steps = Some(vec![step("GitHub", false, None), step("Names", false, Some(&["link"]))]);
        app.tab(SETUP);
        press(&mut app, &[KeyCode::Tab, KeyCode::Enter]);
        assert!(app.popup.is_none() && app.toast.is_some(), "nothing here can do it");
        press(&mut app, &[KeyCode::Down, KeyCode::Enter]);
        assert_eq!(app.entry().unwrap().1.words, ["link"]);
        assert!(matches!(app.popup, Some(Popup::Confirm { .. })));

        // An option left on there does not come along.
        press(&mut app, &[KeyCode::Esc]);
        let (at, entry) = app.entry().unwrap();
        for value in &mut app.forms[at].values {
            if let Value::On(on) = value {
                *on = true;
            }
        }
        assert!(app.forms[at].args(entry).contains(&"--remove".to_owned()));
        app.tab(SETUP);
        app.go(0);
        app.follow(1);
        let Some(Popup::Confirm { question, .. }) = &app.popup else { panic!("no question") };
        assert!(question.ends_with("This runs: stockpot link"), "{question}");
    }

    #[test]
    fn a_search_goes_around_from_the_last_page() {
        let mut app = app();
        let at = place(&["doctor"]).unwrap();
        app.go_to(at);
        let mut job = Job::ended(Some(0), Duration::ZERO);
        for n in 0..30 {
            job.push(if [0, 26, 28].contains(&n) { b"match" } else { b"other" });
        }
        app.jobs.insert(at, job);
        app.output = Rect::new(0, 0, 40, 10);
        app.find.insert("match");
        app.finding = true;
        app.find_key(KeyEvent::from(KeyCode::Enter));
        let mut seen = vec![app.job().unwrap().found];
        for forward in [true, true, true, false, false] {
            app.jump(forward);
            seen.push(app.job().unwrap().found);
        }
        assert_eq!(seen, [0, 26, 28, 0, 28, 26].map(Some));
        assert_eq!(app.job().unwrap().top, 20);
    }
}
