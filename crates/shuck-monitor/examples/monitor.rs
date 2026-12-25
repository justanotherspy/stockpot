//! Runs `shuck monitor` on its own, for checking it end to end:
//! `monitor [shuck] [monitor] <args>`.

use std::ffi::OsString;

fn main() {
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    for word in ["shuck", "monitor"] {
        if args.first().is_some_and(|a| a == word) {
            args.remove(0);
        }
    }
    std::process::exit(shuck_monitor::cli::run(args));
}
