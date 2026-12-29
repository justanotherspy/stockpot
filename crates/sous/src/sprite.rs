//! How a sous is drawn: a sprite of four rows by eleven columns for each
//! species, with its hat and eyes put on, and a face that fits on one row.
//!
//! Everything is plain ASCII, so it looks the same in any font, and nothing
//! here knows about colour or terminals: the rows come back as text.

use crate::{
    dress::{Choice, Eyes, Hat},
    kind::Species,
    mood::Frame,
};

/// How many columns a sprite takes, always.
pub const WIDTH: usize = 11;

/// How many rows a sprite takes, always.
pub const HEIGHT: usize = 4;

/// The most columns a face takes.
pub const FACE_WIDTH: usize = 7;

/// How far to either side of its head a hat clears what was there.
const BRIM: usize = 3;

/// One species, drawn. In the body and the face `E` stands for an eye and `M`
/// for the mouth; no drawing uses those two letters for anything else.
struct Shape {
    /// What is above it when it wears no hat.
    top: &'static str,
    /// The rest of it.
    body: [&'static str; 3],
    /// The column a hat is centred on.
    head: usize,
    /// All of it on one row.
    face: &'static str,
}

const fn shape(species: Species) -> Shape {
    let (top, body, head, face) = match species {
        Species::Kettle => {
            ("    ,-.    ", ["  .-'-'-.  ", " (  EME  )>", "  `-----'  "], 5, "(EME)>")
        }
        Species::Dumpling => {
            ("     ~     ", ["   ,www.   ", "  ( EME )  ", "   `---'   "], 5, "{EME}")
        }
        Species::Whisk => {
            ("     |     ", ["    /|\\    ", "   (EME)   ", "    \\|/    "], 5, "-(EME)")
        }
        Species::Mug => ("    ~ ~    ", ["  .-----.  ", "  | EME |) ", "  `-----'  "], 5, "[EME])"),
        Species::Ladle => {
            ("         ,)", ["  .---. // ", " ( EME )/  ", "  `---'    "], 4, "(EME)/")
        }
        Species::Mill => {
            ("     o     ", ["    /^\\    ", "   |EME|   ", "   /___\\   "], 5, "|EME|")
        }
        Species::Toaster => {
            ("   n   n   ", [" .-'---'-. ", " |  EME  |]", " `-------' "], 5, "[EME]")
        }
        Species::Pot => {
            ("    _o_    ", ["  .-----.  ", " =| EME |= ", "  `-----'  "], 5, "=|EME|=")
        }
        Species::Egg => ("           ", ["    .-.    ", "   (EME)   ", "   \\___/   "], 5, "(EME)"),
        Species::Onion => {
            ("    \\|/    ", ["    .^.    ", "  ((EME))  ", "   `-v-'   "], 5, "((EME))")
        }
        Species::Loaf => ("    ~  ~   ", ["  ,/-/-/.  ", " (  EME  ) ", " `-------' "], 5, "<EME>"),
        Species::Jar => {
            ("   =====   ", ["   |___|   ", "  / EME \\  ", "  \\_____/  "], 5, "/EME\\")
        }
        Species::Clove => {
            ("     ,     ", ["   ./|\\.   ", "  ( EME )  ", "   `~~~'   "], 5, ",(EME)")
        }
        Species::Timer => {
            ("    _|_    ", ["  .'---'.  ", " :  EME  : ", "  '.___.'  "], 5, ":EME:")
        }
        Species::Mitt => ("           ", ["  .----._  ", "  | EME  ) ", "  `-----'  "], 4, "|EME)"),
        Species::Pan => {
            ("    ~~     ", [" .-----.   ", "(  EME  )==", " `-----'   "], 4, "(EME)==")
        }
    };
    Shape { top, body, head, face }
}

/// The eye and the mouth a frame is drawn with.
fn features(eyes: Eyes, frame: Frame) -> (char, char) {
    match frame {
        Frame::Idle => (eyes.glyph(), '_'),
        Frame::Happy => (eyes.glyph(), 'v'),
        Frame::Worried => (eyes.glyph(), '~'),
        Frame::Blink | Frame::Asleep => ('-', '_'),
        Frame::Snore => ('-', 'o'),
    }
}

/// `row` with its eyes and mouth put in.
fn faced(row: &str, (eye, mouth): (char, char)) -> String {
    row.chars()
        .map(|c| match c {
            'E' => eye,
            'M' => mouth,
            other => other,
        })
        .collect()
}

/// Writes `c` at `column` of `row`, if the row is that long.
fn put(row: &mut [char], column: usize, c: char) {
    if let Some(cell) = row.get_mut(column) {
        *cell = c;
    }
}

/// The row above the head: the species' own, or the hat, with whatever the
/// frame adds.
fn top(shape: &Shape, hat: Hat, frame: Frame, copper: bool) -> String {
    let mut row: Vec<char> = shape.top.chars().collect();
    row.resize(WIDTH, ' ');
    if hat != Hat::None {
        // The hat takes the place of what was over the head, and leaves the
        // rest of the row (a ladle's handle) alone.
        let drawn: Vec<char> = hat.sample().chars().collect();
        (shape.head.saturating_sub(BRIM)..=shape.head.saturating_add(BRIM))
            .for_each(|column| put(&mut row, column, ' '));
        let from = shape.head.saturating_sub(drawn.len() / 2);
        (from..).zip(drawn).for_each(|(column, c)| put(&mut row, column, c));
    }
    // Sleep rises from beside the head, clear of a hat and of a handle.
    let beside = shape.head.saturating_add(BRIM);
    match frame {
        Frame::Asleep => put(&mut row, beside, 'z'),
        Frame::Snore => {
            put(&mut row, beside, 'z');
            put(&mut row, beside.saturating_add(1), 'Z');
        }
        // The copper ones catch the light, and lose it when they blink.
        Frame::Idle | Frame::Happy | Frame::Worried if copper => put(&mut row, 0, '*'),
        _ => {}
    }
    row.into_iter().collect()
}

/// The sprite: [`HEIGHT`] rows, each exactly [`WIDTH`] columns.
#[must_use]
pub fn sprite(species: Species, hat: Hat, eyes: Eyes, frame: Frame, copper: bool) -> Vec<String> {
    let shape = shape(species);
    let features = features(eyes, frame);
    std::iter::once(top(&shape, hat, frame, copper))
        .chain(shape.body.iter().map(|row| faced(row, features)))
        .collect()
}

/// The face: one row of at most [`FACE_WIDTH`] columns.
#[must_use]
pub fn face(species: Species, eyes: Eyes, frame: Frame) -> String {
    faced(shape(species).face, features(eyes, frame))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::cells;

    #[test]
    fn every_sprite_is_four_rows_of_eleven_plain_columns() {
        for species in Species::ALL {
            for hat in Hat::ALL {
                for eyes in Eyes::ALL {
                    for frame in Frame::ALL {
                        for copper in [false, true] {
                            let rows = sprite(species, *hat, *eyes, frame, copper);
                            let what = format!("{species:?} {hat:?} {eyes:?} {frame:?}: {rows:#?}");
                            assert_eq!(rows.len(), HEIGHT, "{what}");
                            for row in &rows {
                                assert_eq!(cells(row), WIDTH, "{what}");
                                assert!(
                                    row.chars().all(|c| c == ' ' || c.is_ascii_graphic()),
                                    "{what}"
                                );
                                assert!(
                                    !row.contains(['E', 'M']),
                                    "a face was left unfilled: {what}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_face_fits_on_one_short_row_and_is_its_species_own() {
        let faces: Vec<String> =
            Species::ALL.iter().map(|species| face(*species, Eyes::Round, Frame::Idle)).collect();
        for (at, (species, drawn)) in Species::ALL.iter().zip(&faces).enumerate() {
            assert!(cells(drawn) <= FACE_WIDTH && cells(drawn) >= 5, "{species:?}: {drawn}");
            assert!(drawn.contains("o_o"), "{species:?}: {drawn}");
            assert!(!faces.iter().skip(at + 1).any(|other| other == drawn), "{drawn} twice");
        }
        assert_eq!(face(Species::Pot, Eyes::Spark, Frame::Happy), "=|*v*|=");
        assert_eq!(face(Species::Kettle, Eyes::Wide, Frame::Blink), "(-_-)>");
    }

    #[test]
    fn the_face_is_in_the_body_once_and_changes_with_the_frame() {
        for species in Species::ALL {
            let shape = shape(species);
            let holding = shape.body.iter().filter(|row| row.contains("EME")).count();
            assert_eq!(holding, 1, "{species:?}");
            let all: Vec<_> = Frame::ALL
                .iter()
                .map(|frame| sprite(species, Hat::None, Eyes::Dot, *frame, false))
                .collect();
            for (at, rows) in all.iter().enumerate() {
                assert!(
                    !all.iter().skip(at + 1).any(|other| other == rows),
                    "{species:?}: two frames alike"
                );
            }
            let drawn = |frame| sprite(species, Hat::None, Eyes::Bead, frame, false).join("\n");
            assert!(drawn(Frame::Idle).contains("'_'"));
            assert!(drawn(Frame::Happy).contains("'v'"));
            assert!(drawn(Frame::Worried).contains("'~'"));
            assert!(drawn(Frame::Blink).contains("-_-"));
            assert!(drawn(Frame::Snore).contains("-o-") && drawn(Frame::Snore).contains('Z'));
        }
    }

    #[test]
    fn a_hat_sits_over_the_head_and_nothing_else_moves() {
        for species in Species::ALL {
            let bare = sprite(species, Hat::None, Eyes::Round, Frame::Idle, false);
            assert_eq!(bare.first().map(String::as_str), Some(shape(species).top), "{species:?}");
            for hat in Hat::ALL.iter().filter(|hat| **hat != Hat::None) {
                let worn = sprite(species, *hat, Eyes::Round, Frame::Idle, false);
                let top = worn.first().unwrap();
                assert!(top.contains(hat.sample()), "{species:?} {hat:?}: {top:?}");
                assert_eq!(worn.get(1..), bare.get(1..), "{species:?} {hat:?}");
                // Centred on the head, within a column.
                let from = top.find(hat.sample()).unwrap();
                let middle = from + hat.sample().len() / 2;
                assert_eq!(middle, shape(species).head, "{species:?} {hat:?}: {top:?}");
            }
        }
        // What is beside the head stays: a ladle keeps the end of its handle.
        let ladle = sprite(Species::Ladle, Hat::Toque, Eyes::Round, Frame::Idle, false);
        assert_eq!(ladle.first().map(String::as_str), Some("  (~~~)  ,)"));
    }

    #[test]
    fn sleep_rises_beside_the_head_and_covers_nothing() {
        for species in Species::ALL {
            let awake = sprite(species, Hat::None, Eyes::Round, Frame::Idle, false).remove(0);
            for (frame, marks) in [(Frame::Asleep, "z"), (Frame::Snore, "zZ")] {
                let asleep = sprite(species, Hat::None, Eyes::Round, frame, false).remove(0);
                assert!(asleep.contains(marks), "{species:?}: {asleep:?}");
                let kept =
                    awake.chars().zip(asleep.chars()).all(|(was, is)| was == ' ' || was == is);
                assert!(kept, "{species:?} lost part of itself: {awake:?} became {asleep:?}");
            }
        }
    }

    #[test]
    fn the_copper_ones_glint_until_they_blink() {
        let top =
            |frame, copper| sprite(Species::Egg, Hat::None, Eyes::Round, frame, copper).remove(0);
        assert!(top(Frame::Idle, true).starts_with('*'));
        assert!(top(Frame::Happy, true).starts_with('*'));
        assert!(!top(Frame::Blink, true).contains('*'));
        assert!(!top(Frame::Asleep, true).contains('*'));
        assert!(!top(Frame::Idle, false).contains('*'));
    }
}
