//! The Hardware tab: this laptop's firmware and what the machine is.
//!
//! Three parts: the firmware updates fwupd has waiting with the checks that
//! go before them, the facts of the laptop, and the commands. The pages only
//! read; what installs anything is `stockpot stove --apply`, run in the
//! terminal inside the screen after a yes and a typed word.

mod firmware;
mod laptop;
mod source;

use std::sync::Arc;

use super::menu::Menu;
use crate::ui::{kit::sections::Sections, view::View};

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "Firmware for this machine and what is plugged into it. Updates are listed first and written only when you say so, on mains power and with a backup behind you.";

/// The picture that goes with it.
pub(crate) const SCENE: usize = 6;

/// The tab's first page.
pub(crate) fn page() -> Box<dyn View> {
    let source: Arc<dyn source::Machine> = Arc::new(source::Real);
    Box::new(Sections::new(
        "Hardware",
        vec![
            Box::new(firmware::Stove::new(Arc::clone(&source))),
            Box::new(laptop::Facts::new(source)),
            Box::new(Menu::new(super::HARDWARE, ABOUT, SCENE)),
        ],
    ))
}
