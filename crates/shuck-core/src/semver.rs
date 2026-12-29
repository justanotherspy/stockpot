//! The slice of semantic versioning shuck needs to pick the latest tag from a
//! list: lenient parsing, a version constraint, and ordering.

use std::cmp::Ordering;

/// A tag broken into its numbers and prerelease suffix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Version {
    /// The major version.
    pub major: u64,
    /// The minor version.
    pub minor: u64,
    /// The patch version.
    pub patch: u64,
    /// The suffix after `-`; empty when stable.
    pub pre: String,
    /// The tag as written, the final tie-break.
    pub raw: String,
}

impl Version {
    /// Whether there is no prerelease suffix.
    #[must_use]
    pub const fn stable(&self) -> bool {
        self.pre.is_empty()
    }
}

/// Parses `v4.2.2` or `1.2.3-rc.1`. Build metadata is dropped; `None` when the
/// tag is not `MAJOR[.MINOR[.PATCH]]`.
#[must_use]
pub fn parse(name: &str) -> Option<Version> {
    let raw = name.trim();
    let s = strip_v(raw);
    let s = s.split_once('+').map_or(s, |(s, _)| s);
    let (s, pre) = s.split_once('-').unwrap_or((s, ""));
    let (_, [major, minor, patch]) = numbers(s)?;
    Some(Version { major, minor, patch, pre: pre.to_owned(), raw: raw.to_owned() })
}

fn strip_v(s: &str) -> &str {
    let s = s.strip_prefix('v').unwrap_or(s);
    s.strip_prefix('V').unwrap_or(s)
}

/// One to three dot-separated numbers, and how many there were.
fn numbers(s: &str) -> Option<(usize, [u64; 3])> {
    let mut out = [0; 3];
    let mut count = 0_usize;
    for field in s.split('.') {
        if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Go parses into an int64, so a larger number is not a version.
        *out.get_mut(count)? = field.parse::<i64>().ok().and_then(|n| u64::try_from(n).ok())?;
        count = count.saturating_add(1);
    }
    Some((count, out))
}

/// Orders two versions: by number, then stable over prerelease, then the
/// prerelease by semver precedence, then the tag text.
#[must_use]
pub fn compare(a: &Version, b: &Version) -> Ordering {
    (a.major, a.minor, a.patch)
        .cmp(&(b.major, b.minor, b.patch))
        .then_with(|| a.stable().cmp(&b.stable()))
        .then_with(|| compare_pre(&a.pre, &b.pre))
        .then_with(|| a.raw.cmp(&b.raw))
}

/// Semver section 11: field by field, and more fields win a tie.
fn compare_pre(a: &str, b: &str) -> Ordering {
    a.split('.')
        .zip(b.split('.'))
        .map(|(a, b)| compare_pre_field(a, b))
        .find(|o| o.is_ne())
        .unwrap_or_else(|| a.split('.').count().cmp(&b.split('.').count()))
}

/// A numeric identifier ranks below an alphanumeric one.
fn compare_pre_field(a: &str, b: &str) -> Ordering {
    match (is_numeric(a), is_numeric(b)) {
        (true, true) => {
            let (a, b) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
            a.len().cmp(&b.len()).then_with(|| a.cmp(b))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

fn is_numeric(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// A version filter: `v3`, `3.1`, `3.1.0`, or everything.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Constraint {
    /// How many components were pinned: 0 is none, 3 is exact.
    pub specificity: usize,
    major: u64,
    minor: u64,
    patch: u64,
}

/// Parses a constraint. Empty matches everything; a prerelease or build suffix
/// on the constraint is ignored.
#[must_use]
pub fn parse_constraint(s: &str) -> Option<Constraint> {
    let s = s.trim();
    if s.is_empty() {
        return Some(Constraint::default());
    }
    let s = strip_v(s);
    let s = s.split_once(['+', '-']).map_or(s, |(s, _)| s);
    let (specificity, [major, minor, patch]) = numbers(s)?;
    Some(Constraint { specificity, major, minor, patch })
}

impl Constraint {
    /// Whether `v` satisfies the constraint.
    #[must_use]
    pub const fn matches(&self, v: &Version) -> bool {
        !(self.specificity >= 1 && v.major != self.major
            || self.specificity >= 2 && v.minor != self.minor
            || self.specificity >= 3 && v.patch != self.patch)
    }
}
