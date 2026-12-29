//! The few things the screen remembers between visits: whether the welcome
//! was read, the theme, and whether things move.
//!
//! They live under `$XDG_STATE_HOME/stockpot` (or `~/.local/state/stockpot`).
//! Nothing here is ever a reason to stop: a file that cannot be read or
//! written means the next visit starts as the first one did.

use std::path::{Path, PathBuf};

/// The directory of the screen's own files.
fn home() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("stockpot"))
}

fn read(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name)).ok()
}

fn write(dir: &Path, name: &str, text: &str) {
    // Failing to remember is no harm.
    let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(dir.join(name), text));
}

fn look_from(text: &str) -> (String, bool) {
    let mut words = text.split_whitespace();
    (words.next().unwrap_or_default().to_owned(), words.next() != Some("still"))
}

/// Whether nobody has seen the welcome yet.
pub(super) fn is_new() -> bool {
    home().is_some_and(|dir| !dir.join("welcomed").exists())
}

/// The welcome was read.
pub(super) fn welcomed() {
    if let Some(dir) = home() {
        write(&dir, "welcomed", "");
    }
}

/// The theme's name, and whether things move, as they were left.
pub(super) fn look() -> (String, bool) {
    look_from(&home().and_then(|dir| read(&dir, "look")).unwrap_or_default())
}

/// Keeps the theme and the motion for the next visit.
pub(super) fn keep_look(theme: &str, motion: bool) {
    if let Some(dir) = home() {
        write(&dir, "look", &format!("{theme} {}\n", if motion { "moving" } else { "still" }));
    }
}

/// A value a page wants back next time, under a name of its own.
pub(super) fn get(name: &str) -> Option<String> {
    let text = read(&home()?, name)?;
    Some(text.trim_end_matches('\n').to_owned())
}

/// Keeps a value under `name`. Names are plain words: anything else is not kept.
pub(super) fn set(name: &str, text: &str) {
    let plain = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
        && !name.starts_with('.');
    if plain && let Some(dir) = home() {
        write(&dir, name, &format!("{text}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_is_a_theme_and_whether_things_move() {
        assert_eq!(look_from(""), (String::new(), true));
        assert_eq!(look_from("dusk moving\n"), ("dusk".to_owned(), true));
        assert_eq!(look_from("paper still\n"), ("paper".to_owned(), false));
        assert_eq!(look_from("paper"), ("paper".to_owned(), true));
    }

    #[test]
    fn what_is_written_is_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("not/there/yet");
        assert_eq!(read(&deep, "look"), None);
        write(&deep, "look", "dusk still\n");
        assert_eq!(read(&deep, "look").as_deref(), Some("dusk still\n"));
    }
}
