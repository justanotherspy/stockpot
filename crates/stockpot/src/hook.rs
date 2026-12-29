//! `stockpot hook <event>`: one Claude Code hook that feeds every tool.
//!
//! garlic keeps the time and may answer with a break nudge; shuck follows
//! the session into worktrees and re-checks CI after a push. A hook may never
//! cost a session anything, so every path exits 0 and stays quiet.

use std::io::{Read, Write};

/// Debug builds only: set to `1`, the hook panics once its guard is in
/// place, so that leaving with 0 can be tried through the binary.
const TEST_PANIC_ENV: &str = "STOCKPOT_TEST_PANIC";

/// Handle one event, with Claude Code's payload on stdin.
pub(crate) fn run(event: &str) {
    leave_quietly_on_a_panic();
    test_panic();
    let mut bytes = Vec::new();
    // No payload is still an event worth counting.
    let _ = std::io::stdin().read_to_end(&mut bytes);
    let payload = String::from_utf8_lossy(&bytes);
    let mut out = std::io::stdout().lock();
    match event {
        "post-tool-use" => {
            shuck_monitor::hook::run_hook(event, &mut payload.as_bytes(), &mut out);
        }
        // Following the tree from the start is what gives the status line a CI
        // verdict. The monitor has nothing to say here.
        "watch" | "session-start" => {
            let mut nowhere = std::io::sink();
            shuck_monitor::hook::run_hook("follow", &mut payload.as_bytes(), &mut nowhere);
            if event == "session-start" {
                garlic::cli::hook_from_str(event, &payload, &mut out);
            }
        }
        _ => {
            garlic::cli::hook_from_str(event, &payload, &mut out);
        }
    }
}

/// Make a panic end the hook with status 0.
///
/// The release build aborts on a panic, and an aborted hook is one Claude
/// Code reports to the session. The reason goes to stderr, which a hook that
/// exits 0 does not show.
fn leave_quietly_on_a_panic() {
    std::panic::set_hook(Box::new(|info| {
        let _ = writeln!(std::io::stderr(), "stockpot hook: {info}");
        // Leaving with 0 from inside the panic is the whole point of this hook.
        #[allow(clippy::exit)]
        std::process::exit(0);
    }));
}

/// The [`TEST_PANIC_ENV`] switch: a panic is its whole job, and a release
/// build compiles it out.
fn test_panic() {
    let armed =
        cfg!(debug_assertions) && std::env::var_os(TEST_PANIC_ENV).is_some_and(|v| v == "1");
    assert!(!armed, "{TEST_PANIC_ENV} is set");
}
