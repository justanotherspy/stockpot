//! Text from outside, made safe to print: a name somebody typed or a file
//! somebody edited may carry anything.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// How wide a name may be, in terminal cells.
pub const NAME_CELLS: usize = 16;

/// How many characters a name may have, whatever their width.
const NAME_CHARS: usize = 24;

/// Whether `c` could change what a terminal does or how a line reads.
const fn unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
        )
}

/// `text` on one line with nothing in it that a terminal would act on.
#[must_use]
pub fn plain(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !unsafe_char(*c))
        .collect()
}

/// How many cells `text` takes in a terminal.
#[must_use]
pub fn cells(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// A name fit to keep and to draw: safe, trimmed, single spaces, and cut to
/// [`NAME_CELLS`]. `None` when nothing is left of it.
#[must_use]
pub fn tidy_name(raw: &str) -> Option<String> {
    let safe = plain(raw);
    let words = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut wide = 0_usize;
    let name: String = words
        .chars()
        .take(NAME_CHARS)
        .take_while(|c| {
            wide = wide.saturating_add(c.width().unwrap_or(0));
            wide <= NAME_CELLS
        })
        .collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_drops_what_a_terminal_would_act_on() {
        assert_eq!(plain("a\x1b[31mb\x07c"), "a[31mbc");
        assert_eq!(plain("one\ntwo\tthree"), "one two three");
        assert_eq!(plain("left\u{202e}right\u{200b}"), "leftright");
    }

    #[test]
    fn a_name_is_trimmed_cut_and_never_empty() {
        assert_eq!(tidy_name("  Roux  ").as_deref(), Some("Roux"));
        assert_eq!(
            tidy_name("Sir  Reginald   of the Deep Pantry").as_deref(),
            Some("Sir Reginald of")
        );
        assert_eq!(tidy_name("\x1b]0;title\x07Pip").as_deref(), Some("]0;titlePip"));
        assert_eq!(tidy_name(" \n\t "), None);
        assert_eq!(tidy_name(""), None);
    }

    #[test]
    fn a_name_is_measured_in_cells_not_characters() {
        // Each of these is two cells wide: eight of them fill the sixteen.
        let name = tidy_name(&"\u{9eba}".repeat(20)).unwrap();
        assert_eq!(cells(&name), NAME_CELLS);
        assert_eq!(name.chars().count(), 8);
        // Marks of no width do not pile up without end.
        let marks = tidy_name(&format!("a{}", "\u{301}".repeat(200))).unwrap();
        assert!(marks.chars().count() <= NAME_CHARS);
    }
}
