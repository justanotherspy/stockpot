//! Ctrl-C. The terminal sends SIGINT to the whole foreground group, so the
//! child gets it too. devup must outlive the child, then stop the run, even
//! when the child traps the signal and exits as if nothing happened.

use std::{
    process::ExitStatus,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use signal_hook::{consts::SIGINT, flag};

/// The exit code of an interrupted run.
pub(crate) const EXIT: i32 = 130;

/// Records whether SIGINT has arrived since [`Interrupt::watch`].
#[derive(Debug, Clone, Default)]
pub(crate) struct Interrupt(Arc<AtomicBool>);

impl Interrupt {
    /// Catches SIGINT from here on. When no handler can be installed the
    /// signal keeps its default action, which also stops the run.
    ///
    /// The handler itself sets the flag. The whole group is signalled at once,
    /// so by the time a child has reacted and been waited for, the flag is up.
    /// A second thread told by the handler could still be on its way there.
    pub(crate) fn watch() -> Self {
        let interrupt = Self::default();
        let _ = flag::register(SIGINT, Arc::clone(&interrupt.0));
        interrupt
    }

    /// Whether SIGINT has arrived.
    pub(crate) fn seen(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Whether the run must stop after a child ended with `status`.
    pub(crate) fn stops_after(&self, status: ExitStatus) -> bool {
        killed_by_interrupt(status) || status.code() == Some(EXIT) || self.seen()
    }
}

/// Whether the child died of SIGINT.
#[cfg(unix)]
fn killed_by_interrupt(status: ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    status.signal() == Some(2)
}

/// Whether the child died of SIGINT: never, without signals.
#[cfg(not(unix))]
fn killed_by_interrupt(_status: ExitStatus) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_is_up_as_soon_as_the_signal_has_been_handled() {
        let interrupt = Interrupt::watch();
        assert!(!interrupt.seen());
        signal_hook::low_level::raise(SIGINT).unwrap();
        assert!(interrupt.seen());
    }
}
