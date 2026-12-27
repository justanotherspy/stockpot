//! Following a listing's pages, within a budget. A `Link: rel="next"` header
//! is the server's word, and a listing that never ends must not hold a caller
//! (the monitor's round among them) or its memory for ever.

use color_eyre::eyre::{Result, bail};
use serde_json::Value;

use super::{Client, next_link};

/// The most pages a listing that has to be whole is followed for: 10,000
/// entries at 100 a page, far past any run's jobs or commit's checks.
pub(super) const MAX_PAGES: usize = 100;
/// The most pages of a repository's tags that are read: 2,000 tags.
pub(super) const TAG_PAGES: usize = 20;
/// The most of one page that is read. A page is a hundred JSON records, never
/// a log.
const MAX_PAGE: u64 = 64 * 1024 * 1024;

impl Client {
    /// GETs the pages of a listing, joining the arrays found at `list`, and
    /// says whether the listing went on past `limit` pages.
    pub(super) fn pages_within(
        &self,
        path: &str,
        list: &str,
        limit: usize,
    ) -> Result<(Vec<Value>, bool)> {
        let mut out = Vec::new();
        let mut url = format!("{}{path}", self.base);
        for _ in 0..limit {
            let mut resp = self.get(&url)?;
            let next = next_link(&resp).filter(|n| self.is_ours(n) && *n != url);
            let page = resp.body_mut().with_config().limit(MAX_PAGE).read_to_vec()?;
            let mut v: Value = serde_json::from_slice(&page)?;
            if let Some(Value::Array(page)) = v.pointer_mut(list) {
                out.append(page);
            }
            match next {
                Some(n) => url = n,
                None => return Ok((out, false)),
            }
        }
        Ok((out, true))
    }

    /// Every page of a listing. One that goes on past [`MAX_PAGES`] is an
    /// error and never a shorter answer: the part that was not read could hold
    /// the failed job, the red check or the open alert.
    pub(super) fn every_page(&self, path: &str, list: &str) -> Result<Vec<Value>> {
        let (out, more) = self.pages_within(path, list, MAX_PAGES)?;
        if more {
            bail!(
                "the listing at {path} goes on past {MAX_PAGES} pages; it was not read to the \
                 end, so nothing is concluded from it"
            );
        }
        Ok(out)
    }
}
