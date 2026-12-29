//! The plan of the updates: what `stockpot restock` would do, a module a
//! step. Everything in here reads a plan that was already made. The run
//! itself is `stockpot restock --apply` with the chosen modules.

use std::time::Duration;

use devup::{PlanItem, PlanState};
use ratatui::text::Span;

use super::plan_page::{Do, Kind, Look};
use crate::ui::{
    kit::{
        draw::{faint, muted, toned},
        plan::{PlanList, Step},
        text::ago,
    },
    view::{Ask, Cx, Tone},
};

/// The updates, as a kind of plan.
pub(super) struct Updates;

/// What a bare run would do with each module. Reads only.
pub(super) fn look() -> Look<Vec<PlanItem>> {
    if !devup::supported() {
        return Look::Elsewhere;
    }
    match devup::plan() {
        Ok(items) => Look::Found(items),
        Err(error) => Look::Failed(why(&error)),
    }
}

/// Why no plan could be made, down to the cause: "bad manifest" and the file
/// alone do not say what is wrong with the file.
fn why(error: &color_eyre::Report) -> String {
    plain(&format!("{error:#}"))
}

impl Kind for Updates {
    type Found = Vec<PlanItem>;

    const TITLE: &'static str = "Updates";
    const LOOKING: &'static str = "Planning the updates";
    const VERB: &'static str = "update";
    const AGAIN: &'static str = "plan again";
    const IDLE: &'static str = "Everything was checked lately. The pantry is stocked.";
    const EMPTY: (&'static str, &'static str) =
        ("Nothing to keep fresh", "The manifest lists no modules, so there is nothing to plan.");
    const ASK: &'static str = "software.updates.apply";
    const RUN: &'static str = "software.updates.ran";
    // Cheap to make: it reads the manifest, the stamps and the PATH.
    const FRESH: Duration = Duration::from_secs(30);
    const PARTY: bool = true;
    const WORDS: &'static [&'static str] = &["restock", "--apply"];
    const COMMANDS: &'static [(&'static str, &'static str, Do)] = &[
        (
            "Plan the updates again",
            "Look at what restock would update. Nothing is installed.",
            Do::Again,
        ),
        (
            "Check everything that is due",
            "Choose every tool not checked lately, then ask before anything runs.",
            Do::All,
        ),
    ];

    fn steps(found: &Self::Found) -> Vec<Step> {
        // What can be chosen comes first, in the order it would run.
        let of = |state| found.iter().filter(move |item| item.state == state);
        of(PlanState::Due)
            .map(due)
            .chain(of(PlanState::Fresh).map(fresh))
            .chain(of(PlanState::Missing).map(missing))
            .collect()
    }

    fn head(found: &Self::Found, list: &PlanList) -> Vec<Span<'static>> {
        let count = |state| found.iter().filter(|item| item.state == state).count();
        let due = count(PlanState::Due);
        if due == 0 {
            return vec![toned(Self::IDLE, Tone::Good)];
        }
        let rest: Vec<String> = [
            (count(PlanState::Fresh), "checked lately"),
            (count(PlanState::Missing), "not installed"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!(" · {count} {what}"))
        .collect();
        vec![
            toned(format!("{due} to check"), Tone::Warn),
            muted(format!(" · {}", list.summary())),
            faint(rest.concat()),
        ]
    }

    fn about(found: &Self::Found, id: &str) -> Vec<String> {
        found
            .iter()
            .find(|item| item.name == id)
            .map_or_default(|item| vec![plain(&item.description), runs(item), stands(item)])
    }

    fn ask(found: &Self::Found, list: &PlanList) -> Ask {
        let chosen = list.chosen();
        let sudo = |id: &str| found.iter().any(|item| item.name == id && item.sudo);
        let mut lines: Vec<String> = chosen
            .iter()
            .map(|step| {
                let mark = if sudo(&step.id) { " (sudo)" } else { "" };
                format!("{}{mark}: {}", step.name, step.detail)
            })
            .collect();
        if chosen.iter().any(|step| sudo(&step.id)) {
            lines.push("What is marked sudo asks for your password.".to_owned());
        }
        lines.push("Each is updated if there is a newer version.".to_owned());
        let title = match chosen.as_slice() {
            [one] => format!("Check {} for updates?", one.name),
            many => format!("Check {} tools for updates?", many.len()),
        };
        Ask {
            title,
            lines,
            risk: list.risk(),
            yes: "Update".to_owned(),
            word: None,
            tag: Self::ASK,
        }
    }

    fn running(ids: &[String]) -> String {
        match ids {
            [one] => format!("Update {}", plain(one)),
            many => format!("Update {} tools", many.len()),
        }
    }

    fn badge(found: Option<&Self::Found>, cx: &Cx<'_>) -> Option<(String, Tone)> {
        // Until this page has a plan of its own, the screen's last look says.
        let due = found.map_or(cx.snapshot.toolchain.due.len(), |found| {
            found.iter().filter(|item| item.state == PlanState::Due).count()
        });
        (due > 0).then(|| (due.to_string(), Tone::Warn))
    }
}

/// Text from the manifest as one line that steers nothing: no colour, no
/// cursor moves, no change of reading direction.
fn plain(text: &str) -> String {
    crate::ui::kit::text::plain(&devup::plain(text))
}

/// Whether a module's name can follow `--apply` on a command line. One that
/// starts with a dash would be read as a flag.
fn nameable(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && plain(name) == name
}

/// A module a run would take up.
fn due(item: &PlanItem) -> Step {
    let name = plain(&item.name);
    if !nameable(&item.name) {
        let why = "its name cannot be given to a command: a bare restock --apply runs it";
        return Step::shown(name, why, Tone::Warn);
    }
    let last = item.age_seconds.map_or_else(|| "not checked yet".to_owned(), ran);
    let right = if item.sudo { format!("sudo · {last}") } else { last };
    Step::open(item.name.clone(), name, plain(&item.description)).with_right(right)
}

/// A module whose last run still counts.
fn fresh(item: &PlanItem) -> Step {
    let right = item
        .due_in_seconds
        .map_or_else(|| "checked lately".to_owned(), |left| format!("again in {}", ago(left)));
    let step = Step::shown(plain(&item.name), plain(&item.description), Tone::Good);
    Step { id: item.name.clone(), ..step.with_right(right) }
}

/// A module whose tool is not on this machine.
fn missing(item: &PlanItem) -> Step {
    let right = item
        .skip
        .as_deref()
        .map_or_else(|| format!("needs {}", plain(&item.needs.join(", "))), plain);
    let step = Step::shown(plain(&item.name), plain(&item.description), Tone::Plain);
    Step { id: item.name.clone(), ..step.with_right(right) }
}

/// `checked 3 h ago`, or `checked just now` within the minute.
fn ran(age: u64) -> String {
    if age < 60 { "checked just now".to_owned() } else { format!("checked {} ago", ago(age)) }
}

/// What a run of the module would run.
fn runs(item: &PlanItem) -> String {
    match &item.script {
        Some(script) => format!("Runs the script {}.", plain(script)),
        None if item.commands.is_empty() => "Runs nothing.".to_owned(),
        None => format!("Runs: {}", plain(&item.commands.join(", then "))),
    }
}

/// How the module stands, and why.
fn stands(item: &PlanItem) -> String {
    let cadence = item.cadence.as_deref().map(plain);
    match item.state {
        PlanState::Due => {
            let why = match (item.age_seconds, cadence) {
                (None, _) => {
                    "To check: restock has not looked for a newer version here yet.".to_owned()
                }
                (Some(age), Some(cadence)) => {
                    format!("To check: it was last {}, and that counts for {cadence}.", ran(age))
                }
                (Some(age), None) => format!("Checked on every run. It was last {}.", ran(age)),
            };
            let sudo = if item.sudo { " It asks for your password (sudo)." } else { "" };
            format!("{why}{sudo}")
        }
        PlanState::Fresh => {
            let last =
                item.age_seconds.map_or_else(String::new, |age| format!(": it was {}", ran(age)));
            let again = item.due_in_seconds.map_or_else(String::new, |left| {
                format!(" The next check is due in {}.", ago(left))
            });
            format!(
                "Nothing to do{last}.{again} To check it now anyway: stockpot restock --apply {}",
                plain(&item.name)
            )
        }
        PlanState::Missing => {
            // The page to the right of this one, by its name.
            let offer = if item.install { " The Install page can install it." } else { "" };
            if let Some(why) = &item.skip {
                let why = plain(why);
                return format!("Skipped, because there is nothing here for it: {why}.{offer}");
            }
            let verb = if item.needs.len() == 1 { "is" } else { "are" };
            format!(
                "Skipped: {} {verb} not installed, so there is nothing to update.{offer}",
                plain(&item.needs.join(", "))
            )
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use ratatui::crossterm::event::KeyCode;

    use super::{
        super::plan_page::{
            PlanPage,
            tests::{drawn, looked, press, settle, words},
        },
        *,
    };
    use crate::{
        snapshot::{Snapshot, Toolchain},
        ui::{
            tabs,
            view::{Act, Reply, Risk, View},
        },
    };

    fn item(name: &str, state: PlanState) -> PlanItem {
        PlanItem {
            name: name.to_owned(),
            install: false,
            description: format!("All of {name}"),
            state,
            age_seconds: None,
            cadence: None,
            due_in_seconds: None,
            sudo: false,
            needs: Vec::new(),
            skip: None,
            commands: vec![format!("{name} update")],
            script: None,
        }
    }

    /// A plan with one of everything: fresh, due with and without sudo, missing.
    pub(crate) fn plan() -> Vec<PlanItem> {
        vec![
            PlanItem {
                age_seconds: Some(3 * 3600),
                cadence: Some("1d".to_owned()),
                due_in_seconds: Some(21 * 3600),
                sudo: true,
                commands: vec!["sudo apt-get update".to_owned(), "sudo apt-get upgrade".to_owned()],
                ..item("apt", PlanState::Fresh)
            },
            PlanItem { age_seconds: Some(2 * 86_400), ..item("rustup", PlanState::Due) },
            PlanItem {
                sudo: true,
                commands: Vec::new(),
                script: Some("modules/go.sh".to_owned()),
                ..item("go", PlanState::Due)
            },
            PlanItem { needs: vec!["bun".to_owned()], ..item("bun", PlanState::Missing) },
        ]
    }

    fn found() -> Look<Vec<PlanItem>> {
        Look::Found(plan())
    }

    #[test]
    fn what_is_due_comes_first_and_is_chosen() {
        let steps = Updates::steps(&plan());
        let brief: Vec<(&str, bool, bool, &str)> = steps
            .iter()
            .map(|step| (step.id.as_str(), step.open, step.on, step.right.as_str()))
            .collect();
        assert_eq!(
            brief,
            [
                ("rustup", true, true, "checked 2 days ago"),
                ("go", true, true, "sudo · not checked yet"),
                ("apt", false, false, "again in 21 h"),
                ("bun", false, false, "needs bun"),
            ]
        );
        assert_eq!(steps[0].detail, "All of rustup");
        assert_eq!(
            (steps[0].risk, steps[2].tone, steps[3].tone),
            (Risk::Changes, Tone::Good, Tone::Plain)
        );
    }

    #[test]
    fn the_page_shows_the_plan_and_says_more_about_the_step_under_the_cursor() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Updates>(found, &cx);
        let text = drawn(&mut page, 100, 14, &cx);
        assert!(
            text.contains(
                "  UPDATES  2 to check · all 2 chosen · 1 checked lately · 1 not installed"
            ),
            "{text}"
        );
        assert!(text.contains("▌◉ rustup  All of rustup"), "{text}");
        assert!(text.contains("checked 2 days ago"), "{text}");
        assert!(text.contains(" ◉ go      All of go"), "{text}");
        assert!(text.contains(" ✓ apt     All of apt"), "{text}");
        assert!(text.contains(" · bun     All of bun"), "{text}");
        assert!(text.contains("  Runs: rustup update"), "{text}");
        assert!(text.contains("  Checked on every run. It was last checked 2 days ago."), "{text}");
        assert_eq!(page.title(), "Updates");
        // The rest of what there is to say, a step at a time.
        let about = |id: &str| Updates::about(&plan(), id);
        assert_eq!(
            about("go"),
            [
                "All of go",
                "Runs the script modules/go.sh.",
                "To check: restock has not looked for a newer version here yet. It asks for your password (sudo).",
            ]
        );
        assert_eq!(
            about("apt"),
            [
                "All of apt",
                "Runs: sudo apt-get update, then sudo apt-get upgrade",
                "Nothing to do: it was checked 3 h ago. The next check is due in 21 h. To check it now anyway: \
                 stockpot restock --apply apt",
            ]
        );
        assert_eq!(
            about("bun").last().map(String::as_str),
            Some("Skipped: bun is not installed, so there is nothing to update.")
        );
        let can = PlanItem { install: true, ..plan()[3].clone() };
        assert!(stands(&can).ends_with("nothing to update. The Install page can install it."));
        let stale = PlanItem {
            age_seconds: Some(90_000),
            cadence: Some("1d".to_owned()),
            ..item("flatpak", PlanState::Due)
        };
        assert_eq!(
            stands(&stale),
            "To check: it was last checked 25 h ago, and that counts for 1d."
        );
        let hot = PlanItem { age_seconds: Some(4), ..item("rustup", PlanState::Due) };
        assert_eq!(due(&hot).right, "checked just now");
        assert_eq!(stands(&hot), "Checked on every run. It was last checked just now.");
        assert_eq!(about("nope"), Vec::<String>::new());
    }

    #[test]
    fn a_yes_runs_restock_with_exactly_the_chosen_modules() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Updates>(found, &cx);
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!("it asks") };
        assert_eq!(ask.title, "Check 2 tools for updates?");
        assert_eq!(
            ask.lines,
            [
                "rustup: All of rustup",
                "go (sudo): All of go",
                "What is marked sudo asks for your password.",
                "Each is updated if there is a newer version.",
            ]
        );
        assert_eq!(
            (ask.risk, ask.yes.as_str(), ask.word, ask.tag),
            (Risk::Changes, "Update", None, "software.updates.apply")
        );
        let Act::Run(run) = page.reply(&Reply::Yes("software.updates.apply"), &cx) else {
            panic!("it runs")
        };
        assert_eq!(run.args, ["restock", "--apply", "rustup", "go"]);
        assert_eq!((run.title.as_str(), run.tag), ("Update 2 tools", "software.updates.ran"));
        assert!(run.program.is_none() && run.party && !run.quiet);
        // One module, by its name.
        press(&mut page, KeyCode::Char(' '), &cx);
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!("it asks") };
        assert_eq!((ask.title.as_str(), ask.lines.len()), ("Check go for updates?", 3));
        let Act::Run(run) = page.reply(&Reply::Yes("software.updates.apply"), &cx) else {
            panic!("it runs")
        };
        assert_eq!(run.args, ["restock", "--apply", "go"]);
        assert_eq!(run.title, "Update go");
        assert!(matches!(
            page.reply(&Reply::Ran("software.updates.ran", Some(0)), &cx),
            Act::Refresh
        ));
    }

    #[test]
    fn nothing_due_is_said_pleasantly() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let look =
            || Look::Found(vec![item("apt", PlanState::Fresh), item("bun", PlanState::Missing)]);
        let mut page = looked::<Updates>(look, &cx);
        let text = drawn(&mut page, 90, 12, &cx);
        assert!(
            text.contains("  UPDATES  Everything was checked lately. The pantry is stocked."),
            "{text}"
        );
        assert!(text.contains("▌✓ apt  All of apt"), "{text}");
        let Act::Say(said, tone) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!() };
        assert_eq!(
            (said.as_str(), tone),
            ("Everything was checked lately. The pantry is stocked.", Tone::Good)
        );
        assert_eq!(page.badge(&cx), None);
        // And a manifest with nothing in it.
        let mut page = looked::<Updates>(|| Look::Found(Vec::new()), &cx);
        assert!(words(&drawn(&mut page, 90, 12, &cx)).contains("The manifest lists no modules"));
    }

    #[test]
    fn the_badge_counts_what_is_due() {
        let snapshot = Snapshot {
            toolchain: Toolchain {
                due: vec!["a".into(), "b".into(), "c".into()],
                ..Toolchain::default()
            },
            ..Snapshot::default()
        };
        let cx = tabs::test_cx(&snapshot);
        // Before the page has a plan, the screen's own look says.
        let mut page = PlanPage::<Updates>::new(found);
        assert_eq!(page.badge(&cx), Some(("3".to_owned(), Tone::Warn)));
        page.shown(&cx);
        settle(&mut page, &cx);
        assert_eq!(page.badge(&cx), Some(("2".to_owned(), Tone::Warn)));
        assert_eq!(Updates::badge(Some(&Vec::new()), &cx), None);
    }

    #[test]
    fn text_from_the_manifest_is_data() {
        let hostile = PlanItem {
            description: "nice\u{1b}[31m red\nsecond line".to_owned(),
            commands: vec!["echo \u{1b}]52;c;aGk=\u{7}".to_owned()],
            cadence: Some("1d\u{1b}[2J".to_owned()),
            age_seconds: Some(90_000),
            ..item("tool", PlanState::Due)
        };
        let flag = item("--clean", PlanState::Due);
        let odd = item("to\u{1b}ol", PlanState::Due);
        let plan = vec![hostile, flag, odd];
        let steps = Updates::steps(&plan);
        assert_eq!(steps[0].detail, "nice[31m red second line");
        // A name that would be read as a flag, or that is not what it looks
        // like, is shown and cannot be chosen.
        assert_eq!(
            (steps[1].name.as_str(), steps[1].open, steps[1].tone),
            ("--clean", false, Tone::Warn)
        );
        assert_eq!((steps[2].name.as_str(), steps[2].open), ("tool", false));
        let list = PlanList::new(steps);
        assert_eq!(list.chosen_ids(), ["tool"]);
        for line in Updates::about(&plan, "tool") {
            assert!(
                !line.contains('\u{1b}') && !line.contains('\u{7}') && !line.contains('\n'),
                "{line:?}"
            );
        }
        assert!(!Updates::running(&["a\u{1b}b".to_owned()]).contains('\u{1b}'));
    }

    #[test]
    fn a_plan_that_could_not_be_made_says_what_is_wrong() {
        let error = color_eyre::eyre::eyre!("not valid JSON: EOF at line 1 column 24")
            .wrap_err("bad manifest /home/cook/.config/stockpot/devup.json\u{1b}[2J");
        assert_eq!(
            why(&error),
            "bad manifest /home/cook/.config/stockpot/devup.json[2J: not valid JSON: EOF at line 1 \
             column 24"
        );
    }

    #[test]
    fn it_fits_any_size() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Updates>(found, &cx);
        for (width, height) in [(34, 6), (50, 12), (80, 24), (132, 43), (220, 70)] {
            let text = drawn(&mut page, width, height, &cx);
            assert!(text.contains("UPDATES"), "{width}x{height}: {text}");
        }
    }
}
