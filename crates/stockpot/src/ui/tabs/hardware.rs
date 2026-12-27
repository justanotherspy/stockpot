//! The Hardware tab: this laptop's firmware and what is waiting for it.

use super::menu::Menu;
use crate::ui::{
    kit::sections::Sections,
    view::{Cx, Tone, View},
};

/// A few words about the tab, over its list of commands.
pub const ABOUT: &str = "Firmware for this laptop and what is plugged into it. Updates are listed first and written only when you say so, on mains power and with a backup behind you.";

/// The picture that goes with it.
pub const SCENE: usize = 6;

/// The tab's first page.
pub fn page() -> Box<dyn View> {
    let commands = Menu::new(super::HARDWARE, ABOUT, SCENE).with_badge(badge);
    Box::new(Sections::new("Hardware", vec![Box::new(commands)]))
}

/// What the tab bar says about it.
fn badge(cx: &Cx<'_>) -> Option<(String, Tone)> {
    let waiting = cx.snapshot.laptop.firmware.len();
    (waiting > 0).then(|| (waiting.to_string(), Tone::Warn))
}
