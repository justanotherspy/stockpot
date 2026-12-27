//! `garnish reserve`: the one line of the config that keeps cells free on
//! the right of every row for what stands beside the prompt (SPEC § 2.1,
//! § 7).
//!
//! The words and their numbers live here, and so does the edit: the
//! `reserve_right` line is replaced where it stands, or added under the
//! last top-level key, and every other byte of the file is kept. The edit
//! is checked before it is returned: the new text must parse to the old
//! table with that one key changed, or nothing is written.

use crate::config::MAX_CELLS;

/// The key this command writes.
pub const KEY: &str = "reserve_right";

/// Cells `/buddy` takes: its 12-cell sprite, the blank Claude Code puts
/// before a cell, and one to spare (the sprite's width is measured, the
/// cell's own is not).
pub const BUDDY: usize = 14;

/// Cells stockpot's pot takes: an 11-cell drawing and the blank before it.
pub const POT: usize = 12;

/// Cells for both side by side: 12 and 11, the blank between them, the
/// blank before them, and the one to spare.
pub const BOTH: usize = 26;

/// The words the command takes, with what each reserves, for its help and
/// its refusal.
pub const WORDS: [(&str, usize); 4] = [("buddy", BUDDY), ("pot", POT), ("both", BOTH), ("off", 0)];

/// The cells `word` asks for: one of [`WORDS`], or a number up to
/// [`MAX_CELLS`]. `None` for anything else.
#[must_use]
pub fn cells(word: &str) -> Option<usize> {
    let word = word.trim();
    WORDS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(word))
        .map(|(_, cells)| *cells)
        .or_else(|| word.parse().ok().filter(|cells| *cells <= MAX_CELLS))
}

/// What a number of cells is for, when it is one of the named ones.
#[must_use]
pub fn named(cells: usize) -> Option<&'static str> {
    WORDS.iter().find(|(_, n)| *n == cells).map(|(name, _)| *name)
}

/// Why a file's `reserve_right` could not be set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unset {
    /// The file does not parse; the problem, as `doctor` words it.
    Unparsable(String),
    /// The line could not be placed without changing something else (a
    /// `reserve_right` spread over several lines, say): the person adds it.
    Unplaceable,
}

/// `text` with its top-level `reserve_right` set to `cells`.
///
/// # Errors
/// [`Unset`] when `text` does not parse, or when the edit would change
/// anything but that key.
pub fn set(text: &str, cells: usize) -> Result<String, Unset> {
    let before: toml::Table = toml::from_str(text)
        .map_err(|_| Unset::Unparsable(crate::config::syntax_error(text).unwrap_or_default()))?;
    let line = format!("{KEY} = {cells}");
    let edited = replaced(text, &line).unwrap_or_else(|| added(text, &line));
    let mut wanted = before;
    wanted.insert(KEY.to_owned(), toml::Value::Integer(i64::try_from(cells).unwrap_or(0)));
    match toml::from_str::<toml::Table>(&edited) {
        Ok(after) if after == wanted => Ok(edited),
        _ => Err(Unset::Unplaceable),
    }
}

/// Whether a line opens a table, which ends the top-level keys.
fn opens_table(line: &str) -> bool {
    line.trim_start().starts_with('[')
}

/// The lines of `text` above its first table, each with its line ending.
fn top_level(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('\n').take_while(|line| !opens_table(line))
}

/// `text` with the value of its `reserve_right` line swapped for `line`'s,
/// a comment after the value kept; `None` when no such line is there.
fn replaced(text: &str, line: &str) -> Option<String> {
    let mut at = 0_usize;
    for old in top_level(text) {
        // The bare key and its `=`: a longer key that starts the same way
        // has something else after the name.
        let own = old
            .trim_start()
            .strip_prefix(KEY)
            .is_some_and(|rest| rest.trim_start().starts_with('='));
        if own {
            let body = old.trim_end_matches(['\n', '\r']);
            let ending = old.strip_prefix(body).unwrap_or("\n");
            let comment = body.split_once('#').map(|(_, said)| format!("  #{said}"));
            let head = text.get(..at)?;
            let tail = text.get(at.checked_add(old.len())?..)?;
            return Some(format!("{head}{line}{}{ending}{tail}", comment.unwrap_or_default()));
        }
        at = at.checked_add(old.len())?;
    }
    None
}

/// `text` with `line` added under its last top-level key, or first of all
/// when it has none.
fn added(text: &str, line: &str) -> String {
    let mut at = 0_usize;
    let mut after_last_key = 0_usize;
    for old in top_level(text) {
        at = at.saturating_add(old.len());
        let said = old.trim();
        if !said.is_empty() && !said.starts_with('#') {
            after_last_key = at;
        }
    }
    let (head, tail) = text.split_at_checked(after_last_key).unwrap_or((text, ""));
    let gap = if head.is_empty() || head.ends_with('\n') { "" } else { "\n" };
    // A table right under the new line reads better with a blank between;
    // one that already has its blank keeps just that.
    let touches = tail.lines().next().is_some_and(|next| !next.trim().is_empty());
    let space = if touches && opens_table(tail) { "\n" } else { "" };
    format!("{head}{gap}{line}\n{space}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SPEC § 7: the words and their cells, a number up to the bound, and
    /// nothing else.
    #[test]
    fn the_words_name_their_cells() {
        assert_eq!(cells("buddy"), Some(14));
        assert_eq!(cells("pot"), Some(12));
        assert_eq!(cells("both"), Some(26));
        assert_eq!(cells("off"), Some(0));
        assert_eq!(cells(" Buddy "), Some(14));
        assert_eq!(cells("0"), Some(0));
        assert_eq!(cells("20"), Some(20));
        assert_eq!(cells("1024"), Some(1024));
        for bad in ["1025", "-1", "", "buddies", "1.5", "99999999999999999999999", "0x10"] {
            assert_eq!(cells(bad), None, "{bad}");
        }
        assert_eq!(named(14), Some("buddy"));
        assert_eq!(named(0), Some("off"));
        assert_eq!(named(20), None);
        assert_eq!(BOTH, 12 + 1 + 11 + 1 + 1);
    }

    /// The line is replaced where it stands and nothing else moves: the
    /// comments, the order, the tables, a comment after the value, CRLF.
    #[test]
    fn the_line_is_replaced_where_it_stands() {
        let text = "# mine\npreset = \"compact\"\n# beside the prompt\nreserve_right = 0\nalign = true\n\n[frame]\nstyle = \"none\"\n";
        assert_eq!(
            set(text, 14).unwrap(),
            "# mine\npreset = \"compact\"\n# beside the prompt\nreserve_right = 14\nalign = true\n\n[frame]\nstyle = \"none\"\n"
        );
        assert_eq!(set(&set(text, 14).unwrap(), 0).unwrap(), text, "and back, byte for byte");
        assert_eq!(set(text, 0).unwrap(), text, "the same value changes nothing");
        assert_eq!(
            set("  reserve_right=3 # was three\npadding = 2\n", 12).unwrap(),
            "reserve_right = 12  # was three\npadding = 2\n"
        );
        assert_eq!(
            set("reserve_right = 1\r\npadding = 2\r\n", 2).unwrap(),
            "reserve_right = 2\r\npadding = 2\r\n"
        );
        assert_eq!(set("reserve_right = 1", 2).unwrap(), "reserve_right = 2");
        // A longer key that starts the same way is another key, left alone.
        assert_eq!(
            set("reserve_right_more = 1\n", 2).unwrap(),
            "reserve_right_more = 1\nreserve_right = 2\n"
        );
        // A wrong value is replaced like a right one: the file parses.
        assert_eq!(set("reserve_right = \"buddy\"\n", 14).unwrap(), "reserve_right = 14\n");
    }

    /// A file without the line gets it under its last top-level key, above
    /// the first table and whatever comment introduces that table.
    #[test]
    fn the_line_is_added_under_the_last_top_level_key() {
        assert_eq!(set("", 12).unwrap(), "reserve_right = 12\n");
        assert_eq!(
            set("preset = \"full\"", 12).unwrap(),
            "preset = \"full\"\nreserve_right = 12\n"
        );
        assert_eq!(
            set("preset = \"full\"\n\n# The frame.\n[frame]\nfill = true\n", 12).unwrap(),
            "preset = \"full\"\nreserve_right = 12\n\n# The frame.\n[frame]\nfill = true\n"
        );
        assert_eq!(
            set("[frame]\nfill = true\n", 12).unwrap(),
            "reserve_right = 12\n\n[frame]\nfill = true\n"
        );
        assert_eq!(
            set("# only a comment\n", 26).unwrap(),
            "reserve_right = 26\n# only a comment\n"
        );
        // A key of that name inside a table is another key: the top level
        // gets its own line and the table keeps its value.
        let nested = "padding = 2\n[modules.text.a]\nreserve_right = 5\n";
        assert_eq!(
            set(nested, 14).unwrap(),
            "padding = 2\nreserve_right = 14\n\n[modules.text.a]\nreserve_right = 5\n"
        );
        // A value over several lines ends where its last line ends.
        let array = "ticker_gap = \"\"\"\na\nb\"\"\"\n[[row]]\nmodules = []\n";
        assert_eq!(
            set(array, 14).unwrap(),
            "ticker_gap = \"\"\"\na\nb\"\"\"\nreserve_right = 14\n\n[[row]]\nmodules = []\n"
        );
    }

    /// A file that does not parse is refused with its problem; an edit that
    /// would touch anything else is refused too, and neither returns text.
    #[test]
    fn what_cannot_be_set_safely_is_refused() {
        let broken = set("preset = \n", 14).unwrap_err();
        assert!(matches!(&broken, Unset::Unparsable(problem) if problem.starts_with("line 1")));
        // A nested array whose line opens with `[` looks like a table to
        // the line scan: the check catches it.
        let nested = "x = [\n[1, 2],\n]\ny = 1\n";
        assert_eq!(set(nested, 14), Err(Unset::Unplaceable));
        // The key written across lines cannot be replaced as one line.
        assert_eq!(set("reserve_right = [\n1,\n]\n", 14), Err(Unset::Unplaceable));
        // A dotted or quoted spelling is not the plain line: adding the
        // plain one would define the key twice, which does not parse.
        assert_eq!(set("\"reserve_right\" = 3\n", 14), Err(Unset::Unplaceable));
    }
}
