//! Text from GitHub, made safe to print. Titles, job names, logs and comments
//! are written by whoever opened the pull request.

use std::io::{self, BufRead, BufReader, Read, Write};

/// `text` without what steers a terminal: colours, the cursor, the title, the
/// clipboard, the reading direction. Lines and tabs stay.
#[must_use]
pub fn plain(text: &str) -> String {
    let steers = |c: char| {
        (c.is_control() && !matches!(c, '\n' | '\t'))
            || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    text.chars().filter(|c| !steers(*c)).collect()
}

/// [`plain`] on one line.
#[must_use]
pub fn one_line(text: &str) -> String {
    plain(text).replace(['\n', '\t'], " ")
}

/// The longest piece of a line [`copy`] holds at once.
const COPY_PIECE: u64 = 1 << 16;

/// Copies `from` to `to` through [`plain`], a line at a time.
///
/// For a file that is shown as it is: a log. Bytes that are not UTF-8 become
/// the replacement character. A line longer than 64 KiB goes out in pieces, so
/// a file with no line ends is never held whole.
///
/// # Errors
/// When `from` cannot be read or `to` cannot be written.
pub fn copy(from: impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut from = BufReader::new(from);
    let mut piece = Vec::new();
    loop {
        piece.clear();
        if (&mut from).take(COPY_PIECE).read_until(b'\n', &mut piece)? == 0 {
            return Ok(());
        }
        to.write_all(plain(&String::from_utf8_lossy(&piece)).as_bytes())?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_in_the_text_steers_the_terminal() {
        assert_eq!(plain("a\u{1b}[2J\u{9b}1m\tb\r\n\u{202e}c"), "a[2J1m\tb\nc");
        assert_eq!(one_line("a\nb\tc"), "a b c");
    }

    #[test]
    fn a_copied_file_keeps_its_lines_and_loses_what_steers() {
        let mut out = Vec::new();
        copy(&b"one\x1b[2J\ntwo \x1b]0;title\x07\xff\nlast"[..], &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "one[2J\ntwo ]0;title\u{fffd}\nlast");

        // No line end anywhere: it still comes out, and whole.
        let long = vec![b'a'; 200_000];
        let mut out = Vec::new();
        copy(&long[..], &mut out).unwrap();
        assert_eq!(out, long);
    }
}
