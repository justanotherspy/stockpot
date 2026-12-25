//! Ctrl-C. The terminal sends SIGINT to the whole foreground group, so the
//! child gets it too. devup must outlive the child, then stop the run, even
//! when the child traps the signal and exits as if nothing happened.

use std::{
    process::ExitStatus,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// The exit code of an interrupted run.
pub const EXIT: i32 = 130;

/// Records whether SIGINT has arrived since [`Interrupt::watch`].
#[derive(Debug, Clone, Default)]
pub struct Interrupt(Arc<AtomicBool>);

impl Interrupt {
    /// Catches SIGINT from here on. When no handler can be installed the
    /// signal keeps its default action, which also stops the run.
    pub fn watch() -> Self {
        let interrupt = Self::default();
        let flag = Arc::clone(&interrupt.0);
        let (ready, installed) = mpsc::channel();
        thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build()
            else {
                return;
            };
            runtime.block_on(async {
                let Ok(mut signals) = listen() else { return };
                // The receiver only waits for the handler to be in place.
                let _ = ready.send(());
                while signals.recv().await.is_some() {
                    flag.store(true, Ordering::SeqCst);
                }
            });
        });
        // An error means the thread gave up, there is nothing to wait for.
        let _ = installed.recv();
        interrupt
    }

    /// Whether SIGINT has arrived.
    pub fn seen(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Whether the run must stop after a child ended with `status`.
    pub fn stops_after(&self, status: ExitStatus) -> bool {
        if killed_by_interrupt(status) || status.code() == Some(EXIT) {
            return true;
        }
        if !status.success() {
            // The child may have died of the same signal a moment before the
            // watching thread got to record it.
            thread::sleep(Duration::from_millis(20));
        }
        self.seen()
    }
}

/// The stream of SIGINTs.
#[cfg(unix)]
fn listen() -> std::io::Result<tokio::signal::unix::Signal> {
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
}

/// The stream of Ctrl-C events.
#[cfg(windows)]
fn listen() -> std::io::Result<tokio::signal::windows::CtrlC> {
    tokio::signal::windows::ctrl_c()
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
