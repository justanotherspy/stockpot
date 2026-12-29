//! The page for a machine with no dead drop: it says so, and how to set one
//! up.

use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};

use super::seen::Source;
use crate::ui::{
    catalog,
    command::CommandPage,
    kit::{
        draw::{accent, faint, heading, inset, muted, plain, top},
        text::fold,
    },
    view::Act,
};

/// How wide the names of the steps are.
const NAMES: usize = 10;

/// What is known in this screen of the two things the server needs for
/// Slack. Only whether they are set is known: never what they are.
const fn slack_words(slack: (bool, bool)) -> &'static str {
    match slack {
        (true, true) => {
            "Both are set in this screen, so a server started from here passes drops on."
        }
        (true, false) => "SLACK_CHANNEL_ID is not set in this screen.",
        (false, true) => "SLACK_BOT_TOKEN is not set in this screen.",
        (false, false) => "Neither is set in this screen.",
    }
}

/// One step: its number, its name, and its words folded under one another.
fn step(number: usize, name: &str, words: &str, width: usize) -> Vec<Line<'static>> {
    let room = width.saturating_sub(NAMES + 5).max(16);
    fold(words, room)
        .into_iter()
        .enumerate()
        .map(|(at, row)| {
            if at == 0 {
                Line::from(vec![
                    accent(format!("{number}  ")),
                    plain(format!("{name:<NAMES$}  ")),
                    muted(row),
                ])
            } else {
                Line::from(vec![Span::raw(" ".repeat(NAMES + 5)), muted(row)])
            }
        })
        .collect()
}

/// The page, for a pane `width` cells wide.
pub(super) fn lines(source: &Source, width: usize) -> Vec<Line<'static>> {
    let host = source.endpoint.host();
    let mut lines = vec![heading("no dead drop here yet"), Line::default()];
    let what = format!(
        "A dead drop takes short notes in and passes them on to a private Slack channel. No \
         server has run on this machine, nothing answers on {host}, and STOCKPOT_DROP_URL names \
         no other."
    );
    lines.extend(fold(&what, width.max(16)).into_iter().map(|row| Line::from(plain(row))));
    lines.push(Line::default());
    lines.push(Line::from(faint("To set one up")));
    lines.push(Line::default());
    let slack = format!(
        "The server reads SLACK_BOT_TOKEN and SLACK_CHANNEL_ID from the environment it starts \
         in. {} Without them it keeps every drop in its queue and passes none on.",
        slack_words(source.slack)
    );
    lines.extend(step(1, "Slack", &slack, width));
    lines.push(Line::default());
    lines.extend(step(
        2,
        "The server",
        "stockpot serve runs it until you stop it. Press enter to open it here.",
        width,
    ));
    lines.push(Line::default());
    lines.extend(step(
        3,
        "Elsewhere",
        "To send to a server on another machine instead, start stockpot with STOCKPOT_DROP_URL \
         set to that server's /drop address.",
        width,
    ));
    lines
}

/// Draws the page.
pub(super) fn draw(f: &mut Frame<'_>, area: Rect, source: &Source) {
    let area = inset(area, 2);
    let mut lines = lines(source, usize::from(area.width));
    let room = usize::from(area.height);
    if lines.len() > room {
        // No room for air: the words go straight under one another.
        lines.retain(|line| line.width() > 0);
    }
    // A pane with room to spare starts one line down, as the other pages do.
    let (_, area) = top(area, u16::from(lines.len() < room));
    f.render_widget(Paragraph::new(lines), area);
}

/// Opens the page of the command that starts the server.
pub(super) fn open_serve() -> Act {
    catalog::find(&["serve"])
        .map_or(Act::None, |entry| Act::Push(Box::new(CommandPage::new(entry))))
}

#[cfg(test)]
mod tests {
    use super::{super::seen::testing::source, *};

    fn text(lines: &[Line<'_>]) -> String {
        lines
            .iter()
            .map(|line| line.spans.iter().map(|span| span.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn it_says_there_is_none_and_gives_the_three_steps() {
        let (_dir, source) = source();
        let page = text(&lines(&source, 90));
        assert!(page.starts_with("NO DEAD DROP HERE YET"), "{page}");
        assert!(page.contains("nothing answers on 127.0.0.1:8787"), "{page}");
        for step in ["1  Slack ", "2  The server ", "3  Elsewhere "] {
            assert!(page.contains(step), "{step}\n{page}");
        }
        for word in ["SLACK_BOT_TOKEN", "SLACK_CHANNEL_ID", "stockpot serve", "STOCKPOT_DROP_URL"] {
            assert!(page.contains(word), "{word}\n{page}");
        }
        assert!(page.contains("Neither is set in this screen."), "{page}");
        assert!(page.lines().all(|line| line.chars().count() <= 90), "{page}");
    }

    #[test]
    fn slack_is_told_by_whether_it_is_set_and_nothing_else() {
        assert!(slack_words((true, true)).starts_with("Both are set"));
        assert!(slack_words((true, false)).starts_with("SLACK_CHANNEL_ID is not"));
        assert!(slack_words((false, true)).starts_with("SLACK_BOT_TOKEN is not"));
        let (_dir, mut source) = source();
        source.slack = (true, false);
        assert!(text(&lines(&source, 200)).contains("SLACK_CHANNEL_ID is not set in this screen."));
    }

    #[test]
    fn the_server_has_a_page_to_open_and_a_narrow_pane_still_folds() {
        assert!(matches!(open_serve(), Act::Push(_)));
        let (_dir, source) = source();
        for width in [0, 1, 20, 40] {
            assert_ne!(lines(&source, width), Vec::<Line<'_>>::new());
        }
    }
}
