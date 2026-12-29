//! Something looked up off the screen's thread, so that no key ever waits.

use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

/// A value that a thread is working out, or has.
#[derive(Debug)]
pub(crate) struct Task<T> {
    coming: Option<mpsc::Receiver<T>>,
    value: Option<T>,
    asked: Option<Instant>,
    got: Option<Instant>,
}

impl<T> Default for Task<T> {
    fn default() -> Self {
        Self { coming: None, value: None, asked: None, got: None }
    }
}

impl<T: Send + 'static> Task<T> {
    /// Starts working it out. What was known stays until the new value is in;
    /// a look still under way is dropped for this one.
    pub(crate) fn start(&mut self, work: impl FnOnce() -> T + Send + 'static) {
        let (tell, coming) = mpsc::channel();
        std::thread::spawn(move || {
            // Nobody waiting any more is no failure.
            let _ = tell.send(work());
        });
        self.coming = Some(coming);
        self.asked = Some(Instant::now());
    }

    /// Starts unless it is under way or was done less than `fresh` ago.
    /// Whether it started.
    pub(crate) fn refresh(
        &mut self,
        fresh: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> bool {
        let recent = self.got.is_some_and(|got| got.elapsed() < fresh);
        if self.running() || recent {
            return false;
        }
        self.start(work);
        true
    }

    /// Takes the value in if it has arrived. Whether it just did.
    pub(crate) fn poll(&mut self) -> bool {
        let Some(coming) = &self.coming else { return false };
        match coming.try_recv() {
            Ok(value) => {
                self.value = Some(value);
                self.got = Some(Instant::now());
                self.coming = None;
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            // The thread ended without a value: it panicked.
            Err(mpsc::TryRecvError::Disconnected) => {
                self.coming = None;
                true
            }
        }
    }

    /// Whether a look is under way.
    pub(crate) const fn running(&self) -> bool {
        self.coming.is_some()
    }

    /// Whether nothing was ever asked.
    pub(crate) const fn idle(&self) -> bool {
        self.asked.is_none()
    }

    /// What is known.
    pub(crate) const fn get(&self) -> Option<&T> {
        self.value.as_ref()
    }

    /// What is known, to change it in place.
    pub(crate) const fn get_mut(&mut self) -> Option<&mut T> {
        self.value.as_mut()
    }

    /// How long ago the value arrived.
    pub(crate) fn age(&self) -> Option<Duration> {
        self.got.map(|got| got.elapsed())
    }

    /// Forgets the value, so that the next look starts from nothing.
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait<T: Send + 'static>(task: &mut Task<T>) {
        let until = Instant::now().checked_add(Duration::from_secs(5)).unwrap();
        while !task.poll() {
            assert!(Instant::now() < until, "nothing came");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_value_arrives_once_and_stays() {
        let mut task = Task::default();
        assert!(task.idle() && !task.running() && task.get().is_none());
        task.start(|| 6 * 7);
        assert!(task.running() && !task.idle());
        wait(&mut task);
        assert!(!task.poll(), "it arrives once");
        assert_eq!((task.get(), task.running()), (Some(&42), false));
    }

    #[test]
    fn the_old_value_stays_until_the_new_one_is_in() {
        let mut task = Task::default();
        task.start(|| 1);
        wait(&mut task);
        let (go, gone) = mpsc::channel::<()>();
        task.start(move || {
            let _ = gone.recv();
            2
        });
        assert!(!task.poll());
        assert_eq!(task.get(), Some(&1));
        drop(go);
        wait(&mut task);
        assert_eq!(task.get(), Some(&2));
    }

    #[test]
    fn a_fresh_value_is_not_looked_up_again() {
        let mut task = Task::default();
        assert!(task.refresh(Duration::from_secs(60), || 1));
        assert!(!task.refresh(Duration::from_secs(60), || 2));
        wait(&mut task);
        assert!(!task.refresh(Duration::from_secs(60), || 3));
        assert!(task.refresh(Duration::ZERO, || 4));
        wait(&mut task);
        assert_eq!(task.get(), Some(&4));
    }

    #[test]
    fn work_that_panics_ends_the_wait() {
        let mut task: Task<u8> = Task::default();
        task.start(|| panic!("on purpose"));
        wait(&mut task);
        assert!(!task.running() && task.get().is_none());
    }
}
