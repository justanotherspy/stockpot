//! `stockpot stove`: firmware updates through fwupd. It shows them, and with
//! `--apply` checks power, encryption and the last backup before it lets
//! fwupd install any. Nothing else in stockpot ever does.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use color_eyre::eyre::{Result, WrapErr as _, bail, eyre};
use devup::plain;
use serde::{Deserialize, Serialize};

use crate::{
    Freeze, Stove, ask, freeze,
    home::{Home, answer, on_path, quoted, say, tool},
    record::{Standing, standing},
};

/// The battery charge below which nothing is installed, in percent.
const ENOUGH: u8 = 30;

/// fwupd's exit code for "there was nothing to do".
const NOTHING: i32 = 2;

/// One device with a firmware update waiting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Update {
    /// fwupd's id of the device, which `stockpot stove DEVICE` takes. Not
    /// part of what is written out with the rest: `--json` adds it itself.
    #[serde(skip)]
    pub id: String,
    /// The device.
    pub name: String,
    /// The version it has.
    pub current: String,
    /// The version it would get.
    pub new: String,
    /// `Low`, `Medium`, `High` or `Critical`, when fwupd says.
    pub urgency: Option<String>,
    /// Whether it needs a restart.
    pub reboot: bool,
    /// Whether it needs the charger.
    pub ac: bool,
    /// Why fwupd would refuse it now.
    pub problem: Option<String>,
}

/// How one thing stands before firmware changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    /// Nothing to say either way.
    #[default]
    Plain,
    /// As it should be.
    Good,
    /// Worth knowing before going on.
    Warn,
    /// Nothing is installed while this stands.
    Bad,
}

/// One thing looked at before firmware changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Check {
    /// What was looked at: "Power", "Battery", "Lid".
    pub name: String,
    /// How it is.
    pub detail: String,
    /// How that stands.
    pub mark: Mark,
}

/// What `stockpot stove` would do: the updates, and what stands in their way.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Firmware {
    /// Whether fwupd is here to ask.
    pub available: bool,
    /// Why nothing is known, when it is not.
    pub note: Option<String>,
    /// The updates that are waiting.
    pub updates: Vec<Update>,
    /// What was looked at before any of them would go in.
    pub checks: Vec<Check>,
    /// Why `--apply` would stop now. Empty when it would go on to ask.
    pub blocked: Vec<String>,
    /// The word `--apply` asks for before it installs anything.
    pub word: String,
    /// The command that installs them.
    pub command: String,
}

/// The word that has to be typed before firmware is installed.
pub(crate) const WORD: &str = "flash";

/// An [`Update`] with its id, for `--json`.
#[derive(Serialize)]
struct Row<'a> {
    id: &'a str,
    #[serde(flatten)]
    update: &'a Update,
}

/// What is waiting and how the laptop stands, for a page. Changes nothing,
/// and says why when nothing can be known.
pub(crate) fn firmware(home: &Home, limit: Duration) -> Firmware {
    let command = command(&[]);
    let elsewhere = elsewhere();
    if elsewhere.is_some() || on_path(FWUPD).is_none() {
        let note = elsewhere.map_or_else(
            || "fwupd is not installed here, and it is what updates firmware on Linux.".into(),
            |why| format!("{why}."),
        );
        return Firmware { note: Some(note), word: WORD.into(), command, ..Firmware::default() };
    }
    match waiting(limit) {
        Ok(updates) => look(home, updates, command),
        Err(e) => Firmware {
            available: true,
            note: Some(format!("{e:#}")),
            word: WORD.into(),
            command,
            ..Firmware::default()
        },
    }
}

/// The updates with the checks that go before them.
fn look(home: &Home, updates: Vec<Update>, command: String) -> Firmware {
    let machine = Machine::read(Path::new("/"));
    let needs_charger = updates.iter().any(|update| update.ac);
    let mut checks = machine.checks(needs_charger);
    checks.push(backup_check(&standing(home)));
    let blocked = machine.refuses(needs_charger).into_iter().collect();
    Firmware { available: true, note: None, updates, checks, blocked, word: WORD.into(), command }
}

fn backup_check(backup: &Standing) -> Check {
    let mark = match backup {
        Standing::Good(_, false) => Mark::Good,
        _ => Mark::Warn,
    };
    Check { name: "Backup".into(), detail: backup.to_string(), mark }
}

/// The command that installs the updates for `devices`, or all of them.
fn command(devices: &[String]) -> String {
    let mut words = vec!["stockpot stove --apply".to_owned()];
    words.extend(devices.iter().map(|device| quoted(device)));
    words.join(" ")
}

pub(crate) fn run(args: &Stove, home: &Home) -> Result<()> {
    let elsewhere = elsewhere();
    let Some(fwupd) = on_path(FWUPD).filter(|_| elsewhere.is_none()) else {
        if args.json {
            say(serde_json::to_string_pretty(&firmware(home, Duration::ZERO))?);
            return Ok(());
        }
        if let Some(why) = elsewhere {
            if args.apply {
                bail!("{why}");
            }
            say(format_args!("{why}."));
            say("There is nothing to do here.");
            return Ok(());
        }
        bail!("fwupdmgr is not installed, and it is what updates firmware on Linux");
    };
    if args.apply && !ask::someone() {
        bail!("--apply needs a terminal: firmware is never installed without asking");
    }
    if let Some(word) = args.word.as_deref().filter(|word| *word != WORD) {
        bail!("--word takes the word the last question asks for, and '{word}' is not it");
    }
    // Someone at a terminal waits for as long as they like.
    let updates = pick(pending(&fwupd, None)?, &args.devices)?;
    let plan = look(home, updates, command(&args.devices));
    if args.json {
        return print_json(&plan);
    }
    if plan.updates.is_empty() {
        say("No firmware updates are waiting.");
        return Ok(());
    }
    say("Firmware updates waiting:\n");
    for update in &plan.updates {
        describe(update);
    }
    say("");
    for check in &plan.checks {
        say(format_args!("{:<12} {}", check.name, check.detail));
    }
    if !args.apply {
        match plan.blocked.first() {
            Some(why) => say(format_args!("\nNothing was changed, and --apply would stop: {why}.")),
            None => say(format_args!(
                "\nNothing was changed. {} installs them, after the checks and the word {WORD}.",
                plan.command
            )),
        }
        return Ok(());
    }

    let updates = plan.updates;
    let needs_charger = updates.iter().any(|update| update.ac);
    if let Some(why) = plan.blocked.first() {
        bail!("{why}. Nothing was changed");
    }
    if !backed_up(home, standing(home))? {
        bail!("nothing was changed");
    }
    // A backup can take an hour, and the charger may be out by now.
    let machine = Machine::read(Path::new("/"));
    if let Some(why) = machine.refuses(needs_charger) {
        bail!("{why}. Nothing was changed");
    }
    say("");
    for line in machine.warnings() {
        say(line);
    }
    let names: Vec<&str> = updates.iter().map(|update| update.name.as_str()).collect();
    if args.word.is_none() {
        let question = format!("Install firmware for {}? Type {WORD} to go on:", names.join(", "));
        if ask::line(&question)? != WORD {
            bail!("nothing was changed");
        }
    }
    install(&updates)
}

/// The plan for `--json`: the updates with their ids.
fn print_json(plan: &Firmware) -> Result<()> {
    let rows: Vec<Row> = plan.updates.iter().map(|update| Row { id: &update.id, update }).collect();
    let mut value = serde_json::to_value(plan)?;
    if let Some(object) = value.as_object_mut() {
        object.insert("updates".into(), serde_json::to_value(rows)?);
    }
    say(serde_json::to_string_pretty(&value)?);
    Ok(())
}

/// Makes sure of a backup, or of a clear wish to go without. Returns whether
/// to go on.
fn backed_up(home: &Home, backup: Standing) -> Result<bool> {
    let mut backup = backup;
    if !backup.is_good() {
        match &backup {
            Standing::Partial(_, without) => {
                say(format_args!("\nThe last backup does not have your {without}."));
            }
            _ => say("\nThere is no recent, checked backup."),
        }
        say(
            "A firmware update rarely goes wrong, but when it does the laptop may not start again.",
        );
        if ask::yes("Make a backup now?", true)? {
            freeze::run(&Freeze { apply: true, ..Freeze::default() }, home)?;
            backup = standing(home);
        } else {
            return ask::yes("Go on WITHOUT a backup?", false);
        }
    }
    match backup {
        Standing::Good(_, true) => {
            say(
                "\nThe backup is on this laptop's own disk. If the laptop does not start, it is out",
            );
            say("of reach, unless a copy is somewhere else.");
            ask::yes("Is there a copy somewhere else?", false)
        }
        Standing::Moved(_) => {
            say("\nThe backup folder is no longer where it was written.");
            ask::yes("Is it safe somewhere else?", false)
        }
        // They were just shown what goes in and left something out.
        Standing::Partial(..) => ask::yes("Go on with what is in that backup?", false),
        backup => Ok(backup.is_good()),
    }
}

/// Lets fwupd install them, one at a time, with its own questions.
fn install(updates: &[Update]) -> Result<()> {
    let fwupd = on_path(FWUPD).ok_or_else(|| eyre!("fwupdmgr is no longer installed"))?;
    let mut failed = Vec::new();
    let mut done = 0_i32;
    for update in updates {
        say(format_args!("\n{} {} -> {}", update.name, update.current, update.new));
        let status =
            fwupdmgr(&fwupd, &["update", &update.id, "--no-reboot-check", "--no-unreported-check"])
                .status()
                .wrap_err("running fwupdmgr")?;
        match status.code() {
            Some(0) => done = done.saturating_add(1),
            Some(NOTHING) => say("fwupd had nothing to do here."),
            _ => failed.push(update.name.as_str()),
        }
    }
    if done > 0 && updates.iter().any(|update| update.reboot) {
        say("\nUpdates that need a restart are installed while the laptop starts. Save your work,");
        say("keep the charger in, restart when you are ready, and do not switch it off until the");
        say("desktop is back. It may restart more than once.");
    }
    if !failed.is_empty() {
        bail!("fwupd did not update {}, see above", failed.join(", "));
    }
    Ok(())
}

/// Who updates the firmware of this machine, where fwupd does not.
fn elsewhere() -> Option<&'static str> {
    if devup::wsl() {
        Some("This Linux runs inside Windows, and Windows updates the firmware")
    } else if devup::mac() {
        Some("On a Mac, firmware comes with macOS: System Settings, General, Software Update")
    } else {
        None
    }
}

/// The program that speaks to fwupd.
const FWUPD: &str = "fwupdmgr";

/// A run of the fwupdmgr at `program`: the one found on PATH, by its whole
/// path, and no other of that name.
fn fwupdmgr(program: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    // The words of its listing are read below.
    command.args(args).env("LC_ALL", "C.UTF-8");
    command
}

/// Asks fwupd what is waiting, for as long as `limit`. A machine without
/// fwupd is one where nothing is known, which is not the same as nothing
/// waiting.
pub(crate) fn waiting(limit: Duration) -> Result<Vec<Update>> {
    if devup::wsl() {
        bail!("Windows looks after it");
    }
    if devup::mac() {
        bail!("macOS looks after it");
    }
    waiting_by(on_path(FWUPD), limit)
}

fn waiting_by(fwupd: Option<PathBuf>, limit: Duration) -> Result<Vec<Update>> {
    let fwupd = fwupd.ok_or_else(|| eyre!("not known, fwupd is not installed"))?;
    pending(&fwupd, Some(limit))
}

/// Asks fwupd what is waiting, for as long as `limit` in all. Changes
/// nothing, and leaves no fwupdmgr running when the time is up.
fn pending(fwupd: &Path, limit: Option<Duration>) -> Result<Vec<Update>> {
    let started = Instant::now();
    let ask = |json: bool| {
        let mut command =
            fwupdmgr(fwupd, &["get-updates", "--no-unreported-check", "--no-metadata-check"]);
        if json {
            command.arg("--json");
        }
        let left = limit.map(|limit| limit.saturating_sub(started.elapsed()));
        answer(&mut command, left)?.ok_or_else(|| eyre!("fwupd did not answer"))
    };
    let out = ask(true)?;
    let text = out.out;
    match out.code {
        Some(0) => {}
        Some(NOTHING) => return Ok(Vec::new()),
        _ => {
            let why = if out.err.trim().is_empty() { &text } else { &out.err };
            bail!("fwupd cannot say what is waiting: {}", plain(why.trim()));
        }
    }
    let mut updates = parse(&text)?;
    // fwupd 1.9 leaves the urgency out of its JSON, but not of its listing.
    if updates.iter().any(|update| update.urgency.is_none())
        && let Ok(out) = ask(false)
    {
        let known = urgencies(&out.out);
        for update in &mut updates {
            let key = (update.id.clone(), update.new.clone());
            update.urgency = update.urgency.take().or_else(|| known.get(&key).cloned());
        }
    }
    Ok(updates)
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Listing {
    #[serde(default)]
    devices: Vec<Device>,
}

// The fields are the keys of fwupd's JSON.
#[allow(clippy::struct_field_names)]
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Device {
    device_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    flags: Vec<String>,
    update_error: Option<String>,
    #[serde(default)]
    releases: Vec<Release>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Release {
    version: String,
    urgency: Option<String>,
}

fn parse(json: &str) -> Result<Vec<Update>> {
    // fwupdmgr can print a line of progress first.
    let start = json.find('{').unwrap_or(0);
    let listing: Listing = serde_json::from_str(json.get(start..).unwrap_or_default())
        .wrap_err("reading what fwupdmgr says")?;
    let read = |device: Device| {
        let has = |flag: &str| device.flags.iter().any(|f| f == flag);
        let (reboot, ac) = (has("needs-reboot") || has("needs-shutdown"), has("require-ac"));
        // The newest release is the first, and is what an update installs.
        let release = device.releases.into_iter().next()?;
        // What a device calls itself is printed and asked about: it must not
        // steer the terminal. The id stays as fwupd gave it, to hand it back.
        Some(Update {
            id: device.device_id,
            name: plain(&device.name),
            current: plain(&device.version),
            new: plain(&release.version),
            urgency: release.urgency.map(|urgency| {
                let urgency = plain(&urgency);
                let mut letters = urgency.chars();
                letters
                    .next()
                    .map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
            }),
            reboot,
            ac,
            problem: device.update_error.as_deref().map(plain),
        })
    };
    Ok(listing.devices.into_iter().filter_map(read).collect())
}

/// The urgency of each release in fwupdmgr's listing, by device and version.
fn urgencies(listing: &str) -> HashMap<(String, String), String> {
    let mut found = HashMap::new();
    let (mut device, mut version) = (String::new(), String::new());
    for line in listing.lines() {
        let line = line.trim_start_matches(['│', '├', '└', '─', ' ']);
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match key {
            "Device ID" => value.clone_into(&mut device),
            "New version" => value.clone_into(&mut version),
            "Urgency" => {
                found.entry((device.clone(), version.clone())).or_insert_with(|| plain(value));
            }
            _ => {}
        }
    }
    found
}

/// The updates for the devices named, or all of them.
fn pick(updates: Vec<Update>, names: &[String]) -> Result<Vec<Update>> {
    let fits = |update: &Update, name: &str| {
        update.id == name || update.name.to_lowercase().contains(&name.to_lowercase())
    };
    for name in names {
        if !updates.iter().any(|update| fits(update, name)) {
            bail!("no update is waiting for '{name}'");
        }
    }
    let wanted = |u: &Update| names.is_empty() || names.iter().any(|name| fits(u, name));
    Ok(updates.into_iter().filter(wanted).collect())
}

fn describe(update: &Update) {
    say(format_args!("  {}  {} -> {}", update.name, update.current, update.new));
    let urgency = update.urgency.as_deref().unwrap_or("unknown");
    let restart = if update.reboot { "needs a restart" } else { "installs right away" };
    let power = if update.ac { ", needs the charger" } else { "" };
    say(format_args!("      urgency {urgency}, {restart}{power}"));
    if let Some(problem) = &update.problem {
        say(format_args!("      fwupd says: {problem}"));
    }
}

/// What matters about the laptop before its firmware changes.
#[derive(Debug, Default, PartialEq, Eq)]
struct Machine {
    /// Whether the charger is in. `None` when nothing says.
    ac: Option<bool>,
    battery: Option<u8>,
    luks: bool,
    /// The disk is unlocked by the TPM, which firmware updates can upset.
    tpm: bool,
    secure_boot: Option<bool>,
    /// Whether the lid is open, when the laptop says.
    lid: Option<bool>,
}

impl Machine {
    /// Reads it from `/sys`, `/proc`, `/etc` and `lsblk`. `STOCKPOT_ROOT`
    /// stands in for `/` in the tests.
    fn read(root: &Path) -> Self {
        let root = std::env::var_os("STOCKPOT_ROOT").map_or_else(|| root.into(), PathBuf::from);
        let mut machine = Self::default();
        let supplies = fs::read_dir(root.join("sys/class/power_supply"));
        for supply in supplies.into_iter().flatten().flatten().map(|entry| entry.path()) {
            let read = |name: &str| fs::read_to_string(supply.join(name)).unwrap_or_default();
            // A wireless mouse has a battery too.
            if read("scope").trim() == "Device" {
                continue;
            }
            match read("type").trim() {
                "Mains" => {
                    let on = read("online").trim() == "1";
                    machine.ac = Some(machine.ac.unwrap_or(false) || on);
                }
                "Battery" => {
                    let charge = read("capacity").trim().parse().ok();
                    machine.battery = [machine.battery, charge].into_iter().flatten().min();
                }
                _ => {}
            }
        }
        let crypttab = fs::read_to_string(root.join("etc/crypttab")).unwrap_or_default();
        machine.tpm = crypttab
            .lines()
            .any(|line| !line.trim_start().starts_with('#') && line.contains("tpm2-device="))
            || on_path("clevis-luks-list").is_some();
        let disks = tool("lsblk")
            .and_then(|mut lsblk| lsblk.args(["--noheadings", "--output", "FSTYPE"]).output().ok());
        machine.luks =
            disks.is_some_and(|out| String::from_utf8_lossy(&out.stdout).contains("crypto_LUKS"));
        machine.secure_boot = fs::read_dir(root.join("sys/firmware/efi/efivars"))
            .into_iter()
            .flatten()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with("SecureBoot-"))
            // Four bytes of attributes, then the value.
            .and_then(|entry| fs::read(entry.path()).ok()?.get(4).map(|on| *on == 1));
        machine.lid = fs::read_dir(root.join("proc/acpi/button/lid"))
            .into_iter()
            .flatten()
            .flatten()
            .find_map(|entry| fs::read_to_string(entry.path().join("state")).ok())
            .and_then(|state| match state.split_whitespace().last() {
                Some("open") => Some(true),
                Some("closed") => Some(false),
                _ => None,
            });
        machine
    }

    /// What was looked at, a row each. `needs_charger` when an update does.
    fn checks(&self, needs_charger: bool) -> Vec<Check> {
        let check = |name: &str, detail: String, mark| Check { name: name.into(), detail, mark };
        let mut out = Vec::new();
        out.push(match (self.ac, self.battery) {
            (None, None) => check("Power", "no battery found".into(), Mark::Plain),
            (Some(true), _) => check("Power", "charger in".into(), Mark::Good),
            _ if needs_charger => {
                check("Power", "charger OUT, and an update needs it".into(), Mark::Bad)
            }
            _ => check("Power", "charger OUT".into(), Mark::Warn),
        });
        if let Some(charge) = self.battery {
            let enough = charge >= ENOUGH;
            let detail = if enough {
                format!("{charge}%")
            } else {
                format!("{charge}%, and nothing is installed below {ENOUGH}%")
            };
            out.push(check("Battery", detail, if enough { Mark::Good } else { Mark::Bad }));
        }
        match self.lid {
            Some(true) => out.push(check("Lid", "open".into(), Mark::Good)),
            Some(false) => out.push(check(
                "Lid",
                "closed: open it, so the laptop stays awake".into(),
                Mark::Warn,
            )),
            None => {}
        }
        out.push(match (self.luks, self.tpm) {
            (false, _) => check("Disk", "no disk encryption found".into(), Mark::Plain),
            (true, false) => {
                check("Disk", "encrypted (LUKS): have its passphrase at hand".into(), Mark::Warn)
            }
            (true, true) => check(
                "Disk",
                "encrypted (LUKS), may unlock by TPM: have the recovery passphrase at hand".into(),
                Mark::Warn,
            ),
        });
        out.push(match self.secure_boot {
            Some(true) => check("Secure Boot", "on".into(), Mark::Plain),
            Some(false) => check("Secure Boot", "off".into(), Mark::Plain),
            None => check("Secure Boot", "unknown".into(), Mark::Plain),
        });
        out
    }

    /// Why no update can go in now. `ac` when one of them needs the charger.
    fn refuses(&self, ac: bool) -> Option<String> {
        if self.battery.is_some_and(|charge| charge < ENOUGH) {
            return Some(format!("the battery is below {ENOUGH}%: charge it first"));
        }
        // A machine without a battery has to be plugged in to be on.
        let unplugged = self.ac != Some(true) && self.battery.is_some();
        (ac && unplugged).then(|| "an update needs the charger: plug it in first".into())
    }

    fn warnings(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.luks {
            out.push(
                "The disk is encrypted. Be sure you know its passphrase, without this laptop:",
            );
            out.push("without it the disk cannot be read, whatever else works.");
        }
        if self.tpm {
            out.push(
                "If the TPM unlocks the disk, that can stop after this update, and the laptop will",
            );
            out.push("ask for the recovery passphrase instead.");
        }
        if self.secure_boot == Some(true) {
            out.push(
                "Secure Boot is on. An update can reset its keys, and a disk that unlocks by TPM",
            );
            out.push("will then ask for its passphrase.");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_without_fwupd_is_not_one_with_nothing_waiting() {
        let why = waiting_by(None, Duration::ZERO).unwrap_err().to_string();
        assert!(why.contains("not known"), "{why}");
        let laptop = crate::Laptop { firmware_note: Some(why), ..Default::default() };
        assert_eq!(laptop.firmware_line(), "not known, fwupd is not installed");
    }

    const JSON: &str = r#"Loading...
{"Devices": [
  {"DeviceId": "aa11", "Name": "Engine", "Version": "1.0", "Flags": ["require-ac", "needs-reboot"],
   "Releases": [{"Version": "1.2"}, {"Version": "1.1"}]},
  {"DeviceId": "bb22", "Name": "Reader", "Version": "5", "Flags": [],
   "Releases": [{"Version": "6", "Urgency": "low"}]},
  {"DeviceId": "cc33", "Name": "Quiet", "Version": "5", "Releases": []}
]}"#;

    const LISTING: &str = "\
MAKER 123
│
├─Engine:
│ │   Device ID:          aa11
│ │   Current version:    1.0
│ ├─Engine Update:
│ │     New version:      1.2
│ │     Urgency:          High
│ └─Engine Update:
│       New version:      1.1
│       Urgency:          Medium
└─Reader:
  │   Device ID:          bb22
  └─Reader Update:
        New version:      6
        Urgency:          Low
";

    #[test]
    fn the_newest_release_is_read_with_its_needs() {
        let updates = parse(JSON).unwrap();
        assert_eq!(updates.len(), 2);
        assert_eq!(
            (updates[0].new.as_str(), updates[0].ac, updates[0].reboot),
            ("1.2", true, true)
        );
        assert_eq!(updates[0].urgency, None);
        assert_eq!(updates[1].urgency.as_deref(), Some("Low"));
        assert!(!updates[1].reboot);
    }

    /// What a device says about itself is printed, asked about and drawn.
    #[test]
    fn what_a_device_calls_itself_cannot_steer_the_terminal() {
        let json = r#"{"Devices": [{"DeviceId": "aa11", "Name": "Engine\u001b[2J\u001b]0;owned\u0007",
            "Version": "1.0\u001b[31m", "UpdateError": "no\u009b2Jpe\u202e",
            "Releases": [{"Version": "1.2\r", "Urgency": "hi\u001bgh"}]}]}"#;
        let updates = parse(json).unwrap();
        let update = &updates[0];
        assert_eq!(update.name, "Engine[2J]0;owned");
        assert_eq!((update.current.as_str(), update.new.as_str()), ("1.0[31m", "1.2"));
        assert_eq!(update.urgency.as_deref(), Some("High"));
        assert_eq!(update.problem.as_deref(), Some("no2Jpe"));
        let listing = "Device ID: aa11\nNew version: 1.2\nUrgency: Hi\x1b[5mgh\n";
        let known = urgencies(listing);
        assert_eq!(known.get(&("aa11".into(), "1.2".into())).map(String::as_str), Some("Hi[5mgh"));
    }

    /// A stand-in for fwupdmgr that runs `script`.
    fn fwupd(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let program = dir.join("fwupdmgr");
        fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// The Home tab asks every minute: a fwupd that hangs is given up on in
    /// the time it was given, for both of its questions together.
    #[test]
    fn a_fwupd_that_does_not_answer_is_not_waited_for() {
        let tmp = tempfile::tempdir().unwrap();
        let hangs = fwupd(tmp.path(), "exec sleep 60");
        let started = Instant::now();
        let said = pending(&hangs, Some(Duration::from_millis(300))).unwrap_err();
        assert_eq!(format!("{said:#}"), "fwupd did not answer");
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    /// The program that was found is the one that is asked, with what it
    /// says on both streams read.
    #[test]
    fn what_is_waiting_is_asked_of_the_fwupdmgr_that_was_found() {
        let tmp = tempfile::tempdir().unwrap();
        let json = tmp.path().join("json");
        fs::write(&json, JSON).unwrap();
        let script = format!(
            "case \"$*\" in *--json*) cat '{}';; *) echo 'Device ID: aa11'; echo 'New version: 1.2'; \
             echo 'Urgency: High';; esac",
            json.display()
        );
        let updates = pending(&fwupd(tmp.path(), &script), Some(Duration::from_secs(120))).unwrap();
        let names: Vec<_> = updates.iter().map(|update| update.name.as_str()).collect();
        assert_eq!(names, ["Engine", "Reader"]);
        assert_eq!(updates[0].urgency.as_deref(), Some("High"));

        let refuses = fwupd(tmp.path(), "echo 'no \x1b[2Jdaemon' >&2; exit 1");
        let said = pending(&refuses, None).unwrap_err();
        assert_eq!(format!("{said:#}"), "fwupd cannot say what is waiting: no [2Jdaemon");
        assert_eq!(pending(&fwupd(tmp.path(), "exit 2"), None).unwrap(), Vec::<Update>::new());
    }

    #[test]
    fn the_urgency_comes_from_the_listing() {
        let known = urgencies(LISTING);
        let of = |id: &str, version: &str| known.get(&(id.into(), version.into())).cloned();
        assert_eq!(of("aa11", "1.2").as_deref(), Some("High"));
        assert_eq!(of("aa11", "1.1").as_deref(), Some("Medium"));
        assert_eq!(of("bb22", "6").as_deref(), Some("Low"));
    }

    #[test]
    fn every_check_has_a_row_and_a_mark() {
        let machine =
            Machine { ac: Some(false), battery: Some(20), lid: Some(false), ..Machine::default() };
        let rows: Vec<(String, Mark)> = machine
            .checks(true)
            .into_iter()
            .map(|check| (format!("{}: {}", check.name, check.detail), check.mark))
            .collect();
        assert_eq!(rows[0], ("Power: charger OUT, and an update needs it".into(), Mark::Bad));
        assert_eq!(rows[1], ("Battery: 20%, and nothing is installed below 30%".into(), Mark::Bad));
        assert_eq!(rows[2].1, Mark::Warn);
        assert!(rows[2].0.starts_with("Lid: closed"), "{rows:?}");
        let fine =
            Machine { ac: Some(true), battery: Some(80), lid: Some(true), ..Machine::default() };
        let marks: Vec<Mark> = fine.checks(true).iter().take(3).map(|check| check.mark).collect();
        assert_eq!(marks, [Mark::Good, Mark::Good, Mark::Good]);
        // A desktop has no battery and no lid, and nothing is made up for it.
        let desk = Machine::default().checks(false);
        let names: Vec<&str> = desk.iter().map(|check| check.name.as_str()).collect();
        assert_eq!(names, ["Power", "Disk", "Secure Boot"]);
        assert_eq!(
            Machine { ac: Some(false), battery: Some(80), ..Machine::default() }.checks(false)[0]
                .mark,
            Mark::Warn
        );
    }

    #[test]
    fn the_lid_and_the_power_are_read_from_the_root_given() {
        let tmp = tempfile::tempdir().unwrap();
        let put = |file: &str, text: &str| {
            let path = tmp.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        put("proc/acpi/button/lid/LID0/state", "state:      closed\n");
        put("sys/class/power_supply/AC/type", "Mains\n");
        put("sys/class/power_supply/AC/online", "1\n");
        put("sys/class/power_supply/BAT0/type", "Battery\n");
        put("sys/class/power_supply/BAT0/capacity", "64\n");
        put("sys/class/power_supply/mouse/type", "Battery\n");
        put("sys/class/power_supply/mouse/scope", "Device\n");
        put("sys/class/power_supply/mouse/capacity", "3\n");
        // STOCKPOT_ROOT is not set in a unit test, so the root given is used.
        let machine = Machine::read(tmp.path());
        assert_eq!((machine.ac, machine.battery, machine.lid), (Some(true), Some(64), Some(false)));
    }

    #[test]
    fn the_command_names_the_devices_that_were_named() {
        assert_eq!(command(&[]), "stockpot stove --apply");
        assert_eq!(
            command(&["aa11".into(), "USB Dock".into()]),
            "stockpot stove --apply aa11 'USB Dock'"
        );
    }

    #[test]
    fn power_decides_whether_an_update_can_go_in() {
        let machine = |ac, battery| Machine { ac, battery, ..Machine::default() };
        assert_eq!(machine(Some(true), Some(80)).refuses(true), None);
        assert!(machine(Some(true), Some(10)).refuses(false).is_some());
        assert!(machine(Some(false), Some(80)).refuses(true).is_some());
        assert!(machine(None, Some(80)).refuses(true).is_some());
        assert_eq!(machine(Some(false), Some(80)).refuses(false), None);
        assert_eq!(machine(None, None).refuses(true), None);
    }
}
