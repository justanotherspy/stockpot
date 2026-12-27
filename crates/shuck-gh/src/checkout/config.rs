//! Just enough of git's config syntax to look one variable up: sections and
//! subsections, quoted values, escapes, comments and continued lines.

use std::{iter::Peekable, str::Chars};

/// What a config file says about one variable.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Found {
    /// Whether the file has the section at all.
    pub section: bool,
    /// The variable's values, in file order. A bare key is "".
    pub values: Vec<String>,
}

/// Looks `key` up in `[section]`, or in `[section "sub"]` when `sub` is given.
/// Section and key match without regard to case, a quoted subsection exactly,
/// as git matches them. A line git would reject is skipped.
pub(super) fn lookup(text: &str, section: &str, sub: Option<&str>, key: &str) -> Found {
    let mut found = Found::default();
    let mut inside = false;
    let mut chars = text.chars().peekable();
    loop {
        skip(&mut chars, char::is_whitespace);
        match chars.peek() {
            None => return found,
            Some('#' | ';') => skip(&mut chars, |c| c != '\n'),
            Some('[') => {
                chars.next();
                inside = header(&mut chars).is_some_and(|(name, under)| {
                    name.eq_ignore_ascii_case(section) && under.as_deref() == sub
                });
                found.section |= inside;
            }
            Some(_) => {
                let name = word(&mut chars);
                skip(&mut chars, |c| matches!(c, ' ' | '\t'));
                let value = match chars.peek() {
                    Some('=') => {
                        chars.next();
                        value(&mut chars)
                    }
                    // A bare key, or something git would not read: the rest of
                    // the line says nothing more.
                    _ => {
                        skip(&mut chars, |c| c != '\n');
                        String::new()
                    }
                };
                if inside && !name.is_empty() && name.eq_ignore_ascii_case(key) {
                    found.values.push(value);
                }
            }
        }
    }
}

fn skip(chars: &mut Peekable<Chars<'_>>, while_: impl Fn(char) -> bool) {
    while chars.next_if(|c| while_(*c)).is_some() {}
}

/// A variable's name. Anything that cannot be part of one ends it, and one
/// character is always taken, so the scan moves on.
fn word(chars: &mut Peekable<Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(c) = chars.next_if(|c| c.is_ascii_alphanumeric() || *c == '-') {
        out.push(c);
    }
    if out.is_empty() {
        chars.next();
    }
    out
}

/// The section and subsection of a header whose `[` was just read. `None` for
/// one git would reject; either way the scan is left after it.
fn header(chars: &mut Peekable<Chars<'_>>) -> Option<(String, Option<String>)> {
    let mut name = String::new();
    while let Some(c) = chars.next_if(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')) {
        name.push(c);
    }
    skip(chars, |c| matches!(c, ' ' | '\t'));
    let quoted = match chars.next() {
        Some(']') => None,
        Some('"') => {
            let mut under = String::new();
            loop {
                match chars.next() {
                    None | Some('\n') => return None,
                    Some('"') => break,
                    Some('\\') => under.push(chars.next().filter(|c| *c != '\n')?),
                    Some(c) => under.push(c),
                }
            }
            skip(chars, |c| matches!(c, ' ' | '\t'));
            if chars.next() != Some(']') {
                skip(chars, |c| c != '\n');
                return None;
            }
            Some(under)
        }
        _ => {
            skip(chars, |c| c != '\n');
            return None;
        }
    };
    if quoted.is_some() {
        return Some((name, quoted));
    }
    // The old `[section.sub]` spelling, whose subsection has no case.
    Some(match name.split_once('.') {
        Some((section, under)) => (section.to_owned(), Some(under.to_ascii_lowercase())),
        None => (name, None),
    })
}

/// A value, from after its `=` to the end of its (possibly continued) line.
fn value(chars: &mut Peekable<Chars<'_>>) -> String {
    skip(chars, |c| matches!(c, ' ' | '\t'));
    let mut out = String::new();
    // Where the value ends once trailing blanks outside quotes are dropped.
    let mut end = 0;
    let mut quoted = false;
    loop {
        match chars.next() {
            None | Some('\n') => break,
            Some('\\') => {
                let escaped = match chars.next() {
                    None => break,
                    Some('\n') => continue,
                    Some('\r') if chars.peek() == Some(&'\n') => {
                        chars.next();
                        continue;
                    }
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some('b') => '\u{8}',
                    Some(c) => c,
                };
                out.push(escaped);
                end = out.len();
            }
            Some('"') => {
                quoted = !quoted;
                end = out.len();
            }
            Some('#' | ';') if !quoted => {
                skip(chars, |c| c != '\n');
                break;
            }
            Some(c) => {
                out.push(c);
                if quoted || !c.is_whitespace() {
                    end = out.len();
                }
            }
        }
    }
    out.truncate(end);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(text: &str) -> Vec<String> {
        lookup(text, "remote", Some("origin"), "url").values
    }

    #[test]
    fn a_value_is_read_the_way_git_reads_it() {
        for (text, want) in [
            ("[remote \"origin\"]\n\turl = git@github.com:o/r.git\n", "git@github.com:o/r.git"),
            ("[remote \"origin\"]\n\turl = \"git@github.com:o/r.git\"\n", "git@github.com:o/r.git"),
            ("[remote \"origin\"]\n url=https://h/o/r   # mine\n", "https://h/o/r"),
            ("[remote \"origin\"]\n url = \"a ; b\" ; note\n", "a ; b"),
            ("[remote \"origin\"]\n url = a\\\n  b\n", "a  b"),
            ("[remote \"origin\"]\n url = a\\tb\\\\c\\\"d\n", "a\tb\\c\"d"),
            ("[remote \"origin\"]\r\n\turl = https://h/o/r\r\n", "https://h/o/r"),
            ("[REMOTE \"origin\"]\n URL = x\n", "x"),
            ("[remote.Origin]\n url = x\n", "x"),
            ("[remote \"origin\"] url = x\n", "x"),
        ] {
            assert_eq!(urls(text), [want], "{text:?}");
        }
    }

    #[test]
    fn only_the_section_asked_for_answers() {
        let text = "; a comment\n[core]\n\turl = no\n[remote \"fork\"]\n\turl = no\n\
                    [remote \"Origin\"]\n\turl = no\n[remote \"origin\"]\n\tfetch = +refs\n\
                    \turl = first\n\turl = second\n[branch \"origin\"]\n\turl = no\n";
        assert_eq!(urls(text), ["first", "second"]);
        assert!(lookup(text, "remote", Some("origin"), "url").section);
        let none = lookup("[core]\n\tbare = false\n", "remote", Some("origin"), "url");
        assert_eq!(none, Found::default());
        let empty = lookup("[remote \"origin\"]\n\tfetch = x\n", "remote", Some("origin"), "url");
        assert!(empty.section && empty.values.is_empty());
    }

    #[test]
    fn a_plain_section_and_a_bare_key() {
        let text = "[safe]\n\tdirectory = /a\n\tdirectory\n\tdirectory = *\n[safe \"x\"]\n\tdirectory = no\n";
        assert_eq!(lookup(text, "safe", None, "directory").values, ["/a", "", "*"]);
    }

    #[test]
    fn a_line_git_would_reject_costs_only_itself() {
        let text = "[remote \"origin\n\turl = lost\n[bad header\n!!!\n= x\n[remote \"origin\"]\n\turl = kept\n";
        assert_eq!(urls(text), ["kept"]);
        assert_eq!(urls("[remote \"origin\"]\n\turl = \"unclosed\n"), ["unclosed"]);
        assert_eq!(urls("[remote \"origin\"]\n\turl = trailing\\"), ["trailing"]);
    }
}
