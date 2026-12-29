//! The Software tab: the toolchains and tools restock keeps fresh, and the disk they take.
//!
//! Its first three pages are plans: what `stockpot restock` would update, what
//! `--install` could add to it, and what `--clean` could free. Each is made off the screen's
//! thread, shown as steps to choose from, and run only after a yes, as the
//! same command a person would type with `--apply`.

mod install;
mod plan_page;
mod space;
mod updates;

use self::{install::Install, plan_page::PlanPage, space::DiskSpace, updates::Updates};
use super::menu::Menu;
use crate::ui::{kit::sections::Sections, view::View};

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "Toolchains, command-line tools and the system's own packages, kept fresh by restock. The plan comes first: nothing is installed or removed until you run it.";

/// The picture that goes with it.
pub(crate) const SCENE: usize = 1;

/// The tab's first page.
pub(crate) fn page() -> Box<dyn View> {
    Box::new(Sections::new(
        "Software",
        vec![
            Box::new(PlanPage::<Updates>::new(updates::look)),
            Box::new(PlanPage::<Install>::new(install::look)),
            Box::new(PlanPage::<DiskSpace>::new(space::look)),
            Box::new(Menu::new(super::SOFTWARE, ABOUT, SCENE)),
        ],
    ))
}

#[cfg(test)]
mod tests {
    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    };

    use super::{plan_page::Look, *};
    use crate::{
        snapshot::{Snapshot, Toolchain},
        ui::{
            tabs,
            view::{Act, Cx, Reply, Tone},
        },
    };

    /// The tab as it is on a machine restock is for, with plans from fixtures.
    fn stocked() -> Sections {
        Sections::new(
            "Software",
            vec![
                Box::new(PlanPage::<Updates>::new(|| Look::Found(updates::tests::plan()))),
                Box::new(PlanPage::<Install>::new(|| Look::Found(install::tests::found()))),
                Box::new(PlanPage::<DiskSpace>::new(|| Look::Found(space::tests::found()))),
                Box::new(Menu::new(tabs::SOFTWARE, ABOUT, SCENE)),
            ],
        )
    }

    fn settle(page: &mut dyn View, cx: &Cx<'_>) {
        while page.busy() {
            page.tick(cx);
            std::thread::yield_now();
        }
    }

    fn drawn(page: &mut dyn View, width: u16, height: u16, cx: &Cx<'_>) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                let row: String = (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect();
                row.trim_end().to_owned() + "\n"
            })
            .collect()
    }

    fn press(page: &mut dyn View, code: KeyCode, cx: &Cx<'_>) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn updates_then_install_then_disk_space_then_the_commands() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = stocked();
        assert_eq!(page.title(), "Software › Updates");
        page.shown(&cx);
        settle(&mut page, &cx);
        let text = drawn(&mut page, 100, 24, &cx);
        assert!(text.starts_with("  Updates 2   Install   Disk space   Commands"), "{text}");
        assert!(text.contains("  UPDATES  2 to check · all 2 chosen"), "{text}");
        // The other pages look when they come into sight, not before.
        press(&mut page, KeyCode::Right, &cx);
        assert_eq!(page.title(), "Software › Install");
        assert!(page.busy());
        settle(&mut page, &cx);
        press(&mut page, KeyCode::Right, &cx);
        assert_eq!(page.title(), "Software › Disk space");
        assert!(page.busy());
        settle(&mut page, &cx);
        assert!(drawn(&mut page, 100, 24, &cx).contains("  DISK SPACE  4.4 GB could be freed"));
        press(&mut page, KeyCode::Right, &cx);
        assert_eq!(page.title(), "Software › Commands");
        let text = drawn(&mut page, 100, 24, &cx);
        assert!(text.contains("Update plan") && text.contains("Free disk space"), "{text}");
    }

    #[test]
    fn the_badge_is_the_number_of_modules_due() {
        let due = vec!["rustup".to_owned(), "go".to_owned(), "bun".to_owned()];
        let snapshot = Snapshot {
            toolchain: Toolchain { due, ..Toolchain::default() },
            ..Snapshot::default()
        };
        let cx = tabs::test_cx(&snapshot);
        // From the screen's own look until the page has made its plan.
        let mut page = stocked();
        assert_eq!(page.badge(&cx), Some(("3".to_owned(), Tone::Warn)));
        page.shown(&cx);
        settle(&mut page, &cx);
        assert_eq!(page.badge(&cx), Some(("2".to_owned(), Tone::Warn)));
        let nothing = Snapshot::default();
        assert_eq!(stocked().badge(&tabs::test_cx(&nothing)), None);
    }

    #[test]
    fn the_palette_plans_updates_and_measures() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = stocked();
        let names: Vec<String> = page.commands().into_iter().map(|(name, _)| name).collect();
        assert_eq!(
            names.iter().take(4).map(String::as_str).collect::<Vec<_>>(),
            [
                "Plan the updates again",
                "Check everything that is due",
                "See which tools can be installed",
                "See what can be freed"
            ]
        );
        // Measuring goes to the page that shows it.
        page.command(3, &cx);
        assert_eq!(page.title(), "Software › Disk space");
        assert!(page.busy());
        settle(&mut page, &cx);
        // Updating everything asks first, with every module that is due.
        page.command(0, &cx);
        settle(&mut page, &cx);
        let Act::Many(acts) = page.command(1, &cx) else { panic!("it goes there and asks") };
        assert_eq!(page.title(), "Software › Updates");
        let ask = acts.into_iter().find_map(|act| match act {
            Act::Ask(ask) => Some(ask),
            _ => None,
        });
        let ask = ask.unwrap();
        assert_eq!((ask.title.as_str(), ask.lines.len()), ("Check 2 tools for updates?", 4));
        // And the yes is the command a person would type.
        let Act::Many(acts) = page.reply(&Reply::Yes("software.updates.apply"), &cx) else {
            panic!("it runs")
        };
        let ran: Vec<Vec<String>> = acts
            .into_iter()
            .filter_map(|act| match act {
                Act::Run(run) => Some(run.args),
                _ => None,
            })
            .collect();
        assert_eq!(ran, [["restock", "--apply", "rustup", "go"]]);
    }

    #[test]
    fn the_form_that_frees_space_offers_only_what_comes_back() {
        use crate::ui::catalog::{self, Kind};
        let offered = |words: &[&str]| -> Vec<String> {
            let entry = catalog::find(words).unwrap();
            let lists = entry.fields.iter().filter_map(|field| match field.kind {
                Kind::Many(_, list) => Some(list()),
                _ => None,
            });
            lists.flatten().collect()
        };
        // A form's question takes a plain yes. Old logs are gone for good, and
        // that takes a typed word, which only the Disk space page asks for.
        let form = offered(&["restock", "--clean", "--apply"]);
        assert!(form.contains(&"uv".to_owned()), "{form:?}");
        assert!(form.iter().all(|name| devup::comes_back(name)), "{form:?}");
        assert!(!form.contains(&"logs".to_owned()), "{form:?}");
        // The plan removes nothing, so it shows them all.
        assert!(offered(&["restock", "--clean", "--plan"]).contains(&"logs".to_owned()));
    }

    #[test]
    fn on_this_machine_the_real_page_offers_nothing_that_would_run() {
        // The real looks, on whatever the tests run on. Only a machine that
        // is not a Mac, Pop!_OS or Ubuntu has something to check here.
        if devup::supported() {
            return;
        }
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page();
        page.shown(&cx);
        settle(page.as_mut(), &cx);
        for _ in 0..3 {
            let text = drawn(page.as_mut(), 100, 24, &cx);
            assert!(text.contains(devup::ELSEWHERE), "{text}");
            for code in [KeyCode::Char('a'), KeyCode::Enter, KeyCode::Char(' '), KeyCode::Char('*')]
            {
                assert!(!matches!(press(page.as_mut(), code, &cx), Act::Ask(_) | Act::Run(_)));
            }
            press(page.as_mut(), KeyCode::Right, &cx);
            settle(page.as_mut(), &cx);
        }
        assert_eq!(page.badge(&cx), None);
    }
}
