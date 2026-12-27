//! `stockpot sous`: a small companion of your own.
//!
//! Every machine gets one sous and always the same one: its species, how rare
//! it is and what it is good at come from a hash of the machine's id
//! ([`kind::Traits`]), and nothing can roll them again. What it is called and
//! what it wears are its person's to choose ([`dress`]) and are kept in one
//! small file ([`prefs`]). It is told a few facts about the day, makes a mood
//! of them ([`mood`]) and has a line to say about it ([`lines`]), every one
//! of which is written out in this crate.
//!
//! It is all local: no network, nothing sent anywhere, and nothing written
//! but that one file.
//!
//! # For a drawer
//!
//! ```ignore
//! let place = sous::Place::here();            // the machine's id, hashed
//! let me = sous::Sous::load(&place);          // one small file read
//! let today = sous::Today::now();
//! let mood = me.mood(&sous::Facts { hour: today.hour, ..Default::default() });
//! let face = me.face(mood.frame());           // one row, at most 7 columns
//! let sprite = me.sprite(mood.pose(clock));   // 4 rows of 11 columns
//! let line = me.line(mood, &today);           // "" for a quiet sous
//! ```
//!
//! # For a status line
//!
//! A status line is drawn every second and may start no program, so it finds
//! the seed with [`Seed::quiet`] (which reads and never asks the platform:
//! `None` on a Mac with no `SOUS_SEED`), reads the choices file its own way
//! and hands the text to [`prefs::Prefs::parse`]. [`Sous::look`] then says
//! which frame and line fit the day and the session together ([`status`]).
//!
//! ```ignore
//! let seed = sous::Seed::quiet(&var, &read)?;
//! let me = sous::Sous::of(seed, sous::prefs::Prefs::parse(&text));
//! let session = sous::Session { context: Some(84), ..Default::default() };
//! let look = me.look(&facts, &session, &today);
//! let face = me.face(look.frame);             // look.line goes beside it
//! ```
//!
//! A drawing is rows of plain text and a [`Colour`]; there are no terminal
//! codes in it.

use std::io::Write;

use color_eyre::Result;

pub mod cli;
pub mod dress;
pub mod kind;
pub mod lines;
pub mod mood;
pub mod prefs;
pub mod seed;
pub mod sous;
pub mod sprite;
pub mod status;
pub mod text;

pub use cli::{Cli, Command};
pub use dress::{Choice, Colour, Eyes, Hat, Manner};
pub use kind::{Rarity, Species, Stat, Traits};
pub use mood::{Ci, Facts, Frame, Mood};
pub use prefs::Key;
pub use seed::Seed;
pub use sous::{Drawing, Place, Sous, Today};
pub use status::{Look, Session, Strain};

/// Runs `stockpot sous` on this machine.
///
/// # Errors
///
/// When a choice is not one there is, the sous's file cannot be written, or
/// `out` cannot be written to.
pub fn run(cli: &Cli, out: &mut impl Write) -> Result<()> {
    cli::run_in(cli, &cli::Env::real(), out)
}
