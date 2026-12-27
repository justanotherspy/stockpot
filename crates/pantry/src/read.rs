//! Reading the files: only regular files, never more than a bound, strict
//! JSON, and the few lines a Markdown file starts with. Nothing in here
//! writes, and nothing in here runs anything.

use std::{
    io::Read as _,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value};
use shuck_core::plain::one_line;

/// The most of a JSON file that is read. The state file can be large.
const MAX_JSON: u64 = 32 * 1024 * 1024;

/// The most of a Markdown file that is read for its name and description.
const MAX_FRONT: u64 = 16 * 1024;

/// The longest description kept.
const MAX_DESCRIPTION: usize = 300;

/// The bytes of a file, or `None` when there is no such file.
///
/// # Errors
///
/// A sentence when it is not a regular file, is too big, or cannot be read.
pub(crate) fn bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot be read: {e}")),
    };
    if !meta.is_file() {
        return Err("is not a file".to_owned());
    }
    if meta.len() > MAX_JSON {
        return Err(format!("is too big to read ({} bytes)", meta.len()));
    }
    std::fs::read(path).map(Some).map_err(|e| format!("cannot be read: {e}"))
}

/// Strict JSON out of bytes. An empty file counts as an empty object, the
/// way Claude Code reads one.
///
/// # Errors
///
/// A sentence saying where it stops being JSON.
pub(crate) fn parse(bytes: &[u8]) -> Result<Value, String> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Object(Map::new()));
    }
    serde_json::from_slice(bytes)
        .map_err(|e| format!("is not valid JSON (line {}, column {})", e.line(), e.column()))
}

/// A JSON file whose top level is an object, or `None` when it is not there.
///
/// # Errors
///
/// A sentence when the file is there and is not such a file.
pub(crate) fn object(path: &Path) -> Result<Option<Value>, String> {
    let Some(bytes) = bytes(path)? else { return Ok(None) };
    let value = parse(&bytes)?;
    if value.is_object() { Ok(Some(value)) } else { Err("is not a JSON object".to_owned()) }
}

/// Any JSON file, or `None` when it is not there.
///
/// # Errors
///
/// A sentence when the file is there and does not parse.
pub(crate) fn json(path: &Path) -> Result<Option<Value>, String> {
    bytes(path)?.map(|bytes| parse(&bytes)).transpose()
}

/// The files in a folder whose names end in `ending`, in name order.
pub(crate) fn files_ending(dir: &Path, ending: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(ending))
        })
        .filter(|path| path.is_file())
        .collect();
    found.sort();
    found
}

/// The folders in a folder, in name order. A link to a folder counts.
pub(crate) fn folders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<PathBuf> =
        entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    found.sort();
    found
}

/// Where a link leads, when `path` is one.
pub(crate) fn link(path: &Path) -> Option<PathBuf> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    meta.file_type().is_symlink().then(|| std::fs::read_link(path).ok()).flatten()
}

/// What a Markdown file says about itself before its text begins.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Front {
    /// `name:`.
    pub name: Option<String>,
    /// `description:`, or without one, the first line of the text.
    pub description: Option<String>,
}

/// The front matter of a Markdown file, or `None` when it cannot be read.
pub(crate) fn front(path: &Path) -> Option<Front> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut start = Vec::new();
    file.take(MAX_FRONT).read_to_end(&mut start).ok()?;
    Some(parse_front(&String::from_utf8_lossy(&start)))
}

/// [`front`] for text that is already read. Only `name` and `description`
/// are looked for: a top-level `key: value`, quoted or not, on one line or
/// folded over the indented lines that follow.
pub(crate) fn parse_front(text: &str) -> Front {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    let mut front = Front::default();
    let mut body: Vec<&str> = Vec::new();
    if lines.next().map(str::trim_end) == Some("---") {
        let mut header: Vec<&str> = Vec::new();
        let mut closed = false;
        for line in lines.by_ref() {
            if line.trim_end() == "---" {
                closed = true;
                break;
            }
            header.push(line);
        }
        if closed {
            front.name = field(&header, "name");
            front.description = field(&header, "description");
            body.extend(lines);
        } else {
            body = header;
        }
    } else {
        body = text.lines().collect();
    }
    if front.description.is_none() {
        front.description = body
            .iter()
            .map(|line| line.trim().trim_start_matches('#').trim())
            .find(|line| !line.is_empty())
            .map(tidy);
    }
    front
}

/// The value of a top-level key in a block of front matter.
fn field(header: &[&str], key: &str) -> Option<String> {
    let at = header.iter().position(|line| {
        line.strip_prefix(key).is_some_and(|rest| rest.trim_start().starts_with(':'))
    })?;
    let first = header.get(at)?.split_once(':')?.1.trim();
    let folded = matches!(first, "" | ">" | "|" | ">-" | "|-" | ">+" | "|+");
    let more = header
        .iter()
        .skip(at.saturating_add(1))
        .take_while(|line| line.starts_with([' ', '\t']) || line.trim().is_empty())
        .map(|line| line.trim())
        .filter(|line| !line.is_empty());
    // A quoted value may run over several lines too, so the quotes come
    // off once it is in one piece.
    let value = if folded {
        more.collect::<Vec<_>>().join(" ")
    } else {
        unquoted(&std::iter::once(first).chain(more).collect::<Vec<_>>().join(" "))
    };
    (!value.is_empty()).then(|| tidy(&value))
}

/// A value without the quotes around it, with what YAML doubles or
/// escapes inside them put right.
fn unquoted(value: &str) -> String {
    let inside = |quote: char| value.strip_prefix(quote)?.strip_suffix(quote);
    if let Some(inner) = inside('\'') {
        inner.replace("''", "'")
    } else if let Some(inner) = inside('"') {
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        value.to_owned()
    }
}

/// One safe line, not longer than a description needs to be.
fn tidy(text: &str) -> String {
    clip(&one_line(text), MAX_DESCRIPTION)
}

/// `text`, cut to `max` characters with a mark where it was cut.
pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_gives_a_name_and_a_description() {
        let front = parse_front(
            "---\nname: add-dependency\ndescription: Checklist for a crate\n---\nBody\n",
        );
        assert_eq!(front.name.as_deref(), Some("add-dependency"));
        assert_eq!(front.description.as_deref(), Some("Checklist for a crate"));
    }

    #[test]
    fn a_description_may_be_quoted_or_folded() {
        let quoted =
            parse_front("---\nname: \"a\"\ndescription: 'Says: hello'\ntools: Read\n---\n");
        assert_eq!(quoted.name.as_deref(), Some("a"));
        assert_eq!(quoted.description.as_deref(), Some("Says: hello"));
        let folded = parse_front("---\ndescription: >-\n  Line one\n  line two\nname: b\n---\n");
        assert_eq!(folded.description.as_deref(), Some("Line one line two"));
        assert_eq!(folded.name.as_deref(), Some("b"));
        let run_on = parse_front("---\ndescription: Starts here\n  and goes on\n---\n");
        assert_eq!(run_on.description.as_deref(), Some("Starts here and goes on"));
        // YAML doubles a quote inside single quotes and escapes one inside
        // double quotes; a quoted value may go on over more lines.
        let doubled = parse_front("---\ndescription: 'A prospect''s intake,\n  with files'\n---\n");
        assert_eq!(doubled.description.as_deref(), Some("A prospect's intake, with files"));
        let escaped = parse_front("---\ndescription: \"Say \\\"hi\\\" back\"\n---\n");
        assert_eq!(escaped.description.as_deref(), Some("Say \"hi\" back"));
    }

    #[test]
    fn without_front_matter_the_first_line_is_the_description() {
        let front = parse_front("Run `garlic status` and show the output to me.\n");
        assert_eq!(front.name, None);
        assert_eq!(
            front.description.as_deref(),
            Some("Run `garlic status` and show the output to me.")
        );
        let heading = parse_front("\n# Release\n\nSteps.\n");
        assert_eq!(heading.description.as_deref(), Some("Release"));
        // Front matter that never closes is text.
        let open = parse_front("---\nname: x\n");
        assert_eq!(open.name, None);
    }

    #[test]
    fn what_a_file_says_about_itself_cannot_steer_a_terminal() {
        let front = parse_front("---\ndescription: \"a\u{1b}[2Jb\"\n---\n");
        assert_eq!(front.description.as_deref(), Some("a[2Jb"));
        let long = parse_front(&format!("---\ndescription: {}\n---\n", "x".repeat(900)));
        assert_eq!(long.description.unwrap().chars().count(), MAX_DESCRIPTION);
    }

    #[test]
    fn json_is_strict_and_an_empty_file_is_an_empty_object() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert_eq!(object(&path), Ok(None));
        std::fs::write(&path, "  \n").unwrap();
        assert_eq!(object(&path), Ok(Some(serde_json::json!({}))));
        std::fs::write(&path, "{\n  // a comment\n}").unwrap();
        assert_eq!(object(&path), Err("is not valid JSON (line 2, column 3)".to_owned()));
        std::fs::write(&path, "[1]").unwrap();
        assert_eq!(object(&path), Err("is not a JSON object".to_owned()));
        assert_eq!(object(dir.path()), Err("is not a file".to_owned()));
    }
}
