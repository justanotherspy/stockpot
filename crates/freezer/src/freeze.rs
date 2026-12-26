//! `stockpot freeze`: choose, encrypt, read back.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use color_eyre::eyre::{Result, bail};

use crate::{
    Freeze, ask,
    groups::{self, GROUPS, PACKAGES},
    home::{Home, on_path, pattern_file, private_dir, say, size, within, write_private},
    record::{Choices, Record, now},
    restic::{self, Restic, repo_in},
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

    stockpot thaw --from THIS_FOLDER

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

pub(crate) fn run(args: &Freeze, home: &Home) -> Result<()> {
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
    let asking = !args.yes && !args.plan;
    if asking && !ask::someone() {
        bail!("no terminal to ask in (use --yes, with --groups and --to the first time)");
    }

    let known = !args.groups.is_empty();
    let mut chosen = chosen(if known { Some(&args.groups) } else { choices.groups.as_ref() })?;
    say("Looking at what there is...");
    // Only someone who is about to choose needs the size of everything.
    let only = (known || args.yes).then_some(chosen.as_slice());
    let found = survey(&home.dir, only, &choices.include, Some(&to));
    if asking && !known {
        chosen = pick(&found, &chosen)?;
    }
    let load = found.load(&home.dir, &chosen);
    describe(&found, &load, &chosen, &choices.include);
    if args.plan {
        if !known {
            say("\nThe groups, x for the ones a backup would take:");
            for (row, on) in rows(&found, &chosen) {
                say(format_args!("  [{}] {row}", if on { 'x' } else { ' ' }));
            }
        }
        say(format_args!("\nIt would go to {}. Nothing was changed.", home.show(&to)));
        return Ok(());
    }
    if chosen.is_empty() && choices.include.is_empty() {
        bail!("nothing was chosen");
    }

    let to = if asking && args.to.is_none() { ask_folder(home, &to)? } else { to };
    // The folder may be another one now, and may lie inside what goes in.
    let load =
        survey(&home.dir, Some(&chosen), &choices.include, Some(&to)).load(&home.dir, &chosen);
    if load.targets.is_empty() && !chosen.contains(&"packages") {
        bail!("there is nothing of that to back up");
    }
    let new = check_folder(home, &to)?;
    if asking
        && let Some(free) = restic::free(&existing(&to))
        && free < load.total.bytes
    {
        say(restic::tight(load.total.bytes, free));
        if !ask::yes("Go on anyway?", false)? {
            bail!("nothing was changed");
        }
    }

    let program = restic::find(home, args.yes)?;
    let restic = open(program, &to, new, args.passphrase_stdin)?;
    if new {
        private_dir(&to)?;
        restic.init()?;
    } else {
        restic.unlock()?;
    }
    // Also when an earlier run was cut off before this.
    fs::write(to.join("HOW-TO-RESTORE.txt"), HOW_TO)?;
    choices.to = Some(to.clone());
    choices.groups = Some(chosen.iter().map(ToString::to_string).collect());
    choices.save(home)?;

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
    let made = restic.backup(&home.dir, &chosen, &full(&targets), excludes.path())?;
    say(format_args!(
        "{} file(s), {}. This run added {} to the folder.",
        made.files,
        size(made.bytes),
        size(made.added)
    ));
    say("Reading all of it back to check it...");
    restic.check()?;

    Record {
        at: now(),
        to: to.clone(),
        snapshot: made.snapshot,
        groups: chosen.iter().map(ToString::to_string).collect(),
        unreadable: made.unreadable.len(),
    }
    .save(home)?;
    say(format_args!("\nThe backup in {} is complete and checked.", home.show(&to)));
    if !made.unreadable.is_empty() {
        say(format_args!("{} could not be read, so they are NOT in it:", made.unreadable.len()));
        some(&made.unreadable, "  ");
    }
    say("Copy the whole folder somewhere that is not this laptop: a private Google Drive");
    say("folder, another disk. Until then it is lost together with the laptop.");
    Ok(())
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

/// One line for every group there is something of, and whether it is chosen.
fn rows(found: &Survey, chosen: &[&str]) -> Vec<(String, bool)> {
    let row = |group: &groups::Group| {
        let size = match found.sizes.get(group.name) {
            _ if group.name == "packages" => "small".into(),
            Some(tally) => size(tally.bytes),
            None => "empty".into(),
        };
        (format!("{:<10} {size:>9}  {}", group.name, group.about), chosen.contains(&group.name))
    };
    found.present().into_iter().map(row).collect()
}

fn pick(found: &Survey, chosen: &[&'static str]) -> Result<Vec<&'static str>> {
    say("\nWhat should go in?");
    let (rows, mut on): (Vec<String>, Vec<bool>) = rows(found, chosen).into_iter().unzip();
    ask::pick(&rows, &mut on)?;
    Ok(found.present().iter().zip(on).filter(|(_, on)| *on).map(|(g, _)| g.name).collect())
}

/// What goes in, what is skipped and what nobody asked about.
fn describe(found: &Survey, load: &Load, chosen: &[&str], include: &[PathBuf]) {
    let mut names: Vec<String> = chosen.iter().map(ToString::to_string).collect();
    names.extend(include.iter().map(|rel| format!("~/{}", rel.display())));
    say(format_args!(
        "\nGoing in: {}. {} file(s), {}.",
        names.join(", "),
        load.total.files,
        size(load.total.bytes)
    ));
    let mut reasons: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for skip in &load.skips {
        reasons.entry(skip.why).or_default().push(format!("~/{}", skip.rel.display()));
    }
    for (why, paths) in reasons {
        say(format_args!("Skipped, {why}: {} folder(s)", paths.len()));
        some(&paths, "  ");
    }
    if !found.unclaimed.is_empty() {
        say("In no group, so NOT going in (--include PATH adds one):");
        some(&found.unclaimed, "  ~/");
    }
    if !found.links.is_empty() {
        say("Links out of the home directory, saved without what they lead to:");
        let links: Vec<String> = found.links.iter().map(|rel| rel.display().to_string()).collect();
        some(&links, "  ~/");
    }
}

/// The first of a list that may be very long.
fn some(items: &[String], indent: &str) {
    const SHOWN: usize = 15;
    for item in items.iter().take(SHOWN) {
        say(format_args!("{indent}{item}"));
    }
    if items.len() > SHOWN {
        say(format_args!("  and {} more", items.len() - SHOWN));
    }
}

fn ask_folder(home: &Home, usual: &Path) -> Result<PathBuf> {
    let answer = ask::line(&format!("\nBackup folder [{}]:", home.show(usual)))?;
    if answer.is_empty() { Ok(usual.to_path_buf()) } else { home.typed(Path::new(&answer)) }
}

/// Whether the folder is still to be made. Fails when it holds something else.
fn check_folder(home: &Home, to: &Path) -> Result<bool> {
    if home.dir.starts_with(to) {
        bail!("the backup needs a folder of its own, not {}", to.display());
    }
    if repo_in(to).is_some_and(|repo| repo == to.join("repo")) {
        return Ok(false);
    }
    match fs::read_dir(to) {
        Ok(mut entries) => match entries.next() {
            Some(_) => bail!("{} has other files in it: name a new or empty folder", to.display()),
            None => Ok(true),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => bail!("{} cannot be used: {e}", to.display()),
    }
}

/// The closest folder above `path` that is there.
fn existing(path: &Path) -> PathBuf {
    path.ancestors().find(|p| p.is_dir()).unwrap_or(Path::new("/")).to_path_buf()
}

/// Asks for the passphrase, twice for a new backup, until it is right.
fn open(program: PathBuf, to: &Path, new: bool, from_stdin: bool) -> Result<Restic> {
    let repo = to.join("repo");
    if new {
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
                return Ok(Restic::new(program, repo, passphrase));
            };
            if from_stdin {
                bail!("{problem}");
            }
            say(problem);
        }
    }
    unlock(program, repo, from_stdin)
}

/// Opens a backup that exists.
pub(crate) fn unlock(program: PathBuf, repo: PathBuf, from_stdin: bool) -> Result<Restic> {
    for _ in 0..3 {
        let passphrase = ask::passphrase(from_stdin, "Passphrase of this backup")?;
        let restic = Restic::new(program.clone(), repo.clone(), passphrase);
        if restic.opens()? {
            return Ok(restic);
        }
        if from_stdin {
            break;
        }
        say("That is not it.");
    }
    bail!("the passphrase does not open {}", repo.display());
}

/// Writes one list for each package manager that is here.
fn list_packages(home: &Path) -> Result<()> {
    const LISTS: &[&[&str]] = &[
        &["apt-mark", "showmanual"],
        &["flatpak", "list", "--app", "--columns=application,origin"],
        &["snap", "list"],
        &["brew", "leaves"],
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
        let out = Command::new(program).args(args).current_dir(home).stdin(Stdio::null()).output();
        match out {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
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
