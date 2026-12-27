//! `stockpot stove`: firmware updates through fwupd. It shows them, and with
//! `--apply` checks power, encryption and the last backup before it lets
//! fwupd install any. Nothing else in stockpot ever does.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

use color_eyre::eyre::{Result, WrapErr as _, bail};
use serde::{Deserialize, Serialize};

use crate::{
    Freeze, Stove, ask, freeze,
    home::{Home, on_path, say},
    record::{Standing, standing},
};

/// The battery charge below which nothing is installed, in percent.
const ENOUGH: u8 = 30;

/// fwupd's exit code for "there was nothing to do".
const NOTHING: i32 = 2;

/// One device with a firmware update waiting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Update {
    /// fwupd's id of the device.
    #[serde(skip)]
    pub(crate) id: String,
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

pub(crate) fn run(args: &Stove, home: &Home) -> Result<()> {
    if on_path("fwupdmgr").is_none() {
        bail!("fwupdmgr is not installed, and it is what updates firmware on Linux");
    }
    if args.apply && !ask::someone() {
        bail!("--apply needs a terminal: firmware is never installed without asking");
    }
    let mut updates = pick(pending()?, &args.devices)?;
    if updates.is_empty() {
        say("No firmware updates are waiting.");
        return Ok(());
    }
    say("Firmware updates waiting:\n");
    for update in &updates {
        describe(update);
    }
    let machine = Machine::read(Path::new("/"));
    let backup = standing(home);
    say("");
    for line in machine.lines() {
        say(line);
    }
    say(format_args!("Backup       {backup}"));
    if !args.apply {
        say("\nNothing was changed. stockpot stove --apply installs them, after asking.");
        return Ok(());
    }

    if args.devices.is_empty() && updates.len() > 1 {
        say("\nWhich ones?");
        let rows: Vec<String> = updates.iter().map(|u| format!("{} {}", u.name, u.new)).collect();
        let mut on = vec![true; rows.len()];
        ask::pick(&rows, &mut on)?;
        let mut on = on.into_iter();
        updates.retain(|_| on.next() == Some(true));
        if updates.is_empty() {
            bail!("nothing was chosen, so nothing was changed");
        }
    }
    if let Some(why) = machine.refuses(updates.iter().any(|update| update.ac)) {
        bail!("{why}. Nothing was changed");
    }
    if !backed_up(home, backup)? {
        bail!("nothing was changed");
    }
    // A backup can take an hour, and the charger may be out by now.
    let machine = Machine::read(Path::new("/"));
    if let Some(why) = machine.refuses(updates.iter().any(|update| update.ac)) {
        bail!("{why}. Nothing was changed");
    }
    say("");
    for line in machine.warnings() {
        say(line);
    }
    let names: Vec<&str> = updates.iter().map(|update| update.name.as_str()).collect();
    if !ask::yes(&format!("Install firmware for {}?", names.join(", ")), false)? {
        bail!("nothing was changed");
    }
    install(&updates)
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
            freeze::run(&Freeze::default(), home)?;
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
    let mut failed = Vec::new();
    let mut done = 0;
    for update in updates {
        say(format_args!("\n{} {} -> {}", update.name, update.current, update.new));
        let status =
            fwupdmgr(&["update", &update.id, "--no-reboot-check", "--no-unreported-check"])
                .status()
                .wrap_err("running fwupdmgr")?;
        match status.code() {
            Some(0) => done += 1,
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

fn fwupdmgr(args: &[&str]) -> Command {
    let mut command = Command::new("fwupdmgr");
    // The words of its listing are read below.
    command.args(args).env("LC_ALL", "C.UTF-8");
    command
}

/// Asks fwupd what is waiting, for as long as `limit`. Nothing on a machine
/// without fwupd.
pub(crate) fn waiting(limit: Duration) -> Result<Vec<Update>> {
    if on_path("fwupdmgr").is_none() {
        return Ok(Vec::new());
    }
    let (send, answer) = mpsc::channel();
    std::thread::spawn(move || send.send(pending()));
    answer.recv_timeout(limit).unwrap_or_else(|_| bail!("fwupd did not answer"))
}

/// Asks fwupd what is waiting. Changes nothing.
fn pending() -> Result<Vec<Update>> {
    let ask = |json: bool| {
        let mut command =
            fwupdmgr(&["get-updates", "--no-unreported-check", "--no-metadata-check"]);
        if json {
            command.arg("--json");
        }
        command.stdin(Stdio::null()).output().wrap_err("running fwupdmgr")
    };
    let out = ask(true)?;
    let text = String::from_utf8_lossy(&out.stdout);
    match out.status.code() {
        Some(0) => {}
        Some(NOTHING) => return Ok(Vec::new()),
        _ => {
            let why = String::from_utf8_lossy(&out.stderr);
            let why = if why.trim().is_empty() { text } else { why };
            bail!("fwupd cannot say what is waiting: {}", why.trim());
        }
    }
    let mut updates = parse(&text)?;
    // fwupd 1.9 leaves the urgency out of its JSON, but not of its listing.
    if updates.iter().any(|update| update.urgency.is_none())
        && let Ok(out) = ask(false)
    {
        let known = urgencies(&String::from_utf8_lossy(&out.stdout));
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
        Some(Update {
            id: device.device_id,
            name: device.name,
            current: device.version,
            new: release.version,
            urgency: release.urgency.map(|urgency| {
                let mut letters = urgency.chars();
                letters
                    .next()
                    .map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
            }),
            reboot,
            ac,
            problem: device.update_error,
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
                found.entry((device.clone(), version.clone())).or_insert_with(|| value.to_owned());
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
}

impl Machine {
    /// Reads it from `/sys`, `/etc` and `lsblk`. `STOCKPOT_ROOT` stands in
    /// for `/` in the tests.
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
        let disks = Command::new("lsblk").args(["--noheadings", "--output", "FSTYPE"]).output();
        machine.luks =
            disks.is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("crypto_LUKS"));
        machine.secure_boot = fs::read_dir(root.join("sys/firmware/efi/efivars"))
            .into_iter()
            .flatten()
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().starts_with("SecureBoot-"))
            // Four bytes of attributes, then the value.
            .and_then(|entry| fs::read(entry.path()).ok()?.get(4).map(|on| *on == 1));
        machine
    }

    fn lines(&self) -> Vec<String> {
        let power = match (self.ac, self.battery) {
            (None, None) => "no battery found".into(),
            (ac, battery) => {
                let ac = if ac == Some(true) { "charger in" } else { "charger OUT" };
                battery.map_or_else(|| ac.to_owned(), |charge| format!("{ac}, battery {charge}%"))
            }
        };
        let disk = match (self.luks, self.tpm) {
            (false, _) => "no disk encryption found",
            (true, false) => "encrypted (LUKS): have its passphrase at hand",
            (true, true) => {
                "encrypted (LUKS), may unlock by TPM: have the recovery passphrase at hand"
            }
        };
        let secure = match self.secure_boot {
            Some(true) => "on",
            Some(false) => "off",
            None => "unknown",
        };
        vec![
            format!("Power        {power}"),
            format!("Disk         {disk}"),
            format!("Secure Boot  {secure}"),
        ]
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

    #[test]
    fn the_urgency_comes_from_the_listing() {
        let known = urgencies(LISTING);
        let of = |id: &str, version: &str| known.get(&(id.into(), version.into())).cloned();
        assert_eq!(of("aa11", "1.2").as_deref(), Some("High"));
        assert_eq!(of("aa11", "1.1").as_deref(), Some("Medium"));
        assert_eq!(of("bb22", "6").as_deref(), Some("Low"));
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
