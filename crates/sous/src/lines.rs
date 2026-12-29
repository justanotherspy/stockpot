//! What a sous says. Every line it can ever say is written out here: nothing
//! from a file, a command or the network becomes part of it.
//!
//! A line is picked by the day, the mood and how far the day has got, so the
//! same moment always gets the same line, and a day never hears one twice.

use crate::{dress::Manner, mood::Mood, seed::Seed};

/// How many times a day the line moves on.
pub const TURNS: u32 = 8;

/// Which turn of the day an hour falls in.
#[must_use]
pub fn turn(hour: u8) -> u32 {
    (u32::from(hour) % 24) / (24 / TURNS)
}

const WARM: [&[&str]; 9] = [
    // Asleep
    &[
        "Zzz. The pilot light is on.",
        "Shh. The stock is resting, and so am I.",
        "Dreaming of a clean counter.",
        "Zzz. Wake me when the kettle sings.",
        "The kitchen is closed. Sleep well.",
        "Snoring softly by the stove.",
        "Night shift is for the dough, not for us.",
        "Zzz. Even soup needs to sit overnight.",
    ],
    // Alarmed
    &[
        "Something caught on the bottom. CI is red.",
        "Smoke from the pass. A check has failed.",
        "The pot boiled over. CI wants a look.",
        "A sauce has split. The checks say so.",
        "Oh! Red on the board. Shall we taste it?",
        "One dish came back. CI is failing.",
        "I smell burning. It is the build.",
        "A check fell on the floor. Still warm.",
    ],
    // Spent
    &[
        "You have cooked enough today. Truly.",
        "The day's order is filled. Apron off?",
        "Service is done. The rest keeps till morning.",
        "That was a long shift. Tea?",
        "Target met. Anything more is leftovers.",
        "The kitchen can close now, if you like.",
        "You did the hours. The pots will wait.",
        "Enough stirring. Let it rest, and you too.",
    ],
    // Uneasy
    &[
        "The freezer has not been filled lately.",
        "No fresh backup on the shelf. Just saying.",
        "The last batch in the freezer is getting old.",
        "I would feel better with a backup put away.",
        "Nothing new frozen in a while.",
        "The label on the freezer is an old date.",
        "A backup would settle my stomach.",
        "We are cooking without a spare. A backup?",
    ],
    // Glad
    &[
        "You are back! I kept the stock warm.",
        "There you are. The kitchen missed you.",
        "Welcome back. Nothing burned, I checked.",
        "Oh, hello again! Your apron is on its hook.",
        "Back at the stove. Good to see you.",
        "I counted the spoons while you were away.",
        "Look who walked in. Shall we cook?",
        "The pot and I waited. Welcome back.",
    ],
    // Peckish
    &[
        "Fresh deliveries at the back door. Updates.",
        "The pantry could use a restock.",
        "A few things on the shelf are past their best.",
        "New stock has come in. Updates are waiting.",
        "Some jars want refilling when you have time.",
        "There are updates in the crate by the door.",
        "The shelves are a little stale. Restock soon?",
        "Updates waiting. No rush, they keep.",
    ],
    // Proud
    &[
        "Everything is plating up nicely.",
        "Green across the board. Lovely work.",
        "The checks came back clean. Chef's kiss.",
        "That smells right. All passing.",
        "Clean plates all round.",
        "The pass is clear and the checks are green.",
        "Good seasoning today. It all passes.",
        "Not a thing sent back. Well cooked.",
    ],
    // Fresh
    &[
        "Morning! The stock is just going on.",
        "Good morning. The knives are sharp.",
        "A fresh day and a clean board.",
        "Morning. I put the kettle on.",
        "The ovens are warming. Ready when you are.",
        "Early light, quiet kitchen. Nice.",
        "Good morning! What are we making?",
        "First coffee, then the mise en place.",
    ],
    // Steady
    &[
        "Simmering along. Nothing needs you.",
        "All quiet on the stove.",
        "The pot is ticking over nicely.",
        "Stirring now and then. All is well.",
        "Low heat, lid on. We are fine.",
        "Nothing to report but a good smell.",
        "Keeping an eye on the pot for you.",
        "Steady as a slow braise.",
    ],
];

const DRY: [&[&str]; 9] = [
    // Asleep
    &[
        "Zzz.",
        "Asleep. Leave a note.",
        "Off shift. The soup can mind itself.",
        "Zzz. Do not poke the sous.",
        "Closed. Come back with daylight.",
        "Sleeping. It is a skill.",
        "The kitchen is dark for a reason.",
        "Zzz. Still a better use of the hour.",
    ],
    // Alarmed
    &[
        "CI is red. I did not touch it.",
        "A check failed. Shocking, I know.",
        "The build is on fire. Mildly.",
        "Red. The opposite of the good colour.",
        "Something failed. It was not the soup.",
        "CI sent a dish back. No tip.",
        "A check is burnt. Scrape or redo.",
        "Failing. The pass is not amused.",
    ],
    // Spent
    &[
        "Hours done. The stove pays no overtime.",
        "Target met. Continuing is optional.",
        "You are past the day's order. Noted.",
        "That is enough. Said the timer, not me.",
        "Shift over. Technically.",
        "The target is behind you now.",
        "Done for the day, on paper.",
        "Overcooked hours are still overcooked.",
    ],
    // Uneasy
    &[
        "No recent backup. Bold.",
        "The freezer is ageing. Gracefully, so far.",
        "Backup: not lately.",
        "Living without a spare, I see.",
        "The last backup has grown a beard.",
        "Nothing frozen recently. Fine. Probably.",
        "A backup would be traditional about now.",
        "The freezer misses you. I do not gossip.",
    ],
    // Glad
    &[
        "Oh. You are back.",
        "You returned. The pot did not notice. I did.",
        "Welcome back. Nothing exploded.",
        "Back already? It has only been days.",
        "The prodigal cook.",
        "I kept your spot. Nobody wanted it.",
        "Ah. The one with the keyboard.",
        "Back. I dusted the ladle for the occasion.",
    ],
    // Peckish
    &[
        "Updates waiting. They do not eat much.",
        "The pantry is a little out of date. Like me.",
        "New versions exist. As always.",
        "Restock pending. No one is starving.",
        "Stale shelves. Not urgent. Not ideal.",
        "Updates at the door. They can knock.",
        "Something wants upgrading. Something always does.",
        "The pantry has opinions about its age.",
    ],
    // Proud
    &[
        "All green. Suspicious, but fine.",
        "Everything passes. Do not jinx it.",
        "Clean run. I will allow a small nod.",
        "Nothing failed. Mark the calendar.",
        "Green. The good colour.",
        "It passes. I have checked twice.",
        "No complaints from the pass.",
        "Acceptable. High praise, from me.",
    ],
    // Fresh
    &[
        "Morning. Allegedly.",
        "Early. The onions are not even crying yet.",
        "A new day. Same pot.",
        "Morning. Coffee first, opinions later.",
        "The board is clean. It will not last.",
        "Up already. Ambitious.",
        "Morning. Nothing is broken yet.",
        "Day one of today.",
    ],
    // Steady
    &[
        "Simmering. Riveting stuff.",
        "Nothing to report. My favourite report.",
        "All quiet. I checked the pot. It is a pot.",
        "Still simmering.",
        "No news. Good news in an apron.",
        "Stirred it. Thrilling.",
        "The pot continues to pot.",
        "Calm. Enjoy it.",
    ],
];

const BRISK: [&[&str]; 9] = [
    // Asleep
    &[
        "Kitchen closed.",
        "Lights out, chef.",
        "Off shift. Back at six.",
        "Zzz, chef.",
        "Service over.",
        "Burners off.",
        "Night, chef.",
        "Closed till morning.",
    ],
    // Alarmed
    &[
        "CI red, chef!",
        "Check down on the pass!",
        "Fire on the line. CI failing.",
        "Dish sent back, chef.",
        "Hands! A check has failed.",
        "Red on the board, chef.",
        "Build burnt. Refire?",
        "Failing check, table one.",
    ],
    // Spent
    &[
        "Hours done, chef.",
        "Order filled. Clock out?",
        "Target met, chef.",
        "Last orders, chef.",
        "Shift complete.",
        "Day's covers done.",
        "Over the target, chef.",
        "Close the pass?",
    ],
    // Uneasy
    &[
        "Freezer low, chef.",
        "No recent backup, chef.",
        "Backup is stale.",
        "Nothing put away lately.",
        "Freezer check overdue.",
        "Need a batch frozen, chef.",
        "Backup wanted.",
        "Cold store is behind, chef.",
    ],
    // Glad
    &[
        "Chef on deck!",
        "Welcome back, chef.",
        "Station ready, chef.",
        "Back on the line. Good.",
        "Chef is in!",
        "Apron up, chef.",
        "Held the pass for you.",
        "Good to have you, chef.",
    ],
    // Peckish
    &[
        "Deliveries in, chef.",
        "Updates waiting, chef.",
        "Pantry needs a restock.",
        "Stock to rotate, chef.",
        "New crates at the door.",
        "Shelves stale. Restock?",
        "Upgrades on the dock.",
        "Fresh stock ready, chef.",
    ],
    // Proud
    &[
        "All green, chef!",
        "Clean pass, chef.",
        "Every plate out.",
        "Checks passing, chef.",
        "Board is clear.",
        "Service is smooth, chef.",
        "Nothing sent back.",
        "Yes, chef. All good.",
    ],
    // Fresh
    &[
        "Morning, chef.",
        "Station set, chef.",
        "Knives sharp. Ready.",
        "Stock is on, chef.",
        "Mise en place done.",
        "Ovens hot, chef.",
        "Ready for service.",
        "Board clean, chef.",
    ],
    // Steady
    &[
        "Simmering, chef.",
        "All quiet, chef.",
        "Pot is steady.",
        "Nothing to call.",
        "Holding at a simmer.",
        "Heard, chef. All well.",
        "Line is calm.",
        "On it, chef.",
    ],
];

/// What it says when it is handed a spoon of today's pot.
const VERDICTS: [&str; 12] = [
    "Needs salt.",
    "Needs nothing. Do not touch it.",
    "More time. It is not ready to talk yet.",
    "A squeeze of lemon and it is there.",
    "Somebody has been generous with the garlic. Good.",
    "Better than yesterday.",
    "It could simmer another hour. So could you.",
    "Too hot to tell. Ask again in a minute.",
    "That is the one. Write it down.",
    "A little flat. Check the seasoning and the tests.",
    "Rich. Possibly too many cooks.",
    "Tastes like a clean build.",
];

/// The lines a manner has for a mood. A quiet sous has none.
#[must_use]
pub fn pool(manner: Manner, mood: Mood) -> &'static [&'static str] {
    let pools = match manner {
        Manner::Warm => &WARM,
        Manner::Dry => &DRY,
        Manner::Brisk => &BRISK,
        Manner::Quiet => return &[],
    };
    Mood::ALL
        .iter()
        .zip(pools)
        .find_map(|(one, lines)| (*one == mood).then_some(*lines))
        .unwrap_or(&[])
}

/// One of `lines`: `start` decides where the day begins and `turn` moves on.
pub(crate) fn nth(lines: &'static [&'static str], start: u64, turn: u32) -> &'static str {
    let Ok(count) = u64::try_from(lines.len()) else { return "" };
    let at = start.checked_rem(count).unwrap_or(0).wrapping_add(u64::from(turn));
    let at = usize::try_from(at.checked_rem(count).unwrap_or(0)).unwrap_or(0);
    lines.get(at).copied().unwrap_or("")
}

/// The line for a mood on `day` (any count of days will do) at `turn` of it.
/// Empty for a quiet sous.
#[must_use]
pub fn line(seed: &Seed, manner: Manner, mood: Mood, day: i64, turn: u32) -> &'static str {
    let start = seed.dice(&format!("line:{day}:{}", mood.name())).roll();
    nth(pool(manner, mood), start, turn)
}

/// What it makes of today's pot: one verdict a day.
#[must_use]
pub fn verdict(seed: &Seed, day: i64) -> &'static str {
    nth(&VERDICTS, seed.dice(&format!("taste:{day}")).roll(), 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{dress::Choice, text::cells};

    /// The most cells a line may take, so that it fits beside a prompt.
    const WIDEST: usize = 50;

    fn spoken() -> impl Iterator<Item = (Manner, Mood)> {
        Manner::ALL
            .iter()
            .filter(|manner| **manner != Manner::Quiet)
            .flat_map(|manner| Mood::ALL.iter().map(|mood| (*manner, *mood)))
    }

    fn sound(line: &str) {
        assert_ne!(line, "");
        assert!(cells(line) <= WIDEST, "too long: {line}");
        assert!(line.chars().all(|c| c == ' ' || c.is_ascii_graphic()), "not plain: {line}");
        assert!(!line.contains("--") && !line.contains("  "), "{line}");
        assert!(line.ends_with(['.', '!', '?']), "not a sentence: {line}");
    }

    #[test]
    fn every_mood_has_a_day_of_plain_lines_in_every_voice() {
        let mut all: Vec<&str> = Vec::new();
        for (manner, mood) in spoken() {
            let lines = pool(manner, mood);
            assert!(lines.len() >= usize::try_from(TURNS).unwrap(), "{manner:?} {mood:?}");
            for line in lines {
                sound(line);
            }
            all.extend(lines);
        }
        for line in &VERDICTS {
            sound(line);
        }
        // No line is written twice, anywhere.
        for (at, line) in all.iter().enumerate() {
            assert!(!all.iter().skip(at + 1).any(|other| other == line), "twice: {line}");
        }
    }

    #[test]
    fn a_day_never_hears_a_line_twice() {
        let seed = Seed::of("x");
        for (manner, mood) in spoken() {
            for day in [0, 1, 20_000, -3] {
                let said: Vec<_> =
                    (0..TURNS).map(|turn| line(&seed, manner, mood, day, turn)).collect();
                for (at, one) in said.iter().enumerate() {
                    assert!(
                        !said.iter().skip(at + 1).any(|other| other == one),
                        "{manner:?} {mood:?}: {one}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_same_moment_has_the_same_line_and_days_differ() {
        let seed = Seed::of("x");
        let at = |day| line(&seed, Manner::Warm, Mood::Steady, day, 2);
        assert_eq!(at(7), at(7));
        assert!((0..30).map(at).collect::<std::collections::HashSet<_>>().len() > 3);
        assert_eq!(verdict(&seed, 7), verdict(&seed, 7));
        assert!(
            (0..30).map(|day| verdict(&seed, day)).collect::<std::collections::HashSet<_>>().len()
                > 3
        );
    }

    #[test]
    fn a_quiet_sous_says_nothing() {
        for mood in Mood::ALL {
            assert_eq!(line(&Seed::of("x"), Manner::Quiet, mood, 3, 1), "");
        }
    }

    #[test]
    fn the_hours_of_a_day_fall_into_its_turns() {
        assert_eq!(turn(0), 0);
        assert_eq!(turn(2), 0);
        assert_eq!(turn(3), 1);
        assert_eq!(turn(23), TURNS - 1);
        assert!((0..=255).all(|hour| turn(hour) < TURNS));
    }
}
