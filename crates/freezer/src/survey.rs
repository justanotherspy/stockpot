//! Walks the home directory once: how big each group is, what is left out,
//! and from that the exact paths restic gets.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

use crate::groups::{self, CONFIG, EXTRA, GROUPS};

/// How much there is of something.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Tally {
    pub files: u64,
    pub bytes: u64,
}

/// Something left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skip {
    pub rel: PathBuf,
    pub why: &'static str,
    group: &'static str,
}

/// What is in a home directory.
#[derive(Debug, Default)]
pub(crate) struct Survey {
    pub sizes: BTreeMap<&'static str, Tally>,
    skips: Vec<Skip>,
    /// The paths each group starts at, those that exist.
    roots: Vec<(&'static str, PathBuf)>,
    /// Visible things in the home directory that no group covers.
    pub unclaimed: Vec<String>,
    /// Links that lead out of the home directory. They are saved as links,
    /// without what they lead to.
    pub links: Vec<PathBuf>,
}

/// What restic is told: take `targets`, except `excludes`. All relative to
/// the home directory.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Load {
    pub targets: Vec<PathBuf>,
    pub excludes: Vec<PathBuf>,
    pub skips: Vec<Skip>,
    pub total: Tally,
}

struct Walk<'a> {
    home: &'a Path,
    /// The backup folder itself.
    own: Option<&'a Path>,
    claims: BTreeMap<PathBuf, &'static str>,
    found: Survey,
}

/// Measures `wanted` groups (every group when `None`) and the `extra` paths.
/// `own` is the backup folder, which never goes into itself.
pub(crate) fn survey(
    home: &Path,
    wanted: Option<&[&'static str]>,
    extra: &[PathBuf],
    own: Option<&Path>,
) -> Survey {
    let mut claims: BTreeMap<PathBuf, &'static str> =
        groups::roots().map(|(name, root)| (root.to_path_buf(), name)).collect();
    let mut unclaimed = Vec::new();
    for entry in fs::read_dir(home).into_iter().flatten().flatten() {
        let rel = PathBuf::from(entry.file_name());
        let ours = own.is_some_and(|own| own.starts_with(home.join(&rel)));
        if groups::hidden(&rel) {
            claims.entry(rel).or_insert(CONFIG);
        } else if !claims.contains_key(&rel) && !extra.contains(&rel) && !ours {
            // Of a Mac's Library, groups take some folders and not the rest.
            let part = claims.keys().any(|at| at.starts_with(&rel) && home.join(at).exists());
            let rest = if part { " (the rest of it)" } else { "" };
            unclaimed.push(format!("{}{rest}", rel.display()));
        }
    }
    claims.extend(extra.iter().map(|path| (path.clone(), EXTRA)));
    unclaimed.sort();

    let mut walk = Walk { home, own, claims, found: Survey { unclaimed, ..Survey::default() } };
    for (rel, group) in walk.claims.clone() {
        let wanted = group == EXTRA || wanted.is_none_or(|names| names.contains(&group));
        let Ok(meta) = home.join(&rel).symlink_metadata() else { continue };
        walk.found.roots.push((group, rel.clone()));
        if meta.is_symlink() && home.join(&rel).canonicalize().is_ok_and(|to| !to.starts_with(home))
        {
            walk.found.links.push(rel.clone());
        }
        if wanted {
            // An --include is taken even where a rule would skip it.
            walk.visit(&rel, group, meta.dev(), &meta, group == EXTRA);
        }
    }
    // A backup folder that is still to be made is not met on the walk, and is
    // there all the same by the time restic reads the folder around it.
    if let Some(rel) = own.and_then(|own| own.strip_prefix(home).ok())
        && home.join(rel).symlink_metadata().is_err()
        && let Some(group) = rel.ancestors().skip(1).find_map(|up| walk.claims.get(up).copied())
    {
        walk.found.skips.push(Skip { rel: rel.to_path_buf(), why: "the backup itself", group });
    }
    walk.found
}

impl Walk<'_> {
    fn visit(
        &mut self,
        rel: &Path,
        group: &'static str,
        disk: u64,
        meta: &fs::Metadata,
        named: bool,
    ) {
        let path = self.home.join(rel);
        let tally = self.found.sizes.entry(group).or_default();
        if !meta.is_dir() {
            tally.files = tally.files.saturating_add(1);
            tally.bytes = tally.bytes.saturating_add(if meta.is_file() { meta.len() } else { 0 });
            return;
        }
        let why = if self.own == Some(path.as_path()) {
            Some("the backup itself")
        } else if meta.dev() != disk {
            Some("on another disk")
        } else if named {
            None
        } else {
            groups::skipped(rel, &path)
        };
        if let Some(why) = why {
            self.found.skips.push(Skip { rel: rel.to_path_buf(), why, group });
            return;
        }
        // A folder that cannot be read is reported by restic, with the rest.
        for entry in fs::read_dir(&path).into_iter().flatten().flatten() {
            let child = rel.join(entry.file_name());
            // Another group's folder in here is walked on its own.
            if !self.claims.contains_key(&child)
                && let Ok(meta) = entry.metadata()
            {
                self.visit(&child, group, disk, &meta, false);
            }
        }
    }
}

impl Survey {
    /// The groups there is anything of, in the order they are shown.
    pub(crate) fn present(&self) -> Vec<&'static groups::Group> {
        GROUPS
            .iter()
            .filter(|g| g.name == "packages" || self.roots.iter().any(|(name, _)| *name == g.name))
            .collect()
    }

    /// What restic gets for the `chosen` groups. The extra paths always go in.
    pub(crate) fn load(&self, home: &Path, chosen: &[&'static str]) -> Load {
        let taken = |group: &str| group == EXTRA || chosen.contains(&group);
        let roots = |yes: bool| {
            self.roots.iter().filter(move |(g, _)| taken(g) == yes).map(|(_, rel)| rel.as_path())
        };
        let wanted: BTreeSet<&Path> = roots(true).collect();
        // restic takes a folder whole, so a root inside another goes with it.
        let inside = |rel: &Path| rel.ancestors().skip(1).any(|up| wanted.contains(up));
        let skips: Vec<Skip> = self.skips.iter().filter(|s| taken(s.group)).cloned().collect();
        let others = roots(false).filter(|rel| inside(rel));
        let mut excludes = BTreeSet::new();
        for rel in skips.iter().map(|skip| skip.rel.as_path()).chain(others) {
            fence(home, rel, &wanted, &mut excludes);
        }
        // Folders that hold a wanted one but are themselves unwanted would
        // bring nothing: only what is wanted is a target.
        let targets = wanted
            .iter()
            .filter(|rel| !excludes.contains(**rel))
            .map(|rel| rel.to_path_buf())
            .collect();
        let mut total = Tally::default();
        for (_, tally) in self.sizes.iter().filter(|(group, _)| taken(group)) {
            total.files = total.files.saturating_add(tally.files);
            total.bytes = total.bytes.saturating_add(tally.bytes);
        }
        Load { targets, excludes: excludes.into_iter().collect(), skips, total }
    }
}

/// Excludes `rel`, or, when something wanted is inside it, everything in it
/// that is not on the way there.
fn fence(home: &Path, rel: &Path, wanted: &BTreeSet<&Path>, out: &mut BTreeSet<PathBuf>) {
    if !wanted.iter().any(|keep| *keep != rel && keep.starts_with(rel)) {
        out.insert(rel.to_path_buf());
        return;
    }
    for entry in fs::read_dir(home.join(rel)).into_iter().flatten().flatten() {
        let child = rel.join(entry.file_name());
        if !wanted.contains(child.as_path()) {
            fence(home, &child, wanted, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(files: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for file in files {
            let path = tmp.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "12345").unwrap();
        }
        tmp
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_group_that_was_not_chosen_stays_out_of_one_that_was() {
        let tmp = home(&[".config/a", ".config/chromium/b", ".config/chromium/Cache/c", ".ssh/id"]);
        let found = survey(tmp.path(), None, &[], None);
        assert_eq!(found.sizes.get("config"), Some(&Tally { files: 1, bytes: 5 }));
        assert_eq!(found.sizes.get("browsers"), Some(&Tally { files: 1, bytes: 5 }));

        let load = found.load(tmp.path(), &["config"]);
        assert_eq!(load.targets, paths(&[".config"]));
        assert_eq!(load.excludes, paths(&[".config/chromium"]));
        let load = found.load(tmp.path(), &["browsers"]);
        assert_eq!(load.targets, paths(&[".config/chromium"]));
        assert_eq!(load.excludes, paths(&[".config/chromium/Cache"]));
    }

    #[test]
    fn an_included_path_survives_the_rule_around_it() {
        let tmp = home(&[".cache/keep/a", ".cache/drop/b", ".cache/c"]);
        let found = survey(tmp.path(), None, &paths(&[".cache/keep"]), None);
        let load = found.load(tmp.path(), &["config"]);
        assert_eq!(load.excludes, paths(&[".cache/c", ".cache/drop"]));
        assert!(load.targets.contains(&PathBuf::from(".cache/keep")));
        assert_eq!(load.total, Tally { files: 1, bytes: 5 });
    }

    #[test]
    fn the_backup_never_goes_into_itself_and_loose_folders_are_named() {
        let tmp = home(&["Documents/backup/x", "Documents/a", "Loose/b", "note"]);
        let own = tmp.path().join("Documents/backup");
        let found = survey(tmp.path(), None, &[], Some(&own));
        assert_eq!(found.load(tmp.path(), &["documents"]).excludes, paths(&["Documents/backup"]));
        assert_eq!(found.unclaimed, ["Loose", "note"]);
    }

    /// The first backup makes its folder after the walk, and before restic
    /// reads the folder around it.
    #[test]
    fn a_backup_folder_that_is_still_to_be_made_stays_out_too() {
        let tmp = home(&["Documents/a", "Documents/deep/b", ".config/c"]);
        for own in ["Documents/backup", "Documents/deep/down/backup"] {
            let found = survey(tmp.path(), None, &[], Some(&tmp.path().join(own)));
            let load = found.load(tmp.path(), &["documents", "config"]);
            assert_eq!(load.excludes, paths(&[own]), "{own}");
            assert_eq!(load.skips.len(), 1, "{own}");
            assert_eq!(load.total, Tally { files: 3, bytes: 15 });
            // A group that does not hold it has nothing to leave out.
            assert_eq!(found.load(tmp.path(), &["config"]).excludes, paths(&[]));
        }
        // One that no group reaches, or that is not in the home directory at all.
        for own in [tmp.path().join("stockpot-backup"), PathBuf::from("/mnt/drive/backup")] {
            let found = survey(tmp.path(), None, &[], Some(&own));
            assert_eq!(found.load(tmp.path(), &["documents", "config"]).excludes, paths(&[]));
        }
    }
}
