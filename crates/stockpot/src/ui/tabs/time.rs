//! The Time tab: the hours you and your agents put in, and the nudges to stop.

pub(super) mod address;
mod history;
mod hours;
mod seen;
mod settings;
pub(super) mod shapes;
mod today;
pub(super) mod watch;

use super::menu::Menu;
use crate::ui::{
    kit::sections::Sections,
    view::{Run, View},
};

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "How long you and your agents have been at it today and this week, and the nudges that tell you to stop.";

/// The picture that goes with it.
pub(crate) const SCENE: usize = 3;

/// The tab's first page: today, the days before it, the settings, and the
/// commands.
pub(crate) fn page() -> Box<dyn View> {
    let source = seen::Source::real();
    Box::new(Sections::new(
        "Time",
        vec![
            Box::new(today::Today::new(source.clone())),
            Box::new(history::History::new(source.clone())),
            Box::new(settings::Settings::new(source)),
            Box::new(Menu::new(super::TIME, ABOUT, SCENE)),
        ],
    ))
}

/// A command that runs out of sight: `stockpot` and then `words`. The shell
/// says how it went, and shows what it printed when it failed.
pub(super) fn quiet(title: &str, words: &[&str], tag: &'static str) -> Run {
    Run {
        title: title.to_owned(),
        args: words.iter().map(ToString::to_string).collect(),
        tag,
        quiet: true,
        ..Run::default()
    }
}
