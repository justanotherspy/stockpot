//! The Repos tab: every repository of the owner, Renovate's updates as a
//! plan, the repository you are in, the security posture, and a pull
//! request's review with comments on its lines.
//!
//! The pages read GitHub in the background and show what was kept first.
//! None of them changes anything: a merge, a review and a posture fix are
//! each a plan that is asked about, then a `stockpot skim ... --apply` run
//! inside the screen.

mod common;
mod diffview;
#[cfg(test)]
mod fixtures;
mod here;
mod list;
mod listing;
mod pull;
mod reader;
mod repo;
mod review;
mod secure;
mod store;
mod updates;

use super::menu::Menu;
use crate::ui::{kit::sections::Sections, view::View};

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "Your repositories: what CI made of each default branch, Renovate's updates ready to merge, the open alerts and the posture checks. And the repository you are in: its pull requests, a review with comments on the lines, the action pins.";

/// The picture that goes with it.
pub(crate) const SCENE: usize = 2;

/// The tab's first page.
pub(crate) fn page() -> Box<dyn View> {
    let store = store::Store::new(common::state_dir()).shared();
    Box::new(Sections::new(
        "Repos",
        vec![
            Box::new(list::List::new(store.clone())),
            Box::new(updates::Updates::new(store.clone())),
            Box::new(here::Here::new(store.clone())),
            Box::new(secure::Secure::new(store)),
            Box::new(Menu::new(super::REPOS, ABOUT, SCENE)),
        ],
    ))
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::{tabs, view::Act},
    };

    #[test]
    fn the_tab_has_five_sections_and_every_one_draws_with_nothing_read() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page();
        let mut titles = Vec::new();
        for _ in 0..5 {
            titles.push(page.title());
            for (width, height) in [(34, 6), (70, 18), (100, 30), (220, 70)] {
                fixtures::screen(page.as_mut(), &cx, width, height);
            }
            assert!(!page.typing());
            let act = page.key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE), &cx);
            assert!(!matches!(act, Act::Pass), "right goes to the next section");
        }
        assert_eq!(
            titles,
            [
                "Repos › Repos",
                "Repos › Updates",
                "Repos › This repo",
                "Repos › Security",
                "Repos › Commands"
            ]
        );
        assert_eq!(page.title(), "Repos › Repos", "and round again");
        // Offline and with nothing kept, the first page says so in one place.
        let text = fixtures::screen(page.as_mut(), &cx, 100, 30).join("\n");
        assert!(text.contains("Offline"), "{text}");
        assert_eq!(page.badge(&cx), None);
    }
}
