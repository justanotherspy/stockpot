//! A look at the machine that keeps itself fresh: often while its page is in
//! sight, now and then otherwise, and not at all before the page was ever
//! opened. The look itself runs off the screen's thread.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::ui::kit::task::Task;

/// A page drawn this recently is in sight.
const DRAWN: Duration = Duration::from_millis(1500);

/// How old a look may get before the next one starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pace {
    /// While its page is on the screen.
    pub in_sight: Duration,
    /// Otherwise, for the badge on the tab.
    pub out_of_sight: Duration,
}

/// What one way of looking last found, and when to look again.
pub(crate) struct Watch<T> {
    look: Arc<dyn Fn() -> T + Send + Sync>,
    pace: Pace,
    task: Task<T>,
    drawn: Option<Instant>,
    armed: bool,
}

impl<T: Send + 'static> Watch<T> {
    /// A watch that has not looked yet. `look` only reads.
    pub(crate) fn new(pace: Pace, look: impl Fn() -> T + Send + Sync + 'static) -> Self {
        Self { look: Arc::new(look), pace, task: Task::default(), drawn: None, armed: false }
    }

    /// What the last look found.
    pub(crate) const fn get(&self) -> Option<&T> {
        self.task.get()
    }

    /// The page was drawn: it is in sight.
    pub(crate) fn drawn(&mut self) {
        self.drawn = Some(Instant::now());
    }

    /// Whether the page was drawn a moment ago.
    pub(crate) fn in_sight(&self) -> bool {
        self.drawn.is_some_and(|at| at.elapsed() < DRAWN)
    }

    /// The page came into sight: look, unless a look is fresh.
    pub(crate) fn shown(&mut self) {
        self.armed = true;
        self.drawn();
        self.refresh(self.pace.in_sight);
    }

    /// Looks now, whatever is known: something was just changed.
    pub(crate) fn again(&mut self) {
        self.armed = true;
        let look = Arc::clone(&self.look);
        self.task.start(move || look());
    }

    fn refresh(&mut self, fresh: Duration) {
        let look = Arc::clone(&self.look);
        self.task.refresh(fresh, move || look());
    }

    /// Takes in a look that came back and starts the next one when it is
    /// due. Whether there is news to draw.
    pub(crate) fn tick(&mut self) -> bool {
        let news = self.task.poll();
        if self.armed {
            self.refresh(if self.in_sight() { self.pace.in_sight } else { self.pace.out_of_sight });
        }
        news
    }

    /// A watch that holds `value` as if it had just found it, for tests.
    #[cfg(test)]
    pub(crate) fn holding(
        pace: Pace,
        look: impl Fn() -> T + Send + Sync + 'static,
        value: T,
    ) -> Self {
        let mut watch = Self::new(pace, look);
        watch.task.start(move || value);
        while !watch.task.poll() {
            std::thread::yield_now();
        }
        watch
    }

    /// A watch that has already looked, for tests.
    #[cfg(test)]
    pub(crate) fn looked(pace: Pace, look: impl Fn() -> T + Send + Sync + 'static) -> Self {
        let value = look();
        Self::holding(pace, look, value)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    const PACE: Pace =
        Pace { in_sight: Duration::from_secs(60), out_of_sight: Duration::from_secs(600) };

    fn counting() -> (Arc<AtomicUsize>, impl Fn() -> usize + Send + Sync + 'static) {
        let count = Arc::new(AtomicUsize::new(0));
        let inner = Arc::clone(&count);
        // The count after this look, as `fetch_add` left it.
        (count, move || inner.fetch_add(1, Ordering::SeqCst).wrapping_add(1))
    }

    fn settle(watch: &mut Watch<usize>) {
        while !watch.tick() {
            std::thread::yield_now();
        }
    }

    #[test]
    fn nothing_is_read_until_the_page_was_opened() {
        let (count, look) = counting();
        let mut watch = Watch::new(PACE, look);
        for _ in 0..3 {
            assert!(!watch.tick());
        }
        assert!(watch.get().is_none() && !watch.in_sight());
        assert_eq!(count.load(Ordering::SeqCst), 0);
        watch.shown();
        assert!(watch.in_sight());
        settle(&mut watch);
        assert_eq!(watch.get(), Some(&1));
    }

    #[test]
    fn a_fresh_look_is_kept_and_a_change_looks_again() {
        let (count, look) = counting();
        let mut watch = Watch::new(PACE, look);
        watch.shown();
        settle(&mut watch);
        // Fresh: neither a tick nor coming back into sight reads again.
        watch.shown();
        assert!(!watch.tick());
        assert_eq!(count.load(Ordering::SeqCst), 1);
        watch.again();
        settle(&mut watch);
        assert_eq!(watch.get(), Some(&2));
    }

    #[test]
    fn a_watch_for_tests_holds_what_it_is_given_and_reads_no_more() {
        let (count, look) = counting();
        let mut watch = Watch::holding(PACE, look, 7);
        assert_eq!(watch.get(), Some(&7));
        assert!(!watch.tick());
        assert_eq!(count.load(Ordering::SeqCst), 0);
        let (count, look) = counting();
        let watch = Watch::looked(PACE, look);
        assert_eq!((watch.get(), count.load(Ordering::SeqCst)), (Some(&1), 1));
    }
}
