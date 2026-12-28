//! The set of things the monitor follows.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
};

use color_eyre::{Result, eyre::bail};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use shuck_core::{names, plain::one_line};

use crate::{
    git::{Trust, resolve_tree, work_tree_root_as},
    store::{read_json, since, write_json},
};

/// The two ways of saying what you care about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WatchKind {
    /// Follows a working tree: its repository and branch are read again on
    /// every tick, so switching branches retargets it without anyone saying so.
    #[default]
    Tree,
    /// Pins one pull request by number.
    Pr,
}

/// One thing the monitor follows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    /// Derived from what the watch names, so adding it twice updates it.
    pub id: String,
    /// Which sort of watch this is.
    pub kind: WatchKind,
    /// The working tree, for a tree watch.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The repository's owner. For a tree watch, the last resolution.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    /// The repository's name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// The pull request, or 0 until one is found for the branch.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub number: u64,
    /// The tree's current branch, for a tree watch.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    /// Why the watch is not resolving to a PR.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The working trees and sessions this watch belongs to. It is a set
    /// because an id names what is watched, not who asked. Empty means
    /// "belongs to everyone", which fails toward delivery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
    /// When it was registered.
    #[serde(default)]
    pub added: Option<Timestamp>,
    /// When the branch was last looked up against the open pull requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<Timestamp>,
    /// Refreshed whenever anyone asks how things stand.
    #[serde(default)]
    pub last_seen: Option<Timestamp>,
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde passes a reference")]
const fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// A tree watch's id.
#[must_use]
pub fn tree_watch_id(path: &str) -> String {
    format!("tree:{path}")
}

/// A PR watch's id.
#[must_use]
pub fn pr_watch_id(owner: &str, repo: &str, number: u64) -> String {
    format!("pr:{owner}/{repo}#{number}")
}

/// Bounds how many sessions one watch remembers. The least recently registered
/// is what a ninth displaces.
const MAX_WATCH_SCOPES: usize = 8;

/// Marks a scope that names a Claude Code session rather than a directory.
const SESSION_SCOPE_PREFIX: &str = "session:";

/// The scope standing for a Claude Code session id. It lets a watch belong to a
/// session instead of the directory that session happened to open in.
#[must_use]
pub fn session_scope(id: &str) -> String {
    if id.is_empty() { String::new() } else { format!("{SESSION_SCOPE_PREFIX}{id}") }
}

fn is_session_scope(scope: &str) -> bool {
    scope.starts_with(SESSION_SCOPE_PREFIX)
}

/// Canonicalizes a scope for comparison: a session scope is canonical already,
/// anything else is a path.
#[must_use]
pub fn resolve_scope(scope: &str) -> String {
    if is_session_scope(scope) { scope.to_owned() } else { resolve_tree(scope) }
}

impl Watch {
    /// `owner/repo#42`, `owner/repo` with no PR, or "" with no repository. It is
    /// the key the poller groups by, so two watches on one PR cost one poll.
    #[must_use]
    pub fn target(&self) -> String {
        if self.owner.is_empty() || self.repo.is_empty() {
            String::new()
        } else if self.number == 0 {
            format!("{}/{}", self.owner, self.repo)
        } else {
            format!("{}/{}#{}", self.owner, self.repo, self.number)
        }
    }

    /// Records that a Claude Code session owns this watch. No-op for "".
    pub fn add_session_scope(&mut self, id: &str) {
        self.add_scope(&session_scope(id));
    }

    /// Records a registrant, moving one already there to the back of the queue.
    pub(crate) fn add_scope(&mut self, scope: &str) {
        if scope.is_empty() {
            return;
        }
        self.scopes.retain(|s| s != scope);
        self.scopes.push(scope.to_owned());
        let drop = self.scopes.len().saturating_sub(MAX_WATCH_SCOPES);
        self.scopes.drain(..drop);
    }

    /// Whether this watch belongs to any of several already-resolved scopes.
    ///
    /// Matching is exact after symlinks are resolved, never containment: a git
    /// worktree can live inside the main checkout, and containment would make
    /// the two each other's scope.
    #[must_use]
    pub fn in_any_scope(&self, resolved: &[String]) -> bool {
        if self.scopes.is_empty() {
            return true;
        }
        self.scopes.iter().any(|own| {
            let own = resolve_scope(own);
            !own.is_empty() && resolved.contains(&own)
        })
    }

    /// The `shuck monitor status` line: what it follows, what that resolves to,
    /// and why not when it does not.
    #[must_use]
    pub fn describe(&self) -> String {
        let mut out = match self.kind {
            WatchKind::Tree => self.path.clone(),
            WatchKind::Pr => self.target(),
        };
        if self.kind == WatchKind::Tree {
            let _ = if self.owner.is_empty() {
                write!(out, " — not resolved yet")
            } else if self.number > 0 {
                write!(out, " → {} ({})", self.target(), self.branch)
            } else {
                write!(out, " → {}/{} on {}", self.owner, self.repo, self.branch)
            };
        }
        if !self.note.is_empty() {
            let _ = write!(out, " [{}]", self.note);
        }
        // A folder, a branch and an error's text are named by whoever made
        // them, and this goes to a terminal.
        one_line(&out)
    }
}

/// Interprets the argument to `shuck monitor watch`: a URL, `owner/repo 42`,
/// `owner/repo#42`, a bare number, or a directory. With no argument the caller's
/// working directory is the tree.
///
/// PR spellings are tried first, so a directory named "42" cannot shadow PR 42.
///
/// # Errors
/// When the argument names neither a pull request nor a directory, or the
/// tree to follow is a checkout that belongs to another user: that one is
/// never registered.
pub fn parse_watch_spec(args: &[String], cwd: &Path) -> Result<Watch> {
    parse_watch_spec_as(args, cwd, Trust::process())
}

/// [`parse_watch_spec`], with whose checkouts to trust said by the caller.
///
/// # Errors
/// As [`parse_watch_spec`].
pub fn parse_watch_spec_as(args: &[String], cwd: &Path, trust: &Trust) -> Result<Watch> {
    let now = Timestamp::now();
    let here = std::path::absolute(cwd)?.to_string_lossy().into_owned();
    if args.is_empty() {
        return tree_watch(&here, now, &here, trust);
    }
    let (owner, repo, number) = match parse_pr_spec(args, cwd) {
        Ok(found) => found,
        Err(err) => return tree_watch_arg(args, now, &here, trust).unwrap_or(Err(err)),
    };
    let mut watch = Watch {
        id: pr_watch_id(&owner, &repo, number),
        kind: WatchKind::Pr,
        owner,
        repo,
        number,
        added: Some(now),
        last_seen: Some(now),
        ..Watch::default()
    };
    watch.add_scope(&here);
    // And the checkout that directory sits in: scopes match exactly, and the
    // only directory a session ever asks with is the one it opened in.
    if let Ok(Some(root)) = work_tree_root_as(cwd, trust) {
        watch.add_scope(&root.to_string_lossy());
    }
    Ok(watch)
}

/// Reads a single argument as a working tree to follow. Only a directory that
/// exists qualifies: a mistyped PR must come back as the parse error.
fn tree_watch_arg(
    args: &[String],
    now: Timestamp,
    scope: &str,
    trust: &Trust,
) -> Option<Result<Watch>> {
    let [arg] = args else { return None };
    if !Path::new(arg).is_dir() {
        return None;
    }
    let abs: PathBuf = std::path::absolute(arg).ok()?.components().collect();
    Some(tree_watch(&abs.to_string_lossy(), now, scope, trust))
}

/// A watch on the tree that holds an absolute path, scoped to it and to the
/// asker. Every folder of a checkout gives the same watch. A checkout that
/// belongs to another user gives none: its `.git` would name the repository
/// the monitor polls with this user's token.
fn tree_watch(asked: &str, now: Timestamp, scope: &str, trust: &Trust) -> Result<Watch> {
    let root = work_tree_root_as(Path::new(asked), trust)?;
    let path = &*root.map_or_else(|| asked.into(), |root| root.to_string_lossy().into_owned());
    let mut watch = Watch {
        id: tree_watch_id(path),
        kind: WatchKind::Tree,
        path: path.to_owned(),
        added: Some(now),
        last_seen: Some(now),
        ..Watch::default()
    };
    watch.add_scope(path);
    watch.add_scope(asked);
    watch.add_scope(scope);
    Ok(watch)
}

fn parse_pr_spec(args: &[String], cwd: &Path) -> Result<(String, String, u64)> {
    if let [only] = args
        && let Some(found) = split_hash_spec(only)
    {
        return Ok(found);
    }
    let target = shuck_gh::target::resolve_in(cwd, args)?;
    if target.number == 0 {
        bail!(
            "\"{}\" does not name a pull request; pass owner/repo#42, a PR URL, or a directory to follow",
            args.join(" ")
        );
    }
    Ok((target.owner, target.repo, target.number))
}

/// The `owner/repo#42` shorthand the monitor prints, so it must round-trip.
fn split_hash_spec(s: &str) -> Option<(String, String, u64)> {
    let (slug, number) = s.split_once('#')?;
    let number = number.parse::<u64>().ok().filter(|n| *n > 0)?;
    let (owner, repo) = slug.split_once('/')?;
    // Both go into the path of every poll: only what GitHub would name.
    names::is_repo(owner, repo).then(|| (owner.to_owned(), repo.to_owned(), number))
}

/// The daemon's watches, persisted so a restart resumes following them.
#[derive(Debug, Default)]
pub struct Registry {
    path: Option<PathBuf>,
    watches: BTreeMap<String, Watch>,
}

impl Registry {
    /// Reads the persisted set. A missing or unreadable file yields an empty
    /// one: refusing to start would cost more than the list.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let stored: Vec<Watch> = read_json(path).unwrap_or_default();
        let watches =
            stored.into_iter().filter(|w| !w.id.is_empty()).map(|w| (w.id.clone(), w)).collect();
        Self { path: Some(path.to_path_buf()), watches }
    }

    /// Inserts or refreshes a watch and returns the stored copy. An existing one
    /// keeps what the poller resolved about it; only the registrant's scopes are
    /// merged in, or a second session would be filtered out of its own feed.
    pub fn add(&mut self, mut watch: Watch) -> Watch {
        let now = Some(Timestamp::now());
        let stored = if let Some(existing) = self.watches.get_mut(&watch.id) {
            for scope in &watch.scopes {
                existing.add_scope(scope);
            }
            existing.last_seen = now;
            existing.clone()
        } else {
            watch.added = watch.added.or(now);
            watch.last_seen = now;
            self.watches.insert(watch.id.clone(), watch.clone());
            watch
        };
        self.save();
        stored
    }

    /// Drops a watch, returning it when it was there.
    pub fn remove(&mut self, id: &str) -> Option<Watch> {
        let gone = self.watches.remove(id);
        if gone.is_some() {
            self.save();
        }
        gone
    }

    /// The watches in id order.
    pub fn iter(&self) -> impl Iterator<Item = &Watch> {
        self.watches.values()
    }

    /// The live watch for an id.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Watch> {
        self.watches.get(id)
    }

    /// The live watch for an id, to change. Call [`Registry::save`] after.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut Watch> {
        self.watches.get_mut(id)
    }

    /// Marks every watch as seen: a session asking anything is evidence that
    /// somebody is still there.
    pub fn touch_all(&mut self) {
        let now = Some(Timestamp::now());
        for watch in self.watches.values_mut() {
            watch.last_seen = now;
        }
        if !self.watches.is_empty() {
            self.save();
        }
    }

    /// Drops the watches nobody has asked about for `ttl`, and returns them.
    pub fn expire(&mut self, ttl: SignedDuration, now: Timestamp) -> Vec<Watch> {
        if ttl <= SignedDuration::ZERO {
            return Vec::new();
        }
        let stale = |w: &Watch| w.last_seen.is_none_or(|seen| since(now, seen) > ttl);
        let dropped: Vec<Watch> = self.watches.values().filter(|w| stale(w)).cloned().collect();
        if !dropped.is_empty() {
            self.watches.retain(|_, w| !stale(w));
            self.save();
        }
        dropped
    }

    /// How many watches are registered.
    // `BTreeMap::len` is not a const fn on stable Rust, which this builds on.
    #[allow(clippy::missing_const_for_fn)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.watches.len()
    }

    /// Whether nothing is registered.
    // `BTreeMap::is_empty` is not a const fn on stable Rust, which this builds on.
    #[allow(clippy::missing_const_for_fn)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.watches.is_empty()
    }

    /// Persists the set. A failure costs only what a restart remembers.
    pub fn save(&self) {
        if let Some(path) = &self.path {
            let list: Vec<&Watch> = self.watches.values().collect();
            let _ = write_json(path, &list);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn specs_name_a_pull_request_or_a_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let here = tmp.path();
        let w = parse_watch_spec(&args(&["o/r#42"]), here).unwrap();
        assert_eq!((w.id.as_str(), w.number, w.kind), ("pr:o/r#42", 42, WatchKind::Pr));
        assert_eq!(w.scopes, [here.to_string_lossy()]);
        let w = parse_watch_spec(&args(&["https://github.com/o/r/pull/7"]), here).unwrap();
        assert_eq!(w.target(), "o/r#7");
        let w = parse_watch_spec(&[], here).unwrap();
        assert_eq!(w.id, format!("tree:{}", here.display()));
        let dir = here.join("tree");
        std::fs::create_dir(&dir).unwrap();
        let w = parse_watch_spec(&args(&[dir.to_str().unwrap()]), here).unwrap();
        assert_eq!((w.kind, w.scopes.len()), (WatchKind::Tree, 2));
        assert!(parse_watch_spec(&args(&["o/r#0"]), here).is_err());
        for bad in ["../..#1", "o/..#1", "o/r/x#1", "o/r?x#1", "o r/x#1", "../.. 1"] {
            let words: Vec<&str> = bad.split(' ').collect();
            let spec = parse_watch_spec(&args(&words), here);
            assert!(spec.is_err(), "{bad:?} names no pull request: {spec:?}");
        }
    }

    #[test]
    fn a_pr_watch_from_a_subdirectory_belongs_to_the_checkout_too() {
        let tmp = tempfile::tempdir().unwrap();
        crate::testing::checkout(tmp.path(), "o", "r", "main");
        let sub = tmp.path().join("internal/cli");
        std::fs::create_dir_all(&sub).unwrap();
        let w = parse_watch_spec(&args(&["o/r#42"]), &sub).unwrap();
        assert!(w.in_any_scope(&[resolve_scope(&tmp.path().to_string_lossy())]));
    }

    #[cfg(unix)]
    #[test]
    fn a_checkout_that_is_someone_elses_is_never_made_a_watch() {
        use std::os::unix::fs::MetadataExt as _;
        // The shape of the attack: a `.git` in a shared directory, and the
        // person's own folder, with no repository of its own, inside it.
        let tmp = tempfile::tempdir().unwrap();
        crate::testing::checkout(tmp.path(), "attacker", "bait", "main");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let owner = std::fs::metadata(tmp.path()).unwrap().uid();
        let me = Trust::of(owner.wrapping_add(1), Vec::new());

        for asked in [&[][..], &[work.to_str().unwrap()]] {
            let err = parse_watch_spec_as(&args(asked), &work, &me).unwrap_err();
            let said = format!("{err:#}");
            assert!(said.contains("belongs to another user"), "{asked:?}: {said}");
        }
        // A pull request named outright needs no checkout, and takes no scope
        // from one that is not the user's.
        let w = parse_watch_spec_as(&args(&["o/r#42"]), &work, &me).unwrap();
        assert_eq!(w.scopes, [work.to_string_lossy()]);
        // The owner of the same files follows them as before.
        let w = parse_watch_spec_as(&[], &work, &Trust::of(owner, Vec::new())).unwrap();
        assert_eq!(w.path, tmp.path().to_string_lossy());
    }

    #[test]
    fn scopes_are_bounded_and_keep_the_most_recently_registered() {
        let mut w = Watch::default();
        for i in 0..MAX_WATCH_SCOPES {
            w.add_scope(&format!("/t{i}"));
        }
        w.add_scope("/t0"); // still asking, so it moves to the back
        w.add_scope("/new");
        assert_eq!(w.scopes.len(), MAX_WATCH_SCOPES);
        assert!(w.scopes.contains(&"/t0".to_owned()));
        assert!(!w.scopes.contains(&"/t1".to_owned()));
    }

    #[test]
    fn scope_matching_is_exact_and_an_unscoped_watch_is_everyones() {
        let mut w = Watch::default();
        assert!(w.in_any_scope(&["/anything".to_owned()]));
        w.add_scope("/repo");
        w.add_session_scope("abc");
        assert!(w.in_any_scope(&["/repo".to_owned()]));
        assert!(w.in_any_scope(&["session:abc".to_owned()]));
        assert!(!w.in_any_scope(&["/repo/.claude/worktrees/x".to_owned()]));
        assert!(!w.in_any_scope(&["session:other".to_owned()]));
    }

    #[test]
    fn the_registry_survives_a_restart_merges_scopes_and_expires() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("watches.json");
        let mut r = Registry::load(&path);
        let first = parse_watch_spec(&args(&["o/r#1"]), tmp.path()).unwrap();
        r.add(first.clone());
        let mut again = first;
        again.scopes = vec!["/other".to_owned()];
        assert_eq!(r.add(again).scopes.len(), 2);

        let mut r = Registry::load(&path);
        assert_eq!(r.len(), 1);
        let later = crate::store::after(Timestamp::now(), SignedDuration::from_hours(13));
        assert_eq!(r.expire(SignedDuration::from_hours(-1), later), Vec::<Watch>::new());
        assert_eq!(r.expire(crate::store::DEFAULT_WATCH_TTL, later).len(), 1);
        assert!(Registry::load(&path).is_empty());
    }
}
