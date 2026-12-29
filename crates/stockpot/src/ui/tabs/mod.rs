//! The tabs along the top: what each is called, what it answers to, and its
//! first page.
//!
//! A tab is a stack of pages. This file only says which tabs there are; a
//! tab's own pages live in the file named after it.

pub(super) mod backups;
pub(super) mod claude;
pub(super) mod drops;
pub(super) mod hardware;
pub(super) mod home;
pub(super) mod menu;
pub(super) mod repos;
pub(super) mod software;
pub(super) mod station;
pub(super) mod time;

use super::view::{Cx, Tone, View};

/// The id of the tab that says what needs you.
pub(super) const HOME: &str = "home";
/// The id of the tab for what is installed.
pub(super) const SOFTWARE: &str = "software";
/// The id of the tab for firmware and devices.
pub(super) const HARDWARE: &str = "hardware";
/// The id of the tab for backups.
pub(super) const BACKUPS: &str = "backups";
/// The id of the tab for how the machine is set up.
pub(super) const STATION: &str = "station";
/// The id of the tab for how Claude Code is set up.
pub(super) const CLAUDE: &str = "claude";
/// The id of the tab for repositories.
pub(super) const REPOS: &str = "repos";
/// The id of the tab for time.
pub(super) const TIME: &str = "time";
/// The id of the tab for dead drops.
pub(super) const DROPS: &str = "drops";

/// One tab.
pub(super) struct Tab {
    /// What code calls it, and `stockpot ui <id>`.
    pub id: &'static str,
    /// What the tab bar calls it.
    pub name: &'static str,
    /// A few words for the command list.
    pub brief: &'static str,
    /// A sentence or two for the keys page.
    pub about: &'static str,
    /// Other names it answers to: the commands that live there.
    pub also: &'static [&'static str],
    /// Its pages, the first at the bottom.
    pub stack: Vec<Box<dyn View>>,
}

impl Tab {
    /// Whether it goes by `name`: its id, its name, or a command that lives there.
    pub(super) fn answers_to(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.id == name
            || self.name.to_lowercase() == name
            || self.name.to_lowercase().replace(' ', "-") == name
            || self.also.contains(&name.as_str())
    }

    /// A small mark for the tab bar: how much there wants attention.
    pub(super) fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        self.stack.first().and_then(|page| page.badge(cx))
    }
}

/// Every tab, in the order of the number keys.
pub(super) fn all() -> Vec<Tab> {
    vec![
        Tab {
            id: HOME,
            name: "Home",
            brief: "what needs you, and the day at a glance",
            about: "What needs you, worst first, and the day at a glance. Enter on a line goes \
                    to the tab that deals with it.",
            also: &["board", "status", "today"],
            stack: vec![home::page()],
        },
        Tab {
            id: SOFTWARE,
            name: "Software",
            brief: "updates, tools and disk space",
            about: software::ABOUT,
            also: &["restock", "devup", "updates", "clean", "space"],
            stack: vec![software::page()],
        },
        Tab {
            id: HARDWARE,
            name: "Hardware",
            brief: "firmware and devices",
            about: hardware::ABOUT,
            also: &["stove", "firmware", "laptop"],
            stack: vec![hardware::page()],
        },
        Tab {
            id: BACKUPS,
            name: "Backups",
            brief: "back up and restore",
            about: backups::ABOUT,
            also: &["freeze", "thaw", "backup", "restore", "freezer"],
            stack: vec![backups::page()],
        },
        Tab {
            id: STATION,
            name: "Station",
            brief: "is this machine set up to work on",
            about: station::ABOUT,
            also: &["doctor", "link", "setup-check", "dev-station"],
            stack: vec![station::page()],
        },
        Tab {
            id: CLAUDE,
            name: "Claude",
            brief: "Claude Code: hooks, status line, plugins, skills, MCP",
            about: claude::ABOUT,
            also: &[
                "setup",
                "garnish",
                "status-line",
                "line",
                "plugins",
                "skills",
                "hooks",
                "mcp",
                "pantry",
                "sous",
                "buddy",
            ],
            stack: vec![claude::page()],
        },
        Tab {
            id: REPOS,
            name: "Repos",
            brief: "pull requests, CI, dependencies and security",
            about: repos::ABOUT,
            also: &["shuck", "github", "skim", "ci", "prs", "renovate", "security"],
            stack: vec![repos::page()],
        },
        Tab {
            id: TIME,
            name: "Time",
            brief: "hours today and this week, and the nudges",
            about: time::ABOUT,
            also: &["garlic", "hours"],
            stack: vec![time::page()],
        },
        Tab {
            id: DROPS,
            name: "Drops",
            brief: "dead drops and their server",
            about: drops::ABOUT,
            also: &["drop", "serve", "dead-drop"],
            stack: vec![drops::page()],
        },
    ]
}

/// The number of the tab that answers to `name`.
pub(super) fn named(tabs: &[Tab], name: &str) -> Option<usize> {
    tabs.iter().position(|tab| tab.answers_to(name))
}

/// What a page is told in a test: a look that has happened, nothing running.
#[cfg(test)]
pub(super) fn test_cx(snapshot: &crate::snapshot::Snapshot) -> Cx<'_> {
    Cx {
        snapshot,
        looked: true,
        looking: false,
        dir: std::path::Path::new("/tmp"),
        offline: true,
        clock: std::time::Duration::from_millis(1234),
        motion: true,
        running: None,
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    };

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::{catalog::ENTRIES, view::Act},
    };

    #[test]
    fn there_are_nine_tabs_and_no_two_answer_to_one_name() {
        let tabs = all();
        assert_eq!(tabs.len(), 9, "one for each number key");
        let mut names = Vec::new();
        for tab in &tabs {
            names.push(tab.id.to_owned());
            names.push(tab.name.to_lowercase());
            names.extend(tab.also.iter().map(|name| (*name).to_owned()));
            assert_eq!(tab.id, tab.name.to_lowercase(), "an id is the name in small letters");
            assert_eq!(tab.stack.len(), 1);
            assert!(!tab.brief.is_empty() && !tab.about.is_empty());
        }
        names.sort();
        let before = names.len();
        names.dedup();
        // The id and the name are the same word, once for each tab.
        assert_eq!(names.len(), before - tabs.len(), "{names:?}");
    }

    #[test]
    fn every_command_has_a_tab_and_every_tab_answers_to_its_commands() {
        let tabs = all();
        for entry in ENTRIES {
            let tab = tabs.iter().find(|tab| tab.id == entry.tab);
            assert!(tab.is_some(), "{} is filed under {}", entry.name, entry.tab);
        }
        // `stockpot ui restock` and its like keep working.
        for (word, id) in [
            ("restock", SOFTWARE),
            ("stove", HARDWARE),
            ("freeze", BACKUPS),
            ("thaw", BACKUPS),
            ("doctor", STATION),
            ("setup", CLAUDE),
            ("garnish", CLAUDE),
            ("status-line", CLAUDE),
            ("shuck", REPOS),
            ("github", REPOS),
            ("garlic", TIME),
            ("drop", DROPS),
        ] {
            assert_eq!(named(&tabs, word).and_then(|at| tabs.get(at)).map(|tab| tab.id), Some(id));
        }
        assert_eq!(named(&tabs, "Repos"), named(&tabs, "repos"));
        assert_eq!(named(&tabs, "nope"), None);
    }

    #[test]
    fn no_first_page_takes_a_key_that_works_everywhere() {
        let snapshot = Snapshot::default();
        let cx = test_cx(&snapshot);
        let everywhere = [
            KeyCode::Char('1'),
            KeyCode::Char('9'),
            KeyCode::Tab,
            KeyCode::BackTab,
            KeyCode::Char('?'),
            KeyCode::Char(':'),
            KeyCode::Char('q'),
            KeyCode::Char('t'),
            KeyCode::Char('['),
            KeyCode::Char(']'),
            KeyCode::Esc,
        ];
        for tab in &mut all() {
            let Some(page) = tab.stack.first_mut() else { continue };
            assert!(!page.typing(), "{} starts out taking text", tab.id);
            for code in everywhere {
                let act = page.key(KeyEvent::new(code, KeyModifiers::NONE), &cx);
                assert!(matches!(act, Act::Pass), "{} takes {code:?}", tab.id);
            }
        }
    }

    #[test]
    fn every_first_page_draws_at_any_size_before_and_after_the_first_look() {
        let snapshot = Snapshot::default();
        for looked in [false, true] {
            let mut cx = test_cx(&snapshot);
            cx.looked = looked;
            for (width, height) in [(34, 6), (50, 12), (80, 24), (132, 43), (220, 70)] {
                for tab in &mut all() {
                    let Some(page) = tab.stack.first_mut() else { continue };
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| page.draw(f, f.area(), &cx)).unwrap();
                    assert_ne!(page.title(), "");
                    let _ = page.hints(&cx);
                    let _ = tab.badge(&cx);
                }
            }
        }
    }
}
