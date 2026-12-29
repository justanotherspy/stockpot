//! `stockpot thaw`: the plan of a restore, and with `--apply` the restore:
//! all of a backup, or a part of it.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Path, PathBuf},
};

use color_eyre::eyre::{Result, bail, eyre};
use serde::Serialize;

use crate::{
    Thaw,
    freeze::unlock,
    groups,
    home::{Home, capital, pattern_file, private_dir, quoted, say, size},
    keyring::{self, Keyring},
    place::{self, Mounts, Place},
    record::Choices,
    restic::{self, Node, Restic, Snapshot, repo_in},
    survey::Tally,
};

/// How many of the files that are in the way a plan names.
const NAMED: usize = 5;

/// One backup in a backup folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Kept {
    /// Its whole id.
    pub id: String,
    /// The short id people type.
    pub short: String,
    /// When it was made, to the minute.
    pub when: String,
    /// The groups in it.
    pub groups: Vec<String>,
    /// Whether its date is in the future: a clock was wrong then, or is now.
    pub ahead: bool,
}

/// One group inside a backup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Inside {
    /// The group.
    pub name: String,
    /// How many files of it are there.
    pub files: u64,
    /// How many bytes those are.
    pub bytes: u64,
}

/// What a restore would bring back and where. Making one writes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RestorePlan {
    /// The backup folder, the way a person writes it.
    pub from: String,
    /// The backup it would come from.
    pub backup: Kept,
    /// The groups or paths that were named. None means everything.
    pub items: Vec<String>,
    /// How many files would come back.
    pub files: u64,
    /// How many bytes those are.
    pub bytes: u64,
    /// Where they would go, the way a person writes it.
    pub to: String,
    /// How many of them are already there.
    pub taken: usize,
    /// The first few of those.
    pub taken_some: Vec<String>,
    /// Whether the ones that are there would be replaced.
    pub overwrite: bool,
    /// Why `--apply` would stop now. Empty when it would run.
    pub blocked: Vec<String>,
    /// The command that restores this.
    pub command: String,
}

/// `--list`, for `--json`.
#[derive(Serialize)]
struct Listing<'a> {
    backups: &'a [Kept],
    chosen: &'a str,
    inside: Vec<Inside>,
}

pub(crate) fn run(args: &Thaw, home: &Home) -> Result<()> {
    let choices = Choices::load(home)?;
    let from = folder(home, args.from.as_deref(), &choices)?;
    let repo = repo_of(home, &from, args.from.is_none())?;
    let program = if args.apply { restic::find(home)? } else { located(home)? };
    let keyring = kept(&choices);
    let (restic, _) = unlock(&program, &repo, &from, args.passphrase_stdin, keyring.as_deref())?;
    let vault = Vault { restic, home: home.clone(), from };

    let snapshots = vault.snapshots()?;
    let now = jiff::Timestamp::now();
    let (snapshot, ahead) = choose(&snapshots, args.snapshot.as_deref(), now)
        .ok_or_else(|| eyre!("there is no such backup in {}", vault.from.display()))?;
    if ahead > 0 && !args.json {
        say(format_args!(
            "{ahead} backup(s) have a date in the future, so a clock was wrong. This uses the \
             newest of the others. --list shows all, --snapshot ID takes one."
        ));
    }
    let contents = vault.read(snapshot, now)?;
    if args.list {
        let backups: Vec<Kept> = snapshots.iter().map(|s| describe(s, now)).collect();
        show(&backups, &contents, args.json)?;
        return Ok(());
    }

    let to = args.to.as_deref().map(|to| home.typed(to)).transpose()?;
    let made = contents.lay_out(&args.items, to.as_deref(), args.overwrite)?;
    let plan = RestorePlan { command: command(args), ..made.plan };
    if args.json {
        say(serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    tell(&plan);
    if !args.apply {
        match plan.blocked.first() {
            Some(why) => say(format_args!("\nNothing was changed, and --apply would stop: {why}.")),
            None => say(format_args!("\nNothing was changed. {} restores this.", plan.command)),
        }
        return Ok(());
    }
    if let Some(why) = plan.blocked.first() {
        bail!("{why}. Nothing was changed");
    }
    restore(&vault, &contents, &made.wanted, &made.to, &plan)
}

/// The backup folder: the one named, or the one the last backup went to.
fn folder(home: &Home, named: Option<&Path>, choices: &Choices) -> Result<PathBuf> {
    match (named, &choices.to) {
        (Some(from), _) => home.typed(from),
        (None, Some(to)) => Ok(to.clone()),
        (None, None) => bail!("where is the backup? Name its folder with --from"),
    }
}

/// The repository in a backup folder, or why there is none: a drive that is
/// not in reads differently from a folder that never was a backup.
fn repo_of(home: &Home, from: &Path, remembered: bool) -> Result<PathBuf> {
    if let Some(repo) = repo_in(from) {
        return Ok(repo);
    }
    match place::look(&home.dir, from, remembered, &Mounts::read()) {
        Place::Away(why) => bail!(
            "the backup folder {} is away: {why}. Plug its drive in, or name the folder with --from",
            home.show(from)
        ),
        _ => bail!("{} is not a backup folder (it should have repo/config in it)", from.display()),
    }
}

/// The restic that is here, for something that only reads.
fn located(home: &Home) -> Result<PathBuf> {
    restic::locate(home).ok_or_else(|| {
        eyre!(
            "restic reads the backup, and it is not here yet. stockpot thaw --apply fetches the \
             official release from GitHub and checks it"
        )
    })
}

/// The keyring, when the person had the passphrase kept there.
fn kept(choices: &Choices) -> Option<Box<dyn Keyring>> {
    if choices.keyring == Some(true) { keyring::system() } else { None }
}

/// The command that carries the plan out: what was typed, with `--apply`.
fn command(args: &Thaw) -> String {
    let mut words = vec!["stockpot thaw --apply".to_owned()];
    let path = |path: &PathBuf| quoted(&path.display().to_string());
    if let Some(from) = &args.from {
        words.push(format!("--from {}", path(from)));
    }
    if let Some(id) = &args.snapshot {
        words.push(format!("--snapshot {}", quoted(id)));
    }
    if let Some(to) = &args.to {
        words.push(format!("--to {}", path(to)));
    }
    let flags = [(args.overwrite, "--overwrite"), (args.passphrase_stdin, "--passphrase-stdin")];
    words.extend(flags.iter().filter(|(on, _)| *on).map(|(_, flag)| (*flag).to_owned()));
    // A path may begin with a dash, and must not be read as an option then:
    // a file called --overwrite would turn the plan into another one.
    if args.items.iter().any(|item| item.starts_with('-')) {
        words.push("--".to_owned());
    }
    words.extend(args.items.iter().map(|item| quoted(item)));
    words.join(" ")
}

fn describe(snapshot: &Snapshot, now: jiff::Timestamp) -> Kept {
    Kept {
        id: snapshot.id.clone(),
        short: snapshot.short_id.clone(),
        when: snapshot.when(),
        groups: snapshot.groups().into_iter().map(str::to_owned).collect(),
        ahead: snapshot.is_ahead(now),
    }
}

/// The backup with this id, or the newest. restic goes by the time, and one
/// from the future would stay the newest for good, so those are passed over
/// while there is another. Also says how many were.
fn choose<'a>(
    snapshots: &'a [Snapshot],
    id: Option<&str>,
    now: jiff::Timestamp,
) -> Option<(&'a Snapshot, usize)> {
    if let Some(id) = id {
        let found = snapshots.iter().find(|s| !id.is_empty() && s.id.starts_with(id))?;
        return Some((found, 0));
    }
    let ahead = snapshots.iter().rev().take_while(|s| s.is_ahead(now)).count();
    let past = snapshots.len().saturating_sub(ahead);
    let found = snapshots.iter().take(if past > 0 { past } else { ahead }).next_back()?;
    Some((found, if past > 0 { ahead } else { 0 }))
}

/// A backup folder that is open: its passphrase was right. It holds the
/// passphrase for as long as it lives, and shows it to nobody.
pub struct Vault {
    restic: Restic,
    home: Home,
    from: PathBuf,
}

impl fmt::Debug for Vault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Vault").field("from", &self.from).finish_non_exhaustive()
    }
}

/// What came of trying to open a backup folder.
#[derive(Debug)]
pub enum Opened {
    /// It is open.
    Open(Vault),
    /// It needs a passphrase, or another one. The words say which.
    Locked(String),
    /// There is nothing to open: no folder yet, a drive that is away, or no
    /// restic to read it with. The words say which.
    Nothing(String),
}

/// Opens the backup folder `from` (the remembered one when `None`) to look
/// inside, with `passphrase` or the one the keyring keeps. Writes nothing
/// and fetches nothing.
pub(crate) fn open(home: &Home, from: Option<&Path>, passphrase: Option<&str>) -> Result<Opened> {
    let choices = Choices::load(home)?;
    // Only a folder that is remembered is known to have held a backup.
    let remembered = from.is_none();
    let from = match (from, &choices.to) {
        (Some(from), _) => home.typed(from)?,
        (None, Some(to)) => to.clone(),
        (None, None) => {
            let none = "No backup was made from here yet, so there is no folder to look in.";
            return Ok(Opened::Nothing(none.into()));
        }
    };
    let Some(repo) = repo_in(&from) else {
        let shown = home.show(&from);
        let place = place::look(&home.dir, &from, remembered, &Mounts::read());
        return Ok(Opened::Nothing(match place {
            Place::Away(why) => format!("The backup folder {shown} is away: {why}."),
            _ => format!("{shown} is not a backup folder: it has no repo/config in it."),
        }));
    };
    let Some(program) = restic::locate(home) else {
        let none = "restic reads a backup, and it is not on this machine yet. The next backup \
                    fetches it: the official release from GitHub, checked.";
        return Ok(Opened::Nothing(none.into()));
    };
    let vault = |passphrase: String| Vault {
        restic: Restic::new(program.clone(), repo.clone(), passphrase),
        home: home.clone(),
        from: from.clone(),
    };
    if let Some(passphrase) = passphrase {
        let vault = vault(passphrase.to_owned());
        return Ok(if vault.restic.opens()? {
            Opened::Open(vault)
        } else {
            Opened::Locked("That passphrase does not open it.".into())
        });
    }
    let Some(keyring) = kept(&choices) else {
        return Ok(Opened::Locked("It needs its passphrase.".into()));
    };
    Ok(match keyring.get(&from) {
        Ok(Some(passphrase)) => {
            let vault = vault(passphrase);
            if vault.restic.opens()? {
                Opened::Open(vault)
            } else {
                Opened::Locked(format!("The passphrase in {} does not open it.", keyring.name()))
            }
        }
        Ok(None) => {
            Opened::Locked(format!("{} has no passphrase for it.", capital(keyring.name())))
        }
        Err(e) => Opened::Locked(format!("{}.", capital(&format!("{e:#}")))),
    })
}

impl Vault {
    /// The folder, the way a person writes it.
    #[must_use]
    pub fn folder(&self) -> String {
        self.home.show(&self.from)
    }

    fn snapshots(&self) -> Result<Vec<Snapshot>> {
        let mut snapshots = self.restic.snapshots()?;
        snapshots.retain(|snapshot| snapshot.home().is_some());
        Ok(snapshots)
    }

    /// The backups in the folder, the newest first.
    ///
    /// # Errors
    ///
    /// When restic cannot list them.
    pub fn backups(&self) -> Result<Vec<Kept>> {
        let now = jiff::Timestamp::now();
        Ok(self.snapshots()?.iter().rev().map(|snapshot| describe(snapshot, now)).collect())
    }

    /// What is in the backup with this id.
    ///
    /// # Errors
    ///
    /// When there is no such backup, or restic cannot list it.
    pub fn contents(&self, id: &str) -> Result<Contents> {
        let snapshots = self.snapshots()?;
        let now = jiff::Timestamp::now();
        let (snapshot, _) = choose(&snapshots, Some(id), now)
            .ok_or_else(|| eyre!("there is no such backup in {}", self.from.display()))?;
        self.read(snapshot, now)
    }

    fn read(&self, snapshot: &Snapshot, now: jiff::Timestamp) -> Result<Contents> {
        Ok(Contents {
            nodes: self.restic.list(snapshot)?,
            backup: describe(snapshot, now),
            snapshot: snapshot.clone(),
            home: self.home.clone(),
            from: self.from.clone(),
        })
    }
}

/// Everything in one backup.
#[derive(Debug, Clone)]
pub struct Contents {
    nodes: Vec<Node>,
    backup: Kept,
    snapshot: Snapshot,
    home: Home,
    from: PathBuf,
}

/// A plan with what `--apply` needs to carry it out.
struct LaidOut<'a> {
    plan: RestorePlan,
    wanted: Vec<&'a Node>,
    to: PathBuf,
}

impl Contents {
    /// The backup this is.
    #[must_use]
    pub const fn backup(&self) -> &Kept {
        &self.backup
    }

    /// What is in it, group by group.
    #[must_use]
    pub fn groups(&self) -> Vec<Inside> {
        let mut groups: BTreeMap<&str, Tally> = BTreeMap::new();
        for node in self.nodes.iter().filter(|node| !node.dir) {
            let sum = groups.entry(groups::owner(&node.rel)).or_default();
            sum.files = sum.files.saturating_add(1);
            sum.bytes = sum.bytes.saturating_add(node.bytes);
        }
        // In the order a backup shows them, and anything else after.
        let place = |name: &str| groups::GROUPS.iter().position(|group| group.name == name);
        let mut groups: Vec<(&str, Tally)> = groups.into_iter().collect();
        groups.sort_by_key(|(name, _)| place(name).unwrap_or(usize::MAX));
        let inside = |(name, sum): (&str, Tally)| Inside {
            name: name.to_owned(),
            files: sum.files,
            bytes: sum.bytes,
        };
        groups.into_iter().map(inside).collect()
    }

    /// The plan of restoring `items` (groups or paths; everything when
    /// empty) into `to` (a new folder in the home directory when `None`).
    /// Looks at what is already there, and writes nothing.
    ///
    /// # Errors
    ///
    /// When something named is not in the backup.
    pub fn plan(
        &self,
        items: &[String],
        to: Option<&Path>,
        overwrite: bool,
    ) -> Result<RestorePlan> {
        let to = to.map(|to| self.home.typed(to)).transpose()?;
        let made = self.lay_out(items, to.as_deref(), overwrite)?;
        // Every choice is spelled out: this is run from a page, later.
        let mut words = vec![
            "stockpot thaw --apply".to_owned(),
            format!("--from {}", quoted(&self.from.display().to_string())),
            format!("--snapshot {}", quoted(&self.backup.short)),
            format!("--to {}", quoted(&made.to.display().to_string())),
        ];
        if overwrite {
            words.push("--overwrite".into());
        }
        words.extend(items.iter().map(|item| quoted(item)));
        Ok(RestorePlan { command: words.join(" "), ..made.plan })
    }

    fn lay_out(&self, items: &[String], to: Option<&Path>, overwrite: bool) -> Result<LaidOut<'_>> {
        let wanted = select(&self.nodes, items, &self.home)?;
        let total = tally(wanted.iter().copied());
        let to = to.map_or_else(
            || {
                let name = format!("thawed-{}", jiff::Zoned::now().strftime("%Y-%m-%d"));
                self.home.dir.join(name)
            },
            Path::to_path_buf,
        );
        let clash = Clash::find(&wanted, &to);
        let blocked = clash
            .blocked
            .first()
            .map(|path| {
                format!(
                    "{} is in the way of a folder with that name in the backup. Move it, or \
                     restore to another folder with --to",
                    path.display()
                )
            })
            .into_iter()
            .collect();
        let plan = RestorePlan {
            from: self.home.show(&self.from),
            backup: self.backup.clone(),
            items: items.to_vec(),
            files: total.files,
            bytes: total.bytes,
            to: self.home.show(&to),
            taken: clash.taken.len(),
            taken_some: clash.taken.iter().take(NAMED).map(|path| self.home.show(path)).collect(),
            overwrite,
            blocked,
            command: String::new(),
        };
        Ok(LaidOut { plan, wanted, to })
    }
}

/// Prints the plan.
fn tell(plan: &RestorePlan) {
    say(format_args!(
        "From the backup of {} ({}) in {}: {} file(s), {}, into {}.",
        plan.backup.when,
        plan.backup.short,
        plan.from,
        plan.files,
        size(plan.bytes),
        plan.to
    ));
    if plan.taken == 0 {
        return;
    }
    say(format_args!("{} of these files are already there:", plan.taken));
    for path in &plan.taken_some {
        say(format_args!("  {path}"));
    }
    if plan.taken > plan.taken_some.len() {
        say(format_args!("  and {} more", plan.taken.saturating_sub(plan.taken_some.len())));
    }
    if plan.overwrite {
        say("--overwrite: they are REPLACED by the ones from the backup.");
    } else {
        say("They are kept as they are (--overwrite replaces them).");
    }
}

/// Brings `wanted` back into `to` and checks that all of it came.
fn restore(
    vault: &Vault,
    contents: &Contents,
    wanted: &[&Node],
    to: &Path,
    plan: &RestorePlan,
) -> Result<()> {
    if !to.exists() {
        private_dir(to)?;
    }
    let covered = whole(&contents.nodes, wanted);
    let includes: Vec<PathBuf> = covered.iter().map(|rel| Path::new("/").join(rel)).collect();
    let includes = pattern_file(&includes)?;
    say("Decrypting...");
    vault.restic.restore(&contents.snapshot, includes.path(), to, plan.overwrite)?;
    // restic checked what it wrote. This is that nothing was left out. Its
    // list does not say how a name that is not UTF-8 was really written.
    let odd = |node: &&&Node| node.rel.to_string_lossy().contains(char::REPLACEMENT_CHARACTER);
    let missing = wanted
        .iter()
        .filter(|node| !odd(node))
        .filter(|node| node.rel.ancestors().any(|up| covered.contains(up)))
        .filter(|node| to.join(&node.rel).symlink_metadata().is_err())
        .count();
    if missing > 0 {
        bail!("{missing} files or folders did not come back");
    }
    let unsure = wanted.iter().filter(odd).count();
    if unsure > 0 {
        say(format_args!("{unsure} name(s) are not UTF-8: look for those files yourself."));
    }
    say(format_args!("Restored and checked, in {}.", plan.to));
    if plan.taken > 0 && !plan.overwrite {
        say(format_args!("{} file(s) that were already there were kept as they are.", plan.taken));
    }
    Ok(())
}

/// What is already where the files would go.
#[derive(Debug, Default, PartialEq, Eq)]
struct Clash {
    /// Files that exist.
    taken: Vec<PathBuf>,
    /// A file or link where the backup has a folder, or a folder where it
    /// has a file. restic would remove the first kind without a word.
    blocked: Vec<PathBuf>,
}

impl Clash {
    fn find(wanted: &[&Node], to: &Path) -> Self {
        let mut clash = Self::default();
        let mut seen = BTreeSet::new();
        for node in wanted {
            // The folders above it matter too, wanted or not.
            for up in node.rel.ancestors().skip(1).filter(|up| !up.as_os_str().is_empty()) {
                if seen.insert(up) && to.join(up).symlink_metadata().is_ok_and(|m| !m.is_dir()) {
                    clash.blocked.push(to.join(up));
                }
            }
            let path = to.join(&node.rel);
            let Ok(meta) = path.symlink_metadata() else { continue };
            match (node.dir, meta.is_dir()) {
                (true, true) => {}
                (false, false) => clash.taken.push(path),
                _ if seen.insert(&node.rel) => clash.blocked.push(path),
                _ => {}
            }
        }
        clash
    }
}

/// The files and folders `items` name: groups, or paths in the home directory.
fn select<'a>(nodes: &'a [Node], items: &[String], home: &Home) -> Result<Vec<&'a Node>> {
    if items.is_empty() {
        return Ok(nodes.iter().collect());
    }
    let mut out = BTreeMap::new();
    for item in items {
        let group = groups::named(item)
            .map(|g| g.name)
            .or_else(|| (item == groups::EXTRA).then_some(groups::EXTRA));
        let path = Path::new(item);
        let path = path.strip_prefix("~").or_else(|_| path.strip_prefix(&home.dir)).unwrap_or(path);
        let path: PathBuf = path.components().filter(|c| c.as_os_str() != ".").collect();
        let before = out.len();
        let fits = |node: &&Node| {
            group.map_or_else(
                || node.rel.starts_with(&path),
                |group| !node.dir && groups::owner(&node.rel) == group,
            )
        };
        let found: Vec<&Node> = nodes.iter().filter(fits).collect();
        if found.is_empty() && out.len() == before {
            bail!("there is no '{item}' in this backup (stockpot thaw --list shows what there is)");
        }
        out.extend(found.into_iter().map(|node| (&node.rel, node)));
        if let Some(group) = group {
            // Its folders, for their permissions and the empty ones.
            let dirs = nodes.iter().filter(|n| n.dir && groups::owner(&n.rel) == group);
            out.extend(dirs.map(|node| (&node.rel, node)));
        }
    }
    Ok(out.into_values().collect())
}

/// The fewest paths that cover `wanted` and nothing else: a folder stands
/// for all that is in it only when all of that is wanted.
fn whole(nodes: &[Node], wanted: &[&Node]) -> BTreeSet<PathBuf> {
    let wanted: BTreeSet<&Path> = wanted.iter().map(|node| node.rel.as_path()).collect();
    let mut mixed: BTreeSet<&Path> = BTreeSet::new();
    for node in nodes.iter().filter(|node| !wanted.contains(node.rel.as_path())) {
        mixed.extend(node.rel.ancestors());
    }
    wanted
        .iter()
        .filter(|rel| !mixed.contains(**rel))
        .filter(|rel| {
            rel.parent().is_none_or(|up| {
                up.as_os_str().is_empty() || mixed.contains(up) || !wanted.contains(up)
            })
        })
        .map(|rel| rel.to_path_buf())
        .collect()
}

fn tally<'a>(nodes: impl Iterator<Item = &'a Node>) -> Tally {
    nodes.filter(|node| !node.dir).fold(Tally::default(), |sum, node| Tally {
        files: sum.files.saturating_add(1),
        bytes: sum.bytes.saturating_add(node.bytes),
    })
}

/// `--list`.
fn show(backups: &[Kept], chosen: &Contents, json: bool) -> Result<()> {
    let inside = chosen.groups();
    if json {
        let listing = Listing { backups, chosen: &chosen.backup.id, inside };
        say(serde_json::to_string_pretty(&listing)?);
        return Ok(());
    }
    say("Backups, the newest last:");
    for backup in backups {
        let mark = if backup.id == chosen.backup.id { '>' } else { ' ' };
        say(format_args!("{mark} {}  {}  {}", backup.short, backup.when, backup.groups.join(", ")));
    }
    say(format_args!("\nIn {}, by group:", chosen.backup.short));
    for group in inside {
        say(format_args!("  {:<10} {:>9}  {} file(s)", group.name, size(group.bytes), group.files));
    }
    say("\nstockpot thaw NAME shows the plan of restoring a group, stockpot thaw PATH of a file");
    say("or folder. --apply restores it.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nodes(list: &[&str]) -> Vec<Node> {
        list.iter()
            .map(|path| Node {
                rel: path.trim_end_matches('/').into(),
                dir: path.ends_with('/'),
                bytes: 1,
            })
            .collect()
    }

    fn snapshot(id: &str, time: &str) -> Snapshot {
        let json = format!(
            r#"{{"id": "{id}", "short_id": "{}", "time": "{time}",
                "tags": ["home=/home/cook", "group=keys"]}}"#,
            id.get(..4).unwrap()
        );
        serde_json::from_str(&json).unwrap()
    }

    fn contents(home: &Home, list: &[&str]) -> Contents {
        let snapshot = snapshot("abcdef123456", "2026-12-01T10:30:00Z");
        Contents {
            nodes: nodes(list),
            backup: describe(&snapshot, jiff::Timestamp::now()),
            snapshot,
            home: home.clone(),
            from: home.dir.join("safe"),
        }
    }

    #[test]
    fn a_folder_stands_for_its_files_only_when_all_are_wanted() {
        let all = nodes(&[
            ".config/",
            ".config/a",
            ".config/chromium/",
            ".config/chromium/b",
            ".ssh/",
            ".ssh/id",
        ]);
        let pick = |group: &str| {
            let wanted: Vec<&Node> =
                all.iter().filter(|n| groups::owner(&n.rel) == group).collect();
            whole(&all, &wanted).into_iter().map(|p| p.display().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(pick("config"), [".config/a"]);
        assert_eq!(pick("browsers"), [".config/chromium"]);
        assert_eq!(pick("keys"), [".ssh"]);
        let everything: Vec<&Node> = all.iter().collect();
        assert_eq!(whole(&all, &everything), [".config", ".ssh"].map(PathBuf::from).into());
    }

    #[test]
    fn what_is_in_the_way_is_told_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path();
        std::fs::create_dir(to.join("dir")).unwrap();
        std::fs::write(to.join("dir/file"), "").unwrap();
        std::os::unix::fs::symlink("elsewhere", to.join("link")).unwrap();
        let all = nodes(&["dir/", "dir/file", "dir/new", "link/", "link/x"]);
        let clash = Clash::find(&all.iter().collect::<Vec<_>>(), to);
        assert_eq!(clash.taken, [to.join("dir/file")]);
        assert_eq!(clash.blocked, [to.join("link")]);
    }

    #[test]
    fn the_newest_backup_is_not_one_from_the_future() {
        let now: jiff::Timestamp = "2026-12-27T00:00:00Z".parse().unwrap();
        let all = [
            snapshot("aaaa1111", "2026-12-01T10:00:00Z"),
            snapshot("bbbb2222", "2026-12-20T10:00:00Z"),
            snapshot("cccc3333", "2031-01-01T10:00:00Z"),
        ];
        let pick = |list: &[Snapshot], id| {
            choose(list, id, now).map(|(found, ahead)| (found.short_id.clone(), ahead))
        };
        assert_eq!(pick(&all, None), Some(("bbbb".into(), 1)));
        assert_eq!(pick(&all, Some("cccc")), Some(("cccc".into(), 0)));
        assert_eq!(pick(&all, Some("zz")), None);
        assert_eq!(pick(&all, Some("")), None);
        // When every one is ahead, the newest of them is still the newest.
        assert_eq!(pick(&all[2..], None), Some(("cccc".into(), 0)));
        assert_eq!(pick(&[], None), None);
        assert!(describe(&all[2], now).ahead && !describe(&all[0], now).ahead);
        assert_eq!(describe(&all[0], now).when, "2026-12-01 10:00");
    }

    #[test]
    fn a_plan_of_a_restore_names_what_is_in_the_way_and_writes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::at(tmp.path());
        let inside =
            contents(&home, &[".ssh/", ".ssh/id", ".ssh/config", "Documents/", "Documents/a"]);
        assert_eq!(
            inside.groups(),
            [
                Inside { name: "documents".into(), files: 1, bytes: 1 },
                Inside { name: "keys".into(), files: 2, bytes: 2 },
            ]
        );

        let to = tmp.path().join("back");
        let plan = inside.plan(&["keys".into()], Some(&to), false).unwrap();
        assert_eq!((plan.files, plan.bytes, plan.taken), (2, 2, 0));
        assert_eq!(plan.to, "~/back");
        assert_eq!(plan.blocked, Vec::<String>::new());
        assert_eq!(
            plan.command,
            format!(
                "stockpot thaw --apply --from {} --snapshot abcd --to {} keys",
                home.dir.join("safe").display(),
                home.dir.join("back").display()
            )
        );
        assert!(!to.exists(), "a plan made the folder");

        // A file that is there is kept unless asked, and a file where a
        // folder should be stops everything.
        std::fs::create_dir_all(to.join(".ssh")).unwrap();
        std::fs::write(to.join(".ssh/id"), "mine").unwrap();
        std::fs::write(to.join("Documents"), "a file").unwrap();
        let keys = inside.plan(&["keys".into()], Some(&to), true).unwrap();
        assert_eq!((keys.taken, keys.overwrite), (1, true));
        assert_eq!(keys.taken_some, ["~/back/.ssh/id"]);
        assert!(keys.command.contains("--overwrite keys"), "{}", keys.command);
        let all = inside.plan(&[], Some(&to), false).unwrap();
        assert!(all.blocked[0].contains("is in the way"), "{:?}", all.blocked);
        assert!(inside.plan(&["media".into()], Some(&to), false).is_err());
        // Nowhere named: a new folder with the date, in the home directory.
        let usual = inside.plan(&[], None, false).unwrap();
        assert!(usual.to.starts_with("~/thawed-20"), "{}", usual.to);
    }

    #[test]
    fn the_command_of_a_plan_repeats_what_was_typed() {
        assert_eq!(command(&Thaw::default()), "stockpot thaw --apply");
        let args = Thaw {
            items: vec!["keys".into(), ".config/my app".into()],
            from: Some("/media/cook/safe".into()),
            snapshot: Some("abcd".into()),
            overwrite: true,
            ..Thaw::default()
        };
        assert_eq!(
            command(&args),
            "stockpot thaw --apply --from /media/cook/safe --snapshot abcd --overwrite keys \
             '.config/my app'"
        );
        // A path that looks like an option stays a path.
        let odd = Thaw { items: vec!["keys".into(), "--overwrite".into()], ..Thaw::default() };
        assert_eq!(command(&odd), "stockpot thaw --apply -- keys --overwrite");
    }

    #[test]
    fn an_open_backup_never_shows_its_passphrase() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = Vault {
            restic: Restic::new("restic".into(), tmp.path().join("repo"), "hunter2 hunter2".into()),
            home: Home::at(tmp.path()),
            from: tmp.path().join("safe"),
        };
        let alone = format!("{vault:?}");
        let shown = format!("{alone} {:?}", Opened::Open(vault));
        assert!(shown.contains("safe") && !shown.contains("hunter2"), "{shown}");
    }

    #[test]
    fn a_folder_with_no_backup_in_it_is_nothing_to_open() {
        let tmp = tempfile::tempdir().unwrap();
        let home = Home::at(tmp.path());
        let nothing = |from: Option<&Path>| match open(&home, from, Some("hunter2 hunter2")) {
            Ok(Opened::Nothing(why)) => why,
            other => panic!("{other:?}"),
        };
        assert!(nothing(None).starts_with("No backup was made from here yet"));
        std::fs::create_dir(tmp.path().join("photos")).unwrap();
        assert_eq!(
            nothing(Some(&tmp.path().join("photos"))),
            "~/photos is not a backup folder: it has no repo/config in it."
        );
        // The folder the last backup went to is away when it is gone, not wrong.
        let gone = Some(tmp.path().join("gone"));
        Choices { to: gone, ..Choices::default() }.save(&home).unwrap();
        assert!(nothing(None).starts_with("The backup folder ~/gone is away"), "{}", nothing(None));
    }
}
