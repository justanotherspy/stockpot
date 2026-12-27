//! The Repos tab: the repository you are in: its pull request, CI, pins and alerts.

use super::menu::Menu;
use crate::ui::{
    kit::sections::Sections,
    view::{Cx, Tone, View},
};

/// A few words about the tab, over its list of commands.
pub const ABOUT: &str = "The repository you are in: its pull request and what CI made of it, the reviews, the action pins and the security alerts.";

/// The picture that goes with it.
pub const SCENE: usize = 2;

/// The tab's first page.
pub fn page() -> Box<dyn View> {
    let commands = Menu::new(super::REPOS, ABOUT, SCENE).with_badge(badge);
    Box::new(Sections::new("Repos", vec![Box::new(commands)]))
}

/// What the tab bar says about it.
fn badge(cx: &Cx<'_>) -> Option<(String, Tone)> {
    let s = cx.snapshot;
    if s.ci.verdict == "failing" {
        return Some((s.ci.failed.len().max(1).to_string(), Tone::Bad));
    }
    (s.pins.unpinned > 0).then(|| (s.pins.unpinned.to_string(), Tone::Warn))
}
