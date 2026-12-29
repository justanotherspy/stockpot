//! Resolves an action reference to the latest matching tag and its commit.
//!
//! A reference is `owner/action`, optionally with `@v3` or `@v3.1`, and the
//! answer is what a `uses:` line needs to be pinned to a SHA. The caller
//! fetches the tags; selection is pure.

use std::io;

use serde::Serialize;

use crate::{
    Error,
    golang::{self, quote},
    model::ActionTag,
    names, semver,
};

/// A parsed action reference.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ref {
    /// The repository owner.
    pub owner: String,
    /// The repository.
    pub repo: String,
    /// A path within the repository, such as `init` in
    /// `github/codeql-action/init`.
    pub subpath: String,
    /// `v3`, `3.1`, ...; empty means the latest stable release.
    pub constraint: String,
}

impl Ref {
    /// The `owner/repo` form tags are listed by.
    #[must_use]
    pub fn repo_slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// The `owner/repo[/subpath]` form a `uses:` line carries.
    #[must_use]
    pub fn slug(&self) -> String {
        if self.subpath.is_empty() {
            self.repo_slug()
        } else {
            format!("{}/{}/{}", self.owner, self.repo, self.subpath)
        }
    }
}

/// Parses `owner/action[/subpath][@version]`.
///
/// The owner and the action become the path of the request that lists the
/// action's tags, and the string comes from a workflow file or a tool call, so
/// both must be names GitHub could have given ([`names::is_name`]): `../..`
/// is no action.
///
/// # Errors
/// When there is no owner and repository, either is not a name, or nothing
/// follows the `@`.
pub fn parse_ref(s: &str) -> Result<Ref, Error> {
    let trimmed = s.trim();
    let (slug, constraint) =
        trimmed.split_once('@').map_or((trimmed, None), |(slug, c)| (slug, Some(c.trim())));
    let mut parts = slug.trim_matches('/').split('/');
    let (Some(owner), Some(repo)) =
        (parts.next().filter(|p| !p.is_empty()), parts.next().filter(|p| !p.is_empty()))
    else {
        return Err(Error::new(format!(
            "invalid action {} (expected owner/action[@version])",
            quote(s)
        )));
    };
    if !names::is_repo(owner, repo) {
        return Err(Error::new(format!(
            "invalid action {} (an owner and an action are letters, digits, '.', '_' and '-')",
            quote(s)
        )));
    }
    if constraint == Some("") {
        return Err(Error::new(format!("invalid action {} (empty version after @)", quote(s))));
    }
    Ok(Ref {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        subpath: parts.collect::<Vec<_>>().join("/"),
        constraint: constraint.unwrap_or_default().to_owned(),
    })
}

/// A reference pinned to a tag and the commit it points to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolved {
    /// What was asked for (Go's `Ref` field).
    pub reference: Ref,
    /// The chosen tag.
    pub tag: String,
    /// The commit the tag points to.
    pub sha: String,
}

impl Resolved {
    /// `actions/checkout@<sha>`.
    #[must_use]
    pub fn uses_ref(&self) -> String {
        format!("{}@{}", self.reference.slug(), self.sha)
    }

    /// `actions/checkout@<sha> # v4.2.2`, ready to paste after `uses:`.
    #[must_use]
    pub fn pin_line(&self) -> String {
        format!("{} # {}", self.uses_ref(), self.tag)
    }
}

/// Picks the best tag for a constraint: the latest stable release, or a
/// prerelease only when nothing stable matches.
///
/// # Errors
/// When the constraint is not a version, or no tag matches it.
pub fn select(tags: &[ActionTag], constraint: &str) -> Result<ActionTag, Error> {
    let wanted = semver::parse_constraint(constraint)
        .ok_or_else(|| Error::new(format!("invalid version {}", quote(constraint))))?;
    let mut best: Option<(&ActionTag, semver::Version)> = None;
    for tag in tags {
        let Some(v) = semver::parse(&tag.name).filter(|v| wanted.matches(v)) else { continue };
        let better = best.as_ref().is_none_or(|(_, b)| {
            v.stable().cmp(&b.stable()).then_with(|| semver::compare(&v, b)).is_gt()
        });
        if better {
            best = Some((tag, v));
        }
    }
    match best {
        Some((tag, _)) => Ok(tag.clone()),
        None if constraint.is_empty() => Err(Error::new("no semver-tagged releases found")),
        None => Err(Error::new(format!("no release matches {}", quote(constraint)))),
    }
}

/// Bumped only on a breaking change; new fields keep it.
pub const SCHEMA_VERSION: u32 = 1;

/// The shape `shuck action --json` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[allow(missing_docs)]
pub struct Document {
    pub schema_version: u32,
    pub action: String,
    pub owner: String,
    pub repo: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub subpath: String,
    pub requested: String,
    pub tag: String,
    pub sha: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub pin: String,
}

/// Writes the resolved pin as text.
///
/// # Errors
/// When the writer fails.
pub fn render(w: &mut dyn io::Write, r: &Resolved) -> io::Result<()> {
    writeln!(w, "{}", r.reference.slug())?;
    writeln!(w, "  tag: {}", r.tag)?;
    writeln!(w, "  sha: {}", r.sha)?;
    writeln!(w, "  pin: {}", r.pin_line())
}

/// Projects a resolved pin onto the stable JSON view.
#[must_use]
pub fn new_document(r: &Resolved) -> Document {
    Document {
        schema_version: SCHEMA_VERSION,
        action: r.reference.slug(),
        owner: r.reference.owner.clone(),
        repo: r.reference.repo.clone(),
        subpath: r.reference.subpath.clone(),
        requested: r.reference.constraint.clone(),
        tag: r.tag.clone(),
        sha: r.sha.clone(),
        reference: r.uses_ref(),
        pin: r.pin_line(),
    }
}

/// Writes the resolved pin as an indented JSON document.
///
/// # Errors
/// When the writer fails.
pub fn encode_json(w: &mut dyn io::Write, r: &Resolved) -> io::Result<()> {
    golang::encode_json(w, &new_document(r))
}
