//! Finds the `uses:` references in a checkout's workflow and action files and
//! reports which are not pinned to an immutable commit SHA.
//!
//! [`scan`] is pure text work over the YAML events; [`audit`] classifies the
//! references with a [`Resolver`] the caller supplies. A file whose YAML does
//! not parse is one skipped finding, so it cannot hide the rest. A reference
//! whose owner or action is not a name GitHub gives is skipped with a note and
//! never handed to the resolver: a workflow file does not choose what is asked.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    fs, io,
    path::Path,
};

use jiff::Timestamp;
use saphyr_parser::{Event, Marker, Parser, ScanError};
use serde::Serialize;

use crate::{
    Error, action,
    files::{self, Refused},
    golang::{self, quote},
    semver,
};

/// Where a `uses:` reference points: only a remote action can carry a SHA.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UseKind {
    /// `owner/repo[/subpath][@ref]`: pinnable.
    #[default]
    Remote,
    /// `./path`: ships with this repository.
    Local,
    /// `docker://image`.
    Docker,
    /// A stand-in for a file whose YAML did not parse.
    Invalid,
}

impl UseKind {
    /// The lowercase name used in the JSON view.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Remote => "remote",
            Self::Local => "local",
            Self::Docker => "docker",
            Self::Invalid => "invalid",
        }
    }
}

/// One `uses:` reference and where it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Use {
    /// The repo-relative path, such as `.github/workflows/ci.yml`.
    pub file: String,
    /// The 1-based line of the `uses:` key.
    pub line: u64,
    /// The reference as written.
    pub raw: String,
    /// `owner/repo[/subpath]`; empty for local and docker references.
    pub slug: String,
    /// The part after `@` (Go's `Ref` field); empty when absent.
    pub reference: String,
    /// The trailing comment's text, without the `#`.
    pub comment: String,
    /// Where the reference points.
    pub kind: UseKind,
    /// Why this entry is unusable; only for [`UseKind::Invalid`].
    pub err: String,
}

/// Deepest nesting searched for `uses:` keys.
const MAX_WALK_DEPTH: usize = 100;

/// Every `uses:` reference in `files` (repo-relative path to content), ordered
/// by file then line.
///
/// Any mapping key spelled exactly `uses` counts, which covers job steps,
/// composite actions and reusable workflows without tracking GitHub's schema.
#[must_use]
pub fn scan(files: &BTreeMap<String, Vec<u8>>) -> Vec<Use> {
    files
        .iter()
        .flat_map(|(name, data)| {
            let mut uses = scan_file(name, data);
            uses.sort_by_key(|u| u.line);
            uses
        })
        .collect()
}

fn invalid(file: &str, why: &str) -> Use {
    Use {
        file: file.to_owned(),
        line: 1,
        kind: UseKind::Invalid,
        err: format!("parse {file}: {why}"),
        ..Use::default()
    }
}

/// An open collection while walking the events.
// Three states of a key: none yet, one that is not `uses`, and where `uses` is.
#[allow(clippy::option_option)]
enum Frame {
    Sequence,
    /// A mapping, and the key waiting for its value: its line when the key is
    /// `uses`.
    Mapping {
        key: Option<Option<Marker>>,
    },
}

/// How many badly indented lines one file may have before it is given up on.
const MAX_REINDENTS: usize = 100;

/// Deeper than any real document, so a reindented line is inside its parent.
const REINDENT: &str =
    "                                                                                ";

/// The references of one file. A document that does not parse adds an invalid
/// marker; the documents before it are kept.
///
/// The parser holds flow collections and quoted scalars to the YAML 1.2
/// indentation rule, which GitHub does not: a closing `]` level with its key is
/// common in workflows. Such a line is indented and the file read again, which
/// changes neither the values nor the line numbers.
fn scan_file(name: &str, data: &[u8]) -> Vec<Use> {
    let Ok(text) = std::str::from_utf8(data) else {
        return vec![invalid(name, "yaml: the file is not UTF-8")];
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.split('\n').collect();

    let mut uses = Vec::new();
    let mut error = read_uses(name, &lines, text, &mut uses).err();
    let mut padded: Vec<String> = Vec::new();
    for _ in 0..MAX_REINDENTS {
        let Some(e) = &error else { return uses };
        if padded.is_empty() {
            padded = lines.iter().map(|l| (*l).to_owned()).collect();
        }
        let Some(line) = line_to_reindent(&mut padded, e) else { break };
        line.insert_str(0, REINDENT);
        uses.clear();
        error = read_uses(name, &lines, &padded.join("\n"), &mut uses).err();
    }
    if let Some(e) = error {
        uses.push(invalid(name, &format!("yaml: line {}: {}", e.marker().line(), e.info())));
    }
    uses
}

/// The line that may lack nothing but indentation. Only one that closes a flow
/// collection or continues a quoted scalar qualifies: there, leading space
/// means nothing.
fn line_to_reindent<'a>(lines: &'a mut [String], e: &ScanError) -> Option<&'a mut String> {
    let at = e.marker().line();
    let indented = |l: &str| l.starts_with(REINDENT);
    match e.info() {
        "invalid indentation" => lines
            .get_mut(at.checked_sub(1)?)
            .filter(|l| !indented(l) && l.trim_start().starts_with([']', '}'])),
        // The error names the line the scalar opens on, so its next line that
        // has not been indented yet is still inside it.
        "invalid indentation in quoted scalar" => {
            lines.iter_mut().skip(at).find(|l| !indented(l) && !l.trim().is_empty())
        }
        _ => None,
    }
}

/// Adds the references of every document in `text` that parses to `out`.
/// `lines` is the file as written, for the comments.
fn read_uses(name: &str, lines: &[&str], text: &str, out: &mut Vec<Use>) -> Result<(), ScanError> {
    let mut document = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    for item in Parser::new_from_str(text) {
        let (event, span) = item?;
        let deep = stack.len() > MAX_WALK_DEPTH;
        match event {
            Event::Scalar(value, ..) => match stack.last_mut() {
                Some(Frame::Mapping { key: key @ None }) => {
                    *key = Some((value == "uses" && !deep).then_some(span.start));
                }
                Some(Frame::Mapping { key }) => {
                    // A missing value is reported as `~` with an empty span.
                    let missing = span.start.index() == span.end.index();
                    if let Some(at) = key.take().flatten().filter(|_| !missing) {
                        document.extend(new_use(name, lines, at, &value, span.end));
                    }
                }
                _ => {}
            },
            Event::Alias(_) => finish_node(&mut stack),
            Event::SequenceStart(..) => stack.push(Frame::Sequence),
            Event::MappingStart(..) => stack.push(Frame::Mapping { key: None }),
            Event::SequenceEnd | Event::MappingEnd => {
                stack.pop();
                finish_node(&mut stack);
            }
            Event::DocumentEnd => {
                stack.clear();
                out.append(&mut document);
            }
            Event::Nothing | Event::StreamStart | Event::StreamEnd | Event::DocumentStart(_) => {}
        }
    }
    Ok(())
}

/// Records that a node other than a scalar was a key or a value.
const fn finish_node(stack: &mut [Frame]) {
    if let Some(Frame::Mapping { key }) = stack.last_mut() {
        *key = if key.is_some() { None } else { Some(None) };
    }
}

/// A reference from a `uses:` key and its scalar value; `None` when empty.
fn new_use(file: &str, lines: &[&str], key: Marker, value: &str, end: Marker) -> Option<Use> {
    let raw = value.trim();
    if raw.is_empty() {
        return None;
    }
    let kind = classify(raw);
    let (slug, reference) = match kind {
        UseKind::Remote => raw.split_once('@').unwrap_or((raw, "")),
        _ => ("", ""),
    };
    Some(Use {
        file: file.to_owned(),
        line: u64::try_from(key.line()).unwrap_or(1).max(1),
        raw: raw.to_owned(),
        slug: slug.to_owned(),
        reference: reference.to_owned(),
        comment: line_comment(lines, key, end, raw),
        kind,
        err: String::new(),
    })
}

/// The comment after a value on the line it ends on, or after the key when the
/// value is on a later line. The parser drops comments, so it is read from the
/// source.
fn line_comment(lines: &[&str], key: Marker, end: Marker, raw: &str) -> String {
    let after = |at: Marker, text: &str| {
        let line = lines.get(at.line().checked_sub(1)?)?;
        let rest = line.get(line.rfind(text)?.checked_add(text.len())?..)?;
        let rest = rest.strip_prefix(['"', '\'', ':']).unwrap_or(rest);
        // `a/b@v1#x` is one value: a comment needs a space before it.
        let comment = rest.trim_start().strip_prefix('#')?.trim();
        rest.starts_with([' ', '\t']).then(|| comment.to_owned())
    };
    after(end, raw)
        .or_else(|| (key.line() < end.line()).then(|| after(key, "uses"))?)
        .unwrap_or_default()
}

/// A leading `.` is a path in this repository and `docker://` an image;
/// everything else is a remote action.
fn classify(raw: &str) -> UseKind {
    if raw.starts_with('.') {
        UseKind::Local
    } else if raw.starts_with("docker://") {
        UseKind::Docker
    } else {
        UseKind::Remote
    }
}

/// Whether `r` is an immutable commit SHA: 40 or 64 lowercase hex digits. An
/// abbreviated SHA is not one, because Actions does not resolve it immutably.
#[must_use]
pub fn is_sha(r: &str) -> bool {
    matches!(r.len(), 40 | 64) && r.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The largest file [`workflow_files`] reads.
const MAX_WORKFLOW_FILE_SIZE: u64 = 1 << 20;

/// The most [`workflow_files`] holds, every file together. The checkout may be
/// an archive someone else packed, and a file of the largest size costs no
/// disk when it is sparse: without this a thousand of them are a gigabyte of
/// memory. Real repositories keep well under a tenth of it.
const MAX_WORKFLOW_BYTES: u64 = 32 << 20;

/// The spellings GitHub accepts for an action manifest.
const ACTION_MANIFESTS: [&str; 2] = ["action.yml", "action.yaml"];

/// The files [`scan`] reads under `root`: the workflows, the root action
/// manifest, and the manifests one level under `.github/actions`. A missing
/// directory is not an error and an oversized file is skipped.
///
/// # Errors
/// When a directory or file exists but cannot be read, and when the files
/// together are more than is held at once: a part of them would read as a
/// checkout with fewer references than it has.
pub fn workflow_files(root: impl AsRef<Path>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let root = root.as_ref();
    let mut out = BTreeMap::new();
    let mut left = MAX_WORKFLOW_BYTES;
    for name in dir_entries(root, ".github/workflows", false)? {
        if is_yaml(&name) {
            add_file(&mut out, &mut left, root, format!(".github/workflows/{name}"))?;
        }
    }
    for name in ACTION_MANIFESTS {
        add_file(&mut out, &mut left, root, name.to_owned())?;
    }
    for dir in dir_entries(root, ".github/actions", true)? {
        for name in ACTION_MANIFESTS {
            add_file(&mut out, &mut left, root, format!(".github/actions/{dir}/{name}"))?;
        }
    }
    Ok(out)
}

/// The names of the directories, or of everything else, in `root/rel`.
fn dir_entries(root: &Path, rel: &str, dirs: bool) -> Result<Vec<String>, Error> {
    let read = |e: io::Error| Error::new(format!("read {rel}: {e}"));
    let entries = match fs::read_dir(root.join(rel)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(read(e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(read)?;
        if entry.file_type().map_err(read)?.is_dir() == dirs {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// Reads `root/rel` into `out` and takes its size off `left`, the bytes that
/// may still be held.
fn add_file(
    out: &mut BTreeMap<String, Vec<u8>>,
    left: &mut u64,
    root: &Path,
    rel: String,
) -> Result<(), Error> {
    // A link can lead to a pipe or a device, which never ends, and the file
    // can be swapped for one after any check of its path: the read itself
    // refuses what is not a regular file of a sane size.
    match files::read_regular(&root.join(&rel), MAX_WORKFLOW_FILE_SIZE) {
        Ok(Some(data)) => {
            let size = u64::try_from(data.len()).unwrap_or(u64::MAX);
            *left = left.checked_sub(size).ok_or_else(|| {
                Error::new(format!(
                    "the workflow and action files are more than {} MiB together ({rel} is past \
                     it); they are not read in part, so nothing is said about them",
                    MAX_WORKFLOW_BYTES >> 20
                ))
            })?;
            out.insert(rel, data);
            Ok(())
        }
        Ok(None) | Err(Refused::NotRegular | Refused::TooLarge(_)) => Ok(()),
        Err(Refused::Io(e)) => Err(Error::new(format!("read {rel}: {e}"))),
    }
}

fn is_yaml(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("yml") || ext.eq_ignore_ascii_case("yaml"))
}

/// How one reference compares with its action's latest release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Pinned to a SHA and current.
    Pinned,
    /// Pinned to a SHA, but a newer release exists.
    Stale,
    /// A tag, a branch, or no version at all.
    Unpinned,
    /// Local or docker, or the release could not be looked up.
    Skipped,
}

impl Status {
    /// The lowercase name used in the JSON view.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::Stale => "stale",
            Self::Unpinned => "unpinned",
            Self::Skipped => "skipped",
        }
    }
}

/// One audited reference. The [`Use`] it is about is reachable directly, so
/// `finding.file` works as it does in Go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The reference as found.
    pub usage: Use,
    /// What the audit concluded.
    pub status: Status,
    /// The latest release tag, when known.
    pub latest: String,
    /// The commit of `latest`, when known.
    pub sha: String,
    /// The corrected `owner/action@<sha> # <tag>` line, when a fix is known.
    pub pin_line: String,
    /// Why it was skipped, or what changed.
    pub note: String,
}

impl std::ops::Deref for Finding {
    type Target = Use;

    fn deref(&self) -> &Use {
        &self.usage
    }
}

/// A whole-repository pin audit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// The checkout the findings came from; [`repository`] fills it in.
    pub root: String,
    /// Every reference, by file then line.
    pub findings: Vec<Finding>,
    /// How many are unpinned.
    pub unpinned: usize,
    /// How many are behind their latest release.
    pub stale: usize,
    /// How many could not be judged.
    pub skipped: usize,
    /// When the audit ran.
    pub checked_at: Timestamp,
    /// What could not be done on the way and did not cost a finding. Not part
    /// of the JSON document: whoever owns the screen shows them.
    pub warnings: Vec<String>,
}

impl Report {
    /// How many findings have `status`.
    #[must_use]
    pub fn count(&self, status: Status) -> usize {
        self.findings.iter().filter(|f| f.status == status).count()
    }

    /// Whether a reference is unpinned or stale. A skipped one is not an
    /// issue: shuck could not judge it.
    #[must_use]
    pub const fn has_issues(&self) -> bool {
        self.unpinned > 0 || self.stale > 0
    }
}

/// Resolves an action reference to its latest matching release.
pub trait Resolver {
    /// The latest release matching `reference.constraint`.
    ///
    /// # Errors
    /// When the release cannot be looked up; the message goes in the note.
    fn resolve(&self, reference: &action::Ref) -> Result<action::Resolved, Error>;
}

/// Classifies every reference, sorted by file then line.
///
/// A failed lookup degrades one finding and never aborts the audit. Without a
/// resolver, pinned references with a version comment are skipped and unpinned
/// ones are still reported, so this also works offline.
#[must_use]
pub fn audit(uses: &[Use], resolver: Option<&dyn Resolver>) -> Report {
    let mut cache = ResolveCache { resolver, seen: HashMap::new() };
    let mut findings: Vec<Finding> = uses.iter().map(|u| audit_use(u, &mut cache)).collect();
    findings.sort_by(|a, b| (&a.usage.file, a.usage.line).cmp(&(&b.usage.file, b.usage.line)));
    let mut report = Report { findings, checked_at: Timestamp::now(), ..Report::default() };
    report.unpinned = report.count(Status::Unpinned);
    report.stale = report.count(Status::Stale);
    report.skipped = report.count(Status::Skipped);
    report
}

/// Collects, scans and audits the workflow files under `root`.
///
/// # Errors
/// When the workflow files cannot be read.
pub fn repository(
    root: impl AsRef<Path>,
    resolver: Option<&dyn Resolver>,
) -> Result<Report, Error> {
    let root = root.as_ref();
    let files = workflow_files(root)
        .map_err(|e| Error::new(format!("collect workflow files in {}: {e}", root.display())))?;
    let mut report = audit(&scan(&files), resolver);
    report.root = root.display().to_string();
    Ok(report)
}

fn audit_use(u: &Use, cache: &mut ResolveCache<'_>) -> Finding {
    let mut f = Finding {
        usage: u.clone(),
        status: Status::Skipped,
        latest: String::new(),
        sha: String::new(),
        pin_line: String::new(),
        note: String::new(),
    };
    f.note = match u.kind {
        UseKind::Invalid if u.err.is_empty() => "the file could not be parsed as YAML".to_owned(),
        UseKind::Invalid => u.err.clone(),
        UseKind::Local => {
            "local action reference — it ships with this repository, nothing to pin".to_owned()
        }
        UseKind::Docker => {
            "docker image reference — shuck audits Action refs, not container images".to_owned()
        }
        UseKind::Remote => match action::parse_ref(&u.slug) {
            Ok(base) if is_sha(&u.reference) => {
                audit_pinned(&mut f, &base, cache);
                return f;
            }
            Ok(base) => {
                audit_unpinned(&mut f, &base, cache);
                return f;
            }
            Err(e) => format!("cannot read the action reference: {e}"),
        },
    };
    f
}

/// A tag, a branch, or nothing. The suggested pin stays on the major the
/// author chose; a ref that is not a version gets the latest release.
fn audit_unpinned(f: &mut Finding, base: &action::Ref, cache: &mut ResolveCache<'_>) {
    let reference = f.usage.reference.clone();
    let constraint =
        if semver::parse_constraint(&reference).is_some() { reference.as_str() } else { "" };

    // Unpinned is a property of the reference: a failed lookup costs the
    // suggested fix, never the finding.
    f.status = Status::Unpinned;
    let shown = quote(&reference);
    let resolved = match cache.resolve(base, constraint) {
        Ok(resolved) => resolved,
        Err(e) => {
            f.note =
                format!("{shown} is not a commit SHA; the pin to use could not be resolved: {e}");
            return;
        }
    };
    f.pin_line = resolved.pin_line();
    f.latest = resolved.tag;
    f.sha = resolved.sha;
    f.note = if reference.is_empty() {
        "no version at all — the step runs whatever is on the action's default branch".to_owned()
    } else if constraint.is_empty() {
        format!("{shown} is a branch or non-semver tag — it can be moved to any commit")
    } else {
        format!("{shown} is a mutable tag — each release re-points it")
    };
}

/// A SHA. Staleness can only be judged against the version comment after it,
/// within that comment's major; a newer major goes in the note.
fn audit_pinned(f: &mut Finding, base: &action::Ref, cache: &mut ResolveCache<'_>) {
    let Some(pinned) = comment_version(&f.usage.comment) else {
        f.status = Status::Pinned;
        "no version comment — add `# <tag>` after the SHA so staleness can be checked"
            .clone_into(&mut f.note);
        return;
    };
    let resolved = match cache.resolve(base, &format!("v{}", pinned.major)) {
        Ok(resolved) => resolved,
        Err(e) => {
            f.status = Status::Skipped;
            f.note = e.to_string();
            return;
        }
    };
    f.latest.clone_from(&resolved.tag);
    f.sha.clone_from(&resolved.sha);

    let order = semver::parse(&resolved.tag).map(|v| semver::compare(&v, &pinned));
    if order.is_some_and(Ordering::is_gt) {
        f.status = Status::Stale;
        f.pin_line = resolved.pin_line();
        f.note = format!("{} → {}", pinned.raw, resolved.tag);
    } else if order.is_some_and(Ordering::is_lt) {
        // A prerelease of what is not out yet.
        f.status = Status::Pinned;
        f.note = format!("ahead of the latest release {}", resolved.tag);
    } else if !resolved.sha.is_empty() && !resolved.sha.eq_ignore_ascii_case(&f.usage.reference) {
        // The release was moved after it shipped.
        f.status = Status::Stale;
        f.pin_line = resolved.pin_line();
        f.note = format!("{} was re-tagged — it now points at {}", resolved.tag, resolved.sha);
    } else {
        f.status = Status::Pinned;
    }

    if let Some(tag) = cache.newer_major(base, &pinned) {
        if !f.note.is_empty() {
            f.note.push_str("; ");
        }
        let _ = write!(f.note, "a newer major {tag} is available");
    }
}

/// The version in a pin's comment: its first word only.
fn comment_version(comment: &str) -> Option<semver::Version> {
    comment.trim().split(' ').next().filter(|w| !w.is_empty()).and_then(semver::parse)
}

/// Remembers every answer, errors included, so one action used in every
/// workflow is looked up once.
struct ResolveCache<'a> {
    resolver: Option<&'a dyn Resolver>,
    seen: HashMap<String, Result<action::Resolved, Error>>,
}

impl ResolveCache<'_> {
    fn resolve(&mut self, base: &action::Ref, constraint: &str) -> Result<action::Resolved, Error> {
        let reference = action::Ref { constraint: constraint.to_owned(), ..base.clone() };
        let key = format!("{}@{constraint}", reference.slug());
        let resolver = self.resolver;
        self.seen
            .entry(key)
            .or_insert_with_key(|key| {
                resolver.map_or_else(
                    || {
                        Err(Error::new(format!(
                            "no resolver configured — {} was not checked against its releases",
                            reference.slug()
                        )))
                    },
                    |resolver| {
                        resolver.resolve(&reference).map_err(|e| {
                            Error::new(format!("cannot resolve the latest release of {key}: {e}"))
                        })
                    },
                )
            })
            .clone()
    }

    /// The latest release overall when its major is above the pinned one.
    fn newer_major(&mut self, base: &action::Ref, pinned: &semver::Version) -> Option<String> {
        let tag = self.resolve(base, "").ok()?.tag;
        semver::parse(&tag).filter(|v| v.major > pinned.major).map(|_| tag)
    }
}

/// Bumped only on a breaking change; new fields keep it.
pub const SCHEMA_VERSION: u32 = 1;

/// Writes the audit as text. Only references that need a decision are listed,
/// each with its file and line and the exact replacement.
///
/// # Errors
/// When the writer fails.
pub fn render(w: &mut dyn io::Write, rep: &Report) -> io::Result<()> {
    let root = if rep.root.is_empty() { "." } else { &rep.root };
    writeln!(w, "{root} — action pins")?;

    let total = rep.findings.len();
    if total == 0 {
        return writeln!(w, "\nNo `uses:` references found.");
    }
    write!(
        w,
        "\nSummary: {total} {} — {} pinned, {} stale, {} unpinned",
        references(total),
        rep.count(Status::Pinned),
        rep.stale,
        rep.unpinned
    )?;
    if rep.skipped > 0 {
        write!(w, ", {} skipped", rep.skipped)?;
    }
    writeln!(w)?;

    for f in rep.findings.iter().filter(|f| f.status != Status::Pinned) {
        write_finding(w, f)?;
    }

    if rep.has_issues() {
        let issues = rep.unpinned.saturating_add(rep.stale);
        writeln!(
            w,
            "\n✗ {issues} {} {} attention — {} unpinned, {} behind the latest release.",
            references(issues),
            if issues == 1 { "needs" } else { "need" },
            rep.unpinned,
            rep.stale
        )
    } else if rep.skipped > 0 {
        writeln!(
            w,
            "\n✓ Every checked reference is pinned to a commit SHA and current ({} skipped).",
            rep.skipped
        )
    } else {
        writeln!(w, "\n✓ Every `uses:` reference is pinned to a commit SHA and current.")
    }
}

const fn references(n: usize) -> &'static str {
    if n == 1 { "reference" } else { "references" }
}

fn write_finding(w: &mut dyn io::Write, f: &Finding) -> io::Result<()> {
    let mark = match f.status {
        Status::Unpinned => "✗",
        Status::Stale => "⚠",
        Status::Skipped => "–",
        Status::Pinned => "✓",
    };
    let u = &f.usage;
    let label = if u.raw.is_empty() {
        "(unreadable)".to_owned()
    } else if u.comment.is_empty() {
        u.raw.clone()
    } else {
        format!("{} # {}", u.raw, u.comment)
    };
    writeln!(w, "\n{mark} {}:{}  {label}", u.file, u.line)?;
    if !f.note.is_empty() {
        writeln!(w, "    {}", f.note)?;
    }
    if !f.pin_line.is_empty() {
        writeln!(w, "    uses: {}", f.pin_line)?;
    }
    Ok(())
}

/// The shape `shuck pins --json` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Document {
    pub schema_version: u32,
    pub root: String,
    pub summary: SummaryDoc,
    pub checked_at: Timestamp,
    pub findings: Vec<FindingDoc>,
}

/// The tally of an audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct SummaryDoc {
    pub total: usize,
    pub pinned: usize,
    pub stale: usize,
    pub unpinned: usize,
    pub skipped: usize,
}

/// One reference in the JSON view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct FindingDoc {
    pub file: String,
    pub line: u64,
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub slug: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub comment: String,
    pub kind: String,
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub latest: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sha: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pin: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// Projects a report onto the stable JSON view.
#[must_use]
pub fn new_document(rep: &Report) -> Document {
    Document {
        schema_version: SCHEMA_VERSION,
        root: rep.root.clone(),
        summary: SummaryDoc {
            total: rep.findings.len(),
            pinned: rep.count(Status::Pinned),
            stale: rep.stale,
            unpinned: rep.unpinned,
            skipped: rep.skipped,
        },
        checked_at: rep.checked_at,
        findings: rep
            .findings
            .iter()
            .map(|f| FindingDoc {
                file: f.usage.file.clone(),
                line: f.usage.line,
                reference: f.usage.raw.clone(),
                slug: f.usage.slug.clone(),
                version: f.usage.reference.clone(),
                comment: f.usage.comment.clone(),
                kind: f.usage.kind.as_str().to_owned(),
                status: f.status.as_str().to_owned(),
                latest: f.latest.clone(),
                sha: f.sha.clone(),
                pin: f.pin_line.clone(),
                note: f.note.clone(),
            })
            .collect(),
    }
}

/// Writes the report as an indented JSON document.
///
/// # Errors
/// When the writer fails.
pub fn encode_json(w: &mut dyn io::Write, rep: &Report) -> io::Result<()> {
    golang::encode_json(w, &new_document(rep))
}
