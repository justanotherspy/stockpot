//! `stockpot sous` on the command line: meeting it, dressing it, and the
//! short answers a script wants.
//!
//! Looking only reads, except that the first look keeps today as its
//! birthday. Dressing it writes its one file and says what changed.

use std::io::{IsTerminal as _, Write};

use clap::{Args, Subcommand, ValueEnum};
use color_eyre::{
    Result,
    eyre::{bail, eyre},
};
use serde_json::{Map, Value, json};

use crate::{
    dress::{Choice, Colour, Eyes, Hat, Manner},
    kind::COPPER_SHARE,
    lines,
    mood::{Ci, Facts, Frame, Mood},
    prefs::Key,
    sous::{Place, Sous, Today},
    text::{NAME_CELLS, plain, tidy_name},
};

/// What `stockpot sous` takes.
#[derive(Debug, Args)]
pub struct Cli {
    /// What to do. Nothing is the same as `show`.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The sous's commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Meet your sous: how it looks, what it is good at, what it has to say
    Show {
        /// Print one JSON object with everything a drawer needs
        #[arg(long)]
        json: bool,
        /// What it is told about the day
        #[command(flatten)]
        facts: FactArgs,
    },
    /// The whole card: where it came from, what it wears, how it feels
    Card {
        /// What it is told about the day
        #[command(flatten)]
        facts: FactArgs,
    },
    /// Only the line it has for now, for a script
    Say {
        /// What it is told about the day
        #[command(flatten)]
        facts: FactArgs,
    },
    /// Only its face, on one row, for a script
    Face {
        /// What it is told about the day
        #[command(flatten)]
        facts: FactArgs,
    },
    /// Hand it a spoon of today's pot
    Taste,
    /// Give it a name, or print the one it has
    Name {
        /// The new name, at most sixteen columns wide
        name: Option<String>,
        /// Go back to the name it was born with
        #[arg(long, conflicts_with = "name")]
        reset: bool,
    },
    /// Put a hat on it, or list the hats
    Wear {
        /// The hat, or `none` to take it off
        hat: Option<String>,
    },
    /// Give it a colour, or list the colours
    #[command(alias = "color")]
    Colour {
        /// The colour
        name: Option<String>,
    },
    /// Give it other eyes, or list the kinds
    Eyes {
        /// The kind of eyes
        kind: Option<String>,
    },
    /// Change how it talks, or list the manners
    Manner {
        /// The manner
        kind: Option<String>,
    },
    /// The hats there are
    Hats,
    /// The colours there are
    #[command(alias = "colors")]
    Colours,
    /// The manners there are
    Manners,
}

/// How CI stands, as a flag says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CiArg {
    /// Everything passes
    Passing,
    /// Something has failed
    Failing,
    /// Still running
    Running,
    /// Nobody knows
    Unknown,
}

/// How old the last backup is, as a flag says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BackupArg {
    /// There is a recent one
    Recent,
    /// The last one is old
    Stale,
}

/// What to tell the sous about the day. It knows the hour by itself; the
/// rest it cannot see from here, so a script hands it over.
#[derive(Debug, Clone, Default, Args)]
pub struct FactArgs {
    /// How the checks on your branch stand
    #[arg(long, value_enum, value_name = "STATE")]
    pub ci: Option<CiArg>,
    /// Minutes worked today
    #[arg(long, value_name = "MINUTES")]
    pub worked: Option<u32>,
    /// The day's target, in minutes
    #[arg(long, value_name = "MINUTES")]
    pub target: Option<u32>,
    /// Whether the last backup is recent
    #[arg(long, value_enum, value_name = "AGE")]
    pub backup: Option<BackupArg>,
    /// How many updates are waiting
    #[arg(long, value_name = "COUNT")]
    pub updates: Option<u32>,
    /// Whole days you were away before today
    #[arg(long, value_name = "DAYS")]
    pub away: Option<u32>,
    /// The hour of the day, 0 to 23, in place of the clock's
    #[arg(long, value_name = "HOUR", value_parser = clap::value_parser!(u8).range(0..24))]
    pub hour: Option<u8>,
}

impl FactArgs {
    /// The facts these flags give, at `today`'s hour unless one is given.
    fn facts(&self, today: Today) -> Facts {
        Facts {
            hour: self.hour.unwrap_or(today.hour),
            ci: match self.ci {
                Some(CiArg::Passing) => Ci::Passing,
                Some(CiArg::Failing) => Ci::Failing,
                Some(CiArg::Running) => Ci::Running,
                Some(CiArg::Unknown) | None => Ci::Unknown,
            },
            worked: self.worked,
            target: self.target,
            backup: self.backup.map(|age| age == BackupArg::Recent),
            updates: self.updates.unwrap_or(0),
            away: self.away.unwrap_or(0),
        }
    }
}

/// What a run of the command line is given: where the sous lives, what time
/// it is, and whether the output may be coloured.
#[derive(Debug, Clone)]
pub struct Env {
    /// Where the sous lives.
    pub place: Place,
    /// The day and the hour.
    pub today: Today,
    /// Whether to colour what is printed.
    pub paint: bool,
}

impl Env {
    /// The real thing: this machine, this moment, and colour only when a
    /// person is looking at a terminal that wants it.
    #[must_use]
    pub fn real() -> Self {
        let wanted = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        let dumb = std::env::var_os("TERM").is_some_and(|term| term == "dumb");
        Self {
            place: Place::here(),
            today: Today::now(),
            paint: std::io::stdout().is_terminal() && !wanted("NO_COLOR") && !dumb,
        }
    }
}

/// A sous and the moment it is asked about.
struct Scene {
    sous: Sous,
    today: Today,
    mood: Mood,
    paint: bool,
}

impl Scene {
    fn new(env: &Env, facts: &FactArgs) -> Self {
        let sous = Sous::load(&env.place);
        let facts = facts.facts(env.today);
        let today = Today::at(env.today.date, facts.hour);
        Self { mood: sous.mood(&facts), sous, today, paint: env.paint }
    }

    fn line(&self) -> &'static str {
        self.sous.line(self.mood, &self.today)
    }

    /// `text` in the sous's colour, where colour is wanted.
    fn tinted(&self, text: &str) -> String {
        tint(self.paint, self.sous.colour, text)
    }

    /// The sprite's rows, each with `beside` to its right.
    fn beside(&self, beside: &[String]) -> Vec<String> {
        let rows = self.sous.sprite(self.mood.frame()).lines;
        let mut beside = beside.iter();
        rows.iter()
            .map(|row| match beside.next() {
                Some(text) if !text.is_empty() => format!("  {}   {text}", self.tinted(row)),
                _ => format!("  {}", self.tinted(row)).trim_end().to_owned(),
            })
            .collect()
    }
}

/// The SGR code a colour is painted with: one of the sixteen every terminal has.
const fn sgr(colour: Colour) -> &'static str {
    match colour {
        Colour::Paprika => "31",
        Colour::Saffron => "33",
        Colour::Basil => "32",
        Colour::Mint => "36",
        Colour::Blueberry => "34",
        Colour::Plum => "35",
        Colour::Rhubarb => "95",
        Colour::Cream => "0",
    }
}

fn tint(paint: bool, colour: Colour, text: &str) -> String {
    if paint && colour != Colour::Cream {
        format!("\x1b[{}m{text}\x1b[0m", sgr(colour))
    } else {
        text.to_owned()
    }
}

fn bold(paint: bool, text: &str) -> String {
    if paint { format!("\x1b[1m{text}\x1b[0m") } else { text.to_owned() }
}

/// A stat as a bar of ten.
fn bar(value: u8) -> String {
    let full = usize::from(value.saturating_add(5) / 10).min(10);
    format!("{}{}", "#".repeat(full), ".".repeat(10_usize.saturating_sub(full)))
}

fn stats(sous: &Sous, about: bool, out: &mut impl Write) -> Result<()> {
    for (stat, value) in sous.traits.stats() {
        let about = if about { format!("  {}", stat.about()) } else { String::new() };
        writeln!(out, "  {:<8} {}  {value:>3}{about}", stat.name(), bar(value))?;
    }
    Ok(())
}

/// What is on its head, in words.
fn wearing(hat: Hat) -> String {
    match hat {
        Hat::None => "nothing on its head".to_owned(),
        hat => format!("the {}", hat.name()),
    }
}

/// Keeps the birthday on the first look. A look never fails over it: what
/// went wrong is handed back to be said after everything else.
fn meet(env: &Env) -> (bool, Option<String>) {
    match env.place.meet(&env.today) {
        Ok(first) => (first, None),
        Err(error) => (false, Some(format!("Its birthday could not be kept: {error}"))),
    }
}

fn show(env: &Env, facts: &FactArgs, out: &mut impl Write) -> Result<()> {
    let (first, trouble) = meet(env);
    let scene = Scene::new(env, facts);
    let sous = &scene.sous;
    let said = scene.line();
    let beside = [
        bold(scene.paint, &sous.name),
        sous.traits.kind(),
        format!("{}: {}", scene.mood.name(), scene.mood.why()),
        if said.is_empty() { String::new() } else { format!("\"{said}\"") },
    ];
    writeln!(out)?;
    for row in scene.beside(&beside) {
        writeln!(out, "{row}")?;
    }
    writeln!(out)?;
    stats(sous, false, out)?;
    writeln!(out)?;
    if first {
        writeln!(out, "  You two have not met before, so today is its birthday.")?;
    }
    writeln!(out, "  The whole card: stockpot sous card. To dress it: stockpot sous wear")?;
    trouble.map_or(Ok(()), |trouble| Ok(writeln!(out, "  {trouble}")?))
}

fn card(env: &Env, facts: &FactArgs, out: &mut impl Write) -> Result<()> {
    let (_, trouble) = meet(env);
    let scene = Scene::new(env, facts);
    let sous = &scene.sous;
    let traits = &sous.traits;

    writeln!(out)?;
    writeln!(out, "  {}, {}", bold(scene.paint, &sous.name), traits.kind())?;
    writeln!(out, "  {}", traits.species.about())?;
    writeln!(out)?;
    for row in scene.beside(&[]) {
        writeln!(out, "{row}")?;
    }
    writeln!(out)?;

    let born =
        sous.born.map_or_else(|| "today".to_owned(), |born| born.strftime("%-d %B %Y").to_string());
    let together = match sous.day(&scene.today) {
        1 => "day 1 together".to_owned(),
        days => format!("day {days} together"),
    };
    let cake = if sous.birthday(&scene.today) { ". Happy birthday to it" } else { "" };
    let copper = if traits.copper {
        format!(", and copper-bottomed, which {COPPER_SHARE} in 1000 are")
    } else {
        String::new()
    };
    let rows = [
        (
            "rarity",
            format!(
                "{}: {} machines in 1000 get one{copper}",
                traits.rarity.name(),
                traits.rarity.share()
            ),
        ),
        ("born", format!("{born}, {together}{cake}")),
        ("wears", wearing(sous.hat)),
        ("colour", scene.tinted(sous.colour.name())),
        ("eyes", format!("{} ({})", sous.eyes.name(), sous.eyes.sample())),
        ("manner", sous.manner.name().to_owned()),
        ("mood", format!("{}, because {}", scene.mood.name(), scene.mood.why())),
    ];
    for (label, value) in rows {
        writeln!(out, "  {label:<8} {value}")?;
    }
    writeln!(out)?;
    stats(sous, true, out)?;
    writeln!(out)?;
    let said = scene.line();
    if !said.is_empty() {
        writeln!(out, "  \"{said}\"")?;
        writeln!(out)?;
    }
    writeln!(out, "  What the machine chose stays. The rest is yours:")?;
    writeln!(out, "  stockpot sous name, wear, colour, eyes, manner")?;
    trouble.map_or(Ok(()), |trouble| Ok(writeln!(out, "  {trouble}")?))
}

/// Everything a drawer needs, as one JSON object. Reads only.
fn document(env: &Env, facts: &FactArgs) -> Value {
    let scene = Scene::new(env, facts);
    let sous = &scene.sous;
    let traits = &sous.traits;
    let frames: Map<String, Value> = Frame::ALL
        .iter()
        .map(|frame| (frame.name().to_owned(), json!(sous.sprite(*frame).lines)))
        .collect();
    let face_rows: Map<String, Value> = Frame::ALL
        .iter()
        .map(|frame| (frame.name().to_owned(), json!(sous.face(*frame).lines.concat())))
        .collect();
    let stats: Map<String, Value> =
        traits.stats().map(|(stat, value)| (stat.name().to_owned(), json!(value))).collect();
    let frame = scene.mood.frame();
    json!({
        "name": sous.name,
        "species": traits.species.id(),
        "kind": traits.kind(),
        "about": traits.species.about(),
        "rarity": traits.rarity.name(),
        "copper": traits.copper,
        "stats": stats,
        "born": sous.born.map(|born| born.to_string()),
        "day": sous.day(&scene.today),
        "hat": sous.hat.name(),
        "colour": sous.colour.name(),
        "eyes": sous.eyes.name(),
        "manner": sous.manner.name(),
        "mood": scene.mood.name(),
        "why": scene.mood.why(),
        "line": scene.line(),
        "frame": frame.name(),
        "face": sous.face(frame).lines.concat(),
        "sprite": sous.sprite(frame).lines,
        "faces": face_rows,
        "frames": frames,
    })
}

/// Keeps a choice, and the birthday with it the first time anything is kept.
fn keep(env: &Env, key: Key, value: Option<&str>) -> Result<()> {
    env.place.keep(key, value)?;
    env.place.meet(&env.today).map(|_| ())
}

/// Lists the choices of one kind, with the one in use marked.
fn list<C: Choice>(
    env: &Env,
    now: C,
    heading: &str,
    how: &str,
    out: &mut impl Write,
) -> Result<()> {
    let sous = Sous::load(&env.place);
    writeln!(out, "{heading}")?;
    writeln!(out)?;
    for one in C::ALL {
        let mark = if *one == now { "*" } else { " " };
        writeln!(
            out,
            "{}",
            format!("  {mark} {:<10} {:<7} {}", one.name(), one.sample(), one.about()).trim_end()
        )?;
    }
    writeln!(out)?;
    writeln!(out, "{} has the one marked *. {how}", sous.name)?;
    Ok(())
}

/// The choice called `word`, or an error that names the ones there are.
fn chosen<C: Choice>(word: &str) -> Result<C> {
    C::named(word).ok_or_else(|| {
        eyre!(
            "there is no {} called \"{}\". There are: {}",
            C::WHAT,
            plain(word.trim()),
            C::names().join(", ")
        )
    })
}

fn hats(env: &Env, out: &mut impl Write) -> Result<()> {
    let now = Sous::load(&env.place).hat;
    list(env, now, "The hats:", "Put one on with: stockpot sous wear <HAT>", out)
}

fn colours(env: &Env, out: &mut impl Write) -> Result<()> {
    let now = Sous::load(&env.place).colour;
    list(env, now, "The colours:", "Change it with: stockpot sous colour <NAME>", out)
}

fn eyes(env: &Env, out: &mut impl Write) -> Result<()> {
    let now = Sous::load(&env.place).eyes;
    list(env, now, "The kinds of eyes:", "Change them with: stockpot sous eyes <KIND>", out)
}

fn manners(env: &Env, out: &mut impl Write) -> Result<()> {
    let sous = Sous::load(&env.place);
    list(env, sous.manner, "The manners:", "Change it with: stockpot sous manner <KIND>", out)?;
    writeln!(out)?;
    writeln!(out, "How each would put the same thing:")?;
    for manner in Manner::ALL {
        let said = lines::pool(*manner, Mood::Steady).first().copied().unwrap_or("");
        let said = if said.is_empty() { "(nothing)".to_owned() } else { format!("\"{said}\"") };
        writeln!(out, "    {:<10} {said}", manner.name())?;
    }
    Ok(())
}

fn name(env: &Env, new: Option<&str>, reset: bool, out: &mut impl Write) -> Result<()> {
    let before = Sous::load(&env.place);
    if reset {
        keep(env, Key::Name, None)?;
        writeln!(out, "It goes by {} again, the name it was born with.", before.traits.name)?;
        return Ok(());
    }
    let Some(raw) = new else {
        writeln!(out, "{}", before.name)?;
        return Ok(());
    };
    let Some(tidy) = tidy_name(raw) else {
        bail!("a name needs at least one letter that can be printed");
    };
    keep(env, Key::Name, Some(&tidy))?;
    writeln!(out, "Your sous was {}. Now it is {tidy}.", before.name)?;
    if tidy != raw.trim() {
        writeln!(out, "(The name was tidied to fit: one line, {NAME_CELLS} columns at most.)")?;
    }
    Ok(())
}

fn taste(env: &Env, out: &mut impl Write) -> Result<()> {
    let (_, trouble) = meet(env);
    let sous = Sous::load(&env.place);
    writeln!(out, "{} takes a spoon of today's pot.", sous.name)?;
    writeln!(out, "\"{}\"", sous.verdict(&env.today))?;
    trouble.map_or(Ok(()), |trouble| Ok(writeln!(out, "{trouble}")?))
}

/// Runs one command against `env`.
///
/// # Errors
///
/// When a choice is not one there is, a name has nothing printable in it, the
/// file cannot be written, or `out` cannot be written to.
pub fn run_in(cli: &Cli, env: &Env, out: &mut impl Write) -> Result<()> {
    let show_it = Command::Show { json: false, facts: FactArgs::default() };
    match cli.command.as_ref().unwrap_or(&show_it) {
        Command::Show { json: true, facts } => {
            Ok(writeln!(out, "{}", serde_json::to_string_pretty(&document(env, facts))?)?)
        }
        Command::Show { json: false, facts } => show(env, facts, out),
        Command::Card { facts } => card(env, facts, out),
        Command::Say { facts } => {
            let said = Scene::new(env, facts).line();
            if said.is_empty() { Ok(()) } else { Ok(writeln!(out, "{said}")?) }
        }
        Command::Face { facts } => {
            let scene = Scene::new(env, facts);
            let face = scene.sous.face(scene.mood.frame()).lines.concat();
            Ok(writeln!(out, "{}", scene.tinted(&face))?)
        }
        Command::Taste => taste(env, out),
        Command::Name { name: new, reset } => name(env, new.as_deref(), *reset, out),
        Command::Wear { hat: None } | Command::Hats => hats(env, out),
        Command::Wear { hat: Some(word) } => {
            let hat: Hat = chosen(word)?;
            keep(env, Key::Hat, Some(hat.name()))?;
            let sous = Sous::load(&env.place);
            Ok(writeln!(out, "{} now wears {}.", sous.name, wearing(hat))?)
        }
        Command::Colour { name: None } | Command::Colours => colours(env, out),
        Command::Colour { name: Some(word) } => {
            let colour: Colour = chosen(word)?;
            keep(env, Key::Colour, Some(colour.name()))?;
            let sous = Sous::load(&env.place);
            Ok(writeln!(out, "{} is now {}.", sous.name, tint(env.paint, colour, colour.name()))?)
        }
        Command::Eyes { kind: None } => eyes(env, out),
        Command::Eyes { kind: Some(word) } => {
            let eyes: Eyes = chosen(word)?;
            keep(env, Key::Eyes, Some(eyes.name()))?;
            let sous = Sous::load(&env.place);
            Ok(writeln!(
                out,
                "{} now has {} eyes: {}",
                sous.name,
                eyes.name(),
                sous.face(Frame::Idle).lines.concat()
            )?)
        }
        Command::Manner { kind: None } | Command::Manners => manners(env, out),
        Command::Manner { kind: Some(word) } => {
            let manner: Manner = chosen(word)?;
            keep(env, Key::Manner, Some(manner.name()))?;
            let sous = Sous::load(&env.place);
            Ok(writeln!(
                out,
                "{} now has a {} manner. {}",
                sous.name,
                manner.name(),
                manner.about()
            )?)
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use jiff::civil::Date;

    use super::*;
    use crate::{kind::Stat, seed::Seed, text::cells};

    #[derive(Debug, Parser)]
    struct Line {
        #[command(flatten)]
        cli: Cli,
    }

    struct Kitchen {
        _dir: tempfile::TempDir,
        env: Env,
    }

    impl Kitchen {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let place =
                Place::at(Seed::of("galley"), dir.path().join("stockpot").join("sous.json"));
            let env =
                Env { place, today: Today::at(Date::constant(2026, 12, 27), 13), paint: false };
            Self { _dir: dir, env }
        }

        fn run(&self, words: &[&str]) -> Result<String> {
            let line = Line::try_parse_from(std::iter::once("sous").chain(words.iter().copied()))?;
            let mut out = Vec::new();
            run_in(&line.cli, &self.env, &mut out)?;
            Ok(String::from_utf8(out).unwrap())
        }

        fn ok(&self, words: &[&str]) -> String {
            self.run(words).unwrap()
        }

        fn sous(&self) -> Sous {
            Sous::load(&self.env.place)
        }

        fn file(&self) -> String {
            std::fs::read_to_string(self.env.place.file.as_ref().unwrap()).unwrap_or_default()
        }
    }

    #[test]
    fn no_command_is_show_and_the_first_look_keeps_the_birthday() {
        let kitchen = Kitchen::new();
        let born = kitchen.sous();
        let first = kitchen.ok(&[]);
        assert!(first.contains(&born.name) && first.contains(&born.traits.kind()), "{first}");
        assert!(first.contains("steady: nothing needs you"), "{first}");
        assert!(first.contains("today is its birthday"), "{first}");
        for stat in Stat::ALL {
            assert!(first.contains(stat.name()), "{first}");
        }
        assert_eq!(kitchen.sous().born, Some(Date::constant(2026, 12, 27)));
        let again = kitchen.ok(&["show"]);
        assert!(!again.contains("birthday"), "{again}");
        assert_eq!(
            first.replace("  You two have not met before, so today is its birthday.\n", ""),
            again
        );
        // Nothing wider than a narrow terminal, and no codes when not painting.
        assert!(first.lines().all(|line| cells(line) <= 80), "{first}");
        assert!(!first.contains('\x1b'));
    }

    #[test]
    fn dressing_it_writes_the_file_and_says_what_changed() {
        let kitchen = Kitchen::new();
        let born = kitchen.sous();
        assert_eq!(kitchen.ok(&["wear", "toque"]), format!("{} now wears the toque.\n", born.name));
        assert!(kitchen.ok(&["colour", "plum"]).ends_with("is now plum.\n"));
        assert!(kitchen.ok(&["color", "MINT"]).ends_with("is now mint.\n"));
        assert!(kitchen.ok(&["eyes", "spark"]).contains("now has spark eyes: "));
        assert!(kitchen.ok(&["manner", "dry"]).contains("now has a dry manner."));
        let said = kitchen.ok(&["name", "Roux"]);
        assert_eq!(said, format!("Your sous was {}. Now it is Roux.\n", born.name));

        let sous = kitchen.sous();
        assert_eq!((sous.name.as_str(), sous.hat, sous.colour), ("Roux", Hat::Toque, Colour::Mint));
        assert_eq!((sous.eyes, sous.manner), (Eyes::Spark, Manner::Dry));
        assert_eq!(sous.traits, born.traits);
        // Dressing it is meeting it.
        assert_eq!(sous.born, Some(Date::constant(2026, 12, 27)));
        assert_eq!(kitchen.ok(&["name"]), "Roux\n");

        assert_eq!(kitchen.ok(&["wear", "none"]), "Roux now wears nothing on its head.\n");
        assert_eq!(kitchen.sous().hat, Hat::None);
        let back = kitchen.ok(&["name", "--reset"]);
        assert_eq!(
            back,
            format!("It goes by {} again, the name it was born with.\n", born.traits.name)
        );
        assert_eq!(kitchen.sous().name, born.traits.name);
        assert!(!kitchen.file().contains("\"name\""));
    }

    #[test]
    fn a_choice_there_is_not_changes_nothing_and_names_the_ones_there_are() {
        let kitchen = Kitchen::new();
        let error = kitchen.run(&["wear", "cr\x1b[31mown"]).unwrap_err().to_string();
        assert!(error.contains("there is no hat called \"cr[31mown\""), "{error}");
        assert!(error.contains("none, toque, bandana"), "{error}");
        assert!(!error.contains('\x1b'));
        assert!(kitchen.run(&["colour", "beige"]).is_err());
        assert!(kitchen.run(&["eyes", "laser"]).is_err());
        assert!(kitchen.run(&["manner", "rude"]).is_err());
        assert!(kitchen.run(&["name", " \t "]).is_err());
        assert!(kitchen.run(&["name", "Pip", "--reset"]).is_err());
        assert_eq!(kitchen.file(), "");
    }

    #[test]
    fn a_name_is_made_safe_before_it_is_kept() {
        let kitchen = Kitchen::new();
        let said = kitchen.ok(&["name", "\x1b]0;gotcha\x07 Sir Reginald the Unreasonably Long"]);
        assert!(said.contains("tidied to fit"), "{said}");
        let name = kitchen.sous().name;
        assert!(
            cells(&name) <= NAME_CELLS && !name.contains('\x1b') && !name.contains('\x07'),
            "{name:?}"
        );
        assert!(!kitchen.file().contains("\\u001b"));
    }

    #[test]
    fn the_lists_show_every_choice_and_mark_the_one_in_use() {
        let kitchen = Kitchen::new();
        kitchen.ok(&["wear", "lid"]);
        for words in [&["hats"][..], &["wear"]] {
            let listed = kitchen.ok(words);
            for hat in Hat::ALL {
                assert!(listed.contains(hat.name()), "{listed}");
            }
            assert!(listed.contains("  * lid"), "{listed}");
            assert_eq!(listed.matches("  * ").count(), 1, "{listed}");
            assert!(listed.contains("stockpot sous wear <HAT>"));
        }
        assert_eq!(kitchen.ok(&["colours"]), kitchen.ok(&["colour"]));
        assert_eq!(kitchen.ok(&["colours"]), kitchen.ok(&["colors"]));
        assert_eq!(kitchen.ok(&["manners"]), kitchen.ok(&["manner"]));
        assert!(kitchen.ok(&["eyes"]).contains("button"));
        let manners = kitchen.ok(&["manners"]);
        assert!(
            manners.contains("quiet      (nothing)") && manners.contains("\"Simmering, chef.\""),
            "{manners}"
        );
    }

    #[test]
    fn say_and_face_only_read_and_follow_the_facts() {
        let kitchen = Kitchen::new();
        let steady = kitchen.ok(&["say"]);
        assert!(lines::pool(Manner::Warm, Mood::Steady).contains(&steady.trim_end()), "{steady}");
        let red = kitchen.ok(&["say", "--ci", "failing"]);
        assert!(lines::pool(Manner::Warm, Mood::Alarmed).contains(&red.trim_end()), "{red}");
        let night = kitchen.ok(&["say", "--ci", "failing", "--hour", "3"]);
        assert!(lines::pool(Manner::Warm, Mood::Asleep).contains(&night.trim_end()), "{night}");
        let done = kitchen.ok(&["say", "--worked", "250", "--target", "240"]);
        assert!(lines::pool(Manner::Warm, Mood::Spent).contains(&done.trim_end()), "{done}");
        let stale = kitchen.ok(&["say", "--backup", "stale", "--hour", "10"]);
        assert!(lines::pool(Manner::Warm, Mood::Uneasy).contains(&stale.trim_end()), "{stale}");
        let back = kitchen.ok(&["say", "--away", "4"]);
        assert!(lines::pool(Manner::Warm, Mood::Glad).contains(&back.trim_end()), "{back}");
        let due = kitchen.ok(&["say", "--updates", "2", "--backup", "recent"]);
        assert!(lines::pool(Manner::Warm, Mood::Peckish).contains(&due.trim_end()), "{due}");
        assert!(kitchen.run(&["say", "--hour", "24"]).is_err());

        let face = kitchen.ok(&["face"]);
        assert_eq!(face.trim_end(), kitchen.sous().face(Frame::Idle).lines.concat());
        let asleep = kitchen.ok(&["face", "--hour", "2"]);
        assert!(asleep.contains("-_-"), "{asleep}");
        // Neither of them is a meeting: nothing was written.
        assert_eq!(kitchen.file(), "");
        assert_eq!(kitchen.sous().born, None);
    }

    #[test]
    fn a_quiet_sous_says_nothing_at_all() {
        let kitchen = Kitchen::new();
        kitchen.ok(&["manner", "quiet"]);
        assert_eq!(kitchen.ok(&["say"]), "");
        let shown = kitchen.ok(&["show"]);
        assert!(!shown.contains('"'), "{shown}");
    }

    #[test]
    fn the_json_has_everything_a_drawer_needs_and_only_reads() {
        let kitchen = Kitchen::new();
        let value: Value =
            serde_json::from_str(&kitchen.ok(&["show", "--json", "--ci", "failing"])).unwrap();
        let sous = kitchen.sous();
        assert_eq!(value["name"], json!(sous.name));
        assert_eq!(value["species"], json!(sous.traits.species.id()));
        assert_eq!(value["rarity"], json!(sous.traits.rarity.name()));
        assert_eq!(value["mood"], json!("alarmed"));
        assert_eq!(value["frame"], json!("worried"));
        assert_eq!(value["colour"], json!(sous.colour.name()));
        assert_eq!(value["born"], Value::Null);
        assert_eq!(value["day"], json!(1));
        assert_eq!(value["sprite"], json!(sous.sprite(Frame::Worried).lines));
        assert_eq!(value["face"], json!(sous.face(Frame::Worried).lines.concat()));
        assert!(
            lines::pool(Manner::Warm, Mood::Alarmed).contains(&value["line"].as_str().unwrap())
        );
        for frame in Frame::ALL {
            assert_eq!(value["frames"][frame.name()], json!(sous.sprite(frame).lines));
            assert_eq!(value["faces"][frame.name()], json!(sous.face(frame).lines.concat()));
        }
        assert_eq!(value["stats"].as_object().unwrap().len(), 5);
        assert_eq!(kitchen.file(), "");
    }

    #[test]
    fn the_card_tells_the_whole_story() {
        let kitchen = Kitchen::new();
        kitchen.ok(&["wear", "sprig"]);
        let mut later = Kitchen { _dir: tempfile::tempdir().unwrap(), env: kitchen.env.clone() };
        later.env.today = Today::at(Date::constant(2027, 12, 27), 13);
        let card = later.ok(&["card", "--ci", "passing", "--worked", "60"]);
        let sous = kitchen.sous();
        for part in [
            sous.traits.species.about(),
            "born     27 December 2026, day 366 together. Happy birthday to it",
            "wears    the sprig",
            "mood     proud, because the checks pass and work is going well",
            "machines in 1000 get one",
            "how tidy it keeps its station",
        ] {
            assert!(card.contains(part), "no {part:?} in:\n{card}");
        }
        assert!(card.lines().all(|line| cells(line) <= 80), "{card}");
    }

    #[test]
    fn colour_is_painted_only_when_asked() {
        let mut kitchen = Kitchen::new();
        kitchen.ok(&["colour", "basil"]);
        assert!(!kitchen.ok(&["show"]).contains('\x1b'));
        kitchen.env.paint = true;
        let shown = kitchen.ok(&["show"]);
        assert!(shown.contains("\x1b[32m") && shown.contains("\x1b[0m"), "{shown:?}");
        kitchen.ok(&["colour", "cream"]);
        assert!(!kitchen.ok(&["face"]).contains('\x1b'));
    }

    #[test]
    fn a_broken_file_is_said_and_left_alone() {
        let kitchen = Kitchen::new();
        let file = kitchen.env.place.file.clone().unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{ nope").unwrap();
        let shown = kitchen.ok(&["show"]);
        assert!(
            shown.contains("Its birthday could not be kept") && shown.contains("left alone"),
            "{shown}"
        );
        assert!(kitchen.run(&["wear", "lid"]).is_err());
        assert_eq!(kitchen.file(), "{ nope");
        // A taste goes ahead all the same.
        assert!(kitchen.ok(&["taste"]).contains("takes a spoon of today's pot."));
    }

    #[test]
    fn a_taste_is_one_verdict_a_day() {
        let kitchen = Kitchen::new();
        let today = kitchen.ok(&["taste"]);
        assert_eq!(today, kitchen.ok(&["taste"]));
        assert_eq!(today.lines().count(), 2, "{today}");
        assert!(today.lines().nth(1).unwrap().starts_with('"'));
    }
}
