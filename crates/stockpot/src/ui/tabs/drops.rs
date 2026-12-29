//! The Drops tab: dead drops: what waits in the queue, what was given up on,
//! and one to send from here.

mod queue;
mod seen;
mod send;
mod setup;

use super::menu::Menu;
use crate::ui::{kit::sections::Sections, view::View};

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "Dead drops: short notes a server takes in and passes on to Slack. What waits in its queue, what it gave up on, and a drop to send from here.";

/// The picture that goes with it.
pub(crate) const SCENE: usize = 5;

/// The tab's first page: the queue, a drop to send, and the commands. The
/// queue carries the tab's badge.
pub(crate) fn page() -> Box<dyn View> {
    let source = seen::Source::real();
    Box::new(Sections::new(
        "Drops",
        vec![
            Box::new(queue::QueuePage::new(source.clone())),
            Box::new(send::SendPage::new(source)),
            Box::new(Menu::new(super::DROPS, ABOUT, SCENE)),
        ],
    ))
}
