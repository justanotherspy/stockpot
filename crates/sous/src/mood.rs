//! A view of the day: the facts a sous is handed, the mood it makes of them
//! and the pose that goes with the mood. Nothing here reads anything; whoever
//! calls fills in the facts.

use std::time::Duration;

/// How the checks on the branch stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ci {
    /// Nobody knows.
    #[default]
    Unknown,
    /// Everything passes.
    Passing,
    /// Something has failed.
    Failing,
    /// Still running.
    Running,
}

/// What a sous is told about the day. Leave out what is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    /// The hour of the day where the person is, 0 to 23.
    pub hour: u8,
    /// How the checks stand.
    pub ci: Ci,
    /// Minutes worked today.
    pub worked: Option<u32>,
    /// The day's target, in minutes.
    pub target: Option<u32>,
    /// Whether the last backup is recent.
    pub backup: Option<bool>,
    /// How many updates are waiting.
    pub updates: u32,
    /// Whole days without work before today.
    pub away: u32,
}

/// How a sous feels about the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    /// It is the middle of the night.
    Asleep,
    /// A check has failed.
    Alarmed,
    /// The day's hours are done.
    Spent,
    /// The last backup is old.
    Uneasy,
    /// The person is back after days away.
    Glad,
    /// Updates are waiting.
    Peckish,
    /// The checks pass and work is going well.
    Proud,
    /// It is morning and the day has hardly begun.
    Fresh,
    /// Nothing needs anybody.
    Steady,
}

/// How little work still counts as "hardly begun", in minutes.
const BARELY: u32 = 30;

/// The three-hour stretches of the day in which an old backup is brought up:
/// from nine to noon, and from six to nine in the evening.
const UNEASY_AT: [u8; 2] = [3, 6];

/// The stretches in which waiting updates are brought up: from noon to three,
/// and from nine in the evening.
const PECKISH_AT: [u8; 2] = [4, 7];

impl Mood {
    /// Every mood, the most pressing first.
    pub const ALL: [Self; 9] = [
        Self::Asleep,
        Self::Alarmed,
        Self::Spent,
        Self::Uneasy,
        Self::Glad,
        Self::Peckish,
        Self::Proud,
        Self::Fresh,
        Self::Steady,
    ];

    /// The mood these facts make: the first of [`Mood::ALL`] that fits.
    ///
    /// A worry that stands all day (an old backup, updates that wait) is only
    /// brought up in two stretches of the day each. The rest of the time the
    /// sous lets it be, so that it never nags.
    #[must_use]
    pub fn of(facts: &Facts) -> Self {
        let worked = facts.worked.unwrap_or(0);
        let stretch = facts.hour / 3;
        if facts.hour < 6 {
            Self::Asleep
        } else if facts.ci == Ci::Failing {
            Self::Alarmed
        } else if facts.target.is_some_and(|target| target > 0 && worked >= target) {
            Self::Spent
        } else if facts.backup == Some(false) && UNEASY_AT.contains(&stretch) {
            Self::Uneasy
        } else if facts.away >= 2 && worked < BARELY {
            Self::Glad
        } else if facts.updates > 0 && PECKISH_AT.contains(&stretch) {
            Self::Peckish
        } else if facts.ci == Ci::Passing && worked >= BARELY {
            Self::Proud
        } else if facts.hour < 11 && worked < BARELY {
            Self::Fresh
        } else {
            Self::Steady
        }
    }

    /// The word for it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Asleep => "asleep",
            Self::Alarmed => "alarmed",
            Self::Spent => "spent",
            Self::Uneasy => "uneasy",
            Self::Glad => "glad",
            Self::Peckish => "peckish",
            Self::Proud => "proud",
            Self::Fresh => "fresh",
            Self::Steady => "steady",
        }
    }

    /// Why it feels that way, in a few words.
    #[must_use]
    pub const fn why(self) -> &'static str {
        match self {
            Self::Asleep => "it is the middle of the night",
            Self::Alarmed => "a check has failed",
            Self::Spent => "the day's hours are done",
            Self::Uneasy => "the last backup is old",
            Self::Glad => "you are back after days away",
            Self::Peckish => "updates are waiting",
            Self::Proud => "the checks pass and work is going well",
            Self::Fresh => "the day has hardly begun",
            Self::Steady => "nothing needs you",
        }
    }

    /// The frames it goes through, and how long it holds each, in milliseconds.
    /// Every hold is a whole number of half seconds: a screen that redraws
    /// twice a second then shows each frame, and a blink is never missed.
    const fn frames(self) -> &'static [(Frame, u64)] {
        match self {
            Self::Asleep => &[(Frame::Asleep, 2000), (Frame::Snore, 2000)],
            Self::Alarmed | Self::Spent | Self::Uneasy => {
                &[(Frame::Worried, 3000), (Frame::Blink, 500)]
            }
            Self::Glad | Self::Proud => &[
                (Frame::Happy, 2500),
                (Frame::Blink, 500),
                (Frame::Happy, 1500),
                (Frame::Idle, 1000),
            ],
            Self::Peckish | Self::Fresh | Self::Steady => {
                &[(Frame::Idle, 4000), (Frame::Blink, 500)]
            }
        }
    }

    /// The frame that says this mood when nothing moves.
    #[must_use]
    pub fn frame(self) -> Frame {
        self.frames().first().map_or(Frame::Idle, |(frame, _)| *frame)
    }

    /// The frame to draw `since` some start, for a sprite that moves a little.
    /// Any clock will do as long as it only goes forward.
    #[must_use]
    pub fn pose(self, since: Duration) -> Frame {
        let frames = self.frames();
        let round: u64 = frames.iter().map(|(_, held)| held).sum();
        let mut left =
            u64::try_from(since.as_millis()).unwrap_or(0).checked_rem(round).unwrap_or(0);
        frames
            .iter()
            .find(|(_, held)| {
                let here = left < *held;
                left = left.saturating_sub(*held);
                here
            })
            .map_or_else(|| self.frame(), |(frame, _)| *frame)
    }
}

/// One way a sprite can be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frame {
    /// At rest, eyes open.
    Idle,
    /// The same, eyes shut for a moment.
    Blink,
    /// Pleased.
    Happy,
    /// Something is the matter.
    Worried,
    /// Asleep.
    Asleep,
    /// Asleep, breathing out.
    Snore,
}

impl Frame {
    /// Every frame there is.
    pub const ALL: [Self; 6] =
        [Self::Idle, Self::Blink, Self::Happy, Self::Worried, Self::Asleep, Self::Snore];

    /// The word for it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Blink => "blink",
            Self::Happy => "happy",
            Self::Worried => "worried",
            Self::Asleep => "asleep",
            Self::Snore => "snore",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: u8) -> Facts {
        Facts { hour, ..Facts::default() }
    }

    #[test]
    fn the_most_pressing_fact_decides_the_mood() {
        let noon = at(13);
        assert_eq!(Mood::of(&noon), Mood::Steady);
        assert_eq!(Mood::of(&at(9)), Mood::Fresh);
        assert_eq!(Mood::of(&Facts { worked: Some(45), ..at(9) }), Mood::Steady);
        assert_eq!(Mood::of(&Facts { ci: Ci::Passing, worked: Some(45), ..noon }), Mood::Proud);
        assert_eq!(Mood::of(&Facts { ci: Ci::Passing, ..noon }), Mood::Steady);
        let due = Facts { updates: 3, ci: Ci::Passing, worked: Some(45), ..noon };
        assert_eq!(Mood::of(&due), Mood::Peckish);
        assert_eq!(Mood::of(&Facts { away: 3, updates: 3, ..noon }), Mood::Glad);
        assert_eq!(Mood::of(&Facts { away: 3, worked: Some(90), ..noon }), Mood::Steady);
        let stale = Facts { backup: Some(false), away: 3, ..at(10) };
        assert_eq!(Mood::of(&stale), Mood::Uneasy);
        assert_eq!(Mood::of(&Facts { backup: Some(true), ..at(10) }), Mood::Fresh);
        let done = Facts { worked: Some(240), target: Some(240), backup: Some(false), ..at(10) };
        assert_eq!(Mood::of(&done), Mood::Spent);
        assert_eq!(Mood::of(&Facts { target: Some(0), ..noon }), Mood::Steady);
        assert_eq!(Mood::of(&Facts { ci: Ci::Failing, ..done }), Mood::Alarmed);
        assert_eq!(Mood::of(&Facts { ci: Ci::Failing, hour: 3, ..done }), Mood::Asleep);
        assert_eq!(Mood::of(&Facts { ci: Ci::Running, ..noon }), Mood::Steady);
    }

    #[test]
    fn a_standing_worry_is_brought_up_twice_a_day_and_otherwise_left_alone() {
        let through = |facts: Facts, mood: Mood| -> Vec<u8> {
            (6..24).filter(|hour| Mood::of(&Facts { hour: *hour, ..facts }) == mood).collect()
        };
        let stale = Facts { backup: Some(false), worked: Some(60), ..Facts::default() };
        assert_eq!(through(stale, Mood::Uneasy), [9, 10, 11, 18, 19, 20]);
        let due = Facts { updates: 2, worked: Some(60), ..Facts::default() };
        assert_eq!(through(due, Mood::Peckish), [12, 13, 14, 21, 22, 23]);
        // Both at once take turns, and most of the day belongs to neither.
        let both = Facts { updates: 2, ..stale };
        assert_eq!(through(both, Mood::Steady).len(), 6);
        // What cannot wait is said whatever the hour.
        let red = Facts { ci: Ci::Failing, ..both };
        assert_eq!(through(red, Mood::Alarmed).len(), 18);
    }

    #[test]
    fn every_mood_has_words_of_its_own() {
        for (at, mood) in Mood::ALL.iter().enumerate() {
            assert!(!mood.name().is_empty() && !mood.why().is_empty());
            assert!(!Mood::ALL.iter().skip(at + 1).any(|other| other.name() == mood.name()));
        }
    }

    #[test]
    fn a_pose_holds_then_blinks_then_comes_round_again() {
        let ms = Duration::from_millis;
        assert_eq!(Mood::Steady.pose(ms(0)), Frame::Idle);
        assert_eq!(Mood::Steady.pose(ms(3999)), Frame::Idle);
        assert_eq!(Mood::Steady.pose(ms(4000)), Frame::Blink);
        assert_eq!(Mood::Steady.pose(ms(4499)), Frame::Blink);
        assert_eq!(Mood::Steady.pose(ms(4500)), Frame::Idle);
        assert_eq!(Mood::Asleep.pose(ms(100)), Frame::Asleep);
        assert_eq!(Mood::Asleep.pose(ms(2100)), Frame::Snore);
        assert_eq!(Mood::Alarmed.pose(ms(10)), Frame::Worried);
        assert_eq!(Mood::Proud.pose(ms(10)), Frame::Happy);
        // However long the clock has run, there is a frame.
        assert_eq!(Mood::Glad.pose(Duration::MAX), Mood::Glad.pose(Duration::MAX));
        for mood in Mood::ALL {
            assert_eq!(mood.pose(Duration::ZERO), mood.frame());
            // Looked at twice a second, from any start, a round shows every frame.
            assert!(mood.frames().iter().all(|(_, held)| held % 500 == 0 && *held > 0));
        }
    }
}
