//! The Go formatting rules shuck's output was defined in: `%q` quoting, RFC
//! 3339 times with a zero value, `encoding/json`'s escaping, and RE2's
//! ASCII-only character classes.

use std::{fmt::Write as _, io};

use jiff::Timestamp;
use regex::Regex;
use serde::Serialize;
use serde_json::ser::{CompactFormatter, Formatter, PrettyFormatter};

/// Compiles a pattern written for Go's `regexp`, where `\b`, `\d`, `\s` and
/// `\w` are ASCII only.
///
/// # Errors
/// When the pattern does not compile.
pub fn regex(pattern: &str) -> Result<Regex, regex::Error> {
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('b') => out.push_str(r"(?-u:\b)"),
            Some('B') => out.push_str(r"(?-u:\B)"),
            Some('d') => out.push_str("[0-9]"),
            Some('D') => out.push_str("[^0-9]"),
            Some('s') => out.push_str(r"[\t\n\x0C\r ]"),
            Some('S') => out.push_str(r"[^\t\n\x0C\r ]"),
            Some('w') => out.push_str("[0-9A-Za-z_]"),
            Some('W') => out.push_str("[^0-9A-Za-z_]"),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    Regex::new(&out)
}

/// [`regex`] for the crate's own patterns.
// Every caller passes a literal, and the unit tests compile each of them.
#[allow(clippy::expect_used)]
pub(crate) fn must_regex(pattern: &str) -> Regex {
    regex(pattern).expect("a built-in pattern compiles")
}

/// `strconv.Quote`: what `%q` prints for a string.
#[must_use]
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len().saturating_add(2));
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0C' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0B' => out.push_str("\\v"),
            c if c < ' ' || c == '\x7f' => {
                let _ = write!(out, "\\x{:02x}", u32::from(c));
            }
            c if c != ' ' && (c.is_control() || c.is_whitespace() || is_format(c)) => {
                let n = u32::from(c);
                let _ = if n < 0x1_0000 {
                    write!(out, "\\u{n:04x}")
                } else {
                    write!(out, "\\U{n:08x}")
                };
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The common invisible characters Go does not count as printable.
const fn is_format(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// `time.RFC3339` in UTC; an unset time prints as Go's zero time.
#[must_use]
pub fn rfc3339(at: Option<Timestamp>) -> String {
    at.map_or_else(
        || "0001-01-01T00:00:00Z".to_owned(),
        |t| t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
    )
}

/// `json.Encoder` with two-space indent: the document and a trailing newline.
///
/// # Errors
/// When the writer fails or the value cannot be serialized.
pub fn encode_json<T: Serialize + ?Sized>(w: &mut dyn io::Write, value: &T) -> io::Result<()> {
    let mut buf = Vec::new();
    let formatter = GoFormatter(PrettyFormatter::with_indent(b"  "));
    value.serialize(&mut serde_json::Serializer::with_formatter(&mut buf, formatter))?;
    buf.push(b'\n');
    w.write_all(&buf)
}

/// `json.Marshal`: one line, no newline.
///
/// # Errors
/// When the value cannot be serialized.
pub fn marshal_json<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    let mut buf = Vec::new();
    let formatter = GoFormatter(CompactFormatter);
    value.serialize(&mut serde_json::Serializer::with_formatter(&mut buf, formatter))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Adds `encoding/json`'s HTML escaping to another formatter.
struct GoFormatter<F>(F);

impl<F: Formatter> Formatter for GoFormatter<F> {
    fn write_string_fragment<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let mut rest = fragment;
        while let Some((i, c)) = rest
            .char_indices()
            .find(|(_, c)| matches!(c, '<' | '>' | '&' | '\u{2028}' | '\u{2029}'))
        {
            w.write_all(rest.get(..i).unwrap_or_default().as_bytes())?;
            write!(w, "\\u{:04x}", u32::from(c))?;
            rest = rest.get(i.saturating_add(c.len_utf8())..).unwrap_or_default();
        }
        w.write_all(rest.as_bytes())
    }

    fn begin_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_array(w)
    }
    fn end_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_array(w)
    }
    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.0.begin_array_value(w, first)
    }
    fn end_array_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_array_value(w)
    }
    fn begin_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_object(w)
    }
    fn end_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_object(w)
    }
    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.0.begin_object_key(w, first)
    }
    fn end_object_key<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_object_key(w)
    }
    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_object_value(w)
    }
    fn end_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_object_value(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_like_go() {
        assert_eq!(quote("a \"b\"\n\t\u{1}\u{85}é"), "\"a \\\"b\\\"\\n\\t\\x01\\u0085é\"");
    }

    #[test]
    fn escapes_html_like_go() {
        let got = marshal_json(&["a<b>&\u{2028}\u{1}\u{8}é\"".to_owned()]).unwrap();
        assert_eq!(got, "[\"a\\u003cb\\u003e\\u0026\\u2028\\u0001\\bé\\\"\"]");
    }

    #[test]
    fn unset_time_is_go_zero() {
        assert_eq!(rfc3339(None), "0001-01-01T00:00:00Z");
        assert_eq!(rfc3339("2024-05-01T10:30:00.5Z".parse().ok()), "2024-05-01T10:30:00Z");
    }

    #[test]
    fn classes_are_ascii() {
        assert!(!regex(r"^\w$").unwrap().is_match("é"));
        assert!(regex(r"^[\w.-]+$").unwrap().is_match("a_9.-"));
    }
}
