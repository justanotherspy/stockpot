//! Lines the Backups and Hardware pages share: a fact with its name in a
//! column, a sentence folded under the same margin, and the lines of a
//! question folded to what its box shows.

use ratatui::text::{Line, Span};

use crate::ui::{
    kit::{
        draw::{faint, muted, plain, toned},
        text::{cells, fold, pad},
    },
    view::Tone,
};

/// How wide the column of names is.
pub(crate) const NAME: usize = 11;

/// The widest line the box of a question shows whole: it cuts a longer one
/// short, and what is cut could be where the files go.
const ASKED: usize = 56;

/// `text` in rows of at most `width` cells, broken at spaces, and inside a
/// word only when the word alone is too long (a path has no spaces). Such a
/// word is broken after a `/` when one is far enough along the row.
fn rows(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    for row in fold(text, width) {
        let mut piece = String::new();
        for letter in row.chars() {
            let mut buffer = [0; 4];
            let wide = cells(letter.encode_utf8(&mut buffer));
            if !piece.is_empty() && cells(&piece).saturating_add(wide) > width {
                let (full, rest) = broken(&piece, width);
                rows.push(full);
                piece = rest;
            }
            piece.push(letter);
        }
        rows.push(piece);
    }
    rows
}

/// A full row and what of it moves to the next: everything after its last
/// `/`, when that leaves at least half the row filled, and nothing otherwise.
fn broken(piece: &str, width: usize) -> (String, String) {
    match piece.rsplit_once('/') {
        Some((head, tail))
            if !tail.is_empty() && cells(head).saturating_add(1).saturating_mul(2) >= width =>
        {
            (format!("{head}/"), tail.to_owned())
        }
        _ => (piece.to_owned(), String::new()),
    }
}

/// `  name   value`, the value in the tone's colour and folded under itself
/// to fit `width`, in at most `most` lines. What does not fit ends in a mark.
pub(crate) fn told(
    name: &str,
    value: &str,
    tone: Tone,
    width: usize,
    most: usize,
) -> Vec<Line<'static>> {
    let room = width.saturating_sub(NAME + 5);
    let all = rows(value, room);
    let cut = all.len() > most;
    let last = most.saturating_sub(1);
    all.into_iter()
        .take(most)
        .enumerate()
        .map(|(at, mut row)| {
            if cut && at == last {
                // The mark takes the place of the last letter when the row is full.
                while !row.is_empty() && cells(&row) >= room {
                    row.pop();
                }
                row.push('…');
            }
            let value = if tone == Tone::Plain { plain(row) } else { toned(row, tone) };
            let name = if at == 0 { name } else { "" };
            Line::from(vec![faint("  "), muted(pad(name, NAME)), Span::raw("  "), value])
        })
        .collect()
}

/// A sentence in the tone's colour, folded to `width` under the margin, in
/// at most `most` lines.
pub(crate) fn folded(text: &str, tone: Tone, width: usize, most: usize) -> Vec<Line<'static>> {
    let all = rows(text, width.saturating_sub(4));
    let cut = all.len() > most;
    let mut lines: Vec<Line<'static>> = all
        .into_iter()
        .take(most)
        .map(|row| {
            let row = if tone == Tone::Plain { muted(row) } else { toned(row, tone) };
            Line::from(vec![faint("  "), row])
        })
        .collect();
    if cut && let Some(last) = lines.last_mut() {
        last.spans.push(faint(" …"));
    }
    lines
}

/// The lines of a question, folded so that its box shows all of each. What
/// continues a line is set in by two spaces, under the line's own margin.
pub(crate) fn asked(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .flat_map(|line| {
            let text = line.trim_start();
            let margin = " ".repeat(cells(line).saturating_sub(cells(text)));
            let room = ASKED.saturating_sub(margin.len().saturating_add(2));
            rows(text, room).into_iter().enumerate().map(move |(at, row)| {
                let set_in = if at == 0 { "" } else { "  " };
                format!("{margin}{set_in}{row}")
            })
        })
        .collect()
}

/// The lines of a question as one text, the folds taken out again.
#[cfg(test)]
pub(crate) fn unfolded(lines: &[String]) -> String {
    lines.iter().map(|line| line.trim()).collect::<Vec<_>>().join(" ")
}

/// The text of a line, for a test to read.
#[cfg(test)]
pub(crate) fn text(line: &Line<'_>) -> String {
    line.spans.iter().map(|span| span.content.as_ref()).collect()
}

/// Lets a page take in everything it asked for in the background.
#[cfg(test)]
pub(crate) fn settle(page: &mut dyn crate::ui::view::View, cx: &crate::ui::view::Cx<'_>) {
    let began = std::time::Instant::now();
    // Once more after the last answer: taking one in may ask for the next.
    let mut quiet = 0_u8;
    while quiet < 2 {
        page.tick(cx);
        quiet = if page.busy() { 0 } else { quiet.saturating_add(1) };
        assert!(began.elapsed() < std::time::Duration::from_secs(10), "the page never settled");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// What a page draws into a terminal of this size, as one string.
#[cfg(test)]
pub(crate) fn drawn(
    page: &mut dyn crate::ui::view::View,
    cx: &crate::ui::view::Cx<'_>,
    width: u16,
    height: u16,
) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect::<String>())
        .map(|row| row.trim_end().to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fact_keeps_its_column_and_fits_the_width() {
        let story = "~/safe, a folder with a very long story to tell";
        let lines = told("Where", story, Tone::Warn, 40, 1);
        let [line] = lines.as_slice() else { panic!("one line was asked for") };
        let line = text(line);
        assert!(line.starts_with("  Where        ~/safe"), "{line:?}");
        assert!(cells(&line) <= 40 && line.ends_with('…'), "{line:?}");

        // With room for more lines, all of it is there, under the value.
        let lines: Vec<String> =
            told("Where", story, Tone::Plain, 40, 5).iter().map(text).collect();
        assert_eq!(
            lines,
            ["  Where        ~/safe, a folder with a", "               very long story to tell"]
        );
        // A path has no space to fold at, and is still shown whole.
        let path = "/media/cook/a-drive-with-a-long-name/backups/of/this/laptop";
        let lines: Vec<String> = told("Where", path, Tone::Plain, 40, 5).iter().map(text).collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines.iter().all(|line| cells(line) <= 40), "{lines:?}");
        let whole: String = lines.iter().map(|line| line.get(15..).unwrap_or("")).collect();
        assert_eq!(whole, path);
        // It is broken after a slash when that still fills half the row.
        assert_eq!(
            rows("~/thawed/.local/state/stockpot/packages/apt-mark.txt", 44),
            ["~/thawed/.local/state/stockpot/packages/", "apt-mark.txt"]
        );
        assert_eq!(
            rows("~/a-name-that-goes-on-and-on-without-any-slash.ods", 30),
            ["~/a-name-that-goes-on-and-on-w", "ithout-any-slash.ods"]
        );
        // No room at all is no panic.
        let _ = told("Where", "x", Tone::Plain, 0, 1);
        assert_eq!(told("Where", "x", Tone::Plain, 40, 0), Vec::<Line<'_>>::new());
    }

    #[test]
    fn a_sentence_is_folded_and_cut_with_a_mark() {
        let all = folded("one two three four five six seven", Tone::Bad, 14, 9);
        assert_eq!(all.len(), 4);
        let some = folded("one two three four five six seven", Tone::Bad, 14, 2);
        assert_eq!(some.len(), 2);
        assert!(text(&some[1]).ends_with('…'), "{:?}", text(&some[1]));
    }

    #[test]
    fn a_question_shows_every_line_whole() {
        let lines = [
            "Into /media/cook/a-drive-with-a-long-name/backups/of/this/laptop: new, the first \
             backup makes it."
                .to_owned(),
            "  ~/documents/a file with a name that goes on for quite a while longer.ods".to_owned(),
            "Short.".to_owned(),
        ];
        let folded = asked(&lines);
        assert!(folded.iter().all(|line| cells(line) <= ASKED), "{folded:?}");
        assert!(folded.len() > lines.len());
        assert_eq!(folded.last().map(String::as_str), Some("Short."));
        // A list item keeps its margin, and what continues it is set in further.
        let item = folded.iter().position(|line| line.starts_with("  ~/documents")).unwrap();
        assert!(folded[item + 1].starts_with("    "), "{folded:?}");
        // Nothing is lost: a path broken mid-word reads on in the next line.
        let all: String = folded.iter().map(|line| line.trim()).collect();
        assert!(all.contains("/media/cook/a-drive-with-a-long-name/backups/of/this/laptop:"));
    }
}
