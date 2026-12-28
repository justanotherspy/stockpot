//! What this laptop is: its model, firmware, battery, disks, memory and
//! kernel, read from `/sys`, `/proc`, `/etc` and `df`. A fact that cannot be
//! read is left out, never guessed.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
};

use serde::Serialize;

use crate::{
    home::{size, tool},
    stove::Mark,
};

/// One thing known about the laptop.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Fact {
    /// The part it belongs to: "Machine", "Battery", "Disks".
    pub part: String,
    /// What it is.
    pub name: String,
    /// How it is, in words. Text from the machine, so not yet made safe for
    /// a terminal.
    pub value: String,
    /// How full or how worn, in percent, where a bar says it well.
    pub percent: Option<u8>,
    /// Whether that is fine.
    pub mark: Mark,
}

/// The facts of this laptop. `STOCKPOT_ROOT` stands in for `/` in the tests.
pub(crate) fn read() -> Vec<Fact> {
    let root = std::env::var_os("STOCKPOT_ROOT").map_or_else(|| PathBuf::from("/"), PathBuf::from);
    // POSIX output, so that macOS and Linux read the same.
    let df = tool("df")
        .and_then(|mut df| {
            df.args(["-P", "-k"])
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
        })
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
    facts(&root, df.as_deref())
}

/// The facts under `root`, with the disks from the output of `df -P -k`.
fn facts(root: &Path, df: Option<&str>) -> Vec<Fact> {
    let mut out = machine(root);
    out.extend(batteries(root));
    out.extend(df.map(disks).unwrap_or_default());
    out
}

/// One line of a file, trimmed. Nothing when it is not there or says nothing.
fn line(file: &Path) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    let text = text.lines().next()?.trim();
    // Boards without a name say so in many ways.
    let empty = ["", "Default string", "To Be Filled By O.E.M.", "System Product Name", "None"];
    (!empty.contains(&text)).then(|| text.to_owned())
}

fn number(file: &Path) -> Option<u64> {
    line(file)?.parse().ok()
}

fn fact(part: &str, name: &str, value: String) -> Fact {
    Fact { part: part.into(), name: name.into(), value, ..Fact::default() }
}

/// The value of `key` in a file of `key<sep>value` lines.
fn keyed(text: &str, key: &str, sep: char) -> Option<String> {
    text.lines()
        .filter_map(|line| line.split_once(sep))
        .find(|(name, _)| name.trim() == key)
        .map(|(_, value)| value.trim().trim_matches('"').to_owned())
        .filter(|value| !value.is_empty())
}

fn machine(root: &Path) -> Vec<Fact> {
    let part = "Machine";
    let dmi = |name: &str| line(&root.join("sys/class/dmi/id").join(name));
    let mut out = Vec::new();
    let model: Vec<String> = [dmi("sys_vendor"), dmi("product_name"), dmi("product_version")]
        .into_iter()
        .flatten()
        .collect();
    if !model.is_empty() {
        out.push(fact(part, "Model", model.join(" ")));
    }
    if let Some(version) = dmi("bios_version") {
        let maker = dmi("bios_vendor").map(|maker| format!("{maker} ")).unwrap_or_default();
        let date = dmi("bios_date").map(|date| format!(", {date}")).unwrap_or_default();
        out.push(fact(part, "BIOS", format!("{maker}{version}{date}")));
    }
    if let Some(release) = dmi("ec_firmware_release") {
        out.push(fact(part, "Embedded controller", release));
    }
    let cpus = fs::read_to_string(root.join("proc/cpuinfo")).unwrap_or_default();
    if let Some(name) = keyed(&cpus, "model name", ':') {
        let threads = cpus.lines().filter(|line| line.starts_with("processor")).count();
        out.push(fact(part, "Processor", format!("{name}, {threads} thread(s)")));
    }
    let memory = fs::read_to_string(root.join("proc/meminfo")).unwrap_or_default();
    let kb = |key: &str| keyed(&memory, key, ':')?.split_whitespace().next()?.parse::<u64>().ok();
    if let Some(total) = kb("MemTotal").filter(|total| *total > 0) {
        let mut memory = fact(part, "Memory", size(total.saturating_mul(1024)));
        if let Some(free) = kb("MemAvailable").filter(|free| *free <= total) {
            memory.value += &format!(", {} free", size(free.saturating_mul(1024)));
            memory.percent = percent(total - free, total);
        }
        out.push(memory);
    }
    let kernel = line(&root.join("proc/sys/kernel/osrelease"));
    let wsl = kernel.as_deref().is_some_and(devup::wsl_kernel);
    if let Some(kernel) = kernel {
        out.push(fact(part, "Kernel", kernel));
    }
    let release = fs::read_to_string(root.join("etc/os-release")).unwrap_or_default();
    if let Some(name) = keyed(&release, "PRETTY_NAME", '=') {
        let inside = if wsl { ", in WSL on Windows" } else { "" };
        out.push(fact(part, "System", name + inside));
    }
    out
}

/// `part` of `whole` in percent, when there is a whole.
fn percent(part: u64, whole: u64) -> Option<u8> {
    let share = part.saturating_mul(100).checked_div(whole)?;
    u8::try_from(share.min(100)).ok()
}

fn batteries(root: &Path) -> Vec<Fact> {
    let part = "Battery";
    let mut supplies: Vec<PathBuf> = fs::read_dir(root.join("sys/class/power_supply"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    supplies.sort();
    let mut out = Vec::new();
    for supply in supplies {
        let read = |name: &str| line(&supply.join(name));
        // A wireless mouse has a battery too.
        if read("type").as_deref() != Some("Battery") || read("scope").as_deref() == Some("Device")
        {
            continue;
        }
        if let Some(charge) = number(&supply.join("capacity")) {
            let status = read("status").map(|status| format!(", {}", status.to_lowercase()));
            let mut row = fact(part, "Charge", format!("{charge}%{}", status.unwrap_or_default()));
            row.percent = percent(charge, 100);
            out.push(row);
        }
        // In energy on most laptops, in charge on some: the share is the same.
        let pair = |full: &str, design: &str| {
            Some((number(&supply.join(full))?, number(&supply.join(design))?))
        };
        let health = pair("energy_full", "energy_full_design")
            .or_else(|| pair("charge_full", "charge_full_design"))
            .and_then(|(full, design)| percent(full, design));
        if let Some(health) = health {
            let mut row = fact(part, "Health", format!("holds {health}% of what it did when new"));
            row.percent = Some(health);
            row.mark = match health {
                80.. => Mark::Good,
                60..80 => Mark::Warn,
                _ => Mark::Bad,
            };
            out.push(row);
        }
        if let Some(cycles) = number(&supply.join("cycle_count")).filter(|cycles| *cycles > 0) {
            out.push(fact(part, "Cycles", format!("{cycles} charge cycle(s)")));
        }
    }
    out
}

/// The disks in the output of `df -P -k`: real ones, each once.
fn disks(df: &str) -> Vec<Fact> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for line in df.lines().skip(1) {
        let mut words = line.split_whitespace();
        let (Some(device), Some(total), Some(used), Some(_free), Some(_share)) =
            (words.next(), words.next(), words.next(), words.next(), words.next())
        else {
            continue;
        };
        // A mount point may have spaces in it.
        let mount = words.collect::<Vec<_>>().join(" ");
        let (Ok(total), Ok(used)) = (total.parse::<u64>(), used.parse::<u64>()) else { continue };
        // In WSL the drives of Windows are here as well, as `C:\\`. The disk of
        // this Linux is a file on one, and full when that is.
        let windows = device.ends_with(":\\") && device.len() == 3;
        let real = windows || (device.starts_with("/dev/") && !device.starts_with("/dev/loop"));
        // One row for a disk mounted in several places, and none for the
        // system's own little ones. Whole names of folders: /development is
        // not under /dev, and a drive under /run/media is someone's own.
        let at = Path::new(&mount);
        // WSL mounts the kernel's headers and modules from images that are full.
        let system = [
            "/boot", "/snap", "/var/lib", "/System", "/private", "/run", "/dev", "/sys",
            "/usr/src", "/usr/lib",
        ]
        .iter()
        .any(|under| at.starts_with(under))
            && !at.starts_with("/run/media");
        if total == 0 || !(real || mount == "/") || (system && mount != "/") {
            continue;
        }
        if !seen.insert(device.to_owned()) {
            continue;
        }
        let full = percent(used, total);
        let mut row = fact(
            "Disks",
            &mount,
            format!(
                "{}, {} used ({}% full)",
                size(total.saturating_mul(1024)),
                size(used.saturating_mul(1024)),
                full.unwrap_or_default()
            ),
        );
        row.percent = full;
        row.mark = match full {
            Some(97..) => Mark::Bad,
            Some(90..) => Mark::Warn,
            _ => Mark::Plain,
        };
        out.push(row);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, file: &str, text: &str) {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn value<'a>(facts: &'a [Fact], part: &str, name: &str) -> Option<&'a str> {
        facts.iter().find(|f| f.part == part && f.name == name).map(|f| f.value.as_str())
    }

    #[test]
    fn a_laptop_is_read_from_its_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "sys/class/dmi/id/sys_vendor", "System76\n");
        put(root, "sys/class/dmi/id/product_name", "Lemur Pro\n");
        put(root, "sys/class/dmi/id/product_version", "lemp13\n");
        put(root, "sys/class/dmi/id/bios_vendor", "coreboot\n");
        put(root, "sys/class/dmi/id/bios_version", "2026-10-01_abc\n");
        put(root, "sys/class/dmi/id/bios_date", "10/01/2026\n");
        put(root, "sys/class/dmi/id/ec_firmware_release", "1.7\n");
        put(root, "proc/cpuinfo", "processor\t: 0\nmodel name\t: Core Ultra 7\nprocessor\t: 1\n");
        put(root, "proc/meminfo", "MemTotal:       16000000 kB\nMemAvailable:    4000000 kB\n");
        put(root, "proc/sys/kernel/osrelease", "6.18.0-76061800-generic\n");
        put(root, "etc/os-release", "NAME=\"Pop!_OS\"\nPRETTY_NAME=\"Pop!_OS 24.04 LTS\"\n");
        put(root, "sys/class/power_supply/AC/type", "Mains\n");
        put(root, "sys/class/power_supply/BAT0/type", "Battery\n");
        put(root, "sys/class/power_supply/BAT0/capacity", "64\n");
        put(root, "sys/class/power_supply/BAT0/status", "Discharging\n");
        put(root, "sys/class/power_supply/BAT0/energy_full", "45000000\n");
        put(root, "sys/class/power_supply/BAT0/energy_full_design", "60000000\n");
        put(root, "sys/class/power_supply/BAT0/cycle_count", "212\n");
        put(root, "sys/class/power_supply/hid-mouse/type", "Battery\n");
        put(root, "sys/class/power_supply/hid-mouse/scope", "Device\n");
        put(root, "sys/class/power_supply/hid-mouse/capacity", "5\n");
        let df = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n\
                  /dev/nvme0n1p3   500000000 460000000  40000000      92% /\n\
                  /dev/nvme0n1p3   500000000 460000000  40000000      92% /home\n\
                  /dev/nvme0n1p1     1000000    300000    700000      30% /boot/efi\n\
                  tmpfs              8000000         0   8000000       0% /dev/shm\n\
                  /dev/loop3           60000     60000         0     100% /snap/core/1\n\
                  /dev/sda1       1000000000 100000000 900000000      10% /media/dan/My Drive\n";

        let facts = facts(root, Some(df));
        let of = |part, name| value(&facts, part, name);
        assert_eq!(of("Machine", "Model"), Some("System76 Lemur Pro lemp13"));
        assert_eq!(of("Machine", "BIOS"), Some("coreboot 2026-10-01_abc, 10/01/2026"));
        assert_eq!(of("Machine", "Embedded controller"), Some("1.7"));
        assert_eq!(of("Machine", "Processor"), Some("Core Ultra 7, 2 thread(s)"));
        assert_eq!(of("Machine", "Memory"), Some("16.4 GB, 4.1 GB free"));
        assert_eq!(of("Machine", "Kernel"), Some("6.18.0-76061800-generic"));
        assert_eq!(of("Machine", "System"), Some("Pop!_OS 24.04 LTS"));
        assert_eq!(of("Battery", "Charge"), Some("64%, discharging"));
        assert_eq!(of("Battery", "Health"), Some("holds 75% of what it did when new"));
        assert_eq!(of("Battery", "Cycles"), Some("212 charge cycle(s)"));
        // The mouse's battery is not the laptop's.
        assert_eq!(facts.iter().filter(|f| f.name == "Charge").count(), 1);

        let disks: Vec<&Fact> = facts.iter().filter(|f| f.part == "Disks").collect();
        let names: Vec<&str> = disks.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["/", "/media/dan/My Drive"]);
        assert_eq!(disks[0].value, "512.0 GB, 471.0 GB used (92% full)");
        assert_eq!((disks[0].percent, disks[0].mark), (Some(92), Mark::Warn));
        assert_eq!(disks[1].mark, Mark::Plain);
        let health = facts.iter().find(|f| f.name == "Health").unwrap();
        assert_eq!((health.percent, health.mark), (Some(75), Mark::Warn));
        let memory = facts.iter().find(|f| f.name == "Memory").unwrap();
        assert_eq!(memory.percent, Some(75));
    }

    #[test]
    fn what_cannot_be_read_is_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(facts(tmp.path(), None), []);
        // A board that names nothing, and a battery that says little.
        put(tmp.path(), "sys/class/dmi/id/product_name", "To Be Filled By O.E.M.\n");
        put(tmp.path(), "sys/class/dmi/id/sys_vendor", "Default string\n");
        put(tmp.path(), "proc/meminfo", "MemTotal: 0 kB\n");
        put(tmp.path(), "sys/class/power_supply/BAT1/type", "Battery\n");
        put(tmp.path(), "sys/class/power_supply/BAT1/charge_full", "30\n");
        put(tmp.path(), "sys/class/power_supply/BAT1/charge_full_design", "0\n");
        let facts = facts(tmp.path(), Some("garbage\nmore garbage here that is not a table\n"));
        assert_eq!(facts, []);
    }

    #[test]
    fn in_wsl_it_says_so_and_shows_the_windows_drives() {
        let tmp = tempfile::tempdir().unwrap();
        put(tmp.path(), "etc/os-release", "PRETTY_NAME=\"Ubuntu 26.04.1 LTS\"\n");
        put(tmp.path(), "proc/sys/kernel/osrelease", "6.6.87.2-microsoft-standard-WSL2\n");
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                  none 8000000 4 7999996 1% /mnt/wsl\n\
                  drivers 499000000 480000000 19000000 97% /usr/lib/wsl/drivers\n\
                  /dev/loop0 60000 60000 0 100% /usr/src/linux-headers-6.18\n\
                  /dev/sdd 1055762868 5000000 1000000000 1% /\n\
                  C:\\ 499000000 460000000 39000000 93% /mnt/c\n";
        let facts = facts(tmp.path(), Some(df));
        let system = value(&facts, "Machine", "System");
        assert_eq!(system, Some("Ubuntu 26.04.1 LTS, in WSL on Windows"));
        let disks: Vec<(&str, Mark)> = facts
            .iter()
            .filter(|fact| fact.part == "Disks")
            .map(|fact| (fact.name.as_str(), fact.mark))
            .collect();
        assert_eq!(disks, [("/", Mark::Plain), ("/mnt/c", Mark::Warn)]);
    }

    #[test]
    fn a_container_still_shows_its_root_disk() {
        let df = "Filesystem     1024-blocks    Used Available Capacity Mounted on\n\
                  overlay           10000000 9800000    200000      98% /\n\
                  overlay           10000000 9800000    200000      98% /etc/hosts\n";
        let rows = disks(df);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].name.as_str(), rows[0].mark), ("/", Mark::Bad));
    }

    /// The system's own places are told by whole folder names.
    #[test]
    fn a_drive_is_not_hidden_for_how_its_folder_begins() {
        let df = "Filesystem     1024-blocks    Used Available Capacity Mounted on\n\
                  /dev/sda2        100000000 5000000  95000000       5% /\n\
                  /dev/sdb1         50000000 1000000  49000000       2% /run/media/dan/USB stick\n\
                  /dev/sdc1         50000000 1000000  49000000       2% /development\n\
                  /dev/sdd1         50000000 1000000  49000000       2% /bootleg\n\
                  /dev/sde1           500000  100000    400000      20% /run/user/1000/doc\n\
                  /dev/sda1           500000  100000    400000      20% /boot\n";
        let names: Vec<String> = disks(df).into_iter().map(|row| row.name).collect();
        assert_eq!(names, ["/", "/run/media/dan/USB stick", "/development", "/bootleg"]);
    }
}
