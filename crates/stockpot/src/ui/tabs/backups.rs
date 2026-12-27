//! The Backups tab: encrypted backups and the way back from one.

use super::menu::Menu;
use crate::ui::{
    kit::sections::Sections,
    view::{Cx, Tone, View},
};

/// A few words about the tab, over its list of commands.
pub const ABOUT: &str = "Encrypted backups of what cannot be downloaded again, checked after they are written, and the way back from one.";

/// The picture that goes with it.
pub const SCENE: usize = 1;

/// The tab's first page.
pub fn page() -> Box<dyn View> {
    let commands = Menu::new(super::BACKUPS, ABOUT, SCENE).with_badge(badge);
    Box::new(Sections::new("Backups", vec![Box::new(commands)]))
}

/// What the tab bar says about it.
fn badge(cx: &Cx<'_>) -> Option<(String, Tone)> {
    (cx.looked && !cx.snapshot.laptop.backup.recent).then(|| ("!".to_owned(), Tone::Warn))
}
