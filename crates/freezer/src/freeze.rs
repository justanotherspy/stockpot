//! `stockpot freeze`: the plan of a backup, and with `--apply` the backup
//! itself: choose, encrypt, read back.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use color_eyre::eyre::{Result, bail};
use serde::Serialize;

use crate::{
    Freeze, ask,
    groups::{self, GROUPS, PACKAGES},
    home::{
        Home, Said, answer, capital, note, on_path, pattern_file, private_dir, quoted, say, size,
        within, write_private,
    },
    keyring::{self, Keyring},
    place::{self, Mounts, Place},
    record::{Choices, Failure, Record, now},
    restic::{self, Made, Restic},
    survey::{Load, Survey, survey},
};

/// The shortest passphrase a new backup takes. The folder is meant to be
/// kept online, where anyone who gets it can guess for as long as they like.
const SHORTEST: usize = 12;

/// Left beside the encrypted files, for someone who has nothing else.
const HOW_TO: &str = "\
This folder is an encrypted backup made with restic (https://restic.net).
Without its passphrase nobody can read it, and nobody can recover it.

With stockpot:

    stockpot thaw --from THIS_FOLDER            shows what would come back
    stockpot thaw --from THIS_FOLDER --apply    brings it back

Without stockpot, on any computer: download this whole folder, install restic
0.17 or newer (https://github.com/restic/restic/releases), then

    restic -r THIS_FOLDER/repo snapshots
    restic -r THIS_FOLDER/repo restore latest --target restored

\"latest\" goes by the date: if one is in the future, name the ID of another.
restic asks for the passphrase. The files end up in the folder \"restored\",
under the path they had. To restore only a part, add for example
--include .ssh

Keep every file in repo/ as it is: do not rename, sort or delete any.
";

/// One group in the plan of a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupPlan {
    /// What `--groups` calls it.
    pub name: String,
    /// What is in it.
    pub about: String,
    /// Whether this backup takes it.
    pub chosen: bool,
    /// How many files it has.
    pub files: u64,
    /// How many bytes those are.
    pub bytes: u64,
    /// The size in words: "1.2 GB", "small", "empty".
    pub size: String,
    /// What it takes beside the files counted here, because it is only made
    /// when the backup starts: the lists of installed packages.
    pub also: Option<String>,
}

/// What is left out of the chosen groups, for one reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    /// The reason, such as "a cache".
    pub why: String,
    /// The folders, the way a person writes them.
    pub paths: Vec<String>,
}

/// How the passphrase of the next backup would be had.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Passphrase {
    /// The keyring of this system, when there is one.
    pub keyring: Option<String>,
    /// Whether the person asked for the passphrase to be kept there.
    pub kept: bool,
    /// The same in a few words.
    pub words: String,
}

/// What a backup would take and where it would go. Making one only reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BackupPlan {
    /// Every group there is something of, chosen or not.
    pub groups: Vec<GroupPlan>,
    /// Extra paths that always go in, the way a person writes them.
    pub include: Vec<String>,
    /// How many files would go in.
    pub files: u64,
    /// How many bytes those are, before encryption.
    pub bytes: u64,
    /// The backup folder, the way a person writes it.
    pub to: String,
    /// How that folder stands.
    pub place: Place,
    /// Bytes free on its disk, when that can be told and it is there.
    pub free: Option<u64>,
    /// How the passphrase would be had.
    pub passphrase: Passphrase,
    /// Whether restic is here. When it is not, `--apply` fetches it.
    pub restic: bool,
    /// What is left out of the chosen groups.
    pub skipped: Vec<Skipped>,
    /// Things in the home directory that no group covers.
    pub unclaimed: Vec<String>,
    /// Links out of the home directory, saved without what they lead to.
    pub links: Vec<String>,
    /// Things to know that stop nothing.
    pub notes: Vec<String>,
    /// Why `--apply` would stop now. Empty when it would run.
    pub blocked: Vec<String>,
    /// The command that makes this backup.
    pub command: String,
}

/// A plan with what `--apply` needs to carry it out.
struct Looked {
    choices: Choices,
    chosen: Vec<&'static str>,
    to: PathBuf,
    load: Load,
    plan: BackupPlan,
}

pub(crate) fn run(args: &Freeze, home: &Home) -> Result<()> {
    if args.forget_passphrase {
        return forget(args, home);
    }
    if !args.json {
        say("Looking at what there is...");
    }
    // Only a plan shows the size of what was not chosen.
    let looked = look(args, home, !args.apply)?;
    if args.json {
        say(serde_json::to_string_pretty(&looked.plan)?);
        return Ok(());
    }
    show(&looked.plan, args.apply);
    if args.apply {
        return apply(args, home, looked);
    }
    match looked.plan.blocked.first() {
        Some(why) => say(format_args!("\nNothing was changed, and --apply would stop: {why}.")),
        None => {
            say(format_args!("\nNothing was changed. {} makes this backup.", looked.plan.command));
        }
    }
    Ok(())
}

/// The plan of a backup, for a page. Only reads.
pub(crate) fn plan(args: &Freeze, home: &Home) -> Result<BackupPlan> {
    Ok(look(args, home, true)?.plan)
}

/// Looks at what there is and where it would go. Changes nothing. `all`
/// measures every group, not only the chosen ones.
fn look(args: &Freeze, home: &Home, all: bool) -> Result<Looked> {
    let mut choices = Choices::load(home)?;
    for path in &args.include {
        let path = home.typed(path)?;
        if path.symlink_metadata().is_err() {
            bail!("{} does not exist", path.display());
        }
        let rel = within(home, &path)?;
        if !choices.include.contains(&rel) {
            choices.include.push(rel);
        }
    }
    let to = match args.to.as_ref().or(choices.to.as_ref()) {
        Some(to) => home.typed(to)?,
        None => home.dir.join("stockpot-backup"),
    };
    let known = !args.groups.is_empty();
    let chosen = chosen(if known { Some(&args.groups) } else { choices.groups.as_ref() })?;
    let only = (!all).then_some(chosen.as_slice());
    let found = survey(&home.dir, only, &choices.include, Some(&to));
    let load = found.load(&home.dir, &chosen);

    // A folder remembered from last time is expected to hold a backup.
    let remembered = args.to.is_none() && choices.to.is_some();
    let place = place::look(&home.dir, &to, remembered, &Mounts::read());
    // With its drive out, the disk found there is another one.
    let free = if place.usable() { restic::free(&existing(&to)) } else { None };
    let shown = home.show(&to);
    let mut blocked = Vec::new();
    if load.targets.is_empty() && !chosen.contains(&"packages") {
        blocked.push("there is nothing of that to back up".to_owned());
    }
    match &place {
        Place::Away(why) => {
            let again =
                if place.starts_anew() { " (the same one starts a new backup there)" } else { "" };
            blocked.push(format!(
                "the backup folder {shown} is away: {why}. Plug its drive in, or name a folder \
                 with --to DIR{again}{}",
                drives_here()
            ));
        }
        Place::Refused(why) => blocked.push(why.clone()),
        Place::Ready | Place::New => {}
    }
    let mut notes = Vec::new();
    if let Some(free) = free.filter(|free| *free < load.total.bytes) {
        notes.push(restic::tight(load.total.bytes, free));
    }
    if devup::mac() {
        notes.push(FULL_DISK.into());
    }
    let include = choices.include.iter().map(|rel| format!("~/{}", rel.display())).collect();
    let plan = BackupPlan {
        groups: rows(&found, &chosen),
        include,
        files: load.total.files,
        bytes: load.total.bytes,
        to: shown,
        passphrase: passphrase(args, &choices, &place, keyring::system().as_deref()),
        place,
        free,
        restic: restic::locate(home).is_some(),
        skipped: skipped(&load),
        unclaimed: found.unclaimed.iter().map(|name| format!("~/{name}")).collect(),
        links: found.links.iter().map(|rel| format!("~/{}", rel.display())).collect(),
        notes,
        blocked,
        command: command(args),
    };
    Ok(Looked { choices, chosen, to, load, plan })
}

/// macOS keeps some folders from a terminal, whoever runs it.
const FULL_DISK: &str = "macOS asks before a terminal may read some folders, and refuses others. \
     What could not be read is listed after the backup. To let all of it in, turn your terminal on \
     in System Settings, Privacy & Security, Full Disk Access.";

/// In WSL, the drives of Windows that a folder can be on.
fn drives_here() -> String {
    let drives = devup::windows_drives();
    if drives.is_empty() {
        return String::new();
    }
    let drives: Vec<String> = drives.iter().map(|at| at.display().to_string()).collect();
    format!(". The Windows drives here now: {}", drives.join(", "))
}

/// The groups named, or the usual ones.
fn chosen(names: Option<&Vec<String>>) -> Result<Vec<&'static str>> {
    let Some(names) = names else {
        return Ok(GROUPS.iter().filter(|g| g.usual).map(|g| g.name).collect());
    };
    for name in names {
        if groups::named(name).is_none() {
            let all: Vec<&str> = GROUPS.iter().map(|g| g.name).collect();
            bail!("there is no group '{name}' (there is {})", all.join(", "));
        }
    }
    Ok(GROUPS.iter().map(|g| g.name).filter(|n| names.iter().any(|name| name == n)).collect())
}

/// One row for every group there is something of.
fn rows(found: &Survey, chosen: &[&str]) -> Vec<GroupPlan> {
    let row = |group: &groups::Group| {
        let tally = found.sizes.get(group.name).copied().unwrap_or_default();
        let size = match found.sizes.get(group.name) {
            _ if group.name == "packages" => "small".into(),
            Some(tally) => size(tally.bytes),
            None => "empty".into(),
        };
        GroupPlan {
            name: group.name.to_owned(),
            about: group.about.to_owned(),
            chosen: chosen.contains(&group.name),
            files: tally.files,
            bytes: tally.bytes,
            size,
            also: (group.name == "packages")
                .then(|| "the lists of installed packages, written when the backup starts".into()),
        }
    };
    found.present().into_iter().map(row).collect()
}

/// What is left out of what was chosen, by reason.
fn skipped(load: &Load) -> Vec<Skipped> {
    let mut reasons: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for skip in &load.skips {
        reasons.entry(skip.why).or_default().push(format!("~/{}", skip.rel.display()));
    }
    reasons.into_iter().map(|(why, paths)| Skipped { why: why.to_owned(), paths }).collect()
}

/// How the passphrase would be had. The keyring itself is not asked: a
/// locked one would put a question on the screen for a plan.
fn passphrase(
    args: &Freeze,
    choices: &Choices,
    place: &Place,
    keyring: Option<&dyn Keyring>,
) -> Passphrase {
    let name = keyring.map(|keyring| keyring.name().to_owned());
    let kept = name.is_some() && choices.keyring == Some(true) && *place == Place::Ready;
    let words = if args.passphrase_stdin {
        "read from stdin".into()
    } else if kept {
        format!("kept in {}, so nothing is asked", name.as_deref().unwrap_or_default())
    } else if *place == Place::New {
        "you choose one when the backup starts, and type it twice".into()
    } else if name.is_some() && choices.keyring.is_none() {
        "asked for when the backup starts, and can then be kept in the system keyring".into()
    } else {
        "asked for when the backup starts".into()
    };
    Passphrase { keyring: name, kept, words }
}

/// The command that carries the plan out: what was typed, with `--apply`.
fn command(args: &Freeze) -> String {
    let mut words = vec!["stockpot freeze --apply".to_owned()];
    if !args.groups.is_empty() {
        words.push(format!("--groups {}", quoted(&args.groups.join(","))));
    }
    for path in &args.include {
        words.push(format!("--include {}", quoted(&path.display().to_string())));
    }
    if let Some(to) = &args.to {
        words.push(format!("--to {}", quoted(&to.display().to_string())));
    }
    let flags = [
        (args.passphrase_stdin, "--passphrase-stdin"),
        (args.keep_passphrase, "--keep-passphrase"),
        (args.when_there, "--when-there"),
    ];
    words.extend(flags.iter().filter(|(on, _)| *on).map(|(_, flag)| (*flag).to_owned()));
    words.join(" ")
}

/// Prints the plan. Before the backup itself, only what goes in and where.
fn show(plan: &BackupPlan, applying: bool) {
    if !applying {
        say("\nThe groups, x for the ones this backup takes (--groups NAMES chooses):");
        for group in &plan.groups {
            let mark = if group.chosen { 'x' } else { ' ' };
            say(format_args!("  [{mark}] {:<10} {:>9}  {}", group.name, group.size, group.about));
        }
    }
    let chosen = plan.groups.iter().filter(|group| group.chosen).map(|group| group.name.clone());
    let names: Vec<String> = chosen.chain(plan.include.iter().cloned()).collect();
    let also = plan.groups.iter().filter(|group| group.chosen).filter_map(|g| g.also.as_deref());
    let also = also.fold(String::new(), |mut all, also| {
        let _ = write!(all, ", and {also}");
        all
    });
    say(format_args!(
        "\nGoing in: {}. {} file(s), {}{also}.",
        names.join(", "),
        plan.files,
        size(plan.bytes)
    ));
    for skip in &plan.skipped {
        say(format_args!("Skipped, {}: {} folder(s)", skip.why, skip.paths.len()));
        some(&skip.paths);
    }
    if !plan.unclaimed.is_empty() {
        say("In no group, so NOT going in (--include PATH adds one):");
        some(&plan.unclaimed);
    }
    if !plan.links.is_empty() {
        say("Links out of the home directory, saved without what they lead to:");
        some(&plan.links);
    }
    say(format_args!("\nWhere        {} ({})", plan.to, plan.place.words()));
    if let Some(free) = plan.free {
        say(format_args!("Free there   {}", size(free)));
    }
    // Drives of Windows, and disks attached to WSL, are under /mnt.
    if devup::wsl() && !plan.to.starts_with("/mnt/") {
        say("             This is inside Linux's own disk, a file on the Windows drive: lose");
        let other = devup::windows_drives().into_iter().find(|at| !devup::on_windows_disk(at));
        match other {
            Some(at) => say(format_args!(
                "             one and both are gone. --to {}/backup is on another.",
                at.display()
            )),
            None => say("             one and both are gone. Copy the folder somewhere else too."),
        }
    }
    say(format_args!("Passphrase   {}", plan.passphrase.words));
    if !plan.restic {
        say(format_args!("restic       {}", restic::FETCHED));
    }
    say("Afterwards   all of it is read back and checked");
    for note in &plan.notes {
        say(note);
    }
}

/// The first of a list that may be very long.
fn some(items: &[String]) {
    const SHOWN: usize = 15;
    for item in items.iter().take(SHOWN) {
        say(format_args!("  {item}"));
    }
    if items.len() > SHOWN {
        say(format_args!("  and {} more", items.len().saturating_sub(SHOWN)));
    }
}

/// The closest folder above `path` that is there.
fn existing(path: &Path) -> PathBuf {
    path.ancestors().find(|p| p.is_dir()).unwrap_or_else(|| Path::new("/")).to_path_buf()
}

/// Makes the backup the plan showed.
fn apply(args: &Freeze, home: &Home, looked: Looked) -> Result<()> {
    let Looked { mut choices, chosen, to, load, plan } = looked;
    if let (Place::Away(why), true) = (&plan.place, args.when_there) {
        say(format_args!(
            "\nThe backup folder {} is away ({why}), so no backup was made this time.",
            plan.to
        ));
        return Ok(());
    }
    if let Some(why) = plan.blocked.first() {
        bail!("{why}. Nothing was changed");
    }
    let new = plan.place == Place::New;
    let program = restic::find(home)?;
    let keyring = keyring::system();
    let (restic, typed) = open(program, &to, new, args, &choices, keyring.as_deref())?;

    let noted = |e: &color_eyre::Report| Failure::note(home, &to, &format!("{e:#}"));
    choices.to = Some(to.clone());
    choices.groups = Some(chosen.iter().map(ToString::to_string).collect());
    prepare(home, &restic, &to, new, &choices).inspect_err(noted)?;
    // Asked now, and not an hour from now when the backup is done.
    keep(args, home, &mut choices, keyring.as_deref(), &to, &restic, typed)?;
    let made = fill(home, &restic, &chosen, &load).inspect_err(noted)?;

    Record {
        at: now(),
        to: to.clone(),
        snapshot: made.snapshot,
        groups: chosen.iter().map(ToString::to_string).collect(),
        unreadable: made.unreadable.len(),
        files: made.files,
        bytes: made.bytes,
        added: made.added,
    }
    .save(home)?;
    say(format_args!("\nThe backup in {} is complete and checked.", home.show(&to)));
    if !made.unreadable.is_empty() {
        say(format_args!("{} could not be read, so they are NOT in it:", made.unreadable.len()));
        some(&made.unreadable);
    }
    say("Copy the whole folder somewhere that is not this laptop: a private Google Drive");
    say("folder, another disk. Until then it is lost together with the laptop.");
    Ok(())
}

/// Makes the folder ready and remembers the choices.
fn prepare(home: &Home, restic: &Restic, to: &Path, new: bool, choices: &Choices) -> Result<()> {
    if new {
        private_dir(to)?;
        restic.init()?;
    } else {
        restic.unlock()?;
    }
    // Also when an earlier run was cut off before this. Written beside it and
    // moved into place, so that a link left under that name is replaced and
    // never written through.
    write_private(&to.join("HOW-TO-RESTORE.txt"), HOW_TO)?;
    choices.save(home)
}

/// Encrypts what was chosen and reads all of it back.
fn fill(home: &Home, restic: &Restic, chosen: &[&'static str], load: &Load) -> Result<Made> {
    let mut targets = load.targets.clone();
    if chosen.contains(&"packages") {
        list_packages(&home.dir)?;
        // It may not have existed when the home directory was walked.
        let rel = PathBuf::from(PACKAGES);
        if !targets.contains(&rel) {
            targets.push(rel);
        }
    }
    let full = |list: &[PathBuf]| list.iter().map(|rel| home.dir.join(rel)).collect::<Vec<_>>();
    let excludes = pattern_file(&full(&load.excludes))?;
    say("Encrypting...");
    let made = restic.backup(&home.dir, chosen, &full(&targets), excludes.path())?;
    say(format_args!(
        "{} file(s), {}. This run added {} to the folder.",
        made.files,
        size(made.bytes),
        size(made.added)
    ));
    say("Reading all of it back to check it...");
    restic.check()?;
    Ok(made)
}

/// Opens the backup, or makes the way into a new one. Says whether the
/// passphrase was typed just now.
fn open(
    program: PathBuf,
    to: &Path,
    new: bool,
    args: &Freeze,
    choices: &Choices,
    keyring: Option<&dyn Keyring>,
) -> Result<(Restic, bool)> {
    let repo = to.join("repo");
    let from_stdin = args.passphrase_stdin;
    if !new {
        let kept = if choices.keyring == Some(true) { keyring } else { None };
        return unlock(&program, &repo, to, from_stdin, kept);
    }
    say("\nChoose a passphrase. It is the only way into this backup: lose it, and the backup");
    say("is lost too. Nobody can reset it. Keep it somewhere other than this laptop, such as");
    say("a password manager you can open from your phone, or on paper.");
    loop {
        let passphrase = ask::passphrase(from_stdin, "New passphrase")?;
        let problem = if passphrase.chars().count() < SHORTEST {
            format!("Use at least {SHORTEST} characters: a few random words do well.")
        } else if !from_stdin && ask::passphrase(false, "The same again")? != passphrase {
            "Those two were not the same.".into()
        } else {
            return Ok((Restic::new(program, repo, passphrase), !from_stdin));
        };
        if from_stdin {
            bail!("{problem}");
        }
        say(problem);
    }
}

/// Opens a backup that exists: with the passphrase from stdin, from the
/// keyring `kept` when the person had it kept, or typed. Says whether it was
/// typed. What it has to say on the way goes to stderr, because the answer
/// that follows may be JSON.
pub(crate) fn unlock(
    program: &Path,
    repo: &Path,
    folder: &Path,
    from_stdin: bool,
    kept: Option<&dyn Keyring>,
) -> Result<(Restic, bool)> {
    if let (Some(keyring), false) = (kept, from_stdin) {
        match keyring.get(folder) {
            Ok(Some(passphrase)) => {
                let restic = Restic::new(program.to_path_buf(), repo.to_path_buf(), passphrase);
                if restic.opens()? {
                    return Ok((restic, false));
                }
                note(format_args!(
                    "The passphrase in {} does not open this backup.",
                    keyring.name()
                ));
            }
            Ok(None) => note(format_args!("{} has no passphrase for it.", capital(keyring.name()))),
            Err(e) => note(format_args!("{e:#}.")),
        }
    }
    for _ in 0..3 {
        let passphrase = ask::passphrase(from_stdin, "Passphrase of this backup")?;
        let restic = Restic::new(program.to_path_buf(), repo.to_path_buf(), passphrase);
        if restic.opens()? {
            return Ok((restic, !from_stdin));
        }
        if from_stdin {
            break;
        }
        note("That is not it.");
    }
    bail!("the passphrase does not open {}", repo.display());
}

/// Keeps the passphrase in the keyring when the person wants that: asked
/// once, at the first backup, and remembered either way.
fn keep(
    args: &Freeze,
    home: &Home,
    choices: &mut Choices,
    keyring: Option<&dyn Keyring>,
    to: &Path,
    restic: &Restic,
    typed: bool,
) -> Result<()> {
    let before = choices.keyring;
    let Some(keyring) = keyring else {
        if args.keep_passphrase {
            say("There is no system keyring here, so the passphrase is not kept.");
        }
        return Ok(());
    };
    // One that came out of the keyring is in it already.
    let fresh = typed || args.passphrase_stdin;
    let wanted = match before {
        _ if args.keep_passphrase => true,
        Some(wanted) => wanted && fresh,
        None if typed && ask::someone() => {
            say(format_args!(
                "\n{} can keep this passphrase, so that the next backup asks nothing.",
                capital(keyring.name())
            ));
            say("It is no copy for you: the keyring is lost together with the laptop.");
            let wanted = ask::yes("Keep the passphrase there?", false)?;
            choices.keyring = Some(wanted);
            wanted
        }
        None => false,
    };
    if wanted && (fresh || before != Some(true)) {
        match keyring.put(to, restic.passphrase()) {
            Ok(()) => {
                choices.keyring = Some(true);
                say(format_args!(
                    "The passphrase is kept in {}. stockpot freeze --forget-passphrase --apply \
                     forgets it.",
                    keyring.name()
                ));
            }
            Err(e) => {
                say(format_args!("{e:#}. The passphrase is not kept."));
                choices.keyring = before.or(Some(false));
            }
        }
    }
    if choices.keyring == before { Ok(()) } else { choices.save(home) }
}

/// `--forget-passphrase`: the plan, and with `--apply` the forgetting.
fn forget(args: &Freeze, home: &Home) -> Result<()> {
    let mut choices = Choices::load(home)?;
    let Some(to) = args.to.as_ref().or(choices.to.as_ref()) else {
        bail!("there is no backup folder yet to forget a passphrase for (--to DIR names one)");
    };
    let to = home.typed(to)?;
    let shown = home.show(&to);
    let command = "stockpot freeze --forget-passphrase --apply";
    let keyring = keyring::system();
    if args.json {
        let plan = serde_json::json!({
            "forget": shown,
            "keyring": keyring.as_ref().map(|keyring| keyring.name()),
            "kept": choices.keyring == Some(true),
            "command": command,
        });
        say(serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    let Some(keyring) = keyring else {
        say("There is no system keyring here, so no passphrase is kept. Nothing was changed.");
        return Ok(());
    };
    if !args.apply {
        say(format_args!("This would take the passphrase for {shown} out of {}.", keyring.name()));
        say("The backup itself is not touched, and the next one asks for the passphrase again.");
        say(format_args!("\nNothing was changed. {command} forgets it."));
        return Ok(());
    }
    keyring.forget(&to)?;
    choices.keyring = Some(false);
    choices.save(home)?;
    say(format_args!(
        "{} no longer has the passphrase for {shown}. The next backup asks for it.",
        capital(keyring.name())
    ));
    Ok(())
}

/// How long a package manager may take to say what it installed.
const LIST_LIMIT: Duration = Duration::from_secs(60);

/// Writes one list for each package manager that is here.
fn list_packages(home: &Path) -> Result<()> {
    const LISTS: &[&[&str]] = &[
        &["apt-mark", "showmanual"],
        &["flatpak", "list", "--app", "--columns=application,origin"],
        &["snap", "list"],
        &["brew", "bundle", "dump", "--file=-"],
        &["cargo", "install", "--list"],
        &["npm", "ls", "--global", "--depth=0"],
        &["uv", "tool", "list"],
        &["gh", "extension", "list"],
        &["code", "--list-extensions"],
    ];
    let dir = home.join(PACKAGES);
    private_dir(&dir)?;
    for list in LISTS {
        let Some((tool, args)) = list.split_first() else { continue };
        let Some(program) = on_path(tool) else { continue };
        // Not in the current directory: a checkout can name the cargo to run.
        let mut command = Command::new(program);
        match answer(command.args(args).current_dir(home), Some(LIST_LIMIT)) {
            Ok(Some(Said { code: Some(0), out: text, .. })) => {
                write_private(
                    &dir.join(format!("{tool}.txt")),
                    &format!("# {}\n{text}", list.join(" ")),
                )?;
            }
            _ => say(format_args!("{} did not work, so its list is left out.", list.join(" "))),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn the_command_of_a_plan_repeats_what_was_typed() {
        assert_eq!(command(&Freeze::default()), "stockpot freeze --apply");
        let args = Freeze {
            groups: vec!["keys".into(), "config".into()],
            include: vec!["My Notes".into()],
            to: Some("/media/cook/Back up".into()),
            when_there: true,
            ..Freeze::default()
        };
        assert_eq!(
            command(&args),
            "stockpot freeze --apply --groups keys,config --include 'My Notes' --to \
             '/media/cook/Back up' --when-there"
        );
    }

    #[test]
    fn a_plan_says_where_the_passphrase_comes_from() {
        struct Fake;
        // A plan that touches the keyring at all fails the test where it does.
        #[allow(clippy::panic_in_result_fn)]
        impl Keyring for Fake {
            fn name(&self) -> &'static str {
                "the test keyring"
            }
            fn get(&self, _: &Path) -> Result<Option<String>> {
                panic!("a plan never asks the keyring")
            }
            fn put(&self, _: &Path, _: &str) -> Result<()> {
                panic!("a plan never writes to the keyring")
            }
            fn forget(&self, _: &Path) -> Result<()> {
                panic!("a plan never writes to the keyring")
            }
        }
        let with = |keyring: Option<bool>| Choices { keyring, ..Choices::default() };
        let says = |args: &Freeze, kept, place: &Place, keyring: Option<&dyn Keyring>| {
            passphrase(args, &with(kept), place, keyring)
        };
        let none = Freeze::default();
        let kept = says(&none, Some(true), &Place::Ready, Some(&Fake));
        assert!(kept.kept && kept.words.contains("kept in the test keyring"), "{kept:?}");
        // A new backup has a new passphrase, whatever the keyring holds.
        let new = says(&none, Some(true), &Place::New, Some(&Fake));
        assert!(!new.kept && new.words.contains("type it twice"), "{new:?}");
        let ask = says(&none, None, &Place::Ready, Some(&Fake));
        assert!(ask.words.contains("can then be kept"), "{ask:?}");
        let no = says(&none, Some(false), &Place::Ready, Some(&Fake));
        assert_eq!(no.words, "asked for when the backup starts");
        // No keyring: it keeps asking, whatever was remembered.
        let bare = says(&none, Some(true), &Place::Ready, None);
        assert_eq!((bare.kept, bare.keyring.as_deref()), (false, None));
        assert_eq!(bare.words, "asked for when the backup starts");
        let piped = Freeze { passphrase_stdin: true, ..Freeze::default() };
        assert_eq!(says(&piped, Some(true), &Place::Ready, Some(&Fake)).words, "read from stdin");
    }

    #[test]
    fn a_plan_of_an_empty_home_reads_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("Documents")).unwrap();
        fs::write(tmp.path().join("Documents/a"), "12345").unwrap();
        fs::write(tmp.path().join("loose"), "1").unwrap();
        let home = Home::at(tmp.path());
        let before: Vec<_> =
            fs::read_dir(tmp.path()).unwrap().flatten().map(|e| e.path()).collect();
        let plan = plan(&Freeze::default(), &home).unwrap();
        let after: Vec<_> = fs::read_dir(tmp.path()).unwrap().flatten().map(|e| e.path()).collect();
        assert_eq!(before, after, "a plan made something");
        assert_eq!(plan.to, "~/stockpot-backup");
        assert_eq!(plan.place, Place::New);
        assert_eq!((plan.files, plan.bytes), (1, 5));
        let documents = plan.groups.iter().find(|group| group.name == "documents").unwrap();
        assert!(documents.chosen && documents.size == "5 B", "{documents:?}");
        assert_eq!(plan.unclaimed, ["~/loose"]);
        assert!(plan.blocked.is_empty(), "{:?}", plan.blocked);
        assert_eq!(plan.command, "stockpot freeze --apply");

        // What cannot work is said in the plan, not found out halfway.
        let inside = Freeze { to: Some(tmp.path().into()), ..Freeze::default() };
        let refused = super::plan(&inside, &home).unwrap();
        assert!(refused.blocked[0].contains("a folder of its own"), "{:?}", refused.blocked);
        let media = Freeze { groups: vec!["media".into()], ..Freeze::default() };
        let empty = super::plan(&media, &home).unwrap();
        assert_eq!(empty.blocked, ["there is nothing of that to back up"]);
    }

    #[test]
    fn a_remembered_folder_that_is_gone_is_away() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("Documents")).unwrap();
        fs::write(tmp.path().join("Documents/a"), "12345").unwrap();
        let home = Home::at(tmp.path());
        let gone = tmp.path().join("drive/stockpot");
        Choices { to: Some(gone.clone()), ..Choices::default() }.save(&home).unwrap();
        let plan = super::plan(&Freeze::default(), &home).unwrap();
        assert!(matches!(plan.place, Place::Away(_)), "{:?}", plan.place);
        assert!(plan.blocked[0].contains("is away"), "{:?}", plan.blocked);
        assert!(plan.blocked[0].contains("--to DIR"), "{:?}", plan.blocked);
        // Naming it again is a clear wish to start there.
        let named = Freeze { to: Some(gone), ..Freeze::default() };
        assert_eq!(super::plan(&named, &home).unwrap().place, Place::New);
    }
}
