//! The consumer: a background task that drains the queue into Slack.
//!
//! A failed delivery is retried with exponential backoff, or when Slack's
//! `Retry-After` says; after [`MAX_RETRIES`] retries it is dead-lettered.

use std::{sync::Arc, time::Duration};

use jiff::Timestamp;
use tokio::sync::{Notify, watch};

use super::{
    queue::{Entry, Queue},
    schema::Payload,
    slack::{MAX_RETRY_AFTER, PostError},
};
use crate::server::log;

/// Retries after the first delivery, `max_retries` in the Worker's
/// `wrangler.jsonc`: the sixth failure is the last.
pub const MAX_RETRIES: u32 = 5;
/// How long to sleep at most, so that `stockpot drop retry` run beside the
/// server is noticed.
const POLL: Duration = Duration::from_secs(5);
/// Posted markers are pruned this often.
const PRUNE_EVERY: Duration = Duration::from_secs(3600);
/// Longest backoff in seconds.
const MAX_BACKOFF: u64 = 3600;

/// How long to wait after the `failures`th failed delivery: `base`, then four
/// times more each time (10 s, 40 s, 2 m 40 s, 10 m 40 s, 42 m 40 s with the
/// default base), up to an hour.
#[must_use]
pub fn backoff(base: u64, failures: u32) -> u64 {
    base.saturating_mul(4_u64.saturating_pow(failures.saturating_sub(1))).min(MAX_BACKOFF)
}

/// Seconds until `due`. Nothing waits longer than [`MAX_RETRY_AFTER`], so a
/// time beyond that means the clock moved back: it is due now.
const fn wait_until(due: u64, now: u64) -> u64 {
    let wait = due.saturating_sub(now);
    if wait > MAX_RETRY_AFTER { 0 } else { wait }
}

/// What became of one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// Posted now.
    Posted,
    /// Already posted earlier; only removed.
    Duplicate,
    /// Failed; to be tried again after this many seconds.
    Retry(u64),
    /// Failed for the last time and dead-lettered.
    Dead,
}

/// Deliver `entry` through `post` at `now` (Unix seconds) and record the
/// outcome in `queue`.
pub fn deliver(
    queue: &Queue,
    mut entry: Entry,
    post: impl FnOnce(&Payload) -> Result<(), PostError>,
    base: u64,
    now: u64,
) -> Delivery {
    let id = entry.payload.id.clone();
    if queue.already_posted(&id) {
        queue.remove(&id);
        return Delivery::Duplicate;
    }
    let error = match post(&entry.payload) {
        Ok(()) => {
            if let Err(error) = queue.mark_posted(&id) {
                log(&format!("drop {id} was posted, but its marker was not written: {error}"));
            }
            return Delivery::Posted;
        }
        Err(error) => error,
    };
    entry.attempts = entry.attempts.saturating_add(1);
    let of = MAX_RETRIES + 1;
    if entry.attempts > MAX_RETRIES {
        log(&format!("drop {id} was not delivered in {of} tries, now dead-lettered: {error}"));
        entry.not_before = 0;
        if let Err(error) = queue.bury(&entry) {
            log(&format!("drop {id} could not be dead-lettered: {error}"));
            queue.hold(&id, now.saturating_add(MAX_BACKOFF));
        }
        return Delivery::Dead;
    }
    let wait = error.retry_after.unwrap_or_else(|| backoff(base, entry.attempts));
    entry.not_before = now.saturating_add(wait);
    let tried = entry.attempts;
    log(&format!("drop {id} was not delivered (try {tried} of {of}, next in {wait} s): {error}"));
    if let Err(error) = queue.put(&entry) {
        log(&format!("the try on drop {id} could not be recorded: {error}"));
        queue.hold(&id, entry.not_before);
    }
    Delivery::Retry(wait)
}

/// Drain `queue` through `post` until `stop` turns true. A delivery that has
/// started is finished first.
pub async fn run<P>(
    queue: Arc<Queue>,
    wake: Arc<Notify>,
    post: P,
    base: u64,
    mut stop: watch::Receiver<bool>,
) where
    P: Fn(&Payload) -> Result<(), PostError> + Clone + Send + 'static,
{
    let mut pruned: Option<tokio::time::Instant> = None;
    // Set by a `Retry-After`: it is about the whole app, not one message.
    let mut paused_until = 0_u64;
    while !*stop.borrow() {
        if pruned.is_none_or(|at| at.elapsed() >= PRUNE_EVERY) {
            pruned = Some(tokio::time::Instant::now());
            let queue = Arc::clone(&queue);
            let _ = tokio::task::spawn_blocking(move || queue.prune_posted()).await;
        }
        let entries = {
            let queue = Arc::clone(&queue);
            tokio::task::spawn_blocking(move || queue.waiting()).await.unwrap_or_default()
        };
        for entry in entries {
            if *stop.borrow() {
                return;
            }
            let now = unix_now();
            if wait_until(entry.not_before, now).max(wait_until(paused_until, now)) > 0 {
                continue;
            }
            let (queue, post) = (Arc::clone(&queue), post.clone());
            let done = tokio::task::spawn_blocking(move || {
                let mut limited = false;
                let post = |payload: &Payload| {
                    let posted = post(payload);
                    limited = matches!(&posted, Err(e) if e.retry_after.is_some());
                    posted
                };
                (deliver(&queue, entry, post, base, now), limited)
            });
            if let Ok((Delivery::Retry(wait), true)) = done.await {
                paused_until = unix_now().saturating_add(wait);
            }
        }
        // Sleep until something is due, a drop arrives or the server stops.
        let now = unix_now();
        let next = {
            let queue = Arc::clone(&queue);
            let entries = tokio::task::spawn_blocking(move || queue.waiting()).await;
            let waits =
                entries.unwrap_or_default().into_iter().map(|e| wait_until(e.not_before, now));
            waits.min().map(|wait| wait.max(wait_until(paused_until, now)))
        };
        let sleep = next
            .map_or(POLL, |wait| Duration::from_secs(wait).clamp(Duration::from_millis(100), POLL));
        tokio::select! {
            () = wake.notified() => {}
            () = tokio::time::sleep(sleep) => {}
            _ = stop.changed() => {}
        }
    }
}

fn unix_now() -> u64 {
    u64::try_from(Timestamp::now().as_second()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const ID: &str = "11111111-1111-1111-1111-111111111111";

    fn entry(id: &str) -> Entry {
        Entry::new(Payload {
            id: id.to_owned(),
            ts: "2026-05-25T14:02:00.000Z".to_owned(),
            message: "hello".to_owned(),
            anonymous: true,
            alias: None,
        })
    }

    fn queue_with(ids: &[&str]) -> (tempfile::TempDir, Queue) {
        let dir = tempfile::tempdir().unwrap();
        let queue = Queue::open(dir.path()).unwrap();
        for id in ids {
            queue.put(&entry(id)).unwrap();
        }
        (dir, queue)
    }

    #[test]
    fn posts_and_records_the_id() {
        let (_dir, queue) = queue_with(&[ID]);
        let posted = Cell::new(0);
        let post = |p: &Payload| {
            assert_eq!(p, &entry(ID).payload);
            posted.set(posted.get() + 1);
            Ok(())
        };
        assert_eq!(deliver(&queue, entry(ID), post, 10, 0), Delivery::Posted);
        assert_eq!(posted.get(), 1);
        assert_eq!(queue.counts(), (0, 0));
        assert!(queue.already_posted(ID));
    }

    #[test]
    fn keeps_a_failed_one_for_later() {
        let (_dir, queue) = queue_with(&[ID]);
        let post = |_: &Payload| Err(PostError::new("slack 503"));
        assert_eq!(deliver(&queue, entry(ID), post, 10, 1000), Delivery::Retry(10));
        assert_eq!(queue.waiting(), [Entry { attempts: 1, not_before: 1010, ..entry(ID) }]);
        assert!(!queue.already_posted(ID));
    }

    #[test]
    fn honours_retry_after() {
        let (_dir, queue) = queue_with(&[ID]);
        let post =
            |_: &Payload| Err(PostError { retry_after: Some(42), ..PostError::new("limited") });
        assert_eq!(deliver(&queue, entry(ID), post, 10, 1000), Delivery::Retry(42));
        assert_eq!(queue.waiting()[0].not_before, 1042);
    }

    #[test]
    fn skips_one_already_posted() {
        let (_dir, queue) = queue_with(&[]);
        queue.mark_posted(ID).unwrap();
        queue.put(&entry(ID)).unwrap();
        let post = |_: &Payload| -> Result<(), PostError> { panic!("posted twice") };
        assert_eq!(deliver(&queue, entry(ID), post, 10, 0), Delivery::Duplicate);
        assert_eq!(queue.counts(), (0, 0));
    }

    #[test]
    fn one_failure_does_not_touch_the_others() {
        let (_dir, queue) = queue_with(&["aaaa", "bbbb"]);
        for entry in queue.waiting() {
            let post = |p: &Payload| {
                if p.id == "bbbb" { Err(PostError::new("boom")) } else { Ok(()) }
            };
            deliver(&queue, entry, post, 10, 0);
        }
        assert!(queue.already_posted("aaaa") && !queue.already_posted("bbbb"));
        assert_eq!(queue.ids(), (vec!["bbbb".to_owned()], vec![]));
    }

    #[test]
    fn the_sixth_failure_is_dead_lettered() {
        let (_dir, queue) = queue_with(&[ID]);
        let mut outcomes = Vec::new();
        while let Some(entry) = queue.waiting().pop() {
            let post = |_: &Payload| Err(PostError::new("slack 503"));
            outcomes.push(deliver(&queue, entry, post, 10, 0));
        }
        assert_eq!(
            outcomes,
            [
                Delivery::Retry(10),
                Delivery::Retry(40),
                Delivery::Retry(160),
                Delivery::Retry(640),
                Delivery::Retry(2560),
                Delivery::Dead,
            ]
        );
        assert_eq!(queue.counts(), (0, 1));
    }

    #[test]
    fn an_entry_that_cannot_be_buried_still_waits() {
        let (dir, queue) = queue_with(&[]);
        let last = Entry { attempts: MAX_RETRIES, ..entry(ID) };
        queue.put(&last).unwrap();
        std::fs::remove_dir(dir.path().join("dead")).unwrap();
        let post = |_: &Payload| Err(PostError::new("slack 503"));
        assert_eq!(deliver(&queue, last, post, 10, 1000), Delivery::Dead);
        let waiting = queue.waiting();
        assert_eq!(waiting.len(), 1, "nothing is lost");
        assert_eq!(waiting[0].not_before, 1000 + MAX_BACKOFF);
    }

    #[test]
    fn a_try_that_cannot_be_recorded_still_waits() {
        let (dir, queue) = queue_with(&[ID]);
        let post = |_: &Payload| {
            // The disk fills up: no temp file fits any more.
            let (at, aside) = (dir.path().join("queue"), dir.path().join("aside"));
            std::fs::rename(at, aside).unwrap();
            Err(PostError::new("slack 503"))
        };
        assert_eq!(deliver(&queue, entry(ID), post, 10, 1000), Delivery::Retry(10));
        std::fs::rename(dir.path().join("aside"), dir.path().join("queue")).unwrap();
        assert_eq!(queue.waiting()[0].not_before, 1010);
    }

    #[test]
    fn backoff_is_capped() {
        assert_eq!(backoff(10, 1), 10);
        assert_eq!(backoff(10, 40), MAX_BACKOFF);
        assert_eq!(backoff(0, 3), 0);
    }

    #[test]
    fn a_time_too_far_ahead_means_the_clock_moved() {
        assert_eq!(wait_until(1010, 1000), 10);
        assert_eq!(wait_until(990, 1000), 0);
        assert_eq!(wait_until(1000 + MAX_RETRY_AFTER, 1000), MAX_RETRY_AFTER);
        assert_eq!(wait_until(1001 + MAX_RETRY_AFTER, 1000), 0);
    }

    #[tokio::test]
    async fn a_retry_after_pauses_every_message() {
        let (dir, queue) = queue_with(&["aaaa", "bbbb"]);
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let post = {
            let calls = Arc::clone(&calls);
            move |_: &Payload| {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err(PostError { retry_after: Some(600), ..PostError::new("limited") })
            }
        };
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(run(Arc::new(queue), Arc::default(), post, 10, rx));
        tokio::time::sleep(Duration::from_millis(400)).await;
        tx.send(true).unwrap();
        task.await.unwrap();
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(Queue::at(dir.path()).counts(), (2, 0));
    }
}
