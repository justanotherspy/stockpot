//! The sous itself: what the machine chose and what its person chose, put
//! together, with the few things a drawer asks of it.
//!
//! Everything here is cheap. [`Place::here`] reads the machine's id and
//! [`Sous::load`] reads one small file; the rest is arithmetic on what they
//! found, so a status line can ask every second.

use std::path::PathBuf;

use color_eyre::{Result, eyre::eyre};
use jiff::{Zoned, civil::Date};

use crate::{
    dress::{Colour, Eyes, Hat, Manner},
    kind::Traits,
    lines,
    mood::{Facts, Frame, Mood},
    prefs::{self, Key, Prefs},
    seed::Seed,
    sprite,
    status::Strain,
};

/// Where a sous lives: the machine's seed and the file its person's choices
/// are in.
#[derive(Debug, Clone)]
pub struct Place {
    /// The machine's seed.
    pub seed: Seed,
    /// The file, when there is a home directory to keep one in.
    pub file: Option<PathBuf>,
}

impl Place {
    /// This machine, from the real environment: `SOUS_SEED` or the machine's
    /// id, and `XDG_CONFIG_HOME` or `HOME`.
    #[must_use]
    pub fn here() -> Self {
        Self { seed: Seed::here(), file: prefs::file(&|name| std::env::var(name).ok()) }
    }

    /// A place of the caller's choosing, for tests.
    pub fn at(seed: Seed, file: impl Into<PathBuf>) -> Self {
        Self { seed, file: Some(file.into()) }
    }

    /// The file, or why there is none to write to.
    fn file(&self) -> Result<&PathBuf> {
        self.file.as_ref().ok_or_else(|| {
            eyre!("there is no home directory to keep the sous's choices in (HOME is not set)")
        })
    }

    /// Keeps one choice, or forgets it for `None`. The file is written
    /// through a temporary one and renamed into place.
    ///
    /// # Errors
    ///
    /// When there is nowhere to write, or the file is there and is not ours
    /// to rewrite. Nothing is changed then.
    pub fn keep(&self, key: Key, value: Option<&str>) -> Result<()> {
        prefs::keep(self.file()?, &[(key, value)])
    }

    /// Keeps today as the birthday if none is kept yet. Says whether it did.
    ///
    /// # Errors
    ///
    /// As [`Place::keep`].
    pub fn meet(&self, today: &Today) -> Result<bool> {
        let file = self.file()?;
        if Prefs::read(file).born.is_some() {
            return Ok(false);
        }
        prefs::keep(file, &[(Key::Born, Some(&today.date.to_string()))])?;
        Ok(true)
    }
}

/// The day and the hour, where the person is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Today {
    /// The date.
    pub date: Date,
    /// The hour, 0 to 23.
    pub hour: u8,
}

impl Today {
    /// Now, by the machine's clock and time zone.
    #[must_use]
    pub fn now() -> Self {
        let now = Zoned::now();
        Self { date: now.date(), hour: u8::try_from(now.hour()).unwrap_or(0) }
    }

    /// A moment of the caller's choosing.
    #[must_use]
    pub const fn at(date: Date, hour: u8) -> Self {
        Self { date, hour }
    }

    /// The date as a count of days, which is all a line is picked by.
    #[must_use]
    pub fn day(&self) -> i64 {
        days_between(Date::constant(1970, 1, 1), self.date)
    }
}

/// Whole days from `from` to `to`, negative when `to` is the earlier.
fn days_between(from: Date, to: Date) -> i64 {
    to.since(from).map_or(0, |span| i64::from(span.get_days()))
}

/// Rows of text and the colour to draw them in. There are no terminal codes
/// in the rows: the drawer turns the colour's name into a colour of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drawing {
    /// The rows, top first.
    pub lines: Vec<String>,
    /// The colour of all of it.
    pub colour: Colour,
}

/// A sous, as it is today.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sous {
    seed: Seed,
    /// What the machine chose. It cannot be changed.
    pub traits: Traits,
    /// What it is called.
    pub name: String,
    /// What it wears.
    pub hat: Hat,
    /// What colour it is.
    pub colour: Colour,
    /// What its eyes look like.
    pub eyes: Eyes,
    /// How it talks.
    pub manner: Manner,
    /// The day it was first seen, once that has been kept.
    pub born: Option<Date>,
}

impl Sous {
    /// The sous of `place`: one small file read, and never an error. A file
    /// that is missing or broken gives the sous as it was born.
    pub fn load(place: &Place) -> Self {
        let prefs = place.file.as_deref().map_or_default(Prefs::read);
        Self::of(place.seed, prefs)
    }

    /// The sous a seed and a set of choices make.
    #[must_use]
    pub fn of(seed: Seed, prefs: Prefs) -> Self {
        let traits = Traits::of(&seed);
        Self {
            seed,
            traits,
            name: prefs.name.unwrap_or_else(|| traits.name.to_owned()),
            hat: prefs.hat.unwrap_or(Hat::None),
            colour: prefs.colour.unwrap_or(traits.colour),
            eyes: prefs.eyes.unwrap_or(traits.eyes),
            manner: prefs.manner.unwrap_or(Manner::Warm),
            born: prefs.born,
        }
    }

    /// The sprite: [`sprite::HEIGHT`] rows of [`sprite::WIDTH`] columns.
    #[must_use]
    pub fn sprite(&self, frame: Frame) -> Drawing {
        let lines =
            sprite::sprite(self.traits.species, self.hat, self.eyes, frame, self.traits.copper);
        Drawing { lines, colour: self.colour }
    }

    /// The face: one row of at most [`sprite::FACE_WIDTH`] columns.
    #[must_use]
    pub fn face(&self, frame: Frame) -> Drawing {
        Drawing {
            lines: vec![sprite::face(self.traits.species, self.eyes, frame)],
            colour: self.colour,
        }
    }

    /// How it feels about the day it is told of.
    #[must_use]
    pub fn mood(&self, facts: &Facts) -> Mood {
        Mood::of(facts)
    }

    /// What it has to say in `mood` at this time of `today`, in its own
    /// manner. Empty for a quiet sous. The same moment gives the same line.
    #[must_use]
    pub fn line(&self, mood: Mood, today: &Today) -> &'static str {
        lines::line(&self.seed, self.manner, mood, today.day(), lines::turn(today.hour))
    }

    /// What it has to say about a `strain` on a session, picked as
    /// [`Sous::line`] picks one for a mood. Empty for a quiet sous.
    #[must_use]
    pub fn said_of(&self, strain: Strain, today: &Today) -> &'static str {
        strain.line(&self.seed, self.manner, today.day(), lines::turn(today.hour))
    }

    /// What it makes of today's pot.
    #[must_use]
    pub fn verdict(&self, today: &Today) -> &'static str {
        lines::verdict(&self.seed, today.day())
    }

    /// Which day together `today` is: 1 on its birthday, and 1 until a
    /// birthday is kept.
    #[must_use]
    pub fn day(&self, today: &Today) -> i64 {
        self.born.map_or(1, |born| days_between(born, today.date).saturating_add(1).max(1))
    }

    /// Whether today is its birthday, a year or more on.
    #[must_use]
    pub fn birthday(&self, today: &Today) -> bool {
        self.born.is_some_and(|born| {
            born.year() < today.date.year()
                && born.month() == today.date.month()
                && born.day() == today.date.day()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dress::Choice,
        sprite::{FACE_WIDTH, HEIGHT, WIDTH},
        text::cells,
    };

    fn day(year: i16, month: i8, day: i8) -> Today {
        Today::at(Date::constant(year, month, day), 13)
    }

    #[test]
    fn a_sous_is_its_machine_until_its_person_dresses_it() {
        let dir = tempfile::tempdir().unwrap();
        let place = Place::at(Seed::of("galley"), dir.path().join("stockpot").join("sous.json"));
        let born = Sous::load(&place);
        assert_eq!(born.name, born.traits.name);
        assert_eq!((born.hat, born.manner, born.born), (Hat::None, Manner::Warm, None));
        assert_eq!((born.colour, born.eyes), (born.traits.colour, born.traits.eyes));

        place.keep(Key::Name, Some("Roux")).unwrap();
        place.keep(Key::Hat, Some("lid")).unwrap();
        place.keep(Key::Colour, Some("plum")).unwrap();
        let dressed = Sous::load(&place);
        assert_eq!(
            (dressed.name.as_str(), dressed.hat, dressed.colour),
            ("Roux", Hat::Lid, Colour::Plum)
        );
        // What the machine chose is what it was.
        assert_eq!(dressed.traits, born.traits);

        place.keep(Key::Name, None).unwrap();
        assert_eq!(Sous::load(&place).name, born.traits.name);
    }

    #[test]
    fn no_edit_of_the_file_changes_what_the_machine_chose() {
        let dir = tempfile::tempdir().unwrap();
        let place = Place::at(Seed::of("galley"), dir.path().join("sous.json"));
        let before = Sous::load(&place).traits;
        std::fs::write(
            dir.path().join("sous.json"),
            r#"{"rarity": "legendary", "species": "pan", "copper": true, "stats": [100,100,100,100,100], "seed": "x"}"#,
        )
        .unwrap();
        assert_eq!(Sous::load(&place).traits, before);
    }

    #[test]
    fn the_birthday_is_kept_once_and_the_days_are_counted_from_it() {
        let dir = tempfile::tempdir().unwrap();
        let place = Place::at(Seed::of("galley"), dir.path().join("sous.json"));
        assert_eq!(Sous::load(&place).day(&day(2026, 12, 27)), 1);
        assert!(place.meet(&day(2026, 12, 27)).unwrap());
        assert!(!place.meet(&day(2026, 12, 30)).unwrap());
        let sous = Sous::load(&place);
        assert_eq!(sous.born, Some(Date::constant(2026, 12, 27)));
        assert_eq!(sous.day(&day(2026, 12, 27)), 1);
        assert_eq!(sous.day(&day(2026, 12, 30)), 4);
        assert_eq!(sous.day(&day(2027, 12, 27)), 366);
        // A clock that went backwards does not make it day zero.
        assert_eq!(sous.day(&day(2026, 12, 1)), 1);
        assert!(!sous.birthday(&day(2026, 12, 27)));
        assert!(sous.birthday(&day(2027, 12, 27)));
        assert!(!sous.birthday(&day(2027, 12, 28)));
    }

    #[test]
    fn with_no_home_it_still_draws_and_says_why_it_cannot_keep() {
        let place = Place { seed: Seed::of("galley"), file: None };
        let sous = Sous::load(&place);
        assert_eq!(sous.sprite(Frame::Idle).lines.len(), HEIGHT);
        let error = place.keep(Key::Hat, Some("lid")).unwrap_err();
        assert!(error.to_string().contains("no home directory"), "{error}");
        assert!(place.meet(&day(2026, 12, 27)).is_err());
    }

    #[test]
    fn what_it_draws_fits_and_what_it_says_is_its_manner() {
        for n in 0..40 {
            let mut sous = Sous::of(Seed::of(&format!("machine {n}")), Prefs::default());
            let today = day(2026, 12, 27);
            for frame in Frame::ALL {
                let sprite = sous.sprite(frame);
                assert_eq!(sprite.colour, sous.colour);
                assert!(sprite.lines.iter().all(|row| cells(row) == WIDTH));
                let face = sous.face(frame);
                assert!(
                    face.lines.len() == 1 && face.lines.iter().all(|row| cells(row) <= FACE_WIDTH)
                );
            }
            let mood = sous.mood(&Facts { hour: today.hour, ..Facts::default() });
            assert_eq!(mood, Mood::Steady);
            for manner in Manner::ALL {
                sous.manner = *manner;
                let line = sous.line(mood, &today);
                assert_eq!(line.is_empty(), *manner == Manner::Quiet);
                assert_eq!(line, sous.line(mood, &today));
                assert!(lines::pool(*manner, mood).contains(&line) || line.is_empty());
            }
            assert_ne!(sous.verdict(&today), "");
        }
    }

    #[test]
    fn a_day_is_a_count_of_days() {
        assert_eq!(day(1970, 1, 1).day(), 0);
        assert_eq!(day(1970, 1, 2).day(), 1);
        assert_eq!(day(2026, 12, 27).day() - day(2026, 12, 20).day(), 7);
    }
}
