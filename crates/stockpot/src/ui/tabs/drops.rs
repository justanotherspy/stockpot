//! The Drops tab: dead drops: what was sent, what waits and what was given up on.

use super::menu::Menu;
use crate::ui::{
    kit::sections::Sections,
    view::{Cx, Tone, View},
};

/// A few words about the tab, over its list of commands.
pub const ABOUT: &str = "Dead drops sent from this machine: what waits to go out, what was given up on, and the server that takes them in.";

/// The picture that goes with it.
pub const SCENE: usize = 5;

/// The tab's first page.
pub fn page() -> Box<dyn View> {
    let commands = Menu::new(super::DROPS, ABOUT, SCENE).with_badge(badge);
    Box::new(Sections::new("Drops", vec![Box::new(commands)]))
}

/// What the tab bar says about it.
fn badge(cx: &Cx<'_>) -> Option<(String, Tone)> {
    let s = &cx.snapshot.drops;
    if s.dead > 0 {
        return Some((s.dead.to_string(), Tone::Bad));
    }
    (s.queued > 0).then(|| (s.queued.to_string(), Tone::Plain))
}
