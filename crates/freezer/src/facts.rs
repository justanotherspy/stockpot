//! What this laptop is: its model, firmware, battery, disks, memory and
//! kernel, read from `/sys`, `/proc`, `/etc` and `df`, or on a Mac from the
//! system's own tools. A fact that cannot be read is left out, never guessed.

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
    // POSIX output, so that macOS and Linux read the same.
    let df = said("df", &["-P", "-k"]);
    match std::env::var_os("STOCKPOT_ROOT") {
        None if devup::mac() => mac_facts(&Mac::ask(), df.as_deref()),
        root => facts(&root.map_or_else(|| PathBuf::from("/"), PathBuf::from), df.as_deref()),
    }
}

/// What a tool of the system prints. Nothing when it is not here.
fn said(name: &str, args: &[&str]) -> Option<String> {
    let mut command = tool(name)?;
    command.args(args).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null());
    Some(String::from_utf8_lossy(&command.output().ok()?.stdout).into_owned())
}

/// What the tools of a Mac say about it.
#[derive(Default)]
struct Mac {
    /// `sysctl`, as `name: value` lines.
    sysctl: String,
    /// `sw_vers`.
    version: String,
    /// `vm_stat`: how many pages of memory are used for what.
    pages: String,
    /// `pmset -g batt`.
    charge: String,
    /// `ioreg`, about the battery.
    battery: String,
}

impl Mac {
    fn ask() -> Self {
        let say = |name: &str, args: &[&str]| said(name, args).unwrap_or_default();
        Self {
            sysctl: say(
                "sysctl",
                &[
                    "hw.model",
                    "hw.memsize",
                    "hw.logicalcpu",
                    "machdep.cpu.brand_string",
                    "kern.osrelease",
                ],
            ),
            version: say("sw_vers", &[]),
            pages: say("vm_stat", &[]),
            charge: say("pmset", &["-g", "batt"]),
            battery: say("ioreg", &["-r", "-n", "AppleSmartBattery", "-w", "0"]),
        }
    }
}

/// The facts of a Mac, with the disks from the output of `df -P -k`.
fn mac_facts(mac: &Mac, df: Option<&str>) -> Vec<Fact> {
    let part = "Machine";
    let known = |key: &str| keyed(&mac.sysctl, key, ':');
    let mut out = Vec::new();
    out.extend(known("hw.model").map(|model| fact(part, "Model", format!("Apple {model}"))));
    if let Some(chip) = known("machdep.cpu.brand_string") {
        let threads = known("hw.logicalcpu").map(|n| format!(", {n} thread(s)"));
        out.push(fact(part, "Processor", chip + &threads.unwrap_or_default()));
    }
    if let Some(total) = known("hw.memsize").and_then(|n| n.parse().ok()).filter(|n| *n > 0) {
        out.push(memory(total, free_pages(&mac.pages)));
    }
    out.extend(known("kern.osrelease").map(|kernel| fact(part, "Kernel", kernel)));
    if let Some(version) = keyed(&mac.version, "ProductVersion", ':') {
        let name = keyed(&mac.version, "ProductName", ':').unwrap_or_else(|| "macOS".into());
        out.push(fact(part, "System", format!("{name} {version}")));
    }
    out.extend(mac_battery(mac));
    out.extend(df.map(disks).unwrap_or_default());
    out
}

/// The bytes that `vm_stat` says programs could have: free pages, and those
/// that only hold what can be read again.
fn free_pages(vm_stat: &str) -> Option<u64> {
    let (_, size) = vm_stat.lines().next()?.split_once("page size of ")?;
    let size: u64 = size.split_whitespace().next()?.parse().ok()?;
    let pages =
        |key: &str| -> Option<u64> { keyed(vm_stat, key, ':')?.trim_end_matches('.').parse().ok() };
    let spare = [pages("Pages free")?, pages("Pages inactive")?, pages("Pages speculative")?];
    Some(spare.iter().fold(0_u64, |sum, n| sum.saturating_add(*n)).saturating_mul(size))
}

/// The battery of a MacBook. A Mac without one says nothing here.
fn mac_battery(mac: &Mac) -> Vec<Fact> {
    let mut out = Vec::new();
    // -InternalBattery-0 (id=1234)	85%; discharging; 4:12 remaining present: true
    let line = mac.charge.lines().find(|line| line.trim_start().starts_with("-InternalBattery"));
    let mut words = line
        .and_then(|line| line.split_once('\t'))
        .map(|(_, rest)| rest.split(';').map(str::trim))
        .into_iter()
        .flatten();
    if let Some(charge) = words.next().and_then(|word| word.strip_suffix('%')?.parse().ok()) {
        let status = words.next().map(|status| format!(", {status}")).unwrap_or_default();
        let mut row = fact("Battery", "Charge", format!("{charge}%{status}"));
        row.percent = percent(charge, 100);
        out.push(row);
    }
    let number = |key: &str| -> Option<u64> {
        keyed(&mac.battery, &format!("\"{key}\""), '=')?.parse().ok()
    };
    out.extend(wear(
        number("AppleRawMaxCapacity").zip(number("DesignCapacity")),
        number("CycleCount"),
    ));
    out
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
        let free = kb("MemAvailable").map(|free| free.saturating_mul(1024));
        out.push(self::memory(total.saturating_mul(1024), free));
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

/// The memory there is and what is free of it, in bytes.
fn memory(total: u64, free: Option<u64>) -> Fact {
    let mut memory = fact("Machine", "Memory", size(total));
    if let Some(free) = free.filter(|free| *free <= total) {
        memory.value += &format!(", {} free", size(free));
        memory.percent = percent(total.saturating_sub(free), total);
    }
    memory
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
        let holds = pair("energy_full", "energy_full_design")
            .or_else(|| pair("charge_full", "charge_full_design"));
        out.extend(wear(holds, number(&supply.join("cycle_count"))));
    }
    out
}

/// How worn a battery is: what it holds now and held when new, and how often
/// it was charged.
fn wear(holds: Option<(u64, u64)>, cycles: Option<u64>) -> Vec<Fact> {
    let mut out = Vec::new();
    if let Some(health) = holds.and_then(|(full, design)| percent(full, design)) {
        let mut row = fact("Battery", "Health", format!("holds {health}% of what it did when new"));
        row.percent = Some(health);
        row.mark = match health {
            80.. => Mark::Good,
            60..80 => Mark::Warn,
            _ => Mark::Bad,
        };
        out.push(row);
    }
    if let Some(cycles) = cycles.filter(|cycles| *cycles > 0) {
        out.push(fact("Battery", "Cycles", format!("{cycles} charge cycle(s)")));
    }
    out
}

/// Where macOS mounts the disk with everyone's files. `/` is a small sealed
/// one beside it with the system alone, and both draw on the same space.
const MAC_DATA: &str = "/System/Volumes/Data";

/// The disks in the output of `df -P -k`: real ones, each once.
fn disks(df: &str) -> Vec<Fact> {
    let mac = df.lines().any(|line| line.trim_end().ends_with(MAC_DATA));
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for line in df.lines().skip(1) {
        let mut words = line.split_whitespace();
        let (Some(device), Some(total), Some(used), Some(free), Some(_share)) =
            (words.next(), words.next(), words.next(), words.next(), words.next())
        else {
            continue;
        };
        // A mount point may have spaces in it.
        let mut mount = words.collect::<Vec<_>>().join(" ");
        if mac && mount == "/" {
            continue;
        }
        if mount == MAC_DATA {
            mount = "/".into();
        }
        let (Ok(total), Ok(mut used)) = (total.parse::<u64>(), used.parse::<u64>()) else {
            continue;
        };
        // Volumes of a Mac share one disk: what the others took is not free.
        if mac && let Ok(free) = free.parse::<u64>() {
            used = used.max(total.saturating_sub(free));
        }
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
    fn a_mac_is_read_from_what_its_tools_say() {
        let mac = Mac {
            sysctl: "hw.model: Mac16,1\nhw.memsize: 17179869184\nhw.logicalcpu: 10\n\
                     machdep.cpu.brand_string: Apple M4\nkern.osrelease: 25.1.0\n"
                .into(),
            version: "ProductName:\t\tmacOS\nProductVersion:\t\t26.1\nBuildVersion:\t\t25B78\n"
                .into(),
            pages: "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
                    Pages free:                               62144.\n\
                    Pages active:                            400000.\n\
                    Pages inactive:                          190000.\n\
                    Pages speculative:                        10000.\n"
                .into(),
            charge: "Now drawing from 'Battery Power'\n \
                     -InternalBattery-0 (id=1234567)\t85%; discharging; 4:12 remaining present: true\n"
                .into(),
            battery: "+-o AppleSmartBattery  <class AppleSmartBattery>\n    {\n      \
                      \"BatteryData\" = {\"DesignCapacity\"=1,\"CycleCount\"=2}\n      \
                      \"AppleRawMaxCapacity\" = 4560\n      \"DesignCapacity\" = 6000\n      \
                      \"CycleCount\" = 88\n    }\n"
                .into(),
        };
        let df = "Filesystem     1024-blocks      Used Available Capacity  Mounted on\n\
                  /dev/disk3s1s1   500000000  12000000 100000000    11%    /\n\
                  devfs                  200       200         0   100%    /dev\n\
                  /dev/disk3s6     500000000   2000000 100000000     2%    /System/Volumes/VM\n\
                  /dev/disk3s5     500000000 380000000 100000000    80%    /System/Volumes/Data\n\
                  map auto_home            0         0         0   100%    /System/Volumes/Data/home\n\
                  /dev/disk5s1    1000000000 100000000 900000000    10%    /Volumes/My Drive\n";
        let facts = mac_facts(&mac, Some(df));
        let of = |part, name| value(&facts, part, name);
        assert_eq!(of("Machine", "Model"), Some("Apple Mac16,1"));
        assert_eq!(of("Machine", "Processor"), Some("Apple M4, 10 thread(s)"));
        assert_eq!(of("Machine", "Memory"), Some("17.2 GB, 4.3 GB free"));
        assert_eq!(of("Machine", "Kernel"), Some("25.1.0"));
        assert_eq!(of("Machine", "System"), Some("macOS 26.1"));
        assert_eq!(of("Battery", "Charge"), Some("85%, discharging"));
        assert_eq!(of("Battery", "Health"), Some("holds 76% of what it did when new"));
        assert_eq!(of("Battery", "Cycles"), Some("88 charge cycle(s)"));
        let disks: Vec<(&str, Option<u8>)> = facts
            .iter()
            .filter(|fact| fact.part == "Disks")
            .map(|fact| (fact.name.as_str(), fact.percent))
            .collect();
        assert_eq!(disks, [("/", Some(80)), ("/Volumes/My Drive", Some(10))]);
        assert_eq!(mac_facts(&Mac::default(), None), []);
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
