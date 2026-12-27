//! The Software tab: the toolchains and tools restock keeps fresh, and the disk they take.

use super::menu::Menu;
use crate::ui::{
    kit::sections::Sections,
    view::{Cx, Tone, View},
};

/// A few words about the tab, over its list of commands.
pub const ABOUT: &str = "Toolchains, command-line tools and the system's own packages, kept fresh by restock. The plan comes first: nothing is installed or removed until you run it.";

/// The picture that goes with it.
pub const SCENE: usize = 1;

/// The tab's first page.
pub fn page() -> Box<dyn View> {
    let commands = Menu::new(super::SOFTWARE, ABOUT, SCENE).with_badge(badge);
    Box::new(Sections::new("Software", vec![Box::new(commands)]))
}

/// What the tab bar says about it.
fn badge(cx: &Cx<'_>) -> Option<(String, Tone)> {
    let due = cx.snapshot.toolchain.due.len();
    (due > 0).then(|| (due.to_string(), Tone::Warn))
}
