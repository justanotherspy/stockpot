//! `stockpot hook <event>`: one Claude Code hook that feeds every tool.
//!
//! garlic keeps the time and may answer with a break nudge; shuck follows
//! the session into worktrees and re-checks CI after a push. A hook may never
//! cost a session anything, so every path exits 0 and stays quiet.

use std::io::Read;

/// Handle one event, with Claude Code's payload on stdin.
pub fn run(event: &str) {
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
