//! The Backups tab: encrypted backups and the way back from one.
//!
//! Three parts: the next backup and how the last one stands, the backups
//! there are to restore from, and the commands. The pages only read; what
//! changes anything is `stockpot freeze --apply` or `stockpot thaw --apply`,
//! run in the terminal inside the screen after a yes.

mod backup;
mod inside;
pub(crate) mod lines;
mod restore;
mod source;

use std::sync::Arc;

use super::menu::Menu;
use crate::ui::{kit::sections::Sections, view::View};

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "Encrypted backups of what cannot be downloaded again, checked after they are written, and the way back from one.";

/// The picture that goes with it.
pub(crate) const SCENE: usize = 1;

/// The tab's first page.
pub(crate) fn page() -> Box<dyn View> {
    let source: Arc<dyn source::Freezer> = Arc::new(source::Real);
    Box::new(Sections::new(
        "Backups",
        vec![
            Box::new(backup::Backup::new(Arc::clone(&source))),
            Box::new(restore::Restore::new(source)),
            Box::new(Menu::new(super::BACKUPS, ABOUT, SCENE)),
        ],
    ))
}
