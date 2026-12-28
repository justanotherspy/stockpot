//! Text cleanup. Every field is hostile: messages are plain text end to end,
//! never rendered as HTML and never reflected back to the client.

use std::borrow::Cow;

use unicode_normalization::UnicodeNormalization;

/// Neutralises a leading Slack mention or command sigil.
const ZERO_WIDTH_SPACE: char = '\u{200B}';

/// JavaScript's `String.prototype.trim`, which the site's form and the
/// original Worker use. It differs from [`str::trim`] twice: U+FEFF is
/// whitespace and U+0085 is not.
#[must_use]
pub fn js_trim(input: &str) -> &str {
    input.trim_matches(|c: char| c == '\u{FEFF}' || (c.is_whitespace() && c != '\u{85}'))
}

/// Length as JavaScript counts it, in UTF-16 code units: the unit of the
/// message and alias caps.
#[must_use]
pub fn js_len(input: &str) -> usize {
    input.encode_utf16().count()
}

/// C0 and C1 controls except tab, line feed and carriage return.
const fn is_stripped_control(c: char) -> bool {
    matches!(c, '\0'..='\u{08}' | '\u{0B}' | '\u{0C}' | '\u{0E}'..='\u{1F}' | '\u{7F}'..='\u{9F}')
}

/// Trim, drop control characters (keeping newline and tab), then normalise to
/// NFC.
#[must_use]
pub fn sanitize_text(input: &str) -> String {
    js_trim(input).chars().filter(|c| !is_stripped_control(*c)).nfc().collect()
}

/// Escape Slack mrkdwn control sequences so a message cannot format, mention
/// or ping. Slack asks for `&`, `<` and `>`; a leading `@`, `#` or `!` also
/// gets a zero-width space in front.
#[must_use]
pub fn escape_slack_mrkdwn(input: &str) -> String {
    let escaped = input.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    if escaped.starts_with(['@', '#', '!']) {
        format!("{ZERO_WIDTH_SPACE}{escaped}")
    } else {
        escaped
    }
}

/// Replace `\uD800`..`\uDFFF` escapes that are not half of a pair with
/// `\uFFFD`.
///
/// `JSON.parse` takes a lone surrogate (a browser cutting a string through an
/// emoji sends one) and `serde_json` refuses the whole document.
#[must_use]
pub fn repair_lone_surrogates(json: &str) -> Cow<'_, str> {
    let mut out = String::with_capacity(json.len());
    let mut rest = json;
    let mut changed = false;
    while let Some((before, after)) = rest.split_once('\\') {
        out.push_str(before);
        out.push('\\');
        let Some(unit) = unicode_escape(after) else {
            // Another escape (or the end): copy the escaped character with it,
            // so that `\\ud800` is not read as an escape.
            let mut chars = after.chars();
            if let Some(c) = chars.next() {
                out.push(c);
            }
            rest = chars.as_str();
            continue;
        };
        let (escape, tail) = after.split_at_checked(5).unwrap_or((after, ""));
        let low = tail.strip_prefix('\\').and_then(unicode_escape);
        rest = tail;
        if matches!(unit, 0xD800..=0xDBFF) && low.is_some_and(|l| (0xDC00..=0xDFFF).contains(&l)) {
            let (pair, tail) = tail.split_at_checked(6).unwrap_or((tail, ""));
            out.push_str(escape);
            out.push_str(pair);
            rest = tail;
        } else if matches!(unit, 0xD800..=0xDFFF) {
            out.push_str("uFFFD");
            changed = true;
        } else {
            out.push_str(escape);
        }
    }
    if !changed {
        return Cow::Borrowed(json);
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The code unit of a `uXXXX` at the start of `text` (after its backslash).
fn unicode_escape(text: &str) -> Option<u32> {
    let hex = text.strip_prefix('u')?.get(..4)?;
    hex.bytes().all(|b| b.is_ascii_hexdigit()).then(|| u32::from_str_radix(hex, 16).ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_surrounding_whitespace() {
        assert_eq!(sanitize_text("  hello  "), "hello");
    }

    #[test]
    fn keeps_newlines_and_tabs() {
        assert_eq!(sanitize_text("a\nb\tc"), "a\nb\tc");
    }

    #[test]
    fn strips_c0_controls() {
        assert_eq!(sanitize_text("a\u{1}b\u{7}c"), "abc");
    }

    #[test]
    fn strips_c1_controls() {
        assert_eq!(sanitize_text("x\u{85}y\u{9F}z"), "xyz");
    }

    #[test]
    fn nfc_normalises() {
        assert_eq!(sanitize_text("e\u{301}"), "\u{E9}");
    }

    #[test]
    fn trims_like_javascript() {
        assert_eq!(js_trim("\u{FEFF}\u{A0}\u{3000}x\u{2028}\r\n"), "x");
        assert_eq!(js_trim("\u{85}x"), "\u{85}x");
        assert_eq!(js_len("a\u{1F600}"), 3);
    }

    #[test]
    fn escapes_the_three_characters() {
        assert_eq!(escape_slack_mrkdwn("a & b < c > d"), "a &amp; b &lt; c &gt; d");
    }

    #[test]
    fn neutralises_a_leading_sigil() {
        for text in ["@channel hi", "#general", "!here"] {
            assert_eq!(escape_slack_mrkdwn(text), format!("\u{200B}{text}"));
        }
    }

    #[test]
    fn leaves_a_later_sigil_alone() {
        assert_eq!(escape_slack_mrkdwn("hi @channel"), "hi @channel");
    }

    #[test]
    fn a_mention_link_becomes_text() {
        assert_eq!(escape_slack_mrkdwn("<!channel>"), "&lt;!channel&gt;");
    }

    #[test]
    fn lone_surrogates_are_repaired_and_pairs_kept() {
        let same = r#"{"m":"\ud83d\ude00 \\ud800 \n é \u00e9"}"#;
        assert_eq!(repair_lone_surrogates(same), same);
        assert_eq!(repair_lone_surrogates(r#""a\ud83d""#), r#""a\uFFFD""#);
        assert_eq!(repair_lone_surrogates(r#""\ude00b\ud83dx""#), r#""\uFFFDb\uFFFDx""#);
        assert_eq!(repair_lone_surrogates(r#""\ud83d\ud83d\ude00""#), r#""\uFFFD\ud83d\ude00""#);
        assert_eq!(repair_lone_surrogates("\\"), "\\");
        assert_eq!(repair_lone_surrogates("\\uD8é"), "\\uD8é");
    }
}
