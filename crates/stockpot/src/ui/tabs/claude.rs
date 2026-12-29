//! The Claude tab: how Claude Code is set up on this machine and in this repository.
//!
//! Seven parts side by side. Setup is the checklist `stockpot setup` prints,
//! with what the pantry's doctor finds under it. Plugins, Skills, Hooks and
//! MCP are what the pantry reads, a row a thing, narrowed by one scope
//! filter they share. Status line shows garnish's presets as they would
//! look. Commands is the tab's list of commands.
//!
//! Every part reads the same look ([`stock::Shared`]), taken off the
//! screen's thread. No part changes anything: a key makes a question that
//! lists the steps, and a yes runs a real command (`stockpot setup --apply`,
//! `stockpot pantry ... --apply`, `stockpot garnish config init`).

use std::rc::Rc;

use super::menu::Menu;
use crate::ui::{kit::sections::Sections, view::View};

mod checklist;
mod line;
mod list;
mod reader;
mod stock;

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "How Claude Code is set up here: stockpot's hooks and status line, and the plugins, skills and MCP servers around them.";

/// The picture that goes with it.
pub(crate) const SCENE: usize = 4;

/// The tab's first page.
pub(crate) fn page() -> Box<dyn View> {
    parts(&stock::Shared::new(stock::look), line::current)
}

/// The tab's parts over one shared look.
fn parts(shared: &stock::Handle, current: line::Current) -> Box<dyn View> {
    let list = |kind| -> Box<dyn View> { Box::new(list::List::new(kind, Rc::clone(shared))) };
    Box::new(Sections::new(
        "Claude",
        vec![
            Box::new(checklist::Checklist::new(Rc::clone(shared))),
            list(list::Kind::Plugins),
            list(list::Kind::Skills),
            list(list::Kind::Hooks),
            list(list::Kind::Mcp),
            Box::new(line::StatusLine::new(Rc::clone(shared), current)),
            Box::new(Menu::new(super::CLAUDE, ABOUT, SCENE)),
        ],
    ))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    };

    use super::{stock::testing::Kitchen, *};
    use crate::{
        snapshot::Snapshot,
        ui::{
            tabs,
            view::{Act, Cx, Reply, Tone},
        },
    };

    /// `stockpot setup` and `stockpot link` only look, so their pages run
    /// them without a question; the entries that do it ask first, and not
    /// when they are told to only plan.
    #[test]
    fn looking_at_the_setup_asks_nothing_and_doing_it_asks_unless_it_only_plans() {
        use crate::ui::{catalog::ENTRIES, command::CommandPage, view::Risk};
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let press =
            |page: &mut CommandPage, code| page.key(KeyEvent::new(code, KeyModifiers::NONE), &cx);
        let entry = |words: &[&str]| ENTRIES.iter().find(|entry| entry.words == words).unwrap();
        for name in ["setup", "link"] {
            let mut page = CommandPage::new(entry(&[name]));
            let Act::Run(run) = press(&mut page, KeyCode::Char('a')) else {
                panic!("looking at {name} asks nothing")
            };
            assert_eq!(run.args, [name]);

            let doing = entry(&[name, "--apply"]);
            let mut page = CommandPage::new(doing);
            let Act::Ask(ask) = press(&mut page, KeyCode::Char('a')) else {
                panic!("{name} --apply asks first")
            };
            assert_eq!(ask.lines, [format!("stockpot {name} --apply")]);
            assert_eq!(ask.risk, Risk::Changes);
            assert!(matches!(page.reply(&Reply::No("command.go"), &cx), Act::None));
            let Act::Run(run) = page.reply(&Reply::Yes("command.go"), &cx) else {
                panic!("a yes runs it")
            };
            assert_eq!(run.args, [name, "--apply"]);

            let plan = doing.fields.iter().position(|field| field.label == "plan").unwrap();
            for _ in 0..plan {
                press(&mut page, KeyCode::Down);
            }
            press(&mut page, KeyCode::Enter);
            let Act::Run(run) = press(&mut page, KeyCode::Char('a')) else {
                panic!("only planning asks nothing")
            };
            assert_eq!(run.args, [name, "--apply", "--plan"]);
        }
    }

    fn defaults() -> (garnish::config::Config, Option<PathBuf>) {
        (garnish::config::parse("", &garnish::modules::SCHEMAS).0, None)
    }

    fn drawn(page: &mut Box<dyn View>, width: u16, height: u16, cx: &Cx<'_>) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press(page: &mut Box<dyn View>, code: KeyCode, cx: &Cx<'_>) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn the_seven_parts_fit_in_seventy_columns_with_the_tab_s_mark() {
        let kitchen = Kitchen::empty();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = parts(&kitchen.shared(), defaults);
        let text = drawn(&mut page, 70, 16, &cx);
        let strip = text.lines().next().unwrap();
        for name in ["Setup", "Plugins", "Skills", "Hooks", "MCP", "Status line", "Commands"] {
            assert!(strip.contains(name), "{name} is cut off: {strip:?}");
        }
        // The tab is marked with what is not in place yet.
        let (count, tone) = page.badge(&cx).unwrap();
        assert_eq!(tone, Tone::Warn);
        assert!(strip.contains(&format!("Setup {count}")), "{strip:?}");
        assert_eq!(page.title(), "Claude › Setup");
    }

    #[test]
    fn right_goes_through_every_part_and_each_draws_at_every_size() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = parts(&kitchen.shared(), defaults);
        let mut titles = vec![page.title()];
        for _ in 0..6 {
            press(&mut page, KeyCode::Right, &cx);
            titles.push(page.title());
            for (width, height) in [(34, 6), (50, 12), (70, 18), (80, 24), (132, 43), (220, 70)] {
                drawn(&mut page, width, height, &cx);
            }
            assert!(!page.typing());
        }
        assert_eq!(
            titles,
            [
                "Claude › Setup",
                "Claude › Plugins",
                "Claude › Skills",
                "Claude › Hooks",
                "Claude › MCP",
                "Claude › Status line",
                "Claude › Commands",
            ]
        );
        press(&mut page, KeyCode::Right, &cx);
        assert_eq!(page.title(), "Claude › Setup", "and round again");
    }

    #[test]
    fn an_answer_reaches_only_the_part_that_asked() {
        let kitchen = Kitchen::stocked();
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        cx.dir = &kitchen.repo;
        let mut page = parts(&kitchen.shared(), defaults);
        // The parts' answers come back together.
        let all = |act: Act| match act {
            Act::Many(acts) => acts,
            Act::None => Vec::new(),
            one => vec![one],
        };
        // Nobody asked anything: a yes from nowhere starts nothing.
        for tag in [
            "claude.setup.ask",
            "claude.plugins.ask",
            "claude.hooks.ask",
            "claude.mcp.ask",
            "claude.line.ask",
        ] {
            let acts = all(page.reply(&Reply::Yes(tag), &cx));
            let ran = acts.iter().filter(|act| matches!(act, Act::Run(_))).count();
            // Setup's own yes always has a command; the others need a question first.
            assert_eq!(ran, usize::from(tag == "claude.setup.ask"), "{tag}");
        }
        // A folder named once is taken once, though every part hears of it.
        let folder = kitchen.tmp.path().canonicalize().unwrap();
        let acts = all(page.reply(&Reply::Text(stock::UNDER, folder.display().to_string()), &cx));
        assert!(matches!(acts.as_slice(), [Act::Redraw]), "one part answers");
        let wrong = all(page.reply(&Reply::Text(stock::UNDER, "no-such-folder".to_owned()), &cx));
        assert!(matches!(wrong.as_slice(), [Act::Say(_, Tone::Bad)]), "a wrong one is said once");
    }

    #[test]
    fn the_tab_as_the_screen_makes_it_changes_nothing_by_being_drawn() {
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        cx.looked = false;
        let mut page = page();
        for (width, height) in [(34, 6), (80, 24)] {
            let text = drawn(&mut page, width, height, &cx);
            assert!(text.contains("Looking") || width < 40, "{text}");
        }
        assert_eq!(page.badge(&cx), None);
        assert!(!page.busy(), "no look starts before the screen has had its own");
    }
}
