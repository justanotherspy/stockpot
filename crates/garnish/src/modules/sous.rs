//! `sous`: the machine's sous in a status line (SPEC § 3.9).
//!
//! The drawings, the moods and every line it can say are the `sous` crate's.
//! This module finds the machine's sous without starting a program (its id
//! and its person's choices: two small reads, at most once a tick and only
//! when the module is placed), tells it what the payload says about the
//! session, and places the face it answers with.

use std::path::Path;
use std::time::Duration;

use ::sous::prefs::Prefs;
use ::sous::{Colour, Facts, Mood, Seed, Session, Sous, Today};

use crate::ansi::{Color, Segment, Style};
use crate::config::Config;
use crate::config::schema::{ColorSpec, Kind, ModuleCfg, ModuleSchema, OptSpec, Value};
use crate::payload::Payload;
use crate::render::Clock;

use super::{Ctx, Module, Rendered, seg};

/// The module's id.
pub const ID: &str = "sous";

/// When the sous says its line: `say`'s values, each a [`Say`].
const SAY: &[&str] = &["never", "strained", "always"];

/// When a line follows the face (`say`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Say {
    /// The face alone.
    Never,
    /// Only while something presses on it ([`Shown::pressing`]).
    #[default]
    Strained,
    /// The mood's line the rest of the time.
    Always,
}

impl Say {
    /// The value a config's word names; the default for a word that is none
    /// of `say`'s, which the config parser never lets through.
    #[must_use]
    pub fn named(word: &str) -> Self {
        match word {
            "never" => Self::Never,
            "always" => Self::Always,
            _ => Self::Strained,
        }
    }
}

/// What a sous shows in a status line at one moment: the one rule the
/// module and a caller's own row (`stockpot line`) both draw by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// The face: plain ASCII without a blank, seven cells at most.
    pub face: String,
    /// The colour its person chose for it.
    pub colour: Colour,
    /// Its name, when the name was asked for: one line with nothing in it
    /// that a terminal would act on.
    pub name: Option<String>,
    /// What it says, when it has something to say and `say` lets it.
    pub line: Option<&'static str>,
    /// Something presses on it: the session is strained, a check has
    /// failed, or the day's work is done. Its line is then why.
    pub pressing: bool,
}

impl Shown {
    /// The sous `me` told the day's `facts` and the `session`, drawn `beat`
    /// into its mood's frames (zero holds the mood's own frame; a strained
    /// face holds still whatever the beat). `None` for a face that would be
    /// empty.
    #[must_use]
    pub fn of(
        me: &Sous,
        facts: &Facts,
        session: &Session,
        today: &Today,
        beat: Duration,
        say: Say,
        show_name: bool,
    ) -> Option<Self> {
        let look = me.look(facts, session, today);
        // Frame 0 of a mood's count is the mood's own.
        let frame = if look.strain.is_some() { look.frame } else { look.mood.pose(beat) };
        let drawing = me.face(frame);
        let face = drawing.lines.into_iter().next().filter(|row| !row.is_empty())?;
        let pressing = look.strain.is_some() || matches!(look.mood, Mood::Alarmed | Mood::Spent);
        let says = match say {
            Say::Never => false,
            Say::Strained => pressing,
            Say::Always => true,
        };
        Some(Self {
            face,
            colour: drawing.colour,
            // A name read from the choices file is already plain; one a
            // caller made up is made so here.
            name: show_name.then(|| ::sous::text::plain(&me.name)),
            line: Some(look.line).filter(|line| says && !line.is_empty()),
            pressing,
        })
    }
}

/// What `[modules.sous]` asks for, for a caller's own row.
///
/// It is handed to a caller that shows the sous in a row of its own under
/// garnish's (`stockpot line`), so one table of the config decides both. It
/// is made of the config and the clock alone: nothing is read for it, and
/// the caller reads the sous ([`Whose::find`]) only when it draws one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aside {
    /// When its line follows the face.
    pub say: Say,
    /// Whether its name follows the face.
    pub show_name: bool,
    /// Whether the face is in its own colour.
    pub own_color: bool,
    /// The day and the hour of the tick, in its zone.
    pub today: Today,
}

impl Aside {
    /// What `config` asks for at `clock`'s moment, or `None` when the row
    /// should show no sous: `[modules.sous] enabled = false` switches it
    /// off there too, and a config that places the module on a row of its
    /// own already shows the face, which is enough once.
    #[must_use]
    pub fn of(config: &Config, clock: &Clock) -> Option<Self> {
        let cfg = config.modules.get(ID).filter(|cfg| cfg.enabled)?;
        if config.rows.iter().any(|row| row.ids().any(|id| id == ID)) {
            return None;
        }
        Some(Self {
            say: Say::named(cfg.str("say")),
            show_name: cfg.bool("show_name"),
            own_color: cfg.bool("own_color"),
            today: today(clock.now, &clock.tz),
        })
    }
}

/// Most bytes of a file the seed is made of (the machine's id, or its name
/// where it has none). Both are a line of text.
pub const MAX_ID_BYTES: u64 = 4096;

/// Most bytes of the choices file: the `sous` crate's own limit, past which
/// it is not that crate's file.
pub const MAX_CHOICES_BYTES: u64 = 64 * 1024;

/// What the sample sous of a pinned render is made of.
const SAMPLE_SEED: &str = "garnish: the sous of the samples";

/// The seconds an animation counts before it starts again: every mood's
/// frames come round within it, and a count that small never overflows.
const ROUND_SECS: usize = 3600;

/// Whose sous a render draws (`Clock.sous`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Whose {
    /// A sample made of a fixed seed, with nothing read: every pinned
    /// render, so docs and goldens are the same on every machine.
    #[default]
    Sample,
    /// The machine's own: its id and its person's choices, read when the
    /// module is placed.
    Machine,
}

impl Whose {
    /// The sous to draw, or `None` when the machine's cannot be found
    /// without starting a program.
    #[must_use]
    pub fn find(self) -> Option<Sous> {
        match self {
            Self::Sample => Some(Sous::of(Seed::of(SAMPLE_SEED), Prefs::default())),
            Self::Machine => machine(&|name| std::env::var(name).ok(), &|path, limit| {
                crate::claude_settings::read_regular(path, limit).ok().flatten()
            }),
        }
    }
}

/// The machine's sous, found by reading alone.
///
/// `var` reads the environment and `read` at most so many bytes of a file
/// (`None` for one that is missing or cannot be read), so a test stands in
/// for both. The seed is the one `stockpot sous` makes wherever that only
/// reads; `None` where the platform would have to be asked (a Mac without
/// `SOUS_SEED`) and when an id file is longer than [`MAX_ID_BYTES`], since
/// a seed made of part of it would be another sous. Choices that are
/// missing, too long or not a JSON object give the sous as it was born.
#[must_use]
pub fn machine(
    var: &dyn Fn(&str) -> Option<String>,
    read: &dyn Fn(&Path, u64) -> Option<Vec<u8>>,
) -> Option<Sous> {
    // One byte past the cap tells a file at it from one over it.
    let text = |path: &Path, limit: u64| -> Result<Option<String>, ()> {
        let Some(bytes) = read(path, limit.saturating_add(1)) else { return Ok(None) };
        if u64::try_from(bytes.len()).is_ok_and(|n| n > limit) {
            return Err(());
        }
        Ok(String::from_utf8(bytes).ok())
    };
    let cut = std::cell::Cell::new(false);
    let seed = Seed::quiet(var, &|path| {
        text(path, MAX_ID_BYTES).unwrap_or_else(|()| {
            cut.set(true);
            None
        })
    })?;
    if cut.get() {
        return None;
    }
    let choices = ::sous::prefs::file(var)
        .and_then(|file| text(&file, MAX_CHOICES_BYTES).ok().flatten())
        .unwrap_or_default();
    Some(Sous::of(seed, Prefs::parse(&choices)))
}

/// What a payload says about its session, for a sous to react to.
///
/// How full the context window is, how long the session has run, and the
/// fuller of the five-hour and seven-day limits. Percentages are whole,
/// rounded as the `whole` style prints them. `stockpot line` hands the
/// same numbers to the same sous, so both rows show one face.
#[must_use]
pub fn session_of(payload: &Payload) -> Session {
    let whole = |p: f64| u8::try_from(crate::num::round_to_u64(crate::num::clamp_percent(p))).ok();
    let limits = payload.rate_limits.as_ref();
    let used = |window: Option<&crate::payload::RateWindow>| {
        window.and_then(|w| w.used_percentage).and_then(whole)
    };
    Session {
        context: payload.context_window.as_ref().and_then(|c| c.used_percentage).and_then(whole),
        minutes: payload
            .cost
            .as_ref()
            .and_then(|c| c.total_duration_ms)
            .map(|ms| u32::try_from(ms / 60_000).unwrap_or(u32::MAX)),
        limit: used(limits.and_then(|l| l.five_hour.as_ref()))
            .max(used(limits.and_then(|l| l.seven_day.as_ref()))),
    }
}

/// The day and the hour of a tick, in its zone.
#[must_use]
pub fn today(now: jiff::Timestamp, tz: &jiff::tz::TimeZone) -> Today {
    let zoned = now.to_zoned(tz.clone());
    Today::at(zoned.date(), u8::try_from(zoned.hour()).unwrap_or(0))
}

/// One of the sixteen colours every terminal has for a sous's own colour,
/// the ones `stockpot sous` paints with; `None` for `cream`, which is the
/// colour of the text around it.
#[must_use]
pub const fn ansi_of(colour: Colour) -> Option<Color> {
    match colour {
        Colour::Paprika => Some(Color::Ansi(1)),
        Colour::Basil => Some(Color::Ansi(2)),
        Colour::Saffron => Some(Color::Ansi(3)),
        Colour::Blueberry => Some(Color::Ansi(4)),
        Colour::Plum => Some(Color::Ansi(5)),
        Colour::Mint => Some(Color::Ansi(6)),
        Colour::Rhubarb => Some(Color::Ansi(13)),
        Colour::Cream => None,
    }
}

/// `sous`: the machine's sous, its face first.
pub struct SousModule;

impl Module for SousModule {
    fn schema(&self) -> ModuleSchema {
        ModuleSchema {
            id: ID,
            measure: None,
            summary: "The machine's sous: its face, and a line when the session is strained.",
            doc: "The sous is stockpot's companion, one to a machine: its species comes from a hash of the machine's id, and its name, colour, eyes and manner are what `stockpot sous` keeps. Here it shows its face and reacts to what the payload says: a rate limit (five-hour or seven-day) at 90% or more, the context window at 80% or more, or a session three hours long weigh on it, in that order; otherwise it is asleep before 06:00 and in the mood of the hour after. Every line it can say is written out in the `sous` crate, 44 cells at most; a sous whose manner is `quiet` says nothing. The tick starts no program for it and reads two small files at most once: the machine's id (`SOUS_SEED` stands in for it, and is the only way to have a sous here on macOS, where the id would take a program to ask for) and `sous.json` in stockpot's configuration directory. The id and its hash are never shown or kept. `stockpot line` shows the same sous at the end of the row it adds, with this table's `say`, `show_name` and `own_color`: `enabled = false` here takes it out of that row too, and a config that places the module shows it once, where it is placed. The samples below are of a sample sous, not this machine's.",
            sources: &[
                "/etc/machine-id (or SOUS_SEED; hashed, never kept)",
                "~/.config/stockpot/sous.json",
                "context_window.used_percentage",
                "cost.total_duration_ms",
                "rate_limits.five_hour.used_percentage",
                "rate_limits.seven_day.used_percentage",
            ],
            refresh: 0,
            opts: vec![
                OptSpec::new(
                    "say",
                    Kind::Enum(SAY),
                    "When its line follows the face: `never`; `strained`, only while a rate limit, the context window or the session's length weighs on it; or `always`, the mood's line the rest of the time.",
                    Value::Str("strained".into()),
                )
                .minimal(Value::Str("never".into()))
                .full(Value::Str("always".into())),
                OptSpec::new(
                    "show_name",
                    Kind::Bool,
                    "Show its name after the face.",
                    Value::Bool(false),
                )
                .full(Value::Bool(true)),
                OptSpec::new(
                    "own_color",
                    Kind::Bool,
                    "Draw the face in the colour chosen with `stockpot sous`, as one of the terminal's 16 colours (`cream` is the `face` colour). Off, the face is the `face` colour.",
                    Value::Bool(true),
                ),
            ],
            icons: Vec::new(),
            colors: vec![
                ColorSpec {
                    key: "face",
                    doc: "The face, with `own_color` off or for a `cream` sous.",
                    default: "accent",
                },
                ColorSpec { key: "name", doc: "Its name.", default: "text" },
                ColorSpec { key: "line", doc: "The line of a mood.", default: "muted" },
                ColorSpec {
                    key: "strained",
                    doc: "The line while the session is strained.",
                    default: "warn",
                },
            ],
        }
    }

    fn render(&self, ctx: &Ctx<'_>, cfg: &ModuleCfg) -> Rendered {
        let Some(me) = ctx.sous() else { return Rendered::empty() };
        let today = today(ctx.now, &ctx.tz);
        // The payload knows the hour and the session; the checks and the
        // day's work are `stockpot line`'s to tell it.
        let facts = Facts { hour: today.hour, ..Facts::default() };
        // A mood goes through its frames by the tick's clock, and holds its
        // own while animations are off.
        let beat = Duration::from_secs(u64::try_from(ctx.frame(1.0, ROUND_SECS)).unwrap_or(0));
        let say = Say::named(cfg.str("say"));
        let session = session_of(ctx.payload);
        let Some(shown) = Shown::of(me, &facts, &session, &today, beat, say, cfg.bool("show_name"))
        else {
            return Rendered::empty();
        };
        let own = ansi_of(shown.colour).filter(|_| cfg.bool("own_color"));
        let mut segs =
            vec![Segment::styled(&shown.face, Style::fg(own.unwrap_or_else(|| cfg.color("face"))))];
        if let Some(name) = &shown.name {
            segs.push(seg(cfg, format!(" {name}"), "name"));
        }
        if let Some(line) = shown.line {
            let key = if shown.pressing { "strained" } else { "line" };
            segs.push(seg(cfg, format!(" {line}"), key));
        }
        Rendered::fresh(segs)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use ::sous::{Choice, Manner, Strain};

    use super::*;
    use crate::ansi::{display_width, strip_ansi};
    use crate::render::{Clock, render_lines_at, render_plain_at};

    /// The config of the module alone on an unframed row.
    fn config(extra: &str) -> crate::config::Config {
        let text = format!(
            "icons = \"unicode\"\n[frame]\nstyle = \"none\"\nfill = false\n[[line]]\nmodules = [\"sous\"]\n[modules.sous]\n{extra}"
        );
        let (config, errs) = crate::config::parse(&text, &crate::modules::SCHEMAS);
        assert!(errs.is_empty(), "{errs:?}");
        config
    }

    /// The module alone, plain, for a payload fixture under a clock.
    fn row_for(fixture: &str, extra: &str, clock: &Clock) -> String {
        let payload = crate::fixtures::payload(fixture);
        strip_ansi(&render_plain_at(&payload, &config(extra), Some(120), clock))
            .trim_end()
            .to_owned()
    }

    /// The pinned clock at an hour of its day (it is pinned at 16:00 UTC).
    fn at_hour(hour: i64) -> Clock {
        let base = Clock::fixed();
        let now = jiff::Timestamp::from_second(
            base.now.as_second().saturating_add(hour.saturating_sub(16).saturating_mul(3600)),
        )
        .unwrap();
        Clock { now, ..base }
    }

    /// The sample sous every pinned render draws.
    fn sample() -> Sous {
        Whose::Sample.find().unwrap()
    }

    /// A reader of the files in `files`, counting what it is asked for.
    fn reader<'a>(
        files: &'a BTreeMap<PathBuf, Vec<u8>>,
        asked: &'a std::cell::RefCell<Vec<PathBuf>>,
    ) -> impl Fn(&Path, u64) -> Option<Vec<u8>> + 'a {
        |path, limit| {
            asked.borrow_mut().push(path.to_owned());
            files
                .get(path)
                .map(|bytes| bytes.iter().copied().take(usize::try_from(limit).unwrap()).collect())
        }
    }

    fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_owned())
    }

    /// SPEC § 3.9: a pinned render draws the sample and reads nothing, and
    /// the three presets are the face, the face with a line only under
    /// strain, and the face, the name and a line always.
    #[test]
    fn the_presets_show_the_face_then_a_line_then_the_name() {
        let me = sample();
        let face = me.face(Mood::Steady.frame()).lines.remove(0);
        let calm = "subscription-full";
        let clock = Clock::fixed();
        assert_eq!(row_for(calm, "preset = \"minimal\"\n", &clock), face);
        assert_eq!(row_for(calm, "", &clock), face, "nothing weighs on this session");
        let today = today(clock.now, &clock.tz);
        let mood_line = me.line(Mood::Steady, &today);
        assert!(!mood_line.is_empty(), "the sample sous is not a quiet one");
        assert_eq!(
            row_for(calm, "preset = \"full\"\n", &clock),
            format!("{face} {} {mood_line}", me.name)
        );
        // A context window at 96%: the worried face, and its line by default.
        let worried = me.face(Strain::Context.frame()).lines.remove(0);
        let said = me.said_of(Strain::Context, &today);
        assert_eq!(row_for("ctx-1m-96", "", &clock), format!("{worried} {said}"));
        assert_eq!(row_for("ctx-1m-96", "say = \"never\"\n", &clock), worried);
        assert_eq!(row_for("ctx-1m-96", "preset = \"minimal\"\n", &clock), worried);
        assert_eq!(
            row_for("ctx-1m-96", "show_name = true\n", &clock),
            format!("{worried} {} {said}", me.name)
        );
        assert_ne!(face, worried);
    }

    /// SPEC § 3.9: asleep before six by the tick's own clock and zone, and
    /// a rate limit about to run out wakes it.
    #[test]
    fn it_sleeps_at_night_by_the_ticks_clock() {
        let me = sample();
        let asleep = me.face(Mood::Asleep.frame()).lines.remove(0);
        assert_eq!(row_for("subscription-full", "", &at_hour(3)), asleep);
        assert_ne!(row_for("subscription-full", "", &at_hour(9)), asleep);
        let tokyo = Clock {
            tz: jiff::tz::TimeZone::get("Asia/Tokyo").unwrap_or(jiff::tz::TimeZone::UTC),
            ..at_hour(18)
        };
        // 18:00 UTC is 03:00 in Tokyo, when the zone is to be had here.
        if tokyo.tz != jiff::tz::TimeZone::UTC {
            assert_eq!(row_for("subscription-full", "", &tokyo), asleep);
        }
        let worried = me.face(Strain::Limit.frame()).lines.remove(0);
        let payload = Payload::parse(
            "{\"session_id\": \"s\", \"rate_limits\": {\"five_hour\": {\"used_percentage\": 93.2}}}",
        )
        .unwrap();
        let out = strip_ansi(&render_plain_at(&payload, &config(""), Some(120), &at_hour(3)));
        assert!(out.starts_with(&worried), "{out}");
        assert!(out.trim_end().len() > worried.len(), "it says why: {out}");
    }

    /// What the payload says, as the sous is told it: rounded as printed,
    /// the fuller of the two windows, the spend limit left out, and wrong
    /// numbers held to what a percentage can be.
    #[test]
    fn the_session_is_read_from_the_payload_alone() {
        let of = |json: &str| session_of(&Payload::parse(json).unwrap());
        assert_eq!(of("{}"), Session::default());
        let full = of(
            "{\"context_window\": {\"used_percentage\": 79.5}, \"cost\": {\"total_duration_ms\": 10859999}, \"rate_limits\": {\"five_hour\": {\"used_percentage\": 12.0}, \"seven_day\": {\"used_percentage\": 89.6}, \"spend_limit\": {\"used_percentage\": 250.0}}}",
        );
        assert_eq!(full, Session { context: Some(80), minutes: Some(180), limit: Some(90) });
        assert_eq!(::sous::Strain::of(&full), Some(Strain::Limit));
        let odd = of(
            "{\"context_window\": {\"used_percentage\": 1e300}, \"cost\": {\"total_duration_ms\": 18446744073709551615}, \"rate_limits\": {\"five_hour\": {\"used_percentage\": -4}}}",
        );
        assert_eq!(odd, Session { context: Some(100), minutes: Some(u32::MAX), limit: Some(0) });
        let one = of("{\"rate_limits\": {\"seven_day\": {\"used_percentage\": 41}}}");
        assert_eq!(one.limit, Some(41));
    }

    /// SPEC § 3.9: the machine's sous is found by reading alone. A seed in
    /// the environment reads no id file; the choices come from stockpot's
    /// directory under an absolute `XDG_CONFIG_HOME` or the home; and no
    /// file is asked for more than its cap and one byte.
    #[test]
    fn the_machines_sous_is_two_small_reads() {
        let choices = br#"{"name": "Roux", "colour": "mint", "manner": "dry"}"#.to_vec();
        let files: BTreeMap<PathBuf, Vec<u8>> = [
            (PathBuf::from("/etc/machine-id"), b"0123456789abcdef0123456789abcdef\n".to_vec()),
            (PathBuf::from("/home/dev/.config/stockpot/sous.json"), choices),
            (PathBuf::from("/xdg/stockpot/sous.json"), b"{\"name\": \"Jus\"}".to_vec()),
        ]
        .into();
        let asked = std::cell::RefCell::new(Vec::new());
        let read = reader(&files, &asked);
        let home = vars(&[("HOME", "/home/dev")]);
        let me = machine(&home, &read).unwrap();
        assert_eq!((me.name.as_str(), me.colour, me.manner), ("Roux", Colour::Mint, Manner::Dry));
        assert_eq!(
            *asked.borrow(),
            [
                PathBuf::from("/etc/machine-id"),
                PathBuf::from("/home/dev/.config/stockpot/sous.json")
            ],
            "two reads, the id first"
        );
        // The same machine without its choices is the same sous as born.
        let bare = machine(&vars(&[("HOME", "/nowhere")]), &read).unwrap();
        assert_eq!(bare.traits, me.traits);
        assert_ne!(bare.name, "Roux");
        // A seed from the environment: no id file is read, and it is
        // another sous than the machine's.
        asked.borrow_mut().clear();
        let given =
            machine(&vars(&[("SOUS_SEED", "pepper"), ("XDG_CONFIG_HOME", "/xdg")]), &read).unwrap();
        assert_eq!(*asked.borrow(), [PathBuf::from("/xdg/stockpot/sous.json")]);
        assert_eq!(given.name, "Jus");
        assert_eq!(given, Sous::of(Seed::of("given:pepper"), Prefs::parse("{\"name\": \"Jus\"}")));
        // A relative or empty base is not followed into the working directory.
        for base in ["", "xdg", "./xdg"] {
            asked.borrow_mut().clear();
            let env = move |name: &str| match name {
                "SOUS_SEED" => Some("pepper".to_owned()),
                "XDG_CONFIG_HOME" => Some(base.to_owned()),
                _ => None,
            };
            assert_eq!(machine(&env, &read).unwrap().name, given.traits.name, "{base:?}");
            assert!(asked.borrow().is_empty(), "{base:?}: {:?}", asked.borrow());
        }
    }

    /// An id file over the cap is nobody's sous, never part of one; choices
    /// over theirs, or that are not a JSON object or not text, choose
    /// nothing.
    #[test]
    fn a_file_over_its_cap_is_never_read_in_part() {
        let long_id = vec![b'a'; usize::try_from(MAX_ID_BYTES).unwrap() + 1];
        let at_cap = vec![b'a'; usize::try_from(MAX_ID_BYTES).unwrap()];
        let asked = std::cell::RefCell::new(Vec::new());
        let none = vars(&[("HOME", "/home/dev")]);
        // An id file that is there is read on every platform, so neither
        // answer depends on whether this one would ask a program for it.
        let over: BTreeMap<PathBuf, Vec<u8>> = [(PathBuf::from("/etc/machine-id"), long_id)].into();
        assert_eq!(machine(&none, &reader(&over, &asked)), None);
        let fits: BTreeMap<PathBuf, Vec<u8>> = [(PathBuf::from("/etc/machine-id"), at_cap)].into();
        assert!(machine(&none, &reader(&fits, &asked)).is_some());
        let born = machine(&vars(&[("SOUS_SEED", "pepper")]), &|_, _| None).unwrap();
        let mut big = br#"{"name": "Roux", "pad": ""#.to_vec();
        big.resize(usize::try_from(MAX_CHOICES_BYTES).unwrap(), b' ');
        big.extend_from_slice(b"\"}");
        for bad in [big, b"[1, 2]".to_vec(), b"not json".to_vec(), vec![0xff, 0xfe, b'{', b'}']] {
            let files: BTreeMap<PathBuf, Vec<u8>> =
                [(PathBuf::from("/xdg/stockpot/sous.json"), bad)].into();
            let env = vars(&[("SOUS_SEED", "pepper"), ("XDG_CONFIG_HOME", "/xdg")]);
            assert_eq!(machine(&env, &reader(&files, &asked)).unwrap(), born);
        }
        // Nothing is asked for past its cap and the one byte that tells.
        let caps = std::cell::RefCell::new(Vec::new());
        let _ = machine(&vars(&[("HOME", "/home/dev")]), &|path, limit| {
            caps.borrow_mut().push((path.to_owned(), limit));
            None
        });
        for (path, limit) in caps.borrow().iter() {
            let cap = if path.ends_with("sous.json") { MAX_CHOICES_BYTES } else { MAX_ID_BYTES };
            assert_eq!(*limit, cap + 1, "{}", path.display());
        }
    }

    /// The face is in the sous's own colour, one of the terminal's sixteen,
    /// unless that is switched off or the sous is cream; a strained line
    /// takes its own colour.
    #[test]
    fn the_face_takes_the_colour_its_person_chose() {
        let me = sample();
        let payload = crate::fixtures::payload("ctx-1m-96");
        let lines = |extra: &str| {
            render_lines_at(&payload, &config(extra), Some(120), &Clock::fixed()).remove(0)
        };
        let own = lines("");
        let cfg = config("");
        let module = cfg.modules.get("sous").unwrap();
        assert_eq!(own[0].style.fg, ansi_of(me.colour).unwrap_or_else(|| module.color("face")));
        assert_eq!(own[1].style.fg, module.color("strained"));
        let themed = lines("own_color = false\n");
        assert_eq!(themed[0].style.fg, module.color("face"));
        assert_eq!(themed[0].text(), own[0].text());
        // Every colour but cream has one of the sixteen, each its own.
        let mut seen = Vec::new();
        for colour in Colour::ALL {
            match ansi_of(*colour) {
                Some(Color::Ansi(n)) => {
                    assert!(n < 16 && !seen.contains(&n), "{colour:?}");
                    seen.push(n);
                }
                None => assert_eq!(*colour, Colour::Cream),
                other => panic!("{colour:?} is {other:?}"),
            }
        }
    }

    /// Each word the schema lists for `say` names its own value, and a word
    /// that is none of them is the default.
    #[test]
    fn every_word_of_say_names_its_own_value() {
        let values: Vec<Say> = SAY.iter().map(|word| Say::named(word)).collect();
        assert_eq!(values, [Say::Never, Say::Strained, Say::Always]);
        assert_eq!(Say::named("loud"), Say::default());
        assert_eq!(
            config("").modules.get(ID).map(|cfg| Say::named(cfg.str("say"))),
            Some(Say::Strained)
        );
    }

    /// SPEC § 3.9: a caller's own row is handed the table's options and the
    /// tick's hour, and nothing when the table switches the sous off or a
    /// row of the config already shows it.
    #[test]
    fn a_callers_row_is_handed_what_the_table_asks_for() {
        let parsed = |text: &str| {
            let (config, errs) = crate::config::parse(text, &crate::modules::SCHEMAS);
            assert!(errs.is_empty(), "{errs:?}");
            config
        };
        let clock = at_hour(3);
        let today = today(clock.now, &clock.tz);
        assert_eq!(today.hour, 3);
        assert_eq!(
            Aside::of(&parsed(""), &clock),
            Some(Aside { say: Say::Strained, show_name: false, own_color: true, today })
        );
        let set = "[modules.sous]\nsay = \"always\"\nshow_name = true\nown_color = false\n";
        assert_eq!(
            Aside::of(&parsed(set), &clock),
            Some(Aside { say: Say::Always, show_name: true, own_color: false, today })
        );
        let minimal = Aside::of(&parsed("[modules.sous]\npreset = \"minimal\"\n"), &clock);
        assert_eq!(minimal.map(|aside| aside.say), Some(Say::Never));
        assert_eq!(Aside::of(&parsed("[modules.sous]\nenabled = false\n"), &clock), None);
        // On a row, on the right of one, or in a column's stack: shown once.
        assert_eq!(Aside::of(&config(""), &clock), None);
        let right = "[[row]]\nmodules = [\"model\"]\nright = [\"sous\"]\n";
        assert_eq!(Aside::of(&parsed(right), &clock), None);
        let stacked = "[[row]]\n[[row.col]]\nmodules = [\"model\"]\n[[row.col]]\n[[row.col.row]]\nmodules = [\"sous\"]\n";
        assert_eq!(Aside::of(&parsed(stacked), &clock), None);
    }

    /// The one rule both rows draw by: a failed check or a finished day
    /// presses on the sous as a strain does, so its line follows under
    /// `strained`; a strain comes before either; a quiet sous says nothing.
    #[test]
    fn a_failed_check_or_a_finished_day_presses_like_a_strain() {
        let me = sample();
        let clock = Clock::fixed();
        let today = today(clock.now, &clock.tz);
        let calm = Session::default();
        let face = |frame| me.face(frame).lines.remove(0);
        let of = |facts: &Facts, session: &Session, say| {
            Shown::of(&me, facts, session, &today, Duration::ZERO, say, false).unwrap()
        };
        let steady = Facts { hour: today.hour, ..Facts::default() };
        let failing = Facts { ci: ::sous::Ci::Failing, ..steady };
        let spent = Facts { worked: Some(240), target: Some(240), ..steady };

        let shown = of(&steady, &calm, Say::Strained);
        assert_eq!((shown.pressing, shown.line, shown.name.as_deref()), (false, None, None));
        assert_eq!(shown.face, face(Mood::Steady.frame()));
        assert_eq!(of(&steady, &calm, Say::Always).line, Some(me.line(Mood::Steady, &today)));

        for (facts, mood) in [(&failing, Mood::Alarmed), (&spent, Mood::Spent)] {
            let shown = of(facts, &calm, Say::Strained);
            assert!(shown.pressing, "{mood:?}");
            assert_eq!(shown.line, Some(me.line(mood, &today)), "{mood:?}");
            assert_eq!(shown.face, face(mood.frame()), "{mood:?}");
            assert_eq!(of(facts, &calm, Say::Never).line, None, "{mood:?}");
        }
        // The session's own strain is said before the day's.
        let full = Session { context: Some(96), ..calm };
        let strained = of(&failing, &full, Say::Strained);
        assert_eq!(strained.line, Some(me.said_of(Strain::Context, &today)));
        assert_eq!(strained.face, face(Strain::Context.frame()));
        // The name is asked for apart from the line.
        let named =
            Shown::of(&me, &steady, &calm, &today, Duration::ZERO, Say::Never, true).unwrap();
        assert_eq!((named.name.as_deref(), named.line), (Some(me.name.as_str()), None));
        // A quiet sous has no line for anything.
        let quiet = Sous::of(Seed::of(SAMPLE_SEED), Prefs::parse("{\"manner\": \"quiet\"}"));
        assert_eq!(quiet.manner, Manner::Quiet);
        for say in [Say::Never, Say::Strained, Say::Always] {
            let shown =
                Shown::of(&quiet, &failing, &full, &today, Duration::ZERO, say, false).unwrap();
            assert_eq!(shown.line, None, "{say:?}");
            assert!(shown.pressing);
        }
    }

    /// SPEC § 3.9 Motion: with animations on an unstrained face blinks by
    /// the clock and is as wide in every frame; frozen, or strained, it is
    /// one frame.
    #[test]
    fn a_calm_face_blinks_and_never_changes_width() {
        let calm = "subscription-full";
        let moving = |secs: i64, fixture: &str| {
            let base = Clock::fixed();
            let now =
                jiff::Timestamp::from_second(base.now.as_second().saturating_add(secs)).unwrap();
            row_for(fixture, "", &Clock { now, animate: true, ..base })
        };
        let frames: Vec<String> = (0..18).map(|s| moving(s, calm)).collect();
        let still = row_for(calm, "", &Clock::fixed());
        assert!(frames.contains(&still), "{frames:?}");
        assert!(frames.iter().any(|f| *f != still), "it never blinked: {frames:?}");
        for frame in &frames {
            assert_eq!(display_width(frame), display_width(&still), "{frame}");
        }
        let strained: Vec<String> = (0..18).map(|s| moving(s, "ctx-1m-96")).collect();
        assert!(strained.iter().all(|f| *f == strained[0]), "{strained:?}");
    }

    /// Every face of every species is plain ASCII without a blank, so it
    /// is a row's whole content in any icon set and never trimmed.
    #[test]
    fn every_face_is_ascii_without_a_blank() {
        for species in ::sous::Species::ALL {
            for eyes in ::sous::Eyes::ALL {
                for frame in ::sous::Frame::ALL {
                    let face = ::sous::sprite::face(species, *eyes, frame);
                    assert!(
                        !face.is_empty() && face.chars().all(|c| c.is_ascii_graphic()),
                        "{species:?} {eyes:?} {frame:?}: {face:?}"
                    );
                    assert!(display_width(&face) <= ::sous::sprite::FACE_WIDTH, "{face:?}");
                }
            }
        }
    }
}
