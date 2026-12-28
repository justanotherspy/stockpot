//! The sous in a status line: what a session says about itself, and what the
//! sous makes of it.
//!
//! A status line is drawn again every second and may start nothing, so all of
//! this is arithmetic on numbers its caller already has. Every line is
//! written out here, like the rest of what a sous says.

use crate::{
    dress::Manner,
    lines,
    mood::{Facts, Frame, Mood},
    seed::Seed,
    sous::{Sous, Today},
};

/// What a status line knows about the session it is drawn for. Leave out
/// what is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Session {
    /// How full the context window is, in percent.
    pub context: Option<u8>,
    /// How long the session has run, in minutes.
    pub minutes: Option<u32>,
    /// How much of the fullest rate limit is used, in percent.
    pub limit: Option<u8>,
}

/// From this much of a rate limit used, in percent, it weighs on the sous.
pub const LIMIT_AT: u8 = 90;

/// From this much of the context window used, in percent.
pub const CONTEXT_AT: u8 = 80;

/// From this long a session, in minutes.
pub const LONG_AT: u32 = 180;

/// What weighs on a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strain {
    /// A rate limit is nearly used up.
    Limit,
    /// The context window is nearly full.
    Context,
    /// The session has run for hours.
    Long,
}

impl Strain {
    /// Every strain, the most pressing first.
    pub const ALL: [Self; 3] = [Self::Limit, Self::Context, Self::Long];

    /// What weighs on `session`: the first of [`Strain::ALL`] that fits, or
    /// nothing.
    #[must_use]
    pub fn of(session: &Session) -> Option<Self> {
        if session.limit.is_some_and(|used| used >= LIMIT_AT) {
            Some(Self::Limit)
        } else if session.context.is_some_and(|used| used >= CONTEXT_AT) {
            Some(Self::Context)
        } else if session.minutes.is_some_and(|run| run >= LONG_AT) {
            Some(Self::Long)
        } else {
            None
        }
    }

    /// The word for it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Limit => "limit",
            Self::Context => "context",
            Self::Long => "long",
        }
    }

    /// Why it weighs, in a few words.
    #[must_use]
    pub const fn why(self) -> &'static str {
        match self {
            Self::Limit => "a rate limit is nearly used up",
            Self::Context => "the context window is nearly full",
            Self::Long => "the session has run for hours",
        }
    }

    /// The frame that says it when nothing moves.
    #[must_use]
    pub const fn frame(self) -> Frame {
        match self {
            Self::Limit | Self::Context => Frame::Worried,
            Self::Long => Frame::Blink,
        }
    }

    /// The lines a manner has for it. A quiet sous has none.
    #[must_use]
    pub fn pool(self, manner: Manner) -> &'static [&'static str] {
        let pools = match manner {
            Manner::Warm => &WARM,
            Manner::Dry => &DRY,
            Manner::Brisk => &BRISK,
            Manner::Quiet => return &[],
        };
        Self::ALL
            .iter()
            .zip(pools)
            .find_map(|(one, lines)| (*one == self).then_some(*lines))
            .unwrap_or(&[])
    }

    /// The line for it on `day` at `turn` of it, as [`lines::line`] picks
    /// one for a mood. Empty for a quiet sous.
    #[must_use]
    pub fn line(self, seed: &Seed, manner: Manner, day: i64, turn: u32) -> &'static str {
        let start = seed.dice(&format!("strain:{day}:{}", self.name())).roll();
        lines::nth(self.pool(manner), start, turn)
    }
}

const WARM: [&[&str]; 3] = [
    // Limit
    &[
        "The larder is nearly bare. Go gently.",
        "We are scraping the bottom of the jar.",
        "Almost out of stock until the next delivery.",
        "A few spoonfuls of limit left. Save them.",
    ],
    // Context
    &[
        "The pot is nearly full. Ladle some out?",
        "Mind the rim. The context is near the top.",
        "This pot wants reducing. A compact, perhaps?",
        "Not much room left in the pan.",
    ],
    // Long
    &[
        "This one has simmered for hours. Stretch?",
        "A long service. Have you had water?",
        "Still at the stove? Take a breath.",
        "Hours on one dish. A short break helps.",
    ],
];

const DRY: [&[&str]; 3] = [
    // Limit
    &[
        "Rate limit nearly spent. Riveting.",
        "The jar is almost empty. Plan accordingly.",
        "Close to the limit. I would slow down.",
        "Not much left on the meter.",
    ],
    // Context
    &[
        "Context nearly full. It will compact soon.",
        "The window is getting crowded.",
        "Running out of room. As one does.",
        "Most of the context is used.",
    ],
    // Long
    &[
        "Hours in. Noted.",
        "A long session. The chair agrees.",
        "Still going. So is the clock.",
        "This session is getting on.",
    ],
];

const BRISK: [&[&str]; 3] = [
    // Limit
    &[
        "Limit nearly out. Ease off.",
        "Rate limit low. Pick what matters.",
        "Almost capped. Slow down.",
        "Limit at the brim.",
    ],
    // Context
    &[
        "Context nearly full. Compact.",
        "Window almost full.",
        "Low on room. Wrap up or compact.",
        "Context high.",
    ],
    // Long
    &["Long session. Break.", "Hours in. Stand up.", "Long haul. Water.", "Still on. Stretch."],
];

/// How a sous looks in a status line at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// The frame to draw its face in.
    pub frame: Frame,
    /// What it has to say. Empty for a quiet sous.
    pub line: &'static str,
    /// What weighs on the session, when that is what it shows.
    pub strain: Option<Strain>,
    /// The mood of the day, whether or not that is what it shows.
    pub mood: Mood,
}

impl Sous {
    /// How it looks in a status line: what the day's `facts` and the
    /// `session` make of it together.
    ///
    /// A session about to run out, of a rate limit or of context, comes
    /// first. A failed check comes next, a long session after that, and
    /// otherwise it is the mood of the day.
    #[must_use]
    pub fn look(&self, facts: &Facts, session: &Session, today: &Today) -> Look {
        let mood = self.mood(facts);
        let strain = Strain::of(session)
            .filter(|strain| !(*strain == Strain::Long && mood == Mood::Alarmed));
        strain.map_or_else(
            || Look { frame: mood.frame(), line: self.line(mood, today), strain: None, mood },
            |strain| Look {
                frame: strain.frame(),
                line: self.said_of(strain, today),
                strain: Some(strain),
                mood,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::Date;

    use super::*;
    use crate::{dress::Choice, mood::Ci, prefs::Prefs, text::cells};

    /// The most cells a line may take, so that it fits in a status line.
    const WIDEST: usize = 44;

    fn noon() -> Today {
        Today::at(Date::constant(2026, 3, 4), 12)
    }

    fn sous(manner: Manner) -> Sous {
        Sous::of(Seed::of("galley"), Prefs { manner: Some(manner), ..Prefs::default() })
    }

    #[test]
    fn the_most_pressing_strain_is_the_one_that_shows() {
        let of = |context, minutes, limit| Strain::of(&Session { context, minutes, limit });
        assert_eq!(of(None, None, None), None);
        assert_eq!(of(Some(79), Some(179), Some(89)), None);
        assert_eq!(of(Some(80), None, None), Some(Strain::Context));
        assert_eq!(of(None, Some(180), None), Some(Strain::Long));
        assert_eq!(of(None, None, Some(90)), Some(Strain::Limit));
        assert_eq!(of(Some(99), Some(900), Some(100)), Some(Strain::Limit));
        assert_eq!(of(Some(99), Some(900), Some(10)), Some(Strain::Context));
        assert_eq!(of(Some(255), Some(u32::MAX), Some(255)), Some(Strain::Limit));
    }

    #[test]
    fn every_strain_has_plain_short_lines_in_every_voice() {
        let mut all: Vec<&str> = Vec::new();
        for manner in Manner::ALL.iter().filter(|manner| **manner != Manner::Quiet) {
            for strain in Strain::ALL {
                let pool = strain.pool(*manner);
                assert!(pool.len() >= 4, "{manner:?} {strain:?}");
                for line in pool {
                    assert!(cells(line) <= WIDEST, "too long: {line}");
                    assert!(line.chars().all(|c| c == ' ' || c.is_ascii_graphic()), "{line}");
                    assert!(!line.contains("--") && !line.contains("  "), "{line}");
                    assert!(line.ends_with(['.', '!', '?']), "not a sentence: {line}");
                }
                all.extend(pool);
            }
        }
        for mood in Mood::ALL {
            for manner in Manner::ALL {
                all.extend(lines::pool(*manner, mood));
            }
        }
        for (at, line) in all.iter().enumerate() {
            assert!(!all.iter().skip(at + 1).any(|other| other == line), "twice: {line}");
        }
        let none: &[&str] = &[];
        for strain in Strain::ALL {
            assert_eq!(strain.pool(Manner::Quiet), none);
            assert_eq!(strain.line(&Seed::of("x"), Manner::Quiet, 3, 1), "");
            assert!(!strain.name().is_empty() && !strain.why().is_empty());
        }
    }

    #[test]
    fn a_session_running_out_comes_before_the_day_and_a_failed_check_before_a_long_one() {
        let me = sous(Manner::Warm);
        let calm = Facts { hour: 12, ..Facts::default() };
        let red = Facts { hour: 12, ci: Ci::Failing, ..Facts::default() };
        let quiet = Session::default();
        let full = Session { context: Some(91), ..Session::default() };
        let long = Session { minutes: Some(400), ..Session::default() };

        let look = me.look(&calm, &quiet, &noon());
        assert_eq!((look.strain, look.mood, look.frame), (None, Mood::Steady, Frame::Idle));
        assert_eq!(look.line, me.line(Mood::Steady, &noon()));

        let look = me.look(&calm, &full, &noon());
        assert_eq!((look.strain, look.frame), (Some(Strain::Context), Frame::Worried));
        assert!(Strain::Context.pool(Manner::Warm).contains(&look.line));

        let look = me.look(&red, &full, &noon());
        assert_eq!((look.strain, look.mood), (Some(Strain::Context), Mood::Alarmed));

        let look = me.look(&calm, &long, &noon());
        assert_eq!((look.strain, look.frame), (Some(Strain::Long), Frame::Blink));

        let look = me.look(&red, &long, &noon());
        assert_eq!((look.strain, look.frame), (None, Mood::Alarmed.frame()));
        assert_eq!(look.line, me.line(Mood::Alarmed, &noon()));
    }

    #[test]
    fn the_same_moment_looks_the_same_and_a_quiet_sous_says_nothing() {
        let full = Session { limit: Some(95), ..Session::default() };
        let facts = Facts { hour: 12, ..Facts::default() };
        let me = sous(Manner::Dry);
        assert_eq!(me.look(&facts, &full, &noon()), me.look(&facts, &full, &noon()));
        let quiet = sous(Manner::Quiet);
        assert_eq!(quiet.look(&facts, &full, &noon()).line, "");
        assert_eq!(quiet.look(&facts, &Session::default(), &noon()).line, "");
        assert_eq!(quiet.look(&facts, &full, &noon()).frame, Frame::Worried);
    }
}
