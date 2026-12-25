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

/// A repository's tags, from the cache while fresh.
///
/// # Errors
/// When the tags are not cached and cannot be fetched.
pub fn load_or_fetch_tags(
    client: &Client,
    owner: &str,
    repo: &str,
    refresh: bool,
) -> Result<Vec<ActionTag>> {
    let mut current = String::new();
    if !refresh
        && let Ok(Some(hit)) = cache::load_action_tags(owner, repo)
        && Timestamp::now().duration_since(hit.fetched_at).unsigned_abs() < TTL
    {
        match client.default_branch_sha(owner, repo) {
            Ok(now) if now != hit.default_sha => current = now,
            _ => return Ok(hit.tags),
        }
    }
    let tags = client.list_action_tags(owner, repo)?;
    if current.is_empty() {
        current = client.default_branch_sha(owner, repo).unwrap_or_default();
    }
    if let Err(e) = cache::save_action_tags(owner, repo, &current, &tags) {
        eprintln!("shuck: warning: could not write action cache: {e:#}");
    }
    Ok(tags)
}

/// Resolves `uses:` references for a pin audit, asking for each repository's
/// tags once.
#[derive(Debug)]
pub struct TagResolver {
    client: Client,
    refresh: bool,
    seen: RefCell<HashMap<String, Vec<ActionTag>>>,
}

impl TagResolver {
    /// A resolver that asks as `client`; `refresh` ignores the cached lists.
    #[must_use]
    pub fn new(client: Client, refresh: bool) -> Self {
        Self { client, refresh, seen: RefCell::default() }
    }

    fn tags(&self, reference: &action::Ref) -> Result<Vec<ActionTag>> {
        let slug = reference.repo_slug();
        if let Some(tags) = self.seen.borrow().get(&slug) {
            return Ok(tags.clone());
        }
        let tags =
            load_or_fetch_tags(&self.client, &reference.owner, &reference.repo, self.refresh)?;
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
