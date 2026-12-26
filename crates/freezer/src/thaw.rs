//! `stockpot thaw`: bring all of a backup back, or a part of it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use color_eyre::eyre::{Result, bail, eyre};

use crate::{
    Thaw, ask,
    freeze::unlock,
    groups,
    home::{Home, pattern_file, private_dir, say, size},
    record::Choices,
    restic::{self, Node, Snapshot, repo_in},
    survey::Tally,
};

pub(crate) fn run(args: &Thaw, home: &Home) -> Result<()> {
    let from = match (&args.from, Choices::load(home)?.to) {
        (Some(from), _) => home.typed(from)?,
        (None, Some(to)) => to,
        (None, None) => bail!("where is the backup? Name its folder with --from"),
    };
    let repo = repo_in(&from).ok_or_else(|| {
        eyre!("{} is not a backup folder (it should have repo/config in it)", from.display())
    })?;
    let restic = unlock(restic::find(home, args.yes)?, repo, args.passphrase_stdin)?;
    let mut snapshots = restic.snapshots()?;
    snapshots.retain(|snapshot| snapshot.home().is_some());
    let now = jiff::Timestamp::now();
    let snapshot = match &args.snapshot {
        Some(id) => snapshots.iter().find(|s| !id.is_empty() && s.id.starts_with(id.as_str())),
        // restic goes by the time, and one from the future would stay the
        // newest for good.
        None => {
            let ahead = snapshots.iter().rev().take_while(|s| s.is_ahead(now)).count();
            let past = snapshots.len() - ahead;
            if ahead > 0 && past > 0 {
                say(format_args!(
                    "{ahead} backup(s) have a date in the future, so a clock was wrong. This uses \
                     the newest of the others. --list shows all, --snapshot ID takes one."
                ));
            }
            snapshots.iter().take(if past > 0 { past } else { ahead }).next_back()
        }
    }
    .ok_or_else(|| eyre!("there is no such backup in {}", from.display()))?;
    let nodes = restic.list(snapshot)?;
    if args.list {
        show(&snapshots, snapshot, &nodes);
        return Ok(());
    }

    let wanted = select(&nodes, &args.items, home)?;
    let total = tally(wanted.iter().copied());
    let to = match &args.to {
        Some(to) => home.typed(to)?,
        None => {
            let name = format!("thawed-{}", jiff::Zoned::now().strftime("%Y-%m-%d"));
            let usual = home.dir.join(name);
            if args.yes || args.plan || !ask::someone() {
                usual
            } else {
                let answer = ask::line(&format!("Restore to [{}]:", home.show(&usual)))?;
                if answer.is_empty() { usual } else { home.typed(Path::new(&answer))? }
            }
        }
    };
    say(format_args!(
        "From the backup of {}: {} file(s), {}, into {}.",
        snapshot.when(),
        total.files,
        size(total.bytes),
        home.show(&to)
    ));

    let clash = Clash::find(&wanted, &to);
    clash.describe(home);
    if args.plan {
        say("Nothing was changed.");
        return Ok(());
    }
    if let Some(path) = clash.blocked.first() {
        bail!(
            "{} is in the way of a folder with that name in the backup. Nothing was changed. Move \
             it, or restore to another folder with --to",
            path.display()
        );
    }
    let overwrite = if clash.taken.is_empty() {
        false
    } else if args.overwrite || args.yes {
        args.overwrite
    } else if ask::someone() {
        match ask::line("[k]eep yours, [o]verwrite them, or [q]uit? [k]")?.to_lowercase().as_str() {
            "" | "k" | "keep" => false,
            "o" | "overwrite" => true,
            _ => bail!("nothing was changed"),
        }
    } else {
        bail!("nothing was changed (--yes keeps the files that are there, --overwrite does not)");
    };

    if !to.exists() {
        private_dir(&to)?;
    }
    let covered = whole(&nodes, &wanted);
    let includes: Vec<PathBuf> = covered.iter().map(|rel| Path::new("/").join(rel)).collect();
    let includes = pattern_file(&includes)?;
    say("Decrypting...");
    restic.restore(snapshot, includes.path(), &to, overwrite)?;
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
    let kept = if overwrite { 0 } else { clash.taken.len() };
    say(format_args!("Restored and checked, in {}.", home.show(&to)));
    if kept > 0 {
        say(format_args!("{kept} file(s) that were already there were kept as they are."));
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

    fn describe(&self, home: &Home) {
        if self.taken.is_empty() {
            return;
        }
        say(format_args!("{} of these files are already there:", self.taken.len()));
        for path in self.taken.iter().take(5) {
            say(format_args!("  {}", home.show(path)));
        }
        if self.taken.len() > 5 {
            say(format_args!("  and {} more", self.taken.len() - 5));
        }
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
            .or((item == groups::EXTRA).then_some(groups::EXTRA));
        let path = Path::new(item);
        let path = path.strip_prefix("~").or_else(|_| path.strip_prefix(&home.dir)).unwrap_or(path);
        let path: PathBuf = path.components().filter(|c| c.as_os_str() != ".").collect();
        let before = out.len();
        let fits = |node: &&Node| match group {
            Some(group) => !node.dir && groups::owner(&node.rel) == group,
            None => node.rel.starts_with(&path),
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
        files: sum.files + 1,
        bytes: sum.bytes + node.bytes,
    })
}

/// `--list`.
fn show(snapshots: &[Snapshot], chosen: &Snapshot, nodes: &[Node]) {
    say("Backups, the newest last:");
    for snapshot in snapshots {
        let mark = if snapshot.id == chosen.id { '>' } else { ' ' };
        let groups = snapshot.groups().join(", ");
        say(format_args!("{mark} {}  {}  {groups}", snapshot.short_id, snapshot.when()));
    }
    say(format_args!("\nIn {}, by group:", chosen.short_id));
    let mut groups: BTreeMap<&str, Vec<&Node>> = BTreeMap::new();
    for node in nodes.iter().filter(|node| !node.dir) {
        groups.entry(groups::owner(&node.rel)).or_default().push(node);
    }
    for (name, nodes) in groups {
        let sum = tally(nodes.into_iter());
        say(format_args!("  {name:<10} {:>9}  {} file(s)", size(sum.bytes), sum.files));
    }
    say("\nstockpot thaw NAME restores a group, stockpot thaw PATH a file or folder.");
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
}
