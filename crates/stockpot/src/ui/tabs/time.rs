//! The Time tab: the hours you and your agents put in, and the nudges to stop.

use super::menu::Menu;
use crate::ui::{
    kit::sections::Sections,
    view::{Cx, Tone, View},
};

/// A few words about the tab, over its list of commands.
pub const ABOUT: &str = "How long you and your agents have been at it today and this week, and the nudges that tell you to stop.";

/// The picture that goes with it.
pub const SCENE: usize = 3;

/// The tab's first page.
pub fn page() -> Box<dyn View> {
    let commands = Menu::new(super::TIME, ABOUT, SCENE).with_badge(badge);
    Box::new(Sections::new("Time", vec![Box::new(commands)]))
}

/// What the tab bar says about it.
fn badge(cx: &Cx<'_>) -> Option<(String, Tone)> {
    cx.snapshot.time.nudges_paused.then(|| ("paused".to_owned(), Tone::Plain))
}
