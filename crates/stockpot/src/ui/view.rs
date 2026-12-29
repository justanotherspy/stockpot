//! What a page of the screen is, and what it can ask the screen to do.
//!
//! The screen is one pane. A tab holds a stack of [`View`]s: its own page
//! at the bottom and whatever was opened from it on top. A view draws
//! itself, takes keys, and answers with an [`Act`]. It never touches the
//! terminal, never starts a command by itself and never changes anything
//! on the machine: for that it hands the screen a [`Run`], after the person
//! said yes to an [`Ask`] that shows what will happen.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use ratatui::{Frame, crossterm::event::KeyEvent, layout::Rect};

use crate::snapshot::Snapshot;

/// How something should be read at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Tone {
    /// Nothing to say about it.
    #[default]
    Plain,
    /// As it should be.
    Good,
    /// Worth a look.
    Warn,
    /// Wrong, or failed.
    Bad,
}

/// What running something does to the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(super) enum Risk {
    /// Looks only.
    #[default]
    Reads,
    /// Installs, updates or writes something that can be put back.
    Changes,
    /// Deletes, overwrites or flashes: there is no way back.
    Destroys,
}

/// One key and what it does, for the bottom row and the `?` page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hint {
    /// The key or keys, as shown: `enter`, `space`, `a`.
    pub keys: &'static str,
    /// What they do, in a word or two.
    pub does: String,
}

/// A [`Hint`].
pub(super) fn hint(keys: &'static str, does: impl Into<String>) -> Hint {
    Hint { keys, does: does.into() }
}

/// A command for the terminal inside the screen.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Run {
    /// What it is, in the person's words: "Update 6 things".
    pub title: String,
    /// The program, when it is not stockpot itself.
    pub program: Option<PathBuf>,
    /// Its arguments.
    pub args: Vec<String>,
    /// Where it runs, when not in the directory the screen was started in.
    pub dir: Option<PathBuf>,
    /// More of an environment.
    pub env: Vec<(String, String)>,
    /// Comes back in [`Reply::Ran`], so that a view knows its own.
    pub tag: &'static str,
    /// Whether ending well is worth confetti.
    pub party: bool,
    /// Whether it stays out of sight: for a command that takes a moment and
    /// asks nothing. It is shown after all when it fails, and ctrl-o shows
    /// it at any time.
    pub quiet: bool,
}

/// A question with a yes and a no, asked before anything is changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Ask {
    /// The question: "Run this plan?".
    pub title: String,
    /// What will happen, a line each.
    pub lines: Vec<String>,
    /// How much is at stake, which decides the colour and the care taken.
    pub risk: Risk,
    /// The word on the yes button: "Update", "Delete 3 folders".
    pub yes: String,
    /// A word that has to be typed before yes counts, for what cannot be undone.
    pub word: Option<String>,
    /// Comes back in [`Reply::Yes`] or [`Reply::No`].
    pub tag: &'static str,
}

/// A choice of one from a few.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Pick {
    /// What is being chosen.
    pub title: String,
    /// The choices.
    pub choices: Vec<String>,
    /// The one the cursor starts on.
    pub at: usize,
    /// Comes back in [`Reply::Picked`].
    pub tag: &'static str,
}

/// A line of text to type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Prompt {
    /// What is being asked for.
    pub title: String,
    /// A line under the field: what it is for, or an example.
    pub help: String,
    /// What the field starts with.
    pub value: String,
    /// Whether to show dots instead of the text.
    pub secret: bool,
    /// Comes back in [`Reply::Text`].
    pub tag: &'static str,
}

/// What a view asks the screen to do.
pub(super) enum Act {
    /// Nothing more: the key was used.
    None,
    /// The key was not for this view; the screen may use it.
    Pass,
    /// Draw again, something changed.
    Redraw,
    /// Open a view on top of this one.
    Push(Box<dyn View>),
    /// Close this view and go back to the one below.
    Pop,
    /// Go to another tab, by its id.
    Go(&'static str),
    /// Ask a yes or no.
    Ask(Ask),
    /// Ask for one of a few.
    Pick(Pick),
    /// Ask for a line of text.
    Prompt(Prompt),
    /// Run a command in the terminal inside the screen. Only after an
    /// [`Ask`] when it changes anything.
    Run(Run),
    /// Say something in passing.
    Say(String, Tone),
    /// Put text on the clipboard.
    Copy(String),
    /// Open an address in the browser.
    Open(String),
    /// Look at the machine again: time, CI, the laptop, all that is shared.
    Refresh,
    /// Several of these, in order.
    Many(Vec<Self>),
}

/// The answer to something a view asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Reply {
    /// Yes to the [`Ask`] with this tag.
    Yes(&'static str),
    /// No to it.
    No(&'static str),
    /// The choice made in a [`Pick`].
    Picked(&'static str, usize),
    /// The line typed into a [`Prompt`].
    Text(&'static str, String),
    /// A [`Run`] ended, with its exit code unless it was stopped.
    Ran(&'static str, Option<i32>),
}

/// What every view is told when it draws or takes a key.
// Four facts about the screen that do not depend on one another, not the states of one thing.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Cx<'a> {
    /// The last look at the machine: time, CI, pins, the laptop.
    pub snapshot: &'a Snapshot,
    /// Whether that look has happened yet, or `snapshot` is still empty.
    pub looked: bool,
    /// Whether a new look is under way.
    pub looking: bool,
    /// The directory the screen was started in.
    pub dir: &'a Path,
    /// Whether the network is off limits.
    pub offline: bool,
    /// Time since the screen started, for anything that moves.
    pub clock: Duration,
    /// Whether things may move.
    pub motion: bool,
    /// The title of the command that is running, if one is.
    pub running: Option<&'a str>,
}

/// One page.
pub(super) trait View {
    /// Its name, for the path at the top: "Updates", "PR 41".
    fn title(&self) -> String;

    /// The keys it takes right now, most useful first.
    fn hints(&self, cx: &Cx<'_>) -> Vec<Hint>;

    /// Draws it into `area`.
    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>);

    /// A key. [`Act::Pass`] for one it has no use for.
    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act;

    /// Called a few times a second: take in what was looked up in the
    /// background. [`Act::None`] when nothing changed.
    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        Act::None
    }

    /// The answer to an [`Ask`], [`Pick`], [`Prompt`] or [`Run`] of this
    /// view's. One with a tag it does not know is not for it.
    fn reply(&mut self, _reply: &Reply, _cx: &Cx<'_>) -> Act {
        Act::None
    }

    /// The view came into sight: its tab was chosen, or what lay on it closed.
    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        Act::None
    }

    /// Whether it is taking text, so that letters are not commands.
    fn typing(&self) -> bool {
        false
    }

    /// Text pasted while it is typing.
    fn paste(&mut self, _text: &str) {}

    /// The mouse wheel: `down` or up.
    fn wheel(&mut self, _down: bool) {}

    /// A click at a place inside the area it last drew to.
    fn click(&mut self, _x: u16, _y: u16, _cx: &Cx<'_>) -> Act {
        Act::None
    }

    /// Whether it is moving or waiting for something, and should be drawn often.
    fn busy(&self) -> bool {
        false
    }

    /// A small mark for its tab: how many things want attention, and how badly.
    fn badge(&self, _cx: &Cx<'_>) -> Option<(String, Tone)> {
        None
    }

    /// What it offers in the command palette: a name and a line about it.
    fn commands(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Does the command at `index` of [`Self::commands`].
    fn command(&mut self, _index: usize, _cx: &Cx<'_>) -> Act {
        Act::None
    }
}
