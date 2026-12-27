//! A pull request's reviews and inline threads. Whether a thread is resolved
//! is known to GraphQL only; where GraphQL is refused, the REST listings stand
//! in and the result says that the state is unknown.

use color_eyre::eyre::{Result, bail};
use jiff::Timestamp;
use serde_json::{Value, json};
use shuck_core::model::{AuthorType, Review, ReviewComment, ReviewThread};

use crate::gh::{Client, flag, items, num, text, time};

/// Parts of a login that mark an AI reviewer rather than a plain bot.
const AI_REVIEWERS: [&str; 12] = [
    "copilot",
    "claude",
    "cursor",
    "gemini",
    "codex",
    "devin",
    "coderabbit",
    "sourcery",
    "qodo",
    "codium",
    "ellipsis",
    "sweep",
];

/// Starts a fingerprint taken over REST because GraphQL was refused.
const REST_PREFIX: &str = "rest|";

/// The line a report shows when its reviews came over REST.
pub const REST_NOTE: &str = "note: GitHub's GraphQL API refused the request, so reviews came from REST: resolved threads are shown as open.";

/// The most pages of one GraphQL connection that are followed: 10,000 reviews
/// or threads at 100 a page, far past any pull request's.
const MAX_CONNECTION_PAGES: usize = 100;

/// Whether reviews with this fingerprint were read over REST, where resolved
/// threads cannot be told from open ones.
#[must_use]
pub fn resolution_unknown(fingerprint: &str) -> bool {
    fingerprint.starts_with(REST_PREFIX)
}

fn classify_author(login: &str, typename: &str) -> AuthorType {
    let l = login.to_lowercase();
    if AI_REVIEWERS.iter().any(|n| l.contains(n)) {
        AuthorType::Ai
    } else if typename == "Bot" || l.ends_with("[bot]") {
        AuthorType::Bot
    } else {
        AuthorType::Human
    }
}

fn normalize_state(state: &str) -> Option<&'static str> {
    match state.to_uppercase().as_str() {
        "APPROVED" => Some("approved"),
        "CHANGES_REQUESTED" => Some("changes_requested"),
        "COMMENTED" => Some("commented"),
        "DISMISSED" => Some("dismissed"),
        _ => None,
    }
}

#[derive(Debug, Clone, Default)]
struct Actor {
    login: String,
    typename: String,
}

#[derive(Debug, Clone, Default)]
struct RawReview {
    id: String,
    state: String,
    body: String,
    submitted_at: Option<Timestamp>,
    author: Actor,
}

#[derive(Debug, Clone, Default)]
struct RawComment {
    body: String,
    author: Actor,
    review_id: String,
}

#[derive(Debug, Clone, Default)]
struct RawThread {
    path: String,
    line: u64,
    resolved: bool,
    outdated: bool,
    resolved_by: String,
    comments: Vec<RawComment>,
}

/// Groups threads under the review they began in, collapses the resolved and
/// outdated ones, and drops a "commented" review with nothing in it.
fn build_reviews(reviews: &[RawReview], threads: &[RawThread], limit: usize) -> Vec<Review> {
    let mut out: Vec<(&str, Review)> = reviews
        .iter()
        .filter_map(|r| {
            let state = normalize_state(&r.state)?;
            let review = Review {
                author: r.author.login.clone(),
                author_type: classify_author(&r.author.login, &r.author.typename),
                state: state.to_owned(),
                body: r.body.clone(),
                submitted_at: r.submitted_at,
                threads: Vec::new(),
            };
            Some((r.id.as_str(), review))
        })
        .collect();
    for t in threads {
        let Some(first) = t.comments.first() else { continue };
        // The last review with the id wins, as in the Go map.
        if let Some((_, r)) = out.iter_mut().rfind(|(id, _)| *id == first.review_id) {
            r.threads.push(summarize_thread(t, limit));
        }
    }
    out.into_iter()
        .map(|(_, r)| r)
        .filter(|r| r.state != "commented" || !r.body.is_empty() || !r.threads.is_empty())
        .collect()
}

fn summarize_thread(t: &RawThread, limit: usize) -> ReviewThread {
    let mut out = ReviewThread {
        path: t.path.clone(),
        line: t.line,
        resolved: t.resolved,
        outdated: t.outdated,
        collapsed: t.resolved || t.outdated,
        total_comments: t.comments.len(),
        ..ReviewThread::default()
    };
    if out.collapsed {
        out.collapse_reason = match (t.resolved, t.resolved_by.as_str()) {
            (true, "") => "resolved".to_owned(),
            (true, by) => format!("resolved by {by}"),
            (false, _) => "outdated".to_owned(),
        };
        return out;
    }
    let limit = limit.max(1);
    out.comments = t
        .comments
        .iter()
        .take(limit)
        .map(|c| ReviewComment {
            author: c.author.login.clone(),
            author_type: classify_author(&c.author.login, &c.author.typename),
            body: c.body.clone(),
        })
        .collect();
    out.hidden_comments = t.comments.len().saturating_sub(limit);
    out
}

fn actor(v: &Value) -> Actor {
    Actor { login: text(v, "/author/login"), typename: text(v, "/author/__typename") }
}

const FINGERPRINT: &str = "query($owner:String!,$repo:String!,$number:Int!){
  repository(owner:$owner,name:$repo){
    pullRequest(number:$number){
      updatedAt
      reviews{ totalCount }
      reviewThreads(first:100){ totalCount nodes{ isResolved isOutdated } }
    }
  }
}";

const REVIEWS: &str = "query($owner:String!,$repo:String!,$number:Int!,$after:String){
  repository(owner:$owner,name:$repo){
    pullRequest(number:$number){
      reviews(first:100, after:$after){
        pageInfo{ hasNextPage endCursor }
        nodes{ id state body submittedAt author{ login __typename } }
      }
    }
  }
}";

const THREADS: &str = "query($owner:String!,$repo:String!,$number:Int!,$after:String){
  repository(owner:$owner,name:$repo){
    pullRequest(number:$number){
      reviewThreads(first:100, after:$after){
        pageInfo{ hasNextPage endCursor }
        nodes{
          isResolved isOutdated path line resolvedBy{ login }
          comments(first:100){
            nodes{ body author{ login __typename } pullRequestReview{ id } }
          }
        }
      }
    }
  }
}";

/// Whether GraphQL turned the caller away, as opposed to answering that the
/// query was wrong: a refused status, or no answer at all.
fn refused(err: &color_eyre::Report) -> bool {
    !format!("{err}").starts_with("graphql: ") && !format!("{err}").starts_with("graphql decode")
}

impl Client {
    /// A cheap signature of a pull request's review state: it changes whenever
    /// a full [`Client::pr_reviews`] could answer differently.
    ///
    /// # Errors
    /// When GraphQL answers an error, or both APIs fail.
    pub fn reviews_fingerprint(&self, owner: &str, repo: &str, number: u64) -> Result<String> {
        let vars = json!({"owner": owner, "repo": repo, "number": number});
        let data = match self.graphql(FINGERPRINT, &vars) {
            Ok(data) => data,
            Err(e) if refused(&e) => {
                let Ok(v) = self.json(&format!("/repos/{owner}/{repo}/pulls/{number}")) else {
                    return Err(e);
                };
                let (at, n, m) =
                    (text(&v, "/updated_at"), num(&v, "/review_comments"), num(&v, "/comments"));
                return Ok(format!("{REST_PREFIX}{at}|rc{n}|c{m}"));
            }
            Err(e) => return Err(e),
        };
        let pr = "/repository/pullRequest";
        let nodes = items(&data, &format!("{pr}/reviewThreads/nodes"));
        Ok(format!(
            "{}|r{}|t{}|res{}|out{}",
            text(&data, &format!("{pr}/updatedAt")),
            num(&data, &format!("{pr}/reviews/totalCount")),
            num(&data, &format!("{pr}/reviewThreads/totalCount")),
            nodes.iter().filter(|t| flag(t, "/isResolved")).count(),
            nodes.iter().filter(|t| flag(t, "/isOutdated")).count(),
        ))
    }

    /// A pull request's submitted reviews with their inline threads, at most
    /// `comment_limit` comments shown per open thread. Where GraphQL is
    /// refused this answers from REST; [`Client::reviews_fingerprint`] then
    /// says so (see [`resolution_unknown`]).
    ///
    /// # Errors
    /// When GraphQL answers an error, or both APIs fail.
    pub fn pr_reviews(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
        comment_limit: usize,
    ) -> Result<Vec<Review>> {
        let graphql = self
            .fetch_reviews(owner, repo, number)
            .and_then(|r| Ok((r, self.fetch_threads(owner, repo, number)?)));
        let (reviews, threads) = match graphql {
            Ok(got) => got,
            Err(e) if refused(&e) => self.rest_reviews(owner, repo, number).map_err(|_| e)?,
            Err(e) => return Err(e),
        };
        Ok(build_reviews(&reviews, &threads, comment_limit))
    }

    /// Every node of one paged GraphQL connection of the pull request. One
    /// that goes on past [`MAX_CONNECTION_PAGES`] is an error and never a
    /// shorter answer: the part not read could hold the review that asks for
    /// changes, and a server that always names another page must not hold the
    /// caller for ever.
    fn connection(
        &self,
        query: &str,
        name: &str,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> Result<Vec<Value>> {
        let at = format!("/repository/pullRequest/{name}");
        let mut out = Vec::new();
        let mut after = Value::Null;
        for _ in 0..MAX_CONNECTION_PAGES {
            let vars = json!({"owner": owner, "repo": repo, "number": number, "after": after});
            let data = self.graphql(query, &vars)?;
            out.extend_from_slice(items(&data, &format!("{at}/nodes")));
            let next = text(&data, &format!("{at}/pageInfo/endCursor"));
            if !flag(&data, &format!("{at}/pageInfo/hasNextPage")) || next.is_empty() {
                return Ok(out);
            }
            after = Value::String(next);
        }
        // Worded as GraphQL's own errors are, so that it is not taken for a
        // refusal and answered from REST as if nothing had happened.
        bail!(
            "graphql: the {name} of {owner}/{repo}#{number} go on past {MAX_CONNECTION_PAGES} \
             pages; they were not read to the end, so nothing is concluded from them"
        )
    }

    fn fetch_reviews(&self, owner: &str, repo: &str, number: u64) -> Result<Vec<RawReview>> {
        let nodes = self.connection(REVIEWS, "reviews", owner, repo, number)?;
        Ok(nodes
            .iter()
            .map(|n| RawReview {
                id: text(n, "/id"),
                state: text(n, "/state"),
                body: text(n, "/body"),
                submitted_at: time(n, "/submittedAt"),
                author: actor(n),
            })
            .collect())
    }

    fn fetch_threads(&self, owner: &str, repo: &str, number: u64) -> Result<Vec<RawThread>> {
        let nodes = self.connection(THREADS, "reviewThreads", owner, repo, number)?;
        Ok(nodes
            .iter()
            .map(|n| RawThread {
                path: text(n, "/path"),
                line: num(n, "/line"),
                resolved: flag(n, "/isResolved"),
                outdated: flag(n, "/isOutdated"),
                resolved_by: text(n, "/resolvedBy/login"),
                comments: items(n, "/comments/nodes")
                    .iter()
                    .map(|c| RawComment {
                        body: text(c, "/body"),
                        author: actor(c),
                        review_id: text(c, "/pullRequestReview/id"),
                    })
                    .collect(),
            })
            .collect())
    }

    /// The same shapes from the REST listings. A comment whose line is gone
    /// from the diff is outdated; nothing says which threads are resolved.
    fn rest_reviews(
        &self,
        owner: &str,
        repo: &str,
        number: u64,
    ) -> Result<(Vec<RawReview>, Vec<RawThread>)> {
        let pr = format!("/repos/{owner}/{repo}/pulls/{number}");
        let user =
            |v: &Value| Actor { login: text(v, "/user/login"), typename: text(v, "/user/type") };
        let reviews = self
            .pages(&format!("{pr}/reviews?per_page=100"), "")?
            .iter()
            .map(|r| RawReview {
                id: num(r, "/id").to_string(),
                state: text(r, "/state"),
                body: text(r, "/body"),
                submitted_at: time(r, "/submitted_at"),
                author: user(r),
            })
            .collect();
        let mut threads: Vec<(u64, RawThread)> = Vec::new();
        for c in self.pages(&format!("{pr}/comments?per_page=100"), "")? {
            let comment = RawComment {
                body: text(&c, "/body"),
                author: user(&c),
                review_id: num(&c, "/pull_request_review_id").to_string(),
            };
            let root = num(&c, "/in_reply_to_id");
            if let Some((_, t)) = threads.iter_mut().find(|(id, _)| root != 0 && *id == root) {
                t.comments.push(comment);
                continue;
            }
            let thread = RawThread {
                path: text(&c, "/path"),
                line: num(&c, "/line"),
                outdated: num(&c, "/line") == 0 && text(&c, "/subject_type") != "file",
                comments: vec![comment],
                ..RawThread::default()
            };
            threads.push((num(&c, "/id"), thread));
        }
        Ok((reviews, threads.into_iter().map(|(_, t)| t).collect()))
    }
}
