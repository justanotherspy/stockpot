//! A pull request's patches, parsed into hunks and numbered lines.
//!
//! GitHub gives each changed file's patch as unified diff text without the
//! file header; a review comment is anchored to a side and a line number,
//! which is what a parsed line carries.

use serde::{Deserialize, Serialize};
use shuck_gh::pulls::PullFile;

/// What a line of a hunk is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    /// In both versions.
    Context,
    /// Only in the new version.
    Added,
    /// Only in the old version.
    Removed,
    /// Git's note that a file does not end in a newline.
    Note,
}

/// One line of a hunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// What it is.
    pub kind: LineKind,
    /// Its number in the old file, when it is there.
    pub old: Option<u64>,
    /// Its number in the new file, when it is there.
    pub new: Option<u64>,
    /// The text, without the leading `+`, `-` or space.
    pub text: String,
}

impl Line {
    /// Where a review comment on this line goes: the side GitHub calls
    /// `RIGHT` (the new file) or `LEFT` (the old one), and the line there.
    /// `None` for a note, which cannot be commented on.
    #[must_use]
    pub const fn anchor(&self) -> Option<(&'static str, u64)> {
        match (self.kind, self.old, self.new) {
            (LineKind::Added | LineKind::Context, _, Some(new)) => Some(("RIGHT", new)),
            (LineKind::Removed, Some(old), _) => Some(("LEFT", old)),
            _ => None,
        }
    }
}

/// One hunk of a patch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    /// The first line of the hunk in the old file.
    pub old_start: u64,
    /// How many lines of the old file it covers.
    pub old_lines: u64,
    /// The first line of the hunk in the new file.
    pub new_start: u64,
    /// How many lines of the new file it covers.
    pub new_lines: u64,
    /// What follows the second `@@`: usually the function it is in.
    pub section: String,
    /// Its lines.
    pub lines: Vec<Line>,
}

impl Hunk {
    /// The `@@ -1,4 +1,5 @@` line, rebuilt.
    #[must_use]
    pub fn header(&self) -> String {
        let section =
            if self.section.is_empty() { String::new() } else { format!(" {}", self.section) };
        format!(
            "@@ -{},{} +{},{} @@{section}",
            self.old_start, self.old_lines, self.new_start, self.new_lines
        )
    }
}

/// One changed file of a pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    /// Its path now.
    pub path: String,
    /// Its path before a rename, or empty.
    pub previous_path: String,
    /// `added`, `removed`, `modified`, `renamed` and the like.
    pub status: String,
    /// Lines added.
    pub additions: u64,
    /// Lines removed.
    pub deletions: u64,
    /// Whether GitHub sent no patch: a binary file, or one too large.
    pub no_patch: bool,
    /// The hunks.
    pub hunks: Vec<Hunk>,
}

/// `12` or `12,3` after the `-` or `+` of a hunk header: the start and the
/// count, which is 1 when left out.
fn range(text: &str) -> Option<(u64, u64)> {
    match text.split_once(',') {
        Some((start, count)) => Some((start.parse().ok()?, count.parse().ok()?)),
        None => Some((text.parse().ok()?, 1)),
    }
}

/// A hunk header, `@@ -a,b +c,d @@ section`, as an empty hunk.
fn header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ ")?;
    let (ranges, section) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(' ')?;
    let (old_start, old_lines) = range(old.strip_prefix('-')?)?;
    let (new_start, new_lines) = range(new.strip_prefix('+')?)?;
    Some(Hunk {
        old_start,
        old_lines,
        new_start,
        new_lines,
        section: section.trim().to_owned(),
        lines: Vec::new(),
    })
}

/// Parses the patch of one file. Text before the first hunk header is
/// dropped, and a line that is not a diff line counts as context, so no
/// patch makes this fail.
#[must_use]
pub fn parse(patch: &str) -> Vec<Hunk> {
    let mut hunks: Vec<Hunk> = Vec::new();
    let (mut old, mut new) = (0_u64, 0_u64);
    for raw in patch.lines() {
        if let Some(hunk) = header(raw) {
            (old, new) = (hunk.old_start, hunk.new_start);
            hunks.push(hunk);
            continue;
        }
        let Some(hunk) = hunks.last_mut() else { continue };
        let mut chars = raw.chars();
        let (kind, text) = match chars.next() {
            Some('+') => (LineKind::Added, chars.as_str()),
            Some('-') => (LineKind::Removed, chars.as_str()),
            Some('\\') => (LineKind::Note, raw),
            Some(' ') => (LineKind::Context, chars.as_str()),
            _ => (LineKind::Context, raw),
        };
        let line = match kind {
            LineKind::Added => Line { kind, old: None, new: Some(new), text: text.to_owned() },
            LineKind::Removed => Line { kind, old: Some(old), new: None, text: text.to_owned() },
            LineKind::Context => {
                Line { kind, old: Some(old), new: Some(new), text: text.to_owned() }
            }
            LineKind::Note => Line { kind, old: None, new: None, text: text.to_owned() },
        };
        if line.old.is_some() {
            old = old.saturating_add(1);
        }
        if line.new.is_some() {
            new = new.saturating_add(1);
        }
        hunk.lines.push(line);
    }
    hunks
}

/// One file of a pull request, with its patch parsed.
#[must_use]
pub fn file(file: &PullFile) -> FileDiff {
    FileDiff {
        path: file.path.clone(),
        previous_path: file.previous_path.clone(),
        status: file.status.clone(),
        additions: file.additions,
        deletions: file.deletions,
        no_patch: file.patch.is_empty(),
        hunks: parse(&file.patch),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "@@ -10,4 +10,5 @@ fn main() {\n     let a = 1;\n-    let b = 2;\n+    let b = 3;\n+    let c = 4;\n     run(a, b);\n }\n\\ No newline at end of file";

    #[test]
    fn lines_carry_their_numbers_on_each_side() {
        let hunks = parse(PATCH);
        assert_eq!(hunks.len(), 1);
        let hunk = &hunks[0];
        assert_eq!(hunk.header(), "@@ -10,4 +10,5 @@ fn main() {");
        let seen: Vec<_> = hunk.lines.iter().map(|l| (l.kind, l.old, l.new)).collect();
        assert_eq!(
            seen,
            [
                (LineKind::Context, Some(10), Some(10)),
                (LineKind::Removed, Some(11), None),
                (LineKind::Added, None, Some(11)),
                (LineKind::Added, None, Some(12)),
                (LineKind::Context, Some(12), Some(13)),
                (LineKind::Context, Some(13), Some(14)),
                (LineKind::Note, None, None),
            ]
        );
        assert_eq!(hunk.lines[1].text, "    let b = 2;");
    }

    #[test]
    fn a_comment_goes_on_the_side_the_line_lives_on() {
        let hunks = parse(PATCH);
        let anchors: Vec<_> = hunks[0].lines.iter().map(Line::anchor).collect();
        assert_eq!(anchors[0], Some(("RIGHT", 10)));
        assert_eq!(anchors[1], Some(("LEFT", 11)));
        assert_eq!(anchors[2], Some(("RIGHT", 11)));
        assert_eq!(anchors[6], None);
    }

    #[test]
    fn two_hunks_and_a_count_left_out() {
        let hunks = parse("@@ -1 +1,2 @@\n-a\n+b\n+c\n@@ -40,2 +41,2 @@\n x\n-y\n+z");
        assert_eq!(hunks.len(), 2);
        assert_eq!((hunks[0].old_lines, hunks[0].new_lines), (1, 2));
        assert_eq!(hunks[1].lines[2].new, Some(42));
        assert_eq!(hunks[0].section, "");
    }

    #[test]
    fn nothing_that_is_not_a_patch_makes_it_fail() {
        assert_eq!(parse(""), Vec::<Hunk>::new());
        assert_eq!(parse("Binary files differ"), Vec::<Hunk>::new());
        let odd = parse("@@ -1,1 +1,1 @@\nno marker\n");
        assert_eq!(odd[0].lines[0].kind, LineKind::Context);
        assert_eq!(parse("@@ broken @@\n+x"), Vec::<Hunk>::new());
    }

    #[test]
    fn a_file_without_a_patch_says_so() {
        let binary = file(&PullFile { path: "a.png".into(), ..PullFile::default() });
        assert!(binary.no_patch && binary.hunks.is_empty());
        let text = file(&PullFile { path: "a".into(), patch: PATCH.into(), ..PullFile::default() });
        assert!(!text.no_patch);
        assert_eq!(text.hunks.len(), 1);
    }
}
