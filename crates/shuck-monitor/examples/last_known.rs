//! Prints what a status line would read for a directory, and what it cost.

use std::{io::Write as _, path::PathBuf, time::Instant};

fn main() {
    let dir = std::env::args_os().nth(1).map_or_else(|| PathBuf::from("."), PathBuf::from);
    let started = Instant::now();
    let standing = shuck_monitor::last_known(&dir);
    let cost = started.elapsed();
    let _ = writeln!(std::io::stdout(), "{standing:#?}\n{cost:?}");
}
