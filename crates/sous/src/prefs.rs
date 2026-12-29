//! The one file a sous keeps: what its person chose for it, and the day they
//! met. What kind of sous it is does not go in, so no edit can change that.
//!
//! Reading forgives everything: a missing file, a broken one or a value that
//! means nothing all read as "not chosen". Writing forgives nothing: a file
//! that is not a JSON object is left exactly as it is.

use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

use color_eyre::{
    Result,
    eyre::{WrapErr as _, bail, eyre},
};
use jiff::civil::Date;
use serde_json::{Map, Value};

use crate::{
    dress::{Choice, Colour, Eyes, Hat, Manner},
    text::{plain, tidy_name},
};

/// The file's name, inside stockpot's configuration directory.
pub const FILE: &str = "sous.json";

/// More than this and it is not our file.
const LIMIT: u64 = 64 * 1024;

/// Where the file is: `${XDG_CONFIG_HOME:-~/.config}/stockpot/sous.json`, the
/// directory the rest of stockpot keeps its settings in. `None` when there is
/// no home to put it under.
pub fn file(var: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|path| path.is_absolute());
    let config = absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".config")))?;
    Some(config.join("stockpot").join(FILE))
}

/// One thing the file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// What it is called.
    Name,
    /// What it wears.
    Hat,
    /// What colour it is.
    Colour,
    /// What its eyes look like.
    Eyes,
    /// How it talks.
    Manner,
    /// The day it was first seen.
    Born,
}

impl Key {
    /// The key as the file spells it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Hat => "hat",
            Self::Colour => "colour",
            Self::Eyes => "eyes",
            Self::Manner => "manner",
            Self::Born => "born",
        }
    }
}

/// What the file says. `None` is "not chosen": the sous keeps what it was
/// born with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prefs {
    /// A name, already made safe to print.
    pub name: Option<String>,
    /// A hat.
    pub hat: Option<Hat>,
    /// A colour.
    pub colour: Option<Colour>,
    /// A kind of eyes.
    pub eyes: Option<Eyes>,
    /// A manner.
    pub manner: Option<Manner>,
    /// The day it was first seen.
    pub born: Option<Date>,
}

impl Prefs {
    /// What `file` says, or nothing chosen when it cannot be read. One small
    /// read, and never an error: this is what a status line calls.
    #[must_use]
    pub fn read(file: &Path) -> Self {
        text(file).map_or_default(|text| Self::parse(&text))
    }

    /// What the file's `text` says, for a caller that reads the file its own
    /// way. As forgiving as [`Prefs::read`]: text that is not a JSON object
    /// chooses nothing.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        serde_json::from_str::<Value>(text)
            .ok()
            .and_then(|value| value.as_object().map(Self::of))
            .unwrap_or_default()
    }

    /// The choices in `table`. A value that means nothing is not a choice.
    fn of(table: &Map<String, Value>) -> Self {
        let word = |key: Key| table.get(key.name()).and_then(Value::as_str);
        Self {
            name: word(Key::Name).and_then(tidy_name),
            hat: word(Key::Hat).and_then(Hat::named),
            colour: word(Key::Colour).and_then(Colour::named),
            eyes: word(Key::Eyes).and_then(Eyes::named),
            manner: word(Key::Manner).and_then(Manner::named),
            born: word(Key::Born).and_then(|day| day.trim().parse().ok()),
        }
    }
}

/// The text of `file`, if it is an ordinary file of a sensible size.
fn text(file: &Path) -> Option<String> {
    let about = fs::metadata(file).ok()?;
    (about.is_file() && about.len() <= LIMIT).then(|| fs::read_to_string(file).ok())?
}

/// The file's table as it stands, to be changed and written back. A missing
/// or empty file is an empty table; anything else that is not a JSON object
/// is an error, and the file is not touched.
fn table(file: &Path) -> Result<Map<String, Value>> {
    let shown = plain(&file.display().to_string());
    let refuse = || {
        eyre!(
            "{shown} is not a JSON object, so it was left alone. Mend it or move it away, then try again."
        )
    };
    match fs::metadata(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(error).wrap_err_with(|| format!("could not look at {shown}")),
        Ok(about) if !about.is_file() || about.len() > LIMIT => return Err(refuse()),
        Ok(_) => {}
    }
    let text = fs::read_to_string(file).wrap_err_with(|| format!("could not read {shown}"))?;
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(&text) {
        Ok(Value::Object(table)) => Ok(table),
        _ => Err(refuse()),
    }
}

/// Sets each key to its value in `file`, or takes the key out for `None`.
/// Everything else in the file stays as it is.
///
/// # Errors
///
/// When the file is there and is not a JSON object, or cannot be written. In
/// both cases the file is as it was.
pub fn keep(file: &Path, changes: &[(Key, Option<&str>)]) -> Result<()> {
    let mut table = table(file)?;
    for (key, value) in changes {
        match value {
            Some(value) => table.insert(key.name().to_owned(), Value::from(*value)),
            None => table.shift_remove(key.name()),
        };
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(table))?;
    text.push('\n');
    replace(file, &text)
}

/// Writes `text` beside `file` and renames it into place, so that the file is
/// either the old one or the new one and never half of either.
fn replace(file: &Path, text: &str) -> Result<()> {
    let shown = plain(&file.display().to_string());
    let Some(dir) = file.parent() else { bail!("{shown} has no directory to write it in") };
    fs::create_dir_all(dir)
        .wrap_err_with(|| format!("could not make the directory for {shown}"))?;
    let temp = dir.join(format!(".{FILE}.{}.tmp", std::process::id()));
    let written = (|| -> io::Result<()> {
        // A stale one of ours from a run that died is in the way of `create_new`.
        match fs::remove_file(&temp) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        out.write_all(text.as_bytes())?;
        if let Ok(about) = fs::metadata(file) {
            out.set_permissions(about.permissions())?;
        }
        out.sync_all()?;
        fs::rename(&temp, file)
    })();
    if written.is_err() {
        // Best effort: there may be nothing to remove.
        let _ = fs::remove_file(&temp);
    }
    written.wrap_err_with(|| format!("could not write {shown}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| (*value).to_owned())
    }

    #[test]
    fn the_file_is_under_stockpots_config_directory() {
        let xdg = var(&[("XDG_CONFIG_HOME", "/x/cfg"), ("HOME", "/home/cook")]);
        assert_eq!(file(&xdg), Some(PathBuf::from("/x/cfg/stockpot/sous.json")));
        let home = var(&[("HOME", "/home/cook")]);
        assert_eq!(file(&home), Some(PathBuf::from("/home/cook/.config/stockpot/sous.json")));
        // A path that is not absolute is nobody's directory.
        let loose = var(&[("XDG_CONFIG_HOME", "cfg"), ("HOME", "/home/cook")]);
        assert_eq!(file(&loose), Some(PathBuf::from("/home/cook/.config/stockpot/sous.json")));
        assert_eq!(file(&var(&[("HOME", "relative")])), None);
        assert_eq!(file(&var(&[])), None);
    }

    #[test]
    fn what_is_kept_is_read_back_and_the_rest_of_the_file_stays() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("stockpot").join(FILE);
        assert_eq!(Prefs::read(&file), Prefs::default());

        keep(&file, &[(Key::Hat, Some("toque")), (Key::Born, Some("2026-12-27"))]).unwrap();
        keep(&file, &[(Key::Name, Some("Roux")), (Key::Manner, Some("dry"))]).unwrap();
        let read = Prefs::read(&file);
        assert_eq!(read.hat, Some(Hat::Toque));
        assert_eq!(read.name.as_deref(), Some("Roux"));
        assert_eq!(read.manner, Some(Manner::Dry));
        assert_eq!(read.born, Some(Date::constant(2026, 12, 27)));
        assert_eq!(read.colour, None);

        // A key somebody else put there is not ours to drop.
        let mut text = fs::read_to_string(&file).unwrap();
        text = text.replacen('{', "{\n  \"later\": [1, 2],", 1);
        fs::write(&file, text).unwrap();
        keep(&file, &[(Key::Hat, None)]).unwrap();
        let after = fs::read_to_string(&file).unwrap();
        assert!(after.contains("\"later\"") && !after.contains("\"hat\""), "{after}");
        assert!(after.ends_with("}\n"));
        assert_eq!(Prefs::read(&file).hat, None);
        // Nothing of the writing is left lying about.
        let left: Vec<_> = fs::read_dir(file.parent().unwrap()).unwrap().flatten().collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn values_that_mean_nothing_are_not_choices() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        fs::write(
            &file,
            r#"{"name": "\u001b[31m  Evil\u0007  ", "hat": "crown", "colour": 7, "eyes": "WIDE",
                "manner": null, "born": "yesterday", "rarity": "legendary", "species": "pot"}"#,
        )
        .unwrap();
        let read = Prefs::read(&file);
        assert_eq!(read.name.as_deref(), Some("[31m Evil"));
        assert_eq!((read.hat, read.colour, read.manner, read.born), (None, None, None, None));
        assert_eq!(read.eyes, Some(Eyes::Wide));
    }

    #[test]
    fn a_file_that_does_not_parse_reads_as_nothing_and_is_never_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        for broken in ["{ not json", "[1, 2]", "\"a string\""] {
            fs::write(&file, broken).unwrap();
            assert_eq!(Prefs::read(&file), Prefs::default());
            let error = keep(&file, &[(Key::Hat, Some("lid"))]).unwrap_err();
            assert!(error.to_string().contains("left alone"), "{error}");
            assert_eq!(fs::read_to_string(&file).unwrap(), broken);
        }
        // An empty file is only a file nobody has written to yet.
        fs::write(&file, "  \n").unwrap();
        keep(&file, &[(Key::Hat, Some("lid"))]).unwrap();
        assert_eq!(Prefs::read(&file).hat, Some(Hat::Lid));
        // A directory where the file should be is refused too.
        let taken = dir.path().join("taken");
        fs::create_dir(&taken).unwrap();
        assert!(keep(&taken, &[(Key::Hat, Some("lid"))]).is_err());
        assert_eq!(Prefs::read(&taken), Prefs::default());
    }

    #[test]
    fn a_file_too_big_to_be_ours_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        let big = format!("{{\"hat\": \"lid\", \"pad\": \"{}\"}}", "x".repeat(70_000));
        fs::write(&file, &big).unwrap();
        assert_eq!(Prefs::read(&file), Prefs::default());
        assert!(keep(&file, &[(Key::Hat, Some("toque"))]).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), big);
    }

    #[cfg(unix)]
    #[test]
    fn the_files_mode_is_kept() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        fs::write(&file, "{}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        keep(&file, &[(Key::Eyes, Some("dot"))]).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Prefs::read(&file).eyes, Some(Eyes::Dot));
    }
}
