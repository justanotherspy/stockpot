//! What a sous can be dressed in: a hat, a colour, eyes and a manner. These
//! are the person's to choose. What the machine chose is in [`crate::kind`].

/// One of a fixed list of things to choose from.
pub trait Choice: Copy + PartialEq + Sized + 'static {
    /// Every one there is, the plainest first.
    const ALL: &'static [Self];
    /// What one of them is called, as in "there is no hat called".
    const WHAT: &'static str;
    /// The word that picks it.
    fn name(self) -> &'static str;
    /// A few words about it.
    fn about(self) -> &'static str;
    /// How it looks, where it has a look of its own.
    fn sample(self) -> &'static str;

    /// The one called `name`, whatever the case.
    fn named(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|one| one.name().eq_ignore_ascii_case(name.trim()))
    }

    /// The words that pick each of them.
    fn names() -> Vec<&'static str> {
        Self::ALL.iter().map(|one| one.name()).collect()
    }
}

/// An enum of choices: for each, its word, how it looks and a few words about it.
macro_rules! choices {
    (
        $(#[$doc:meta])*
        $name:ident, $what:literal:
        $($variant:ident = $word:literal, $sample:literal, $about:literal;)+
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $(#[doc = $about] $variant,)+
        }

        impl Choice for $name {
            const ALL: &'static [Self] = &[$(Self::$variant,)+];
            const WHAT: &'static str = $what;

            fn name(self) -> &'static str {
                match self { $(Self::$variant => $word,)+ }
            }

            fn about(self) -> &'static str {
                match self { $(Self::$variant => $about,)+ }
            }

            fn sample(self) -> &'static str {
                match self { $(Self::$variant => $sample,)+ }
            }
        }
    };
}

choices! {
    /// What sits on its head. The sample is drawn over the sprite's top row.
    Hat, "hat":
    None = "none", "", "Nothing at all.";
    Toque = "toque", "(~~~)", "The tall white one. It has to be earned.";
    Bandana = "bandana", "====<", "Knotted at the side, for a hot line.";
    Lid = "lid", "_-o-_", "Borrowed from a pot that will want it back.";
    Colander = "colander", "\\:::/", "Lets the steam out and the ideas in.";
    Paper = "paper", "_/^\\_", "Folded from yesterday's order slips.";
    Sprig = "sprig", "\\%/", "A little parsley, for garnish.";
    Cherry = "cherry", ",o", "The one on top.";
}

choices! {
    /// What colour it is drawn in. A drawer turns the name into a colour of its own.
    Colour, "colour":
    Paprika = "paprika", "red", "Warm and red.";
    Saffron = "saffron", "orange", "Golden, and worth its weight.";
    Basil = "basil", "green", "Fresh and green.";
    Mint = "mint", "teal", "Cool, between green and blue.";
    Blueberry = "blueberry", "blue", "A deep blue.";
    Plum = "plum", "purple", "Dark and purple.";
    Rhubarb = "rhubarb", "pink", "Pink, and a little sharp.";
    Cream = "cream", "plain", "The colour of the text around it.";
}

choices! {
    /// What its eyes look like. The sample is one eye.
    Eyes, "kind of eyes":
    Round = "round", "o", "Open and easy.";
    Wide = "wide", "O", "Has seen the size of the order.";
    Dot = "dot", ".", "Small and thoughtful.";
    Bead = "bead", "'", "Bright little beads.";
    Spark = "spark", "*", "Always a new idea.";
    Button = "button", "@", "Stitched on, and none the worse.";
}

choices! {
    /// How it talks.
    Manner, "manner":
    Warm = "warm", "", "Kind words and a pot kept warm for you.";
    Dry = "dry", "", "Says little, and means most of it.";
    Brisk = "brisk", "", "Short calls from the line. Yes, chef.";
    Quiet = "quiet", "", "Keeps you company and says nothing.";
}

impl Eyes {
    /// One eye, as it is drawn.
    #[must_use]
    pub fn glyph(self) -> char {
        self.sample().chars().next().unwrap_or('o')
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::cells;

    fn sound<C: Choice + std::fmt::Debug>() {
        let names = C::names();
        assert!(names.len() >= 4, "{} has too few to choose from", C::WHAT);
        for (at, one) in C::ALL.iter().enumerate() {
            assert_eq!(C::named(one.name()), Some(*one));
            assert_eq!(C::named(&format!(" {} ", one.name().to_uppercase())), Some(*one));
            assert!(one.name().chars().all(|c| c.is_ascii_lowercase()), "{one:?}");
            assert!(!one.about().is_empty() && one.about().is_ascii(), "{one:?}");
            assert!(one.sample().is_ascii(), "{one:?}");
            let mut later = names.iter().skip(at.saturating_add(1));
            assert!(!later.any(|other| *other == one.name()), "{one:?} twice");
        }
        assert_eq!(C::named("no such thing"), None);
    }

    #[test]
    fn every_choice_is_found_by_its_own_name_and_no_other() {
        sound::<Hat>();
        sound::<Colour>();
        sound::<Eyes>();
        sound::<Manner>();
    }

    #[test]
    fn hats_fit_on_a_head_and_eyes_are_one_cell() {
        for hat in Hat::ALL {
            assert!(cells(hat.sample()) <= 7, "{hat:?} is too wide");
        }
        for eyes in Eyes::ALL {
            assert_eq!(cells(eyes.sample()), 1, "{eyes:?}");
            assert!(
                !matches!(eyes.glyph(), 'E' | 'M' | '-'),
                "{eyes:?} would be taken for something else"
            );
        }
    }
}
