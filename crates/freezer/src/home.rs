//! Where things are, and small helpers everything else uses.

use std::{
    ffi::OsStr,
    fs,
    io::Write as _,
    os::unix::{
        ffi::OsStrExt as _,
        fs::{DirBuilderExt as _, PermissionsExt as _},
    },
    path::{Component, Path, PathBuf},
};

use color_eyre::eyre::{Result, WrapErr as _, bail, eyre};

/// The home directory and the places stockpot keeps its own files in it.
#[derive(Debug, Clone)]
pub(crate) struct Home {
    /// The home directory, without links in its path.
    pub dir: PathBuf,
    config: PathBuf,
    state: PathBuf,
    data: PathBuf,
}

impl Home {
    pub fn from_process() -> Result<Self> {
        let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let dir = var("HOME").ok_or_else(|| eyre!("HOME is not set"))?;
        let dir = dir.canonicalize().wrap_err_with(|| format!("looking at {}", dir.display()))?;
        let place = |name, default: &str| var(name).unwrap_or_else(|| dir.join(default));
        Ok(Self {
            config: place("XDG_CONFIG_HOME", ".config").join("stockpot"),
            state: place("XDG_STATE_HOME", ".local/state").join("stockpot"),
            data: place("XDG_DATA_HOME", ".local/share").join("stockpot"),
            dir,
        })
    }

    /// A home directory at `dir` with the usual places in it, for a test.
    #[cfg(test)]
    pub fn at(dir: &Path) -> Self {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        Self {
            config: dir.join(".config/stockpot"),
            state: dir.join(".local/state/stockpot"),
            data: dir.join(".local/share/stockpot"),
            dir,
        }
    }

    /// The choices remembered for next time.
    pub fn choices(&self) -> PathBuf {
        self.config.join("freeze.json")
    }

    /// The record of the last backup.
    pub fn record(&self) -> PathBuf {
        self.state.join("freeze.json")
    }

    /// Why the last try at a backup failed, while it is newer than the record.
    pub fn failed(&self) -> PathBuf {
        self.state.join("freeze-failed.json")
    }

    /// The restic that stockpot fetched, where the restock module keeps it.
    pub fn restic(&self) -> PathBuf {
        self.data.join("bin/restic")
    }

    /// A path someone typed: `~` is the home directory, anything else is
    /// taken from the current one.
    pub fn typed(&self, path: &Path) -> Result<PathBuf> {
        let path = match path.strip_prefix("~") {
            Ok(rest) => self.dir.join(rest),
            Err(_) => std::path::absolute(path)?,
        };
        Ok(resolve(&path))
    }

    /// A path for people: `~` for the home directory.
    pub fn show(&self, path: &Path) -> String {
        match path.strip_prefix(&self.dir) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }
}

/// `path` without `..` or links, as far as it exists.
fn resolve(path: &Path) -> PathBuf {
    let mut done = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                done.pop();
            }
            other => done.push(other),
        }
        if let Ok(real) = done.canonicalize() {
            done = real;
        }
    }
    done
}

/// Whether this name is an executable on `PATH`.
pub(crate) fn on_path(tool: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(tool)).find(|file| is_program(file))
}

/// Whether `file` can be run.
pub(crate) fn is_program(file: &Path) -> bool {
    file.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Makes a directory only this user can enter, with its parents.
pub(crate) fn private_dir(dir: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .wrap_err_with(|| format!("making {}", dir.display()))
}

/// Writes a file only this user can read, in one step.
pub(crate) fn write_private(file: &Path, text: &str) -> Result<()> {
    let dir = file.parent().ok_or_else(|| eyre!("{} has no directory", file.display()))?;
    private_dir(dir)?;
    let mut new = tempfile::NamedTempFile::new_in(dir)?;
    new.write_all(text.as_bytes())?;
    new.persist(file).wrap_err_with(|| format!("writing {}", file.display()))?;
    Ok(())
}

/// Prints a line. A reader that stopped reading must not stop a backup, and
/// the name of a file must not steer the terminal.
pub(crate) fn say(text: impl std::fmt::Display) {
    let _ = writeln!(std::io::stdout(), "{}", devup::plain(&text.to_string()));
}

/// One word for a command line someone may copy: in quotes when a shell
/// would read it as anything else.
pub(crate) fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._~-+=:,@%".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// `text` with a capital first letter, to start a sentence with.
pub(crate) fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

/// A size for people.
pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    #[expect(clippy::cast_precision_loss, reason = "one decimal is shown")]
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in UNITS {
        if value < 999.95 {
            break;
        }
        value /= 1000.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

/// One path as a restic pattern that matches it and nothing else, for a
/// pattern file: restic trims each line and expands `$NAME` in it. A byte that
/// is not UTF-8 matches any one character, for want of a way to write it.
pub(crate) fn pattern(path: &Path) -> String {
    let mut out = String::with_capacity(path.as_os_str().len());
    for chunk in path.as_os_str().as_bytes().utf8_chunks() {
        chunk.valid().chars().for_each(|c| spell(c, &mut out));
        out.extend(chunk.invalid().iter().map(|_| '?'));
    }
    out
}

fn spell(c: char, out: &mut String) {
    match c {
        '*' | '?' | '[' | '\\' => {
            out.push('\\');
            out.push(c);
        }
        '$' => out.push_str("$$"),
        // A line of its own, and trimmed at its end: match one character.
        // The last one is how restic lists a byte that is not UTF-8.
        '\n' | '\r' | char::REPLACEMENT_CHARACTER => out.push('?'),
        c if c.is_whitespace() => {
            out.push('[');
            out.push(c);
            out.push(']');
        }
        c => out.push(c),
    }
}

/// Writes patterns to a temporary file that goes away by itself.
pub(crate) fn pattern_file<'a>(
    paths: impl IntoIterator<Item = &'a PathBuf>,
) -> Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new()?;
    for path in paths {
        writeln!(file, "{}", pattern(path))?;
    }
    file.flush()?;
    Ok(file)
}

/// Writes paths to a temporary file, with a zero byte after each.
pub(crate) fn path_file(paths: &[PathBuf]) -> Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new()?;
    for path in paths {
        file.write_all(path.as_os_str().as_bytes())?;
        file.write_all(&[0])?;
    }
    file.flush()?;
    Ok(file)
}

/// `path` relative to the home directory, or why it cannot go in a backup.
pub(crate) fn within(home: &Home, path: &Path) -> Result<PathBuf> {
    match path.strip_prefix(&home.dir) {
        Ok(rest) if rest.as_os_str() != OsStr::new("") => Ok(rest.to_path_buf()),
        Ok(_) => bail!("name something in the home directory, not all of it"),
        Err(_) => {
            bail!("{} is outside the home directory, which is all this backs up", path.display())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_well() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(999), "999 B");
        assert_eq!(size(1500), "1.5 kB");
        assert_eq!(size(999_999), "1.0 MB");
        assert_eq!(size(30_000_000_000), "30.0 GB");
    }

    #[test]
    fn a_word_is_quoted_only_when_a_shell_needs_it() {
        assert_eq!(quoted("~/safe-1/a.b"), "~/safe-1/a.b");
        assert_eq!(quoted("My Notes"), "'My Notes'");
        assert_eq!(quoted("it's $HOME"), "'it'\\''s $HOME'");
        assert_eq!(quoted(""), "''");
    }

    #[test]
    fn a_pattern_matches_only_its_path() {
        let of = |p: &str| pattern(Path::new(p));
        assert_eq!(of("/h/a[1]*"), "/h/a\\[1]\\*");
        assert_eq!(of("/h/$HOME"), "/h/$$HOME");
        assert_eq!(of("/h/end "), "/h/end[ ]");
        assert_eq!(of("/h/two\nlines"), "/h/two?lines");
        assert_eq!(pattern(Path::new(OsStr::from_bytes(b"/h/caf\xe9/a"))), "/h/caf?/a");
    }
}
