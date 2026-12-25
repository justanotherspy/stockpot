//! Runs [`devup::run`] as a process of its own, for the integration tests.

fn main() {
    let code = devup::run(std::env::args_os().collect());
    std::process::exit(code);
}
