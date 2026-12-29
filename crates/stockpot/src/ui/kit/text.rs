//! Text for the screen: a command's coloured output as lines, cut to fit,
//! and the small words for sizes and ages.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};

use crate::num;

/// One line of output with its colours. Every other control sequence is left
/// out, and of a line drawn over itself only the last version stays.
pub(crate) fn styled(text: &str) -> Line<'static> {
    let text = text.trim_end_matches(['\n', '\r']);
    let text = text.rsplit('\r').next().unwrap_or_default();
    let mut spans = Vec::new();
    let mut style = Style::new();
    let mut run = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        // What follows an ESC, or the one character that says both at once.
        let lead = match c {
            '\x1b' => chars.next(),
            '\u{9b}' => Some('['),
            '\u{90}' => Some('P'),
            '\u{98}' => Some('X'),
            '\u{9d}' => Some(']'),
            '\u{9e}' => Some('^'),
            '\u{9f}' => Some('_'),
            '\t' => {
                run.push_str("    ");
                continue;
            }
            c if steers(c) => continue,
            c => {
                run.push(c);
                continue;
            }
        };
        match lead {
            Some('[') => {
                let mut codes = String::new();
                let end = loop {
                    match chars.next() {
                        Some(c @ '\x40'..='\x7e') => break c,
                        Some(c) => codes.push(c),
                        None => break ' ',
                    }
                };
                if end == 'm' {
                    if !run.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut run), style));
                    }
                    style = colour(style, &codes);
                }
            }
            // A title, a link, a picture, a message to the terminal: all of
            // it, up to BEL or the end of the string.
            Some(']' | 'P' | 'X' | '^' | '_') => {
                while let Some(c) = chars.next() {
                    if matches!(c, '\x07' | '\u{9c}')
                        || (c == '\x1b' && chars.next_if_eq(&'\\').is_some())
                    {
                        break;
                    }
                }
            }
            // A character set and its like: marks, then the letter that ends it.
            Some('\x20'..='\x2f') => {
                while chars.next_if(|c| matches!(c, '\x20'..='\x2f')).is_some() {}
                chars.next();
            }
            _ => {}
        }
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, style));
    }
    Line::from(spans)
}

/// Text that came with colours, a line each.
pub(crate) fn styled_lines(text: &str) -> Vec<Line<'static>> {
    text.lines().map(styled).collect()
}

/// `style` after the numbers of one `ESC [ ... m`.
fn colour(mut style: Style, codes: &str) -> Style {
    let mut codes = codes.split([';', ':']).map(|code| code.parse::<u8>().unwrap_or(0));
    while let Some(code) = codes.next() {
        style = match code {
            0 => Style::new(),
            1 => style.add_modifier(Modifier::BOLD),
            2 => style.add_modifier(Modifier::DIM),
            3 => style.add_modifier(Modifier::ITALIC),
            4 => style.add_modifier(Modifier::UNDERLINED),
            7 => style.add_modifier(Modifier::REVERSED),
            22 => style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => style.remove_modifier(Modifier::ITALIC),
            24 => style.remove_modifier(Modifier::UNDERLINED),
            27 => style.remove_modifier(Modifier::REVERSED),
            30..=37 => style.fg(Color::Indexed(code.saturating_sub(30))),
            40..=47 => style.bg(Color::Indexed(code.saturating_sub(40))),
            90..=97 => style.fg(Color::Indexed(code.saturating_sub(82))),
            100..=107 => style.bg(Color::Indexed(code.saturating_sub(92))),
            39 => style.fg(Color::Reset),
            49 => style.bg(Color::Reset),
            38 | 48 => {
                let mut next = || codes.next().unwrap_or(0);
                let colour = match next() {
                    5 => Color::Indexed(next()),
                    2 => Color::Rgb(next(), next(), next()),
                    _ => return style,
                };
                if code == 38 { style.fg(colour) } else { style.bg(colour) }
            }
            _ => style,
        };
    }
    style
}

/// `line` cut into rows of at most `width` cells; an empty one is one row.
pub(crate) fn wrap(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut used: usize = 0;
    for span in &line.spans {
        let mut run = String::new();
        for c in span.content.chars() {
            let cells = c.width().unwrap_or(0);
            if used.saturating_add(cells) > width && used > 0 {
                row.push(Span::styled(std::mem::take(&mut run), span.style));
                rows.push(Line::from(std::mem::take(&mut row)).style(line.style));
                used = 0;
            }
            run.push(c);
            used = used.saturating_add(cells);
        }
        row.push(Span::styled(run, span.style));
    }
    rows.push(Line::from(row).style(line.style));
    rows
}

/// Plain prose broken at spaces into rows of at most `width` cells.
pub(crate) fn fold(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    for paragraph in text.lines() {
        let mut row = String::new();
        for word in paragraph.split_whitespace() {
            let room = width.saturating_sub(row.width());
            if !row.is_empty() && word.width().saturating_add(1) > room {
                rows.push(std::mem::take(&mut row));
            }
            if !row.is_empty() {
                row.push(' ');
            }
            row.push_str(word);
        }
        rows.push(row);
    }
    rows
}

/// How many cells `text` takes.
pub(crate) fn cells(text: &str) -> usize {
    text.width()
}

/// `text` in at most `width` cells, the cut marked with an ellipsis.
pub(crate) fn clip(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut kept = String::new();
    let mut used: usize = 0;
    for c in text.chars() {
        let cells = c.width().unwrap_or(0);
        if used.saturating_add(cells).saturating_add(1) > width {
            break;
        }
        kept.push(c);
        used = used.saturating_add(cells);
    }
    if width > 0 {
        kept.push('…');
    }
    kept
}

/// `text` padded with spaces to `width` cells, or cut to it.
pub(crate) fn pad(text: &str, width: usize) -> String {
    let mut text = clip(text, width);
    let short = width.saturating_sub(text.width());
    text.extend(std::iter::repeat_n(' ', short));
    text
}

/// Text from outside with nothing in it that moves the cursor, changes
/// colour or turns the reading direction round: one line, control
/// characters and direction marks gone.
pub(crate) fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|c| !steers(*c))
        .collect()
}

/// Whether a character acts on the terminal or on the text around it
/// instead of being drawn: a control character, or one of the marks that
/// reorder a line (a file named `gpj.exe` can be made to read `exe.jpg`).
pub(crate) const fn steers(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// How long ago, in the largest unit that fits: `40 s`, `3 min`, `2 h`, `5 days`.
pub(crate) fn ago(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        3600..172_800 => format!("{} h", seconds / 3600),
        _ => format!("{} days", seconds / 86_400),
    }
}

/// A size in bytes, in the largest unit that fits.
pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut amount = num::u64_to_f64(bytes);
    let mut unit = "B";
    for next in UNITS {
        unit = next;
        if amount < 1024.0 {
            break;
        }
        if next != "TB" {
            amount /= 1024.0;
        }
    }
    if unit == "B" { format!("{bytes} B") } else { format!("{amount:.1} {unit}") }
}

/// Minutes as `2h 05m`, or `45m` under an hour.
pub(crate) fn minutes(m: i64) -> String {
    let m = m.max(0);
    if m >= 60 { format!("{}h {:02}m", m / 60, m % 60) } else { format!("{m}m") }
}

/// A command line as one would type it.
pub(crate) fn quoted(args: &[String]) -> String {
    let plain = |arg: &str| {
        !arg.is_empty() && arg.chars().all(|c| c.is_alphanumeric() || "-_=./:,@+%~".contains(c))
    };
    args.iter()
        .map(
            |arg| {
                if plain(arg) { arg.clone() } else { format!("'{}'", arg.replace('\'', "'\\''")) }
            },
        )
        .collect::<Vec<_>>()
        .join(" ")
}

/// A typed command line cut into its words: spaces part them, quotes keep
/// them together, a backslash takes the next character as it is.
pub(crate) fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut open = false;
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', None | Some('"')) => {
                if let Some(next) = chars.next() {
                    word.push(next);
                    open = true;
                }
            }
            ('\'' | '"', None) => {
                quote = Some(c);
                open = true;
            }
            (c, Some(q)) if c == q => quote = None,
            (c, None) if c.is_whitespace() => {
                if open {
                    words.push(std::mem::take(&mut word));
                    open = false;
                }
            }
            (c, _) => {
                word.push(c);
                open = true;
            }
        }
    }
    if open {
        words.push(word);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line<'_>) -> String {
        line.spans.iter().map(|span| span.content.as_ref()).collect()
    }

    #[test]
    fn colours_stay_and_other_sequences_go() {
        let line = styled("\x1b[1;31mred\x1b[0m plain \x1b[2Kgone\x1b]0;title\x07 \x1b[38;5;42mx");
        assert_eq!(text(&line), "red plain gone x");
        assert_eq!(line.spans[0].style.fg, Some(Color::Indexed(1)));
        assert!(line.spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(line.spans.last().unwrap().style.fg, Some(Color::Indexed(42)));
    }

    #[test]
    fn no_sequence_leaves_its_insides_behind_as_text() {
        // A character set (what `tput sgr0` sends), a picture, a message to
        // the terminal, a string nobody ends.
        assert_eq!(text(&styled("a\x1b(Bb\x1b(0c")), "abc");
        assert_eq!(text(&styled("a\x1bPq#0;2;0;0;0\x1b\\b")), "ab");
        assert_eq!(text(&styled("a\x1b_payload\x1b\\b\x1b^more\x07c\x1bXs\u{9c}d")), "abcd");
        assert_eq!(text(&styled("a\x1b]0;title")), "a");
        assert_eq!(text(&styled("a\x1b")), "a");
        // The same in one character each.
        let line = styled("a\u{9b}31mb\u{9d}0;title\u{9c}c\u{90}q\u{9c}d");
        assert_eq!(text(&line), "abcd");
        assert_eq!(line.spans[1].style.fg, Some(Color::Indexed(1)));
        // And nothing turns the line round.
        assert_eq!(text(&styled("photo\u{202e}gpj.exe")), "photogpj.exe");
    }

    #[test]
    fn a_line_drawn_over_itself_shows_its_last_version() {
        assert_eq!(text(&styled("10%\r50%\r100%\n")), "100%");
    }

    #[test]
    fn a_long_line_wraps_by_cells() {
        let rows = wrap(&Line::from("abcdefgh"), 3);
        assert_eq!(rows.iter().map(text).collect::<Vec<_>>(), ["abc", "def", "gh"]);
        let rows = wrap(&Line::from("日本語"), 4);
        assert_eq!(rows.iter().map(text).collect::<Vec<_>>(), ["日本", "語"]);
        assert_eq!(wrap(&Line::from(""), 10).len(), 1);
    }

    #[test]
    fn prose_folds_at_spaces() {
        assert_eq!(fold("one two three four", 9), ["one two", "three", "four"]);
        assert_eq!(fold("a\n\nb", 9), ["a", "", "b"]);
    }

    #[test]
    fn text_is_cut_to_fit_with_a_mark() {
        assert_eq!(clip("stockpot", 20), "stockpot");
        assert_eq!(clip("stockpot", 5), "stoc…");
        assert_eq!(clip("日本語", 5), "日本…");
        assert_eq!(pad("ab", 4), "ab  ");
        assert_eq!(cells(&pad("日本語", 5)), 5);
    }

    #[test]
    fn text_from_outside_cannot_move_the_cursor() {
        assert_eq!(plain("a\x1b[2Jb\nc\td\x07"), "a[2Jb c d");
        // A name that reads backwards from here on is still its letters.
        assert_eq!(plain("photo\u{202e}gpj.exe\u{2066}\u{200f}"), "photogpj.exe");
    }

    #[test]
    fn ages_and_sizes_read_naturally() {
        assert_eq!([ago(5), ago(200), ago(7300), ago(400_000)], ["5 s", "3 min", "2 h", "4 days"]);
        assert_eq!([size(12), size(2048), size(5 << 30)], ["12 B", "2.0 KB", "5.0 GB"]);
        assert_eq!([minutes(45), minutes(125)], ["45m", "2h 05m"]);
    }

    #[test]
    fn a_command_line_goes_out_and_comes_back() {
        let args =
            ["drop".to_owned(), "it's here".to_owned(), "--alias=x".to_owned(), String::new()];
        let line = quoted(&args);
        assert_eq!(line, "drop 'it'\\''s here' --alias=x ''");
        assert_eq!(words(&line), args);
        assert_eq!(words("  a  \"b c\" d\\ e "), ["a", "b c", "d e"]);
        assert_eq!(words("   "), Vec::<String>::new());
    }
}
