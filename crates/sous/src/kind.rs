//! What the machine chose: the species, how rare it is, what it is good at
//! and the name it was born with.
//!
//! All of it is worked out from the seed every time and none of it is kept in
//! a file, so no edit can change it.

use crate::{
    dress::{Choice, Colour, Eyes},
    seed::Seed,
};

/// What kind of kitchen thing a sous is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Species {
    /// A kettle.
    Kettle,
    /// A dumpling.
    Dumpling,
    /// A whisk.
    Whisk,
    /// A mug.
    Mug,
    /// A ladle.
    Ladle,
    /// A pepper mill.
    Mill,
    /// A toaster.
    Toaster,
    /// A stockpot.
    Pot,
    /// An egg in its cup.
    Egg,
    /// An onion.
    Onion,
    /// A loaf.
    Loaf,
    /// A jar.
    Jar,
    /// A clove of garlic.
    Clove,
    /// An egg timer.
    Timer,
    /// An oven mitt.
    Mitt,
    /// A frying pan.
    Pan,
}

impl Species {
    /// Every species there is.
    pub const ALL: [Self; 16] = [
        Self::Kettle,
        Self::Dumpling,
        Self::Whisk,
        Self::Mug,
        Self::Ladle,
        Self::Mill,
        Self::Toaster,
        Self::Pot,
        Self::Egg,
        Self::Onion,
        Self::Loaf,
        Self::Jar,
        Self::Clove,
        Self::Timer,
        Self::Mitt,
        Self::Pan,
    ];

    /// One short word for it, as a script would want.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Kettle => "kettle",
            Self::Dumpling => "dumpling",
            Self::Whisk => "whisk",
            Self::Mug => "mug",
            Self::Ladle => "ladle",
            Self::Mill => "mill",
            Self::Toaster => "toaster",
            Self::Pot => "pot",
            Self::Egg => "egg",
            Self::Onion => "onion",
            Self::Loaf => "loaf",
            Self::Jar => "jar",
            Self::Clove => "clove",
            Self::Timer => "timer",
            Self::Mitt => "mitt",
            Self::Pan => "pan",
        }
    }

    /// What a person would call it.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Mill => "pepper mill",
            Self::Pot => "stockpot",
            Self::Egg => "soft-boiled egg",
            Self::Clove => "garlic clove",
            Self::Timer => "egg timer",
            Self::Mitt => "oven mitt",
            Self::Pan => "frying pan",
            _ => self.id(),
        }
    }

    /// A line about its kind.
    #[must_use]
    pub const fn about(self) -> &'static str {
        match self {
            Self::Kettle => "Sings when it has something to say, and not before.",
            Self::Dumpling => "Soft outside, full of surprises, best in company.",
            Self::Whisk => "Cannot sit still. Gets air into everything.",
            Self::Mug => "Holds something warm and expects nothing back.",
            Self::Ladle => "Goes deep, comes up with the good bits.",
            Self::Mill => "Turns once and makes its point.",
            Self::Toaster => "Patient for two minutes, then very sudden.",
            Self::Pot => "Everything ends up in it sooner or later.",
            Self::Egg => "Timed to the second and still a little runny.",
            Self::Onion => "Many layers. Means no harm by the tears.",
            Self::Loaf => "Rose slowly and has no regrets about it.",
            Self::Jar => "Keeps things for later and remembers where.",
            Self::Clove => "Small, strong, and no friend of vampires.",
            Self::Timer => "Counts down so that nobody else has to.",
            Self::Mitt => "First to reach in when things get hot.",
            Self::Pan => "Quick to heat, quick to forgive.",
        }
    }
}

/// How rare a sous is. The shares are the real odds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rarity {
    /// More than half of all machines.
    Common,
    /// About one in four.
    Uncommon,
    /// About one in eight.
    Rare,
    /// One in twenty-five.
    Epic,
    /// One in a hundred.
    Legendary,
}

impl Rarity {
    /// Every rarity, the most common first.
    pub const ALL: [Self; 5] =
        [Self::Common, Self::Uncommon, Self::Rare, Self::Epic, Self::Legendary];

    /// The word for it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Common => "common",
            Self::Uncommon => "uncommon",
            Self::Rare => "rare",
            Self::Epic => "epic",
            Self::Legendary => "legendary",
        }
    }

    /// How many machines in a thousand get one of these.
    #[must_use]
    pub const fn share(self) -> u32 {
        match self {
            Self::Common => 550,
            Self::Uncommon => 280,
            Self::Rare => 120,
            Self::Epic => 40,
            Self::Legendary => 10,
        }
    }

    /// The least any of its stats can be.
    const fn floor(self) -> u64 {
        match self {
            Self::Common => 5,
            Self::Uncommon => 15,
            Self::Rare => 25,
            Self::Epic => 35,
            Self::Legendary => 50,
        }
    }

    /// The rarity a roll below a thousand lands on.
    fn at(roll: u64) -> Self {
        let mut above = 0_u64;
        Self::ALL
            .into_iter()
            .find(|rarity| {
                above = above.saturating_add(u64::from(rarity.share()));
                roll < above
            })
            .unwrap_or(Self::Common)
    }
}

/// How many machines in a thousand get the copper-bottomed variant.
pub const COPPER_SHARE: u32 = 20;

/// One thing a sous can be good at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stat {
    /// How much go it has.
    Zest,
    /// How long it can wait.
    Simmer,
    /// How much cheek it has.
    Salt,
    /// How soon it notices that something is off.
    Nose,
    /// How tidy it keeps its station.
    Mise,
}

impl Stat {
    /// Every stat, in the order they are shown.
    pub const ALL: [Self; 5] = [Self::Zest, Self::Simmer, Self::Salt, Self::Nose, Self::Mise];

    /// The word for it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Zest => "zest",
            Self::Simmer => "simmer",
            Self::Salt => "salt",
            Self::Nose => "nose",
            Self::Mise => "mise",
        }
    }

    /// What it measures.
    #[must_use]
    pub const fn about(self) -> &'static str {
        match self {
            Self::Zest => "how much go it has",
            Self::Simmer => "how long it can wait",
            Self::Salt => "how much cheek it has",
            Self::Nose => "how soon it smells trouble",
            Self::Mise => "how tidy it keeps its station",
        }
    }
}

/// The names a sous can be born with.
const NAMES: [&str; 32] = [
    "Pip",
    "Nori",
    "Basil",
    "Miso",
    "Roux",
    "Sage",
    "Fennel",
    "Pesto",
    "Crumb",
    "Tansy",
    "Chive",
    "Okra",
    "Barley",
    "Soba",
    "Tamari",
    "Anise",
    "Caper",
    "Dill",
    "Mace",
    "Clem",
    "Plum",
    "Juniper",
    "Borage",
    "Sorrel",
    "Nib",
    "Peppercorn",
    "Saffron",
    "Quince",
    "Rye",
    "Tarragon",
    "Ziti",
    "Brisket",
];

/// Everything the seed decides. There is no way to roll again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traits {
    /// What kind of thing it is.
    pub species: Species,
    /// How rare it is.
    pub rarity: Rarity,
    /// Whether it is the copper-bottomed variant, which few are.
    pub copper: bool,
    /// Its stats, each from 1 to 100, in the order of [`Stat::ALL`].
    pub stats: [u8; 5],
    /// The name it was born with.
    pub name: &'static str,
    /// The colour it was born with.
    pub colour: Colour,
    /// The eyes it was born with.
    pub eyes: Eyes,
}

impl Traits {
    /// What `seed` decides: the same every time it is asked.
    #[must_use]
    pub fn of(seed: &Seed) -> Self {
        let species = seed.dice("species").pick(&Species::ALL).copied().unwrap_or(Species::Pot);
        let rarity = Rarity::at(seed.dice("rarity").below(1000));
        let copper = seed.dice("copper").below(1000) < u64::from(COPPER_SHARE);

        // Each stat is somewhere above its rarity's floor, and one of them is
        // what this sous is known for.
        let mut dice = seed.dice("stats");
        let floor = rarity.floor();
        let best = dice.below(5);
        let mut stats = [0_u8; 5];
        for (at, stat) in (0_u64..).zip(stats.iter_mut()) {
            let rolled = floor.saturating_add(dice.below(96_u64.saturating_sub(floor)));
            let known = dice.below(21).saturating_add(80);
            let value = if at == best { rolled.max(known) } else { rolled };
            *stat = u8::try_from(value.clamp(1, 100)).unwrap_or(100);
        }

        Self {
            species,
            rarity,
            copper,
            stats,
            name: seed.dice("name").pick(&NAMES).copied().unwrap_or("Pip"),
            colour: seed.dice("colour").pick(Colour::ALL).copied().unwrap_or(Colour::Saffron),
            eyes: seed.dice("eyes").pick(Eyes::ALL).copied().unwrap_or(Eyes::Round),
        }
    }

    /// Each stat with its value.
    pub fn stats(&self) -> impl Iterator<Item = (Stat, u8)> + '_ {
        Stat::ALL.into_iter().zip(self.stats.iter().copied())
    }

    /// What it is, in a few words: "a rare stockpot, copper-bottomed".
    #[must_use]
    pub fn kind(&self) -> String {
        let article =
            if matches!(self.rarity, Rarity::Uncommon | Rarity::Epic) { "an" } else { "a" };
        let copper = if self.copper { ", copper-bottomed" } else { "" };
        format!("{article} {} {}{copper}", self.rarity.name(), self.species.title())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{cells, tidy_name};

    fn many() -> impl Iterator<Item = Traits> {
        (0..4000).map(|n| Traits::of(&Seed::of(&format!("machine {n}"))))
    }

    #[test]
    fn one_seed_is_one_sous_for_good() {
        let seed = Seed::of("this machine");
        assert_eq!(Traits::of(&seed), Traits::of(&seed));
        assert_ne!(Traits::of(&seed), Traits::of(&Seed::of("that machine")));
    }

    #[test]
    fn the_shares_add_up_and_every_roll_lands_on_its_rarity() {
        assert_eq!(Rarity::ALL.iter().map(|rarity| rarity.share()).sum::<u32>(), 1000);
        assert_eq!(Rarity::at(0), Rarity::Common);
        assert_eq!(Rarity::at(549), Rarity::Common);
        assert_eq!(Rarity::at(550), Rarity::Uncommon);
        assert_eq!(Rarity::at(829), Rarity::Uncommon);
        assert_eq!(Rarity::at(830), Rarity::Rare);
        assert_eq!(Rarity::at(949), Rarity::Rare);
        assert_eq!(Rarity::at(950), Rarity::Epic);
        assert_eq!(Rarity::at(989), Rarity::Epic);
        assert_eq!(Rarity::at(990), Rarity::Legendary);
        assert_eq!(Rarity::at(999), Rarity::Legendary);
    }

    #[test]
    fn the_odds_are_the_ones_given() {
        let all: Vec<Traits> = many().collect();
        let share = |rarity: Rarity| all.iter().filter(|traits| traits.rarity == rarity).count();
        // Four thousand machines: each count is within a wide margin of its share.
        assert!((2000..2400).contains(&share(Rarity::Common)), "{}", share(Rarity::Common));
        assert!((1000..1250).contains(&share(Rarity::Uncommon)), "{}", share(Rarity::Uncommon));
        assert!((380..580).contains(&share(Rarity::Rare)), "{}", share(Rarity::Rare));
        assert!((100..230).contains(&share(Rarity::Epic)), "{}", share(Rarity::Epic));
        assert!((15..75).contains(&share(Rarity::Legendary)), "{}", share(Rarity::Legendary));
        let copper = all.iter().filter(|traits| traits.copper).count();
        assert!((40..130).contains(&copper), "{copper}");
    }

    #[test]
    fn every_species_turns_up_and_stats_stay_in_range() {
        let all: Vec<Traits> = many().collect();
        for species in Species::ALL {
            assert!(all.iter().any(|traits| traits.species == species), "no {species:?}");
        }
        for traits in &all {
            assert!(traits.stats.iter().all(|stat| (1..=100).contains(stat)), "{traits:?}");
            assert!(traits.stats.iter().any(|stat| *stat >= 80), "nothing it is known for");
            let floor = u8::try_from(traits.rarity.floor()).unwrap();
            assert!(traits.stats.iter().all(|stat| *stat >= floor), "{traits:?}");
        }
    }

    #[test]
    fn names_and_words_are_plain_and_their_own() {
        for (at, name) in NAMES.iter().enumerate() {
            assert_eq!(tidy_name(name).as_deref(), Some(*name));
            assert!(!NAMES.iter().skip(at + 1).any(|other| other == name), "{name} twice");
        }
        for (at, species) in Species::ALL.iter().enumerate() {
            assert!(species.about().is_ascii() && cells(species.about()) <= 56, "{species:?}");
            assert!(!Species::ALL.iter().skip(at + 1).any(|other| other.id() == species.id()));
        }
    }

    #[test]
    fn its_kind_reads_as_a_phrase() {
        let mut traits = Traits::of(&Seed::of("x"));
        traits.species = Species::Pot;
        traits.rarity = Rarity::Epic;
        traits.copper = true;
        assert_eq!(traits.kind(), "an epic stockpot, copper-bottomed");
        traits.rarity = Rarity::Rare;
        traits.copper = false;
        assert_eq!(traits.kind(), "a rare stockpot");
    }
}
