//! Text from GitHub, made safe to print. Titles, job names, logs and comments
//! are written by whoever opened the pull request.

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_in_the_text_steers_the_terminal() {
        assert_eq!(plain("a\u{1b}[2J\u{9b}1m\tb\r\n\u{202e}c"), "a[2J1m\tb\nc");
        assert_eq!(one_line("a\nb\tc"), "a b c");
    }
}
