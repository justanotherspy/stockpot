//! What the Repos pages share: why a page has nothing to show and what to
//! do about it, the session every background read opens for itself, and a
//! few cells that are spelled the same on every page.

use std::path::PathBuf;

use ratatui::{Frame, layout::Rect, text::Line};
use shuck_core::model::SourceStatus;
use shuck_gh::gh::{api_message, api_status};
use skim::{
    load::Session,
    model::{CiState, PullSummary, Readiness, Repo, Verdict},
};

use crate::ui::{
    kit::{
        draw::{self, Row, toned},
        text::{cells, fold, plain},
    },
    view::{Act, Run, Tone},
};

/// Why there is nothing to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Trouble {
    /// The screen was started with `--offline`.
    Offline,
    /// There is no token to ask GitHub with.
    NoToken,
    /// The directory is no checkout of a GitHub repository.
    NoRepo,
    /// Nobody said whose repositories to list, and the directory does not say.
    NoOwner,
    /// GitHub said no: the status and what it said.
    Refused(u16, String),
    /// Anything else: no network, a file that does not parse.
    Other(String),
}

impl Trouble {
    /// What went wrong, from the error of a read.
    pub(super) fn of(err: &color_eyre::Report) -> Self {
        let said = format!("{err:#}");
        match api_status(err) {
            _ if said.contains("no GitHub token found") => Self::NoToken,
            Some(status @ (401 | 403 | 404 | 407)) => {
                Self::Refused(status, api_message(err).map_or_else(|| plain(&said), plain))
            }
            _ => Self::Other(plain(&said)),
        }
    }

    /// A title and a few lines: what is missing, and how to give it.
    pub(super) fn words(&self) -> (&'static str, String) {
        match self {
            Self::Offline => (
                "Offline",
                "The screen was started with --offline, so GitHub is not asked. Start it without --offline to read your repositories.".to_owned(),
            ),
            Self::NoToken => (
                "No GitHub token",
                "Reading your repositories needs one. Set GITHUB_TOKEN (or GH_TOKEN) before you start stockpot, or run: gh auth login. Then press r to look again.".to_owned(),
            ),
            Self::NoRepo => (
                "Not a GitHub checkout",
                "The screen was not started inside a checkout of a GitHub repository, so there is no repository to show here. Start stockpot from one.".to_owned(),
            ),
            Self::NoOwner => (
                "Whose repositories?",
                "The screen was not started inside a checkout of a GitHub repository, so it cannot tell whose repositories to list. Press o and name an owner, or repositories as OWNER/NAME.".to_owned(),
            ),
            Self::Refused(status, said) => (
                "GitHub said no",
                format!(
                    "{status}: {said}. The token may not reach this. See what it can do with: gh auth status. Or set GITHUB_TOKEN to one that can read it, then press r."
                ),
            ),
            Self::Other(said) => ("Could not read GitHub", format!("{said}. Press r to try again.")),
        }
    }

    /// One line for a list: why this row has nothing.
    pub(super) fn line(&self) -> String {
        match self {
            Self::Offline => "offline".to_owned(),
            Self::NoToken => "no GitHub token".to_owned(),
            Self::NoRepo => "not a GitHub checkout".to_owned(),
            Self::NoOwner => "nobody's repositories to list".to_owned(),
            Self::Refused(status, said) => format!("{status}: {said}"),
            Self::Other(said) => said.clone(),
        }
    }

    /// Draws it in the middle of `area`.
    pub(super) fn draw(&self, f: &mut Frame<'_>, area: Rect) {
        let (title, why) = self.words();
        draw::empty(f, area, title, &why);
    }
}

/// A session for one background read: the token from the environment or
/// `gh`, the config from the config directory. Opening one can start `gh`,
/// so it is only ever called on a thread of its own.
pub(super) fn open() -> Result<Session, Trouble> {
    Session::open().map_err(|e| Trouble::of(&e))
}

/// Where the screen keeps what it read and what was written: the state
/// directory. Tests have none, so that nothing they do reaches a real home.
pub(super) fn state_dir() -> Option<PathBuf> {
    if cfg!(test) { None } else { skim::keep::state_dir_env() }
}

/// The first seven characters of a commit id.
pub(super) fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// `stockpot <words>` as a run inside the screen.
pub(super) fn run(title: impl Into<String>, words: &[String], tag: &'static str) -> Act {
    Act::Run(Run { title: title.into(), args: words.to_vec(), tag, ..Run::default() })
}

/// The cells the shell's question shows of one of its lines.
const ASK_WIDE: usize = 56;

/// The lines of a question, folded to what the shell shows of a line: it
/// cuts a longer one at its edge, and a plan whose command is cut is no plan.
/// A line starts at the edge and its further rows are set in, so the rows
/// read back into the lines they were.
pub(super) fn asked(lines: &[String]) -> Vec<String> {
    let mut rows = Vec::new();
    for line in lines {
        for (at, row) in fold(line.trim_start(), ASK_WIDE.saturating_sub(2)).into_iter().enumerate()
        {
            rows.push(if at == 0 { row } else { format!("  {row}") });
        }
    }
    rows
}

/// The checks of the default branch, as a word and how to colour it.
pub(super) fn ci_cell(repo: &Repo) -> (String, Tone) {
    match repo.ci.state {
        CiState::Passing => ("passing".to_owned(), Tone::Good),
        CiState::Failing => {
            // Two checks can go by one name: say it once.
            let mut names: Vec<String> = Vec::new();
            for name in repo.ci.failing.iter().map(|n| plain(n)) {
                if names.len() < 2 && !names.contains(&name) {
                    names.push(name);
                }
            }
            let what =
                if names.is_empty() { String::new() } else { format!(": {}", names.join(", ")) };
            (format!("failing{what}"), Tone::Bad)
        }
        CiState::Pending => ("running".to_owned(), Tone::Warn),
        CiState::None => ("no checks".to_owned(), Tone::Plain),
        CiState::Unknown => ("unknown".to_owned(), Tone::Plain),
    }
}

/// `2 of 5 ready`, or nothing when no update is open.
pub(super) fn updates_cell(repo: &Repo) -> (String, Tone) {
    let (ready, all) = (repo.ready_updates(), repo.updates.len());
    match (ready, all) {
        (_, 0) => (String::new(), Tone::Plain),
        (0, all) => (format!("0 of {all} ready"), Tone::Plain),
        (ready, all) => (format!("{ready} of {all} ready"), Tone::Warn),
    }
}

/// The open alerts in a few words. Sources that were not read are said so:
/// alerts nobody could read are never "none".
pub(super) fn alerts_cell(repo: &Repo) -> (String, Tone) {
    let alerts = &repo.alerts;
    if !alerts.asked {
        return (String::new(), Tone::Plain);
    }
    let unread =
        [&alerts.dependabot_source, &alerts.code_scanning_source, &alerts.secret_scanning_source]
            .iter()
            .filter(|s| matches!(s.status, SourceStatus::Forbidden | SourceStatus::Error))
            .count();
    let total = alerts.total();
    let tone = if alerts.urgent() > 0 {
        Tone::Bad
    } else if total > 0 {
        Tone::Warn
    } else {
        Tone::Plain
    };
    let count = match (total, alerts.urgent()) {
        (0, _) if unread == 3 => return ("alerts unread".to_owned(), Tone::Plain),
        (0, _) if unread > 0 => "none seen".to_owned(),
        (0, _) => "no alerts".to_owned(),
        (n, 0) => format!("{n} alert(s)"),
        (n, urgent) => format!("{n} alert(s), {urgent} urgent"),
    };
    if unread > 0 { (format!("{count}, {unread} unread"), tone) } else { (count, tone) }
}

/// The posture checks in a few words: how many fail and warn.
pub(super) fn posture_cell(repo: &Repo) -> (String, Tone) {
    if repo.posture.is_empty() {
        return (String::new(), Tone::Plain);
    }
    let (fail, warn) = (repo.count(Verdict::Fail), repo.count(Verdict::Warn));
    match (fail, warn) {
        (0, 0) => ("posture ok".to_owned(), Tone::Good),
        (0, warn) => (format!("{warn} to look at"), Tone::Plain),
        (fail, 0) => (format!("{fail} to fix"), Tone::Warn),
        (fail, warn) => (format!("{fail} to fix, {warn} to look at"), Tone::Warn),
    }
}

/// How a pull request stands, as a word and how to colour it.
pub(super) fn ready_cell(pull: &PullSummary) -> (String, Tone) {
    let tone = match pull.readiness.state {
        Readiness::Ready => Tone::Good,
        Readiness::ChecksFailed | Readiness::Conflict => Tone::Bad,
        Readiness::Held | Readiness::Blocked | Readiness::Behind | Readiness::ChecksPending => {
            Tone::Warn
        }
        Readiness::Draft | Readiness::Unknown => Tone::Plain,
    };
    (pull.readiness.state.as_str().replace('_', " "), tone)
}

/// What kind of update a pull request of Renovate's is, in a few words.
pub(super) fn update_cell(pull: &PullSummary) -> String {
    pull.update.as_ref().map_or_else(String::new, |update| {
        let kind = if update.major && update.kind.as_str() != "major" {
            format!("{}, major", update.kind.as_str())
        } else {
            update.kind.as_str().to_owned()
        };
        if update.change.is_empty() { kind } else { format!("{kind}, {}", plain(&update.change)) }
    })
}

/// A pull request as one row of a list: its number and title, why it can
/// or cannot merge, and the word for that at the right.
pub(super) fn pull_row(pull: &PullSummary, width: usize, picked: bool) -> Line<'static> {
    let (word, tone) = ready_cell(pull);
    let name = format!("#{} {}", pull.number, plain(&pull.title));
    let kind = update_cell(pull);
    let why = plain(&pull.readiness.why);
    let detail = if kind.is_empty() { why } else { format!("{kind} · {why}") };
    Row {
        mark: toned(draw::mark(tone), tone),
        name: &name,
        detail: &detail,
        right: toned(word, tone),
        picked,
        name_width: cells(&name).min(width / 2),
    }
    .line(width)
}

/// The whole of what there is to say about a pull request, for under a list.
pub(super) fn pull_about(pull: &PullSummary) -> Vec<String> {
    let mut first = vec![format!("#{} {}", pull.number, plain(&pull.title))];
    if !pull.author.is_empty() {
        first.push(format!("by {}", plain(&pull.author)));
    }
    first.push(format!(
        "{} into {}",
        plain(&pull.head_ref),
        if pull.base_ref.is_empty() { "?".to_owned() } else { plain(&pull.base_ref) }
    ));
    let mut second = vec![format!("{}: {}", ready_cell(pull).0, plain(&pull.readiness.why))];
    if !pull.readiness.failing.is_empty() {
        second.push(format!("failing: {}", plain(&pull.readiness.failing.join(", "))));
    }
    if !pull.readiness.pending.is_empty() {
        second.push(format!("waiting: {}", plain(&pull.readiness.pending.join(", "))));
    }
    if !pull.auto_merge.is_empty() {
        second.push(format!("auto-merge armed ({})", plain(&pull.auto_merge)));
    }
    vec![first.join(" · "), second.join(" · ")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tabs::repos::fixtures::whole;

    #[test]
    fn a_question_shows_every_line_whole_however_long_it_is() {
        let command = "Runs: stockpot skim pr justanotherspy/garlic#483 --review comment --merge=squash --head 176c2f9258ea357374d508c7d098694b35f187be --apply --expect 0123456789abcdef";
        let lines = vec![
            "merge o/r#4 (squash): Update serde".to_owned(),
            "  A detail that was set in under its step.".to_owned(),
            command.to_owned(),
        ];
        let rows = asked(&lines);
        // No row is wider than what the question shows of one.
        assert!(rows.iter().all(|row| cells(row) <= ASK_WIDE), "{rows:?}");
        assert!(rows.len() > lines.len(), "{rows:?}");
        // A line starts at the edge, and its further rows are set in.
        assert_eq!(rows[0], "merge o/r#4 (squash): Update serde");
        assert_eq!(rows[1], "A detail that was set in under its step.");
        assert!(rows[2].starts_with("Runs: stockpot skim pr") && rows[3].starts_with("  "));
        // Nothing is lost: the rows read back into the lines.
        let back = whole(&rows);
        assert_eq!(back.len(), 3, "{back:?}");
        assert_eq!(back[2], command);
    }

    #[test]
    fn every_trouble_says_what_is_missing_and_how_to_give_it() {
        let token = Trouble::NoToken.words().1;
        assert!(token.contains("GITHUB_TOKEN") && token.contains("gh auth login"), "{token}");
        let refused = Trouble::Refused(403, "Resource not accessible".into()).words().1;
        assert!(refused.starts_with("403: Resource not accessible."), "{refused}");
        assert!(refused.contains("gh auth status") && refused.contains("GITHUB_TOKEN"));
        assert!(Trouble::Offline.words().1.contains("--offline"));
        for trouble in [Trouble::Offline, Trouble::NoToken, Trouble::NoRepo] {
            assert_ne!(trouble.line(), "");
        }
    }

    #[test]
    fn an_error_is_sorted_by_what_the_person_can_do_about_it() {
        // The words shuck-gh says when no token is to be found.
        let none = color_eyre::eyre::eyre!(
            "no GitHub token found: set GITHUB_TOKEN (or GH_TOKEN), run `gh auth login`, or pass --token"
        );
        assert_eq!(Trouble::of(&none), Trouble::NoToken);
        let other = color_eyre::eyre::eyre!("connection \u{1b}[31mrefused");
        assert_eq!(Trouble::of(&other), Trouble::Other("connection [31mrefused".to_owned()));
    }

    #[test]
    fn alerts_that_were_not_read_are_never_none() {
        let mut repo = Repo::default();
        assert_eq!(alerts_cell(&repo).0, "");
        repo.alerts.asked = true;
        // Asked, and not one source answered: that is not "none".
        assert_eq!(alerts_cell(&repo).0, "alerts unread");
        repo.alerts.dependabot_source.status = SourceStatus::Ok;
        repo.alerts.code_scanning_source.status = SourceStatus::Disabled;
        repo.alerts.secret_scanning_source.status = SourceStatus::Ok;
        assert_eq!(alerts_cell(&repo).0, "no alerts");
        repo.alerts.code_scanning_source.status = SourceStatus::Forbidden;
        assert_eq!(alerts_cell(&repo).0, "none seen, 1 unread");
        repo.alerts.high = 2;
        repo.alerts.dependabot = 2;
        assert_eq!(alerts_cell(&repo), ("2 alert(s), 2 urgent, 1 unread".to_owned(), Tone::Bad));
    }
}
