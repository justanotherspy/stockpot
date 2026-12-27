//! `stockpot ui` spells commands that live elsewhere. These hold its list
//! against what the commands say about themselves.
#![allow(clippy::unwrap_used, reason = "a test may fail")]

use std::{collections::BTreeSet, process::Command};

fn stockpot(args: &[&str]) -> (Option<i32>, String) {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_stockpot"))
        .args(args)
        .env("HOME", home.path())
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code(), String::from_utf8_lossy(&text).into_owned())
}

/// The commands on offer, each with its flags.
fn catalog() -> Vec<(Vec<String>, Vec<String>)> {
    let (code, text) = stockpot(&["ui", "--catalog"]);
    assert_eq!(code, Some(0), "{text}");
    let words = |text: &str| text.split_whitespace().map(str::to_owned).collect();
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(a, b)| (words(a), words(b)))
        .collect()
}

/// Whether a help text names a flag, with one dash or two.
fn names(help: &str, flag: &str) -> bool {
    let bare = flag.trim_start_matches('-');
    help.split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .any(|word| word.starts_with('-') && word.trim_start_matches('-') == bare)
}

#[test]
fn every_command_and_flag_on_offer_exists() {
    let catalog = catalog();
    assert!(catalog.len() > 40, "{}", catalog.len());
    for (words, flags) in catalog {
        let (flagged, bare): (Vec<_>, Vec<_>) =
            words.iter().partition(|word| word.starts_with('-'));
        let mut args: Vec<&str> = bare.iter().map(|word| word.as_str()).collect();
        // The monitor's commands share one help text.
        if let ["shuck", "monitor", ..] = args.as_slice() {
            args.truncate(2);
        }
        args.push("--help");
        // Not every tool exits 0 after its help.
        let (_, help) = stockpot(&args);
        assert!(help.contains("Usage"), "{args:?}\n{help}");
        for flag in flagged.iter().map(|flag| flag.as_str()).chain(flags.iter().map(String::as_str))
        {
            assert!(names(&help, flag), "{words:?} has no {flag}\n{help}");
        }
    }
}

/// The subcommands a clap help text lists.
fn listed(args: &[&str]) -> BTreeSet<String> {
    let (_, help) = stockpot(args);
    let commands = help.split("Commands:\n").nth(1).unwrap().split("\n\n").next().unwrap();
    commands
        .lines()
        .filter(|line| line.starts_with("  ") && !line.starts_with("   "))
        .filter_map(|line| line.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn no_command_is_left_out() {
    let catalog = catalog();
    let offered = |tool: &[&str], name: &str| {
        catalog.iter().any(|(words, _)| {
            words
                .iter()
                .map(String::as_str)
                .take(tool.len() + 1)
                .eq(tool.iter().copied().chain([name]))
        })
    };
    // For Claude Code and scripts, about the version, or the screen itself.
    for (tool, not_for_people) in [
        (&[][..], &["board", "ui", "line", "hook", "mcp"][..]),
        (&["garlic"], &["version", "statusline", "hook"]),
        (&["garnish"], &["render"]),
        (&["garnish", "config"], &[]),
        (&["garnish", "skills"], &[]),
        // One line for a script, and the lists a bare `wear`, `colour` or
        // `manner` prints as well.
        (&["sous"], &["say", "face", "hats", "colours", "manners"]),
    ] {
        let mut args = tool.to_vec();
        args.push("--help");
        for name in listed(&args) {
            let known = name == "help" || not_for_people.contains(&name.as_str());
            assert!(known || offered(tool, &name), "{tool:?} {name} is missing from the screen");
        }
    }
}

/// A script that calls `stockpot` alone still gets text.
#[test]
fn without_a_terminal_there_is_no_screen() {
    let (code, text) = stockpot(&["ui", "nope"]);
    assert_eq!(code, Some(2));
    assert!(text.contains("no tab called nope"), "{text}");
    let (code, text) = stockpot(&["ui"]);
    assert_eq!(code, Some(2));
    assert!(text.contains("needs a terminal"), "{text}");
}
