//! `stockpot doctor`: is everything wired, and what to do when it is not.

use std::{path::PathBuf, process::ExitCode, time::Duration};

use crate::{TOOLS, setup, snapshot, summary::Paint};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Good,
    /// Works, but something is left out.
    Note,
    Bad,
}

/// Print every check. The exit code is 1 when something is broken.
pub fn run() -> ExitCode {
    use std::io::{IsTerminal as _, Write as _};
    let paint = Paint(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    let mut broken = false;
    for (mark, what, detail) in checks() {
        let mark = match mark {
            Mark::Good => paint.green("✓"),
            Mark::Note => paint.yellow("·"),
            Mark::Bad => {
                broken = true;
                paint.red("✗")
            }
        };
        // A reader that stopped reading is not a failure.
        let _ = writeln!(std::io::stdout(), "{mark} {what:<12} {detail}");
    }
    ExitCode::from(u8::from(broken))
}

/// Every check: how it went, what of, and the details.
pub fn checks() -> Vec<(Mark, &'static str, String)> {
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).unwrap_or_default();
    let mut all = vec![(
        Mark::Good,
        "binary",
        format!("stockpot {} at {}", env!("CARGO_PKG_VERSION"), exe.display()),
    )];

    let path = std::env::var_os("PATH").unwrap_or_default();
    let first = |name: &str| -> Option<PathBuf> {
        std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
    };
    for tool in TOOLS {
        all.push(match first(tool) {
            Some(p) if p.canonicalize().is_ok_and(|p| p == exe) => {
                (Mark::Good, tool, format!("{} is this binary", p.display()))
            }
            Some(p) => (
                Mark::Note,
                tool,
                format!("{} is another program (stockpot link --force replaces it)", p.display()),
            ),
            None => (Mark::Note, tool, format!("not on PATH by name (stockpot {tool} works)")),
        });
    }

    all.push(match setup::default_path().and_then(|p| Ok((setup::read(&p)?, p))) {
        Err(e) => (Mark::Bad, "settings", format!("{e:#}")),
        Ok((settings, path)) => match setup::wiring(&settings) {
            (Some(line), 0)
                if line.contains("stockpot") && !setup::hooks_from_plugin(&settings) =>
            {
                (
                    Mark::Note,
                    "settings",
                    "the status line is wired, but no hooks are, so no time is counted (stockpot \
                 setup wires them)"
                        .into(),
                )
            }
            (Some(line), hooks) if line.contains("stockpot") => (
                Mark::Good,
                "settings",
                format!("status line and {hooks} hook(s) wired in {}", path.display()),
            ),
            (line, hooks) => (
                Mark::Note,
                "settings",
                format!(
                    "the status line runs {}, {hooks} hook(s) wired (stockpot setup wires them)",
                    line.unwrap_or_else(|| "nothing".into())
                ),
            ),
        },
    });

    let token = ["GITHUB_TOKEN", "GH_TOKEN"]
        .into_iter()
        .find(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()));
    all.push(match token {
        Some(key) => (Mark::Good, "github", format!("token from {key}")),
        None => {
            let mut gh = std::process::Command::new("gh");
            gh.args(["auth", "token", "--hostname", "github.com"]);
            match snapshot::output_within(&mut gh, Duration::from_secs(5)) {
                Ok((0, _)) => (Mark::Good, "github", "token from gh".into()),
                _ => (
                    Mark::Bad,
                    "github",
                    "no token: set GITHUB_TOKEN or run gh auth login (shuck needs one)".into(),
                ),
            }
        }
    });
    all.push(match first("hey") {
        Some(_) => (Mark::Good, "mail", "hey is installed".into()),
        None => (Mark::Note, "mail", "hey is not installed, so the Imbox count is left out".into()),
    });
    let backup = freezer::backup();
    all.push((if backup.recent { Mark::Good } else { Mark::Note }, "backup", backup.detail));
    all.push(match devup::plan() {
        _ if !devup::supported() => (Mark::Note, "toolchain", "restock is only for Pop!_OS".into()),
        Ok(items) => (Mark::Good, "toolchain", format!("{} modules in the manifest", items.len())),
        Err(e) => (Mark::Bad, "toolchain", format!("{e:#}")),
    });
    all
}
