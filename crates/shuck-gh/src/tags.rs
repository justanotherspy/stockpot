//! An action repository's tags, cached on disk for an hour, and the resolver
//! that `shuck pins`, `shuck action` and the monitor share, so that one pin
//! suggestion reads the same wherever it comes from.

use std::{cell::RefCell, collections::HashMap, time::Duration};

use color_eyre::eyre::Result;
use jiff::Timestamp;
use shuck_core::{Error, action, model::ActionTag, pins};

use crate::{cache, gh::Client};

/// How long a cached tag list may be reused. Within it the list is reused
/// while the default branch has not moved; past it a new tag may exist.
pub const TTL: Duration = Duration::from_secs(3600);

/// The most warnings a resolver keeps for whoever asks; the monitor's lives
/// as long as the daemon and nobody asks it.
const MAX_WARNINGS: usize = 16;

/// A repository's tags, and what went wrong on the way without costing them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags {
    /// The tags, as GitHub lists them.
    pub tags: Vec<ActionTag>,
    /// Why the fresh list could not be cached, when it could not. Nothing
    /// here prints it: the caller may be a dashboard that owns the terminal.
    pub warning: Option<String>,
}

/// A repository's tags, from the cache while fresh.
///
/// # Errors
/// When the tags are not cached and cannot be fetched.
pub fn load_or_fetch_tags(client: &Client, owner: &str, repo: &str, refresh: bool) -> Result<Tags> {
    let mut current = String::new();
    if !refresh
        && let Ok(Some(hit)) = cache::load_action_tags(owner, repo)
        && Timestamp::now().duration_since(hit.fetched_at).unsigned_abs() < TTL
    {
        match client.default_branch_sha(owner, repo) {
            Ok(now) if now != hit.default_sha => current = now,
            _ => return Ok(Tags { tags: hit.tags, warning: None }),
        }
    }
    let tags = client.list_action_tags(owner, repo)?;
    if current.is_empty() {
        current = client.default_branch_sha(owner, repo).unwrap_or_default();
    }
    let warning = cache::save_action_tags(owner, repo, &current, &tags)
        .err()
        .map(|e| format!("could not write action cache: {e:#}"));
    Ok(Tags { tags, warning })
}

/// Resolves `uses:` references for a pin audit, asking for each repository's
/// tags once.
#[derive(Debug)]
pub struct TagResolver {
    client: Client,
    refresh: bool,
    seen: RefCell<HashMap<String, Vec<ActionTag>>>,
    warnings: RefCell<Vec<String>>,
}

impl TagResolver {
    /// A resolver that asks as `client`; `refresh` ignores the cached lists.
    #[must_use]
    pub fn new(client: Client, refresh: bool) -> Self {
        Self { client, refresh, seen: RefCell::default(), warnings: RefCell::default() }
    }

    /// What went wrong since the last call without costing an answer, oldest
    /// first, and at most a handful of them.
    #[must_use]
    pub fn take_warnings(&self) -> Vec<String> {
        self.warnings.take()
    }

    fn tags(&self, reference: &action::Ref) -> Result<Vec<ActionTag>> {
        let slug = reference.repo_slug();
        if let Some(tags) = self.seen.borrow().get(&slug) {
            return Ok(tags.clone());
        }
        let Tags { tags, warning } =
            load_or_fetch_tags(&self.client, &reference.owner, &reference.repo, self.refresh)?;
        if let Some(warning) = warning {
            let mut kept = self.warnings.borrow_mut();
            if kept.len() < MAX_WARNINGS {
                kept.push(warning);
            }
        }
        self.seen.borrow_mut().insert(slug, tags.clone());
        Ok(tags)
    }
}

impl pins::Resolver for TagResolver {
    fn resolve(&self, reference: &action::Ref) -> Result<action::Resolved, Error> {
        let tags = self.tags(reference).map_err(|e| Error::new(format!("{e:#}")))?;
        let tag = action::select(&tags, &reference.constraint)
            .map_err(|e| Error::new(format!("resolve {}: {e}", reference.slug())))?;
        Ok(action::Resolved { reference: reference.clone(), tag: tag.name, sha: tag.sha })
    }
}
