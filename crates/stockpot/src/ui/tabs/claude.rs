//! The Claude tab: how Claude Code is set up on this machine and in this repository.

use super::menu::Menu;
use crate::ui::{
    kit::sections::Sections,
    view::{Cx, Tone, View},
};

/// A few words about the tab, over its list of commands.
pub const ABOUT: &str = "How Claude Code is set up here: stockpot's hooks and status line, and the plugins, skills and MCP servers around them.";

/// The picture that goes with it.
pub const SCENE: usize = 4;

/// The tab's first page.
pub fn page() -> Box<dyn View> {
    let commands = Menu::new(super::CLAUDE, ABOUT, SCENE).with_badge(badge);
    Box::new(Sections::new("Claude", vec![Box::new(commands)]))
}

/// What the tab bar says about it.
fn badge(cx: &Cx<'_>) -> Option<(String, Tone)> {
    let _ = cx;
    None
}
