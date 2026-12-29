//! The plan of `stockpot restock --clean`: what takes room and could give it
//! back, a thing a step. Everything in here reads what a look found. The
//! removing itself is `stockpot restock --clean --apply` with the chosen names.

use std::time::Duration;

use devup::{Space, human};
use ratatui::text::Span;

use super::plan_page::{Do, Kind, Look};
use crate::ui::{
    kit::{
        draw::{muted, strong},
        plan::{PlanList, Step},
        text::plain,
    },
    view::{Ask, Cx, Risk, Tone},
};

/// The word to type before something goes that does not come back.
const WORD: &str = "remove";

/// What can be freed, as a kind of plan.
pub(super) struct DiskSpace;

/// What takes room on this machine and could give it back. Reads only: it
/// measures folders and asks each tool where its cache is.
pub(super) fn look() -> Look<Vec<Space>> {
    if !devup::supported() {
        return Look::Elsewhere;
    }
    let mut found = devup::space();
    if let Ok(home) = std::env::var("HOME") {
        found
            .iter_mut()
            .flat_map(|space| space.paths.iter_mut())
            .for_each(|path| *path = tilde(path, &home));
    }
    Look::Found(found)
}

/// `path` with the home directory written `~`, as a person would say it: a
/// long home makes a line the screen has to cut. Only for showing: the run is
/// handed names, never these paths.
fn tilde(path: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => path.to_owned(),
    }
}

impl Kind for DiskSpace {
    type Found = Vec<Space>;

    const TITLE: &'static str = "Disk space";
    const LOOKING: &'static str = "Measuring what could be freed";
    const VERB: &'static str = "free";
    const AGAIN: &'static str = "measure again";
    const IDLE: &'static str = "Nothing here can be freed";
    const EMPTY: (&'static str, &'static str) = (
        "Nothing worth freeing",
        "No cache, old build or log on this machine takes more than 10 MB. A tidy kitchen.",
    );
    const ASK: &'static str = "software.space.apply";
    const RUN: &'static str = "software.space.ran";
    // The look walks whole caches, so it is not made again in passing.
    const FRESH: Duration = Duration::from_secs(300);
    const PARTY: bool = false;
    const WORDS: &'static [&'static str] = &["restock", "--clean", "--apply"];
    const COMMANDS: &'static [(&'static str, &'static str, Do)] = &[(
        "See what can be freed",
        "Measure the caches, old builds and logs. Nothing is removed.",
        Do::Again,
    )];

    fn steps(found: &Self::Found) -> Vec<Step> {
        found
            .iter()
            .map(|space| {
                let detail = format!("{}{}", plain(&space.what), notes(space, "in use"));
                let step = Step::open(space.name, space.name, detail)
                    .with_right(human(space.bytes))
                    .risking(if space.renewable { Risk::Changes } else { Risk::Destroys });
                // What does not come back, or is busy, waits to be chosen by hand.
                if space.renewable && space.held_by.is_empty() { step } else { step.off() }
            })
            .collect()
    }

    fn head(found: &Self::Found, list: &PlanList) -> Vec<Span<'static>> {
        let all: u64 = found.iter().map(|space| space.bytes).sum();
        let chosen = match chosen(found, list).iter().map(|space| space.bytes).sum::<u64>() {
            0 => "nothing chosen".to_owned(),
            bytes => format!("{} chosen", human(bytes)),
        };
        vec![strong(format!("{} could be freed", human(all))), muted(format!(" · {chosen}"))]
    }

    fn about(found: &Self::Found, id: &str) -> Vec<String> {
        let Some(space) = found.iter().find(|space| space.name == id) else { return Vec::new() };
        let place = match space.paths.as_slice() {
            [] => String::new(),
            [one] => format!(" in {}", plain(one)),
            [first, more @ ..] => format!(" in {} and {} more", plain(first), more.len()),
        };
        let sudo = if space.sudo { " It asks for your password (sudo)." } else { "" };
        let how = space.command.as_deref().map_or_else(
            || "Removed by deleting what is listed.".to_owned(),
            |command| format!("Removed by: {}.", plain(command)),
        );
        let after = if !space.renewable {
            "Gone for good once removed: it does not come back by itself. It stays out until you \
             choose it."
                .to_owned()
        } else if space.held_by.is_empty() {
            "It is downloaded or built again when it is needed.".to_owned()
        } else {
            format!(
                "In use by {}. Quit that first: the run names it and waits for your word.",
                plain(&space.held_by.join("; "))
            )
        };
        vec![
            format!("{} of {}{place}.", human(space.bytes), plain(&space.what)),
            format!("{how}{sudo}"),
            after,
        ]
    }

    fn ask(found: &Self::Found, list: &PlanList) -> Ask {
        let chosen = chosen(found, list);
        let bytes = human(chosen.iter().map(|space| space.bytes).sum());
        let lines = chosen
            .iter()
            .map(|space| {
                let notes = notes(space, "in use, the run asks first");
                format!("{}: {}{notes}, {}", space.name, human(space.bytes), plain(&space.what))
            })
            .collect();
        let risk = list.risk();
        Ask {
            title: format!("Free {bytes}?"),
            lines,
            risk,
            yes: format!("Free {bytes}"),
            // What cannot be fetched again takes a typed word.
            word: (risk == Risk::Destroys).then(|| WORD.to_owned()),
            tag: Self::ASK,
        }
    }

    fn running(ids: &[String]) -> String {
        match ids {
            [one] => format!("Free {}", plain(one)),
            many => format!("Free {} things", many.len()),
        }
    }

    fn badge(_found: Option<&Self::Found>, _cx: &Cx<'_>) -> Option<(String, Tone)> {
        // Room that could be freed is an offer, not something that wants attention.
        None
    }
}

/// The things of `found` that are chosen in `list`, in the order found.
fn chosen<'a>(found: &'a [Space], list: &PlanList) -> Vec<&'a Space> {
    let ids = list.chosen_ids();
    found.iter().filter(|space| ids.iter().any(|id| id == space.name)).collect()
}

/// What sets a thing apart, in brackets after it: ` (sudo, gone for good)`.
/// Nothing for a cache that just goes and comes back.
fn notes(space: &Space, held: &str) -> String {
    let notes: Vec<&str> = [
        (space.sudo, "sudo"),
        (!space.renewable, "gone for good"),
        (!space.held_by.is_empty(), held),
    ]
    .into_iter()
    .filter_map(|(holds, note)| holds.then_some(note))
    .collect();
    if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) }
}

#[cfg(test)]
pub(super) mod tests {
    use ratatui::crossterm::event::KeyCode;

    use super::{
        super::plan_page::tests::{drawn, looked, press, words},
        *,
    };
    use crate::{
        snapshot::Snapshot,
        ui::{
            tabs,
            view::{Act, Reply, View},
        },
    };

    fn thing(name: &'static str, what: &str, bytes: u64) -> Space {
        Space {
            name,
            what: what.to_owned(),
            bytes,
            paths: vec![format!("/home/cook/.cache/{name}")],
            command: Some(format!("{name} cache clean")),
            sudo: false,
            renewable: true,
            held_by: Vec::new(),
        }
    }

    /// One of everything: a plain cache, one that asks for sudo, one that is
    /// in use, folders that are deleted, and logs that do not come back.
    pub(crate) fn found() -> Vec<Space> {
        vec![
            Space {
                paths: vec!["/var/cache/apt/archives".to_owned()],
                command: Some("sudo apt-get clean".to_owned()),
                sudo: true,
                ..thing("apt", "downloaded apt packages", 340_000_000)
            },
            Space {
                held_by: vec!["notes-app (pid 1234): uv tool uvx ladle".to_owned()],
                ..thing("uv", "uv's download cache", 1_200_000_000)
            },
            Space {
                paths: vec![
                    "/home/cook/repos/a/target".to_owned(),
                    "/home/cook/repos/b/target".to_owned(),
                ],
                command: None,
                ..thing("rust-builds", "2 Rust build folders unused for two weeks", 2_100_000_000)
            },
            Space {
                paths: vec!["/var/log/journal".to_owned()],
                command: Some("sudo journalctl --vacuum-size=200M".to_owned()),
                sudo: true,
                renewable: false,
                ..thing("logs", "system logs beyond the newest 200 MB", 800_000_000)
            },
        ]
    }

    fn look() -> Look<Vec<Space>> {
        Look::Found(found())
    }

    #[test]
    fn what_comes_back_is_chosen_and_the_rest_waits() {
        let steps = DiskSpace::steps(&found());
        let brief: Vec<(&str, bool, Risk, &str, &str)> = steps
            .iter()
            .map(|step| {
                (step.id.as_str(), step.on, step.risk, step.right.as_str(), step.detail.as_str())
            })
            .collect();
        assert_eq!(
            brief,
            [
                ("apt", true, Risk::Changes, "340 MB", "downloaded apt packages (sudo)"),
                ("uv", false, Risk::Changes, "1.2 GB", "uv's download cache (in use)"),
                (
                    "rust-builds",
                    true,
                    Risk::Changes,
                    "2.1 GB",
                    "2 Rust build folders unused for two weeks"
                ),
                (
                    "logs",
                    false,
                    Risk::Destroys,
                    "800 MB",
                    "system logs beyond the newest 200 MB (sudo, gone for good)"
                ),
            ]
        );
        assert!(steps.iter().all(|step| step.open));
    }

    #[test]
    fn the_page_shows_the_total_and_what_is_chosen() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<DiskSpace>(look, &cx);
        let text = drawn(&mut page, 110, 14, &cx);
        assert!(text.contains("  DISK SPACE  4.4 GB could be freed · 2.4 GB chosen"), "{text}");
        assert!(text.contains("▌◉ apt          downloaded apt packages (sudo)"), "{text}");
        assert!(text.contains(" ○ uv           uv's download cache (in use)"), "{text}");
        assert!(text.contains("340 MB") && text.contains("1.2 GB"), "{text}");
        assert!(
            text.contains("  340 MB of downloaded apt packages in /var/cache/apt/archives."),
            "{text}"
        );
        assert!(
            text.contains("  Removed by: sudo apt-get clean. It asks for your password (sudo)."),
            "{text}"
        );
        assert!(text.contains("  It is downloaded or built again when it is needed."), "{text}");
        assert_eq!((page.title().as_str(), page.badge(&cx)), ("Disk space", None));
        let keys: Vec<&str> = page.hints(&cx).iter().map(|hint| hint.keys).collect();
        assert_eq!(keys, ["a", "space", "*", "p", "↑↓"]);
        // Turning everything off says so.
        press(&mut page, KeyCode::Char(' '), &cx);
        press(&mut page, KeyCode::Down, &cx);
        press(&mut page, KeyCode::Char(' '), &cx);
        assert!(drawn(&mut page, 110, 14, &cx).contains("4.4 GB could be freed · nothing chosen"));
        let about = |id: &str| DiskSpace::about(&found(), id);
        assert_eq!(
            about("uv"),
            [
                "1.2 GB of uv's download cache in /home/cook/.cache/uv.",
                "Removed by: uv cache clean.",
                "In use by notes-app (pid 1234): uv tool uvx ladle. Quit that first: the run names \
                 it and waits for your word.",
            ]
        );
        assert_eq!(
            about("rust-builds"),
            [
                "2.1 GB of 2 Rust build folders unused for two weeks in /home/cook/repos/a/target and \
                 1 more.",
                "Removed by deleting what is listed.",
                "It is downloaded or built again when it is needed.",
            ]
        );
        assert!(about("logs")[2].starts_with("Gone for good once removed"));
        assert_eq!(about("nope"), Vec::<String>::new());
    }

    #[test]
    fn a_yes_removes_exactly_what_was_chosen() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<DiskSpace>(look, &cx);
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!("it asks") };
        assert_eq!((ask.title.as_str(), ask.yes.as_str()), ("Free 2.4 GB?", "Free 2.4 GB"));
        assert_eq!(
            ask.lines,
            [
                "apt: 340 MB (sudo), downloaded apt packages",
                "rust-builds: 2.1 GB, 2 Rust build folders unused for two weeks",
            ]
        );
        // What is chosen comes back when it is needed: a change, and a plain yes.
        assert_eq!((ask.risk, ask.word, ask.tag), (Risk::Changes, None, "software.space.apply"));
        let Act::Run(run) = page.reply(&Reply::Yes("software.space.apply"), &cx) else {
            panic!("it runs")
        };
        assert_eq!(run.args, ["restock", "--clean", "--apply", "apt", "rust-builds"]);
        assert_eq!((run.title.as_str(), run.tag), ("Free 2 things", "software.space.ran"));
        assert!(run.program.is_none() && !run.party);
        assert!(matches!(
            page.reply(&Reply::Ran("software.space.ran", Some(1)), &cx),
            Act::Refresh
        ));
        assert!(page.busy());
    }

    #[test]
    fn what_does_not_come_back_takes_a_typed_word() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<DiskSpace>(look, &cx);
        // Everything, the logs and the busy cache too.
        press(&mut page, KeyCode::Char('*'), &cx);
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!("it asks") };
        assert_eq!(ask.title, "Free 4.4 GB?");
        assert_eq!((ask.risk, ask.word.as_deref()), (Risk::Destroys, Some("remove")));
        assert_eq!(
            ask.lines[1..],
            [
                "uv: 1.2 GB (in use, the run asks first), uv's download cache",
                "rust-builds: 2.1 GB, 2 Rust build folders unused for two weeks",
                "logs: 800 MB (sudo, gone for good), system logs beyond the newest 200 MB",
            ]
        );
        let Act::Run(run) = page.reply(&Reply::Yes("software.space.apply"), &cx) else {
            panic!("it runs")
        };
        assert_eq!(run.args, ["restock", "--clean", "--apply", "apt", "uv", "rust-builds", "logs"]);
        // One thing, by its name.
        assert_eq!(DiskSpace::running(&["logs".to_owned()]), "Free logs");
    }

    #[test]
    fn nothing_worth_freeing_is_said_pleasantly() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<DiskSpace>(|| Look::Found(Vec::new()), &cx);
        let text = words(&drawn(&mut page, 80, 12, &cx));
        assert!(text.contains("Nothing worth freeing"), "{text}");
        assert!(text.contains("takes more than 10 MB. A tidy kitchen."), "{text}");
        assert!(matches!(press(&mut page, KeyCode::Char('a'), &cx), Act::Say(..)));
    }

    #[test]
    fn a_path_under_home_is_written_with_a_tilde() {
        assert_eq!(tilde("/home/cook/.cache/uv", "/home/cook"), "~/.cache/uv");
        assert_eq!(tilde("/home/cook/.cache/uv", "/home/cook/"), "~/.cache/uv");
        assert_eq!(tilde("/home/cook", "/home/cook"), "~");
        // Somebody else's home, the system's folders and a home of nothing stay as they are.
        assert_eq!(tilde("/home/cookie/.cache", "/home/cook"), "/home/cookie/.cache");
        assert_eq!(tilde("/var/cache/apt/archives", "/home/cook"), "/var/cache/apt/archives");
        assert_eq!(tilde("/var/log/journal", "/"), "/var/log/journal");
        assert_eq!(tilde("/var/log/journal", ""), "/var/log/journal");
    }

    #[test]
    fn it_fits_any_size() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<DiskSpace>(look, &cx);
        for (width, height) in [(34, 6), (50, 12), (80, 24), (132, 43), (220, 70)] {
            let text = drawn(&mut page, width, height, &cx);
            assert!(text.contains("DISK SPACE"), "{width}x{height}: {text}");
        }
    }
}
