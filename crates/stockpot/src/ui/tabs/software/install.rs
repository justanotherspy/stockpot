//! The tools that are not on this machine and that `stockpot restock` can
//! install, a tool a step. None is chosen to begin with: what belongs on a
//! machine is for its owner to say. The installing itself is
//! `stockpot restock --install --apply` with the chosen names.

use std::time::Duration;

use devup::InstallItem;
use ratatui::text::Span;

use super::plan_page::{Do, Kind, Look};
use crate::ui::{
    kit::{
        draw::{muted, strong},
        plan::{PlanList, Step},
        text::plain,
    },
    view::{Ask, Cx, Tone},
};

/// What can be installed, as a kind of plan.
pub(super) struct Install;

/// The tools that are missing. Reads only.
pub(super) fn look() -> Look<Vec<InstallItem>> {
    if !devup::supported() {
        return Look::Elsewhere;
    }
    match devup::installs() {
        Ok(items) => Look::Found(items),
        Err(error) => Look::Failed(plain(&format!("{error:#}"))),
    }
}

impl Kind for Install {
    type Found = Vec<InstallItem>;

    const TITLE: &'static str = "Install";
    const LOOKING: &'static str = "Looking for what is missing";
    const VERB: &'static str = "install";
    const AGAIN: &'static str = "look again";
    const IDLE: &'static str = "Nothing here can be installed on this machine";
    const EMPTY: (&'static str, &'static str) = (
        "Nothing is missing",
        "Every tool that restock can install is on this machine. A full pantry.",
    );
    const ASK: &'static str = "software.install.apply";
    const RUN: &'static str = "software.install.ran";
    // As cheap as the plan of the updates.
    const FRESH: Duration = Duration::from_secs(30);
    const PARTY: bool = true;
    const WORDS: &'static [&'static str] = &["restock", "--install", "--apply"];
    const COMMANDS: &'static [(&'static str, &'static str, Do)] = &[(
        "See which tools can be installed",
        "Look for the tools that are not on this machine. Nothing is installed.",
        Do::Again,
    )];

    fn steps(found: &Self::Found) -> Vec<Step> {
        let open = found.iter().filter(|item| item.cannot.is_none()).map(|item| {
            let step = Step::open(item.name.clone(), plain(&item.name), plain(&item.description));
            step.with_right(if item.sudo { "sudo" } else { "" }).off()
        });
        let shut = found.iter().filter(|item| item.cannot.is_some()).map(|item| {
            let step = Step::shown(plain(&item.name), plain(&item.description), Tone::Plain);
            Step { id: item.name.clone(), ..step.with_right("not on this machine") }
        });
        open.chain(shut).collect()
    }

    fn head(found: &Self::Found, list: &PlanList) -> Vec<Span<'static>> {
        let count = found.iter().filter(|item| item.cannot.is_none()).count();
        let chosen = match list.chosen().len() {
            0 => "space chooses one".to_owned(),
            some => format!("{some} chosen"),
        };
        vec![strong(format!("{count} can be installed")), muted(format!(" · {chosen}"))]
    }

    fn about(found: &Self::Found, id: &str) -> Vec<String> {
        let Some(item) = found.iter().find(|item| item.name == id) else { return Vec::new() };
        let mut lines = vec![plain(&item.description)];
        if let Some(cannot) = &item.cannot {
            lines.push(format!("Cannot be installed: {}.", plain(cannot)));
            return lines;
        }
        lines.push(format!("Comes from: {}.", plain(&item.how)));
        lines.extend(extras(item));
        lines
    }

    fn ask(found: &Self::Found, list: &PlanList) -> Ask {
        let chosen = list.chosen_ids();
        let items: Vec<&InstallItem> =
            found.iter().filter(|item| chosen.contains(&item.name)).collect();
        let lines = items
            .iter()
            .flat_map(|item| {
                let first = format!("{}: {}", plain(&item.name), plain(&item.how));
                std::iter::once(first).chain(extras(item).map(|extra| format!("  {extra}")))
            })
            .collect();
        let title = match items.as_slice() {
            [one] => format!("Install {}?", plain(&one.name)),
            many => format!("Install {} tools?", many.len()),
        };
        Ask {
            title,
            lines,
            risk: list.risk(),
            yes: "Install".to_owned(),
            word: None,
            tag: Self::ASK,
        }
    }

    fn running(ids: &[String]) -> String {
        match ids {
            [one] => format!("Install {}", plain(one)),
            many => format!("Install {} tools", many.len()),
        }
    }

    fn badge(_found: Option<&Self::Found>, _cx: &Cx<'_>) -> Option<(String, Tone)> {
        // An offer, not something that wants attention.
        None
    }
}

/// What comes along with a tool, in a line, and nothing when it comes alone.
fn extras(item: &InstallItem) -> Option<String> {
    let mut parts = Vec::new();
    if !item.also.is_empty() {
        parts.push(format!("Installs {} first.", plain(&item.also.join(", "))));
    }
    if !item.packages.is_empty() {
        parts.push(format!("Adds the packages {}.", plain(&item.packages.join(", "))));
    }
    if item.sudo {
        parts.push("Asks for your password (sudo).".to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

#[cfg(test)]
pub(super) mod tests {
    use ratatui::crossterm::event::KeyCode;

    use super::{
        super::plan_page::tests::{drawn, looked, press},
        *,
    };
    use crate::{
        snapshot::Snapshot,
        ui::{
            tabs,
            view::{Act, Reply, Risk, View},
        },
    };

    fn item(name: &str, how: &str) -> InstallItem {
        InstallItem {
            name: name.to_owned(),
            description: format!("All of {name}"),
            how: how.to_owned(),
            also: Vec::new(),
            packages: Vec::new(),
            sudo: false,
            cannot: None,
        }
    }

    /// One that comes alone, one that brings others, and one that cannot be.
    pub(crate) fn found() -> Vec<InstallItem> {
        vec![
            InstallItem { cannot: Some("wrong processor".to_owned()), ..item("helm", "") },
            item("claude", "its maker's own installer"),
            InstallItem {
                also: vec!["go".to_owned()],
                packages: vec!["jq".to_owned(), "fuse3".to_owned()],
                sudo: true,
                ..item("gocryptfs", "built from source")
            },
        ]
    }

    fn look() -> Look<Vec<InstallItem>> {
        Look::Found(found())
    }

    #[test]
    fn nothing_is_chosen_until_someone_does() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = looked::<Install>(look, &cx);
        let text = drawn(&mut page, 100, 16, &cx);
        assert!(text.contains("  INSTALL  2 can be installed · space chooses one"), "{text}");
        assert!(text.contains("▌○ claude     All of claude"), "{text}");
        assert!(text.contains(" ○ gocryptfs  All of gocryptfs"), "{text}");
        assert!(text.contains("  Comes from: its maker's own installer."), "{text}");
        assert!(matches!(press(&mut page, KeyCode::Char('a'), &cx), Act::Say(..)));

        press(&mut page, KeyCode::Down, &cx);
        press(&mut page, KeyCode::Char(' '), &cx);
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!("it asks") };
        assert_eq!(ask.title, "Install gocryptfs?");
        assert_eq!(
            ask.lines,
            [
                "gocryptfs: built from source",
                "  Installs go first. Adds the packages jq, fuse3. Asks for your password (sudo).",
            ]
        );
        assert_eq!((ask.risk, ask.word, ask.yes.as_str()), (Risk::Changes, None, "Install"));
        let Act::Run(run) = page.reply(&Reply::Yes("software.install.apply"), &cx) else {
            panic!("it runs")
        };
        assert_eq!(run.args, ["restock", "--install", "--apply", "gocryptfs"]);
        assert_eq!(run.title, "Install gocryptfs");
    }

    #[test]
    fn what_cannot_be_installed_says_why() {
        assert_eq!(
            Install::about(&found(), "helm"),
            ["All of helm", "Cannot be installed: wrong processor."]
        );
        let steps = Install::steps(&found());
        assert_eq!(steps.iter().map(|step| step.open).collect::<Vec<_>>(), [true, true, false]);
        assert!(steps.iter().all(|step| !step.on));
    }
}
