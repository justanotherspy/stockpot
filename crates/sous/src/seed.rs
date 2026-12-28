//! Where a sous comes from: one seed to a machine, hashed before anything is
//! made of it, and the dice rolled from that hash.
//!
//! The machine's id is read, hashed with a label of our own and dropped. It is
//! never shown, kept in a file or sent anywhere, and neither is the hash.

use std::{fmt, path::Path};

use sha2::{Digest, Sha256};

/// Hashed in with the id, so that the hash means nothing outside this crate.
const LABEL: &[u8] = b"stockpot sous, one to a machine, v1\n";

/// The variable that stands in for the machine's id, for tests and for fun.
pub const SEED_ENV: &str = "SOUS_SEED";

/// Where Linux keeps the machine's id.
const ID_FILES: [&str; 2] = ["/etc/machine-id", "/var/lib/dbus/machine-id"];

/// Where a name for the machine is found when it has no id to read.
const NAME_FILES: [&str; 2] = ["/etc/hostname", "/proc/sys/kernel/hostname"];

/// A machine's seed, already hashed. What it was made from is not kept.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Seed([u8; 32]);

impl fmt::Debug for Seed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Seed(..)")
    }
}

impl Seed {
    /// The seed made of `raw`. The same text gives the same seed for good.
    #[must_use]
    pub fn of(raw: &str) -> Self {
        let mut hash = Sha256::new();
        hash.update(LABEL);
        hash.update(raw.trim().as_bytes());
        let mut seed = [0; 32];
        seed.iter_mut().zip(hash.finalize().iter()).for_each(|(to, from)| *to = *from);
        Self(seed)
    }

    /// Dice for one purpose. Two purposes never share a roll.
    #[must_use]
    pub fn dice(&self, purpose: &str) -> Dice {
        Dice { seed: self.0, purpose: purpose.to_owned(), turn: 0 }
    }

    /// This machine's seed.
    ///
    /// `var` reads the environment, `read` a small file and `ask` the
    /// platform, so that a test can stand in for all three.
    pub fn find(
        var: &dyn Fn(&str) -> Option<String>,
        read: &dyn Fn(&Path) -> Option<String>,
        ask: &dyn Fn() -> Option<String>,
    ) -> Self {
        let filled = |text: String| Some(text).filter(|text| !text.trim().is_empty());
        if let Some(given) = var(SEED_ENV).and_then(filled) {
            return Self::of(&format!("given:{given}"));
        }
        let first =
            |files: &[&str]| files.iter().find_map(|file| read(Path::new(file)).and_then(filled));
        if let Some(id) = first(&ID_FILES).or_else(|| ask().and_then(filled)) {
            return Self::of(&format!("machine:{id}"));
        }
        // No id to be had: the machine's name and the home directory are the
        // steadiest things left.
        let name = first(&NAME_FILES).or_else(|| var("HOSTNAME")).unwrap_or_default();
        let home = var("HOME").unwrap_or_default();
        Self::of(&format!("fallback:{}:{}", name.trim(), home.trim()))
    }

    /// This machine's seed, found without starting a program: what a status
    /// line may spend every second.
    ///
    /// It is the seed [`Seed::find`] gives wherever that one only reads.
    /// Where the platform would have to be asked (a Mac with no `SOUS_SEED`)
    /// there is `None`: a seed made of anything else would be another sous.
    pub fn quiet(
        var: &dyn Fn(&str) -> Option<String>,
        read: &dyn Fn(&Path) -> Option<String>,
    ) -> Option<Self> {
        Self::quiet_on(cfg!(target_os = "macos"), var, read)
    }

    /// [`Seed::quiet`] on a platform that asks a program for its id (`asks`)
    /// or on one that has a file for it.
    fn quiet_on(
        asks: bool,
        var: &dyn Fn(&str) -> Option<String>,
        read: &dyn Fn(&Path) -> Option<String>,
    ) -> Option<Self> {
        let asked = std::cell::Cell::new(false);
        let seed = Self::find(var, read, &|| {
            asked.set(true);
            None
        });
        (!(asks && asked.get())).then_some(seed)
    }

    /// This machine's seed, from the real environment.
    #[must_use]
    pub fn here() -> Self {
        Self::find(
            &|name| std::env::var(name).ok(),
            &|file| std::fs::read_to_string(file).ok(),
            &platform_id,
        )
    }
}

/// Rolls made from a seed, the same every time.
#[derive(Debug, Clone)]
pub struct Dice {
    seed: [u8; 32],
    purpose: String,
    turn: u32,
}

impl Dice {
    /// The next number.
    pub fn roll(&mut self) -> u64 {
        let mut hash = Sha256::new();
        hash.update(self.seed);
        hash.update(self.purpose.as_bytes());
        hash.update(self.turn.to_be_bytes());
        self.turn = self.turn.wrapping_add(1);
        hash.finalize().iter().take(8).fold(0, |all, byte| (all << 8) | u64::from(*byte))
    }

    /// The next number below `sides`, or 0 when there are none.
    pub fn below(&mut self, sides: u64) -> u64 {
        self.roll().checked_rem(sides).unwrap_or(0)
    }

    /// One of `things`, if there are any.
    pub fn pick<'a, T>(&mut self, things: &'a [T]) -> Option<&'a T> {
        let at = self.below(u64::try_from(things.len()).unwrap_or(0));
        things.get(usize::try_from(at).unwrap_or(0))
    }
}

/// The platform's id for this Mac: the one thing `ioreg` is asked for.
#[cfg(target_os = "macos")]
fn platform_id() -> Option<String> {
    // By its full path: nothing is looked up on PATH.
    let said = std::process::Command::new("/usr/sbin/ioreg")
        .args(["-rd1", "-c", "IOPlatformExpertDevice"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    platform_uuid(&String::from_utf8_lossy(&said.stdout))
}

/// Only a Mac is asked: Linux has a file for it.
#[cfg(not(target_os = "macos"))]
const fn platform_id() -> Option<String> {
    None
}

/// The `IOPlatformUUID` in what `ioreg` prints.
#[cfg(any(target_os = "macos", test))]
fn platform_uuid(said: &str) -> Option<String> {
    let line = said.lines().find(|line| line.contains("\"IOPlatformUUID\""))?;
    let (_, value) = line.split_once('=')?;
    let id = value.trim().trim_matches('"');
    (!id.is_empty()).then(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn the_same_text_gives_the_same_seed_and_other_text_another() {
        assert_eq!(Seed::of("abc"), Seed::of("abc\n"));
        assert_ne!(Seed::of("abc"), Seed::of("abd"));
    }

    #[test]
    fn a_seed_never_prints_what_it_is_made_of() {
        assert_eq!(format!("{:?}", Seed::of("secret-machine-id")), "Seed(..)");
    }

    #[test]
    fn dice_repeat_themselves_and_purposes_differ() {
        let seed = Seed::of("abc");
        let rolls = |purpose: &str| {
            let mut dice = seed.dice(purpose);
            (0..6).map(|_| dice.roll()).collect::<Vec<_>>()
        };
        assert_eq!(rolls("kind"), rolls("kind"));
        assert_ne!(rolls("kind"), rolls("name"));
        let mut dice = seed.dice("kind");
        assert!((0..200).all(|_| dice.below(7) < 7));
        assert_eq!(dice.below(0), 0);
        assert_eq!(dice.pick::<u8>(&[]), None);
    }

    #[test]
    fn the_variable_wins_then_the_machine_id_then_the_platform_then_a_fallback() {
        let id =
            |file: &Path| (file == Path::new("/etc/machine-id")).then(|| "0123abcd\n".to_owned());
        let given = |name: &str| (name == SEED_ENV).then(|| "pick me".to_owned());
        let blank = |name: &str| (name == SEED_ENV).then(|| "  ".to_owned());
        let nothing = |_: &Path| None;
        let mac = || Some("AAAA-BBBB".to_owned());
        let no = || None;

        assert_eq!(Seed::find(&given, &id, &mac), Seed::of("given:pick me"));
        assert_eq!(Seed::find(&blank, &id, &mac), Seed::of("machine:0123abcd\n"));
        assert_eq!(Seed::find(&none, &id, &mac), Seed::of("machine:0123abcd"));
        assert_eq!(Seed::find(&none, &nothing, &mac), Seed::of("machine:AAAA-BBBB"));

        let named =
            |file: &Path| (file == Path::new("/etc/hostname")).then(|| "galley\n".to_owned());
        let home = |name: &str| (name == "HOME").then(|| "/home/cook".to_owned());
        assert_eq!(Seed::find(&home, &named, &no), Seed::of("fallback:galley:/home/cook"));
        // With nothing at all to read there is still one answer, always the same.
        assert_eq!(Seed::find(&none, &nothing, &no), Seed::find(&none, &nothing, &no));
    }

    #[test]
    fn a_quiet_seed_is_the_same_seed_or_none_where_a_program_would_be_asked() {
        let id =
            |file: &Path| (file == Path::new("/etc/machine-id")).then(|| "0123abcd\n".to_owned());
        let given = |name: &str| (name == SEED_ENV).then(|| "pick me".to_owned());
        let home = |name: &str| (name == "HOME").then(|| "/home/cook".to_owned());
        let nothing = |_: &Path| None;
        let no = || None;
        for asks in [false, true] {
            // What is given or on file needs no program, on any platform.
            assert_eq!(Seed::quiet_on(asks, &given, &nothing), Some(Seed::of("given:pick me")));
            assert_eq!(Seed::quiet_on(asks, &none, &id), Some(Seed::find(&none, &id, &no)));
        }
        // Linux with no id file falls back as `find` does; a Mac would have
        // run `ioreg`, so a quiet caller gets no sous there.
        assert_eq!(Seed::quiet_on(false, &home, &nothing), Some(Seed::find(&home, &nothing, &no)));
        assert_eq!(Seed::quiet_on(true, &home, &nothing), None);
    }

    #[test]
    fn the_platform_id_is_read_out_of_what_ioreg_prints() {
        let said = "+-o Root\n    {\n      \"IOPlatformSerialNumber\" = \"C02\"\n      \
                    \"IOPlatformUUID\" = \"12345678-ABCD-EF01-2345-6789ABCDEF01\"\n    }\n";
        assert_eq!(platform_uuid(said).as_deref(), Some("12345678-ABCD-EF01-2345-6789ABCDEF01"));
        assert_eq!(platform_uuid("nothing of the kind"), None);
        assert_eq!(platform_uuid("\"IOPlatformUUID\" = \"\""), None);
    }
}
