//! `stockpot link`: make this binary answer to the names of the tools it
//! replaces, so hooks, plugins and settings that call them keep working.
//!
//! It plans first: without `--apply` it prints what it would link, keep
//! aside or take away, and changes nothing.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use color_eyre::{
    Result,
    eyre::{WrapErr, bail, eyre},
};
use pantry::one_line;

use crate::TOOLS;

/// What stands at one of the tool names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// No file and no link.
    Nothing,
    /// A link to this binary, or one an earlier version of it left.
    Ours,
    /// Something else: the original tool, most likely.
    Other,
}

/// What the plan does at one name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// It links here already.
    Kept(PathBuf),
    /// Make the link. What is there first moves `aside`; a link an older
    /// stockpot left (`stale`) is taken away first.
    Link { path: PathBuf, aside: Option<PathBuf>, stale: bool },
    /// Take the link away, and put the file that was kept aside `back`.
    Unlink { path: PathBuf, back: Option<PathBuf> },
}

impl Step {
    /// Whether carrying it out changes anything.
    const fn acts(&self) -> bool {
        !matches!(self, Self::Kept(_))
    }

    /// The step as a line of the plan.
    fn planned(&self, to: &Path) -> String {
        let show = |path: &Path| one_line(&path.display().to_string());
        match self {
            Self::Kept(path) => format!("as it is  {} links here already", show(path)),
            Self::Link { path, aside: Some(aside), .. } => {
                format!("keep      {} as {}, then link it -> {}", show(path), show(aside), show(to))
            }
            Self::Link { path, stale: true, .. } => {
                format!(
                    "relink    {} -> {} (it points at a stockpot that moved)",
                    show(path),
                    show(to)
                )
            }
            Self::Link { path, .. } => format!("link      {} -> {}", show(path), show(to)),
            Self::Unlink { path, back: Some(back) } => {
                format!("restore   {} from {}", show(path), show(back))
            }
            Self::Unlink { path, back: None } => format!("remove    {}", show(path)),
        }
    }
}

/// Plan the links, or taking them out, and with `apply` do it.
///
/// # Errors
///
/// When this binary cannot say where it is, the answer cannot be written,
/// or a plan that was to be carried out is refused or fails.
pub(crate) fn run(dir: Option<PathBuf>, remove: bool, force: bool, apply: bool) -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let to = launcher(&exe, dir.as_deref(), std::env::var_os("PATH").as_deref());
    let dir = match dir {
        Some(dir) => dir,
        None => to.parent().ok_or_else(|| eyre!("{} has no directory", to.display()))?.into(),
    };
    act(&dir, &exe, &to, remove, force, apply, &mut std::io::stdout().lock())
}

/// The words that carry this plan out.
fn command(dir: &Path, given: bool, remove: bool, force: bool) -> String {
    let mut words = vec!["stockpot link".to_owned()];
    if given {
        words.push(format!("--dir {}", one_line(&dir.display().to_string())));
    }
    words.extend(
        [(remove, "--remove"), (force, "--force")]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, flag)| (*flag).to_owned()),
    );
    words.push("--apply".to_owned());
    words.join(" ")
}

/// [`run`] with the places handed in.
fn act(
    dir: &Path,
    exe: &Path,
    to: &Path,
    remove: bool,
    force: bool,
    apply: bool,
    out: &mut impl Write,
) -> Result<()> {
    let given = to.parent() != Some(dir);
    let command = command(dir, given, remove, force);
    let planned = if remove { Ok(plan_unlink(dir, exe)) } else { plan_link(dir, exe, force) };
    if apply {
        for line in carry_out(&planned?, to)? {
            writeln!(out, "{line}")?;
        }
        return Ok(());
    }
    writeln!(out, "What `{command}` would do. Nothing is changed now.")?;
    let steps = match planned {
        Ok(steps) => steps,
        Err(why) => {
            writeln!(out, "refused   {why:#}")?;
            return Ok(());
        }
    };
    for step in &steps {
        writeln!(out, "{}", step.planned(to))?;
    }
    match steps.iter().filter(|step| step.acts()).count() {
        0 if remove => {
            writeln!(out, "No links to this binary in {}. Nothing to do.", dir.display())?;
        }
        0 => writeln!(out, "Every name links here already. Nothing to do.")?,
        1 => writeln!(out, "1 step to do: {command}")?,
        n => writeln!(out, "{n} steps to do: {command}")?,
    }
    Ok(())
}

/// The path links should name: the `stockpot` in `dir` or on `PATH` that is
/// this very file, else the file. A package manager's launcher outlives the
/// versioned directory it points into.
fn launcher(exe: &Path, dir: Option<&Path>, path: Option<&std::ffi::OsStr>) -> PathBuf {
    dir.map(Path::to_path_buf)
        .into_iter()
        .chain(path.into_iter().flat_map(std::env::split_paths))
        .filter_map(|d| std::path::absolute(d.join("stockpot")).ok())
        .find(|p| p.canonicalize().is_ok_and(|p| p == exe))
        .unwrap_or_else(|| exe.to_path_buf())
}

/// What is at `path` now.
pub(crate) fn look(path: &Path, exe: &Path) -> Found {
    if path.symlink_metadata().is_err() {
        return Found::Nothing;
    }
    let names_us =
        |to: PathBuf| to.file_name().is_some_and(|n| n.to_string_lossy().starts_with("stockpot"));
    if path.is_symlink()
        && (path.canonicalize().is_ok_and(|p| p == exe) || path.read_link().is_ok_and(names_us))
    {
        Found::Ours
    } else {
        Found::Other
    }
}

fn backup(path: &Path) -> PathBuf {
    path.with_extension("bak")
}

/// What linking would do, name by name.
///
/// It is refused whole, before anything is touched, when a name is taken
/// by another program and `--force` was not given, and when a `NAME.bak`
/// is there beside a name that is not ours yet. Such a backup was not made
/// by `link`, and `link --remove` restores `NAME.bak` over `NAME`: it must
/// never have one to restore that it did not make itself.
fn plan_link(dir: &Path, exe: &Path, force: bool) -> Result<Vec<Step>> {
    let show = |paths: &[PathBuf]| {
        paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
    };
    let all: Vec<(PathBuf, Found)> = TOOLS
        .iter()
        .map(|tool| dir.join(tool))
        .map(|path| {
            let found = look(&path, exe);
            (path, found)
        })
        .collect();
    let taken: Vec<PathBuf> =
        all.iter().filter(|(_, found)| *found == Found::Other).map(|(p, _)| p.clone()).collect();
    if !taken.is_empty() && !force {
        bail!(
            "{} already there. Nothing changed. Use --force to keep each as NAME.bak and link \
             over it, or --dir for another directory",
            show(&taken)
        );
    }
    let strays: Vec<PathBuf> = all
        .iter()
        .filter(|(_, found)| *found != Found::Ours)
        .map(|(path, _)| backup(path))
        .filter(|bak| bak.symlink_metadata().is_ok())
        .collect();
    if !strays.is_empty() {
        bail!(
            "{} already there, and link did not make it. Nothing changed. Move it away first: \
             taking the links out again would put it in the tool's place",
            show(&strays)
        );
    }
    Ok(all
        .into_iter()
        .map(|(path, found)| match found {
            Found::Ours if path.canonicalize().is_ok_and(|p| p == exe) => Step::Kept(path),
            // Left by a version that has since moved or gone.
            Found::Ours => Step::Link { path, aside: None, stale: true },
            Found::Other => Step::Link { aside: Some(backup(&path)), path, stale: false },
            Found::Nothing => Step::Link { path, aside: None, stale: false },
        })
        .collect())
}

/// What taking the links out would do: only links to this binary go, and a
/// file that linking kept aside comes back.
fn plan_unlink(dir: &Path, exe: &Path) -> Vec<Step> {
    TOOLS
        .iter()
        .map(|tool| dir.join(tool))
        .filter(|path| look(path, exe) == Found::Ours)
        .map(|path| {
            let bak = backup(&path);
            Step::Unlink { back: bak.symlink_metadata().is_ok().then_some(bak), path }
        })
        .collect()
}

/// Does the steps, and says what was done.
fn carry_out(steps: &[Step], to: &Path) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for step in steps {
        match step {
            Step::Kept(path) => lines.push(format!("{} already links here", path.display())),
            Step::Link { path, aside, stale } => {
                if *stale {
                    std::fs::remove_file(path)?;
                }
                if let Some(bak) = aside {
                    std::fs::rename(path, bak)
                        .wrap_err_with(|| format!("moving {}", path.display()))?;
                    lines.push(format!("{} kept as {}", path.display(), bak.display()));
                }
                if let Err(error) = symlink(to, path) {
                    // Better the original than nothing by that name.
                    if let Some(bak) = aside {
                        let _ = std::fs::rename(bak, path);
                    }
                    return Err(error).wrap_err_with(|| format!("linking {}", path.display()));
                }
                lines.push(format!("{} -> {}", path.display(), to.display()));
            }
            Step::Unlink { path, back } => {
                std::fs::remove_file(path)?;
                match back {
                    Some(bak) => {
                        std::fs::rename(bak, path)?;
                        lines.push(format!("{} restored from {}", path.display(), bak.display()));
                    }
                    None => lines.push(format!("{} removed", path.display())),
                }
            }
        }
    }
    if lines.is_empty() {
        lines.push("no links to this binary there".to_owned());
    }
    Ok(lines)
}

#[cfg(unix)]
fn symlink(exe: &Path, path: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(exe, path)
}

#[cfg(not(unix))]
fn symlink(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "links need Unix; copy the binary to the tool's name instead",
    ))
}

#[cfg(all(test, unix))]
// clippy.toml allows this in tests only, which a test helper is not.
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let exe = root.join("stockpot");
        std::fs::write(&exe, "binary").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        (tmp, exe, bin)
    }

    fn link(dir: &Path, exe: &Path, to: &Path, force: bool) -> Result<Vec<String>> {
        carry_out(&plan_link(dir, exe, force)?, to)
    }

    fn unlink(dir: &Path, exe: &Path) -> Result<Vec<String>> {
        carry_out(&plan_unlink(dir, exe), exe)
    }

    /// Everything in a folder, with what each file holds or links to.
    fn all(dir: &Path) -> Vec<(String, String)> {
        let mut found: Vec<(String, String)> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| {
                let holds = entry.path().read_link().map_or_else(
                    |_| std::fs::read_to_string(entry.path()).unwrap(),
                    |to| format!("-> {}", to.display()),
                );
                (entry.file_name().to_string_lossy().into_owned(), holds)
            })
            .collect();
        found.sort();
        found
    }

    fn said(dir: &Path, exe: &Path, remove: bool, force: bool, apply: bool) -> String {
        let mut out = Vec::new();
        act(dir, exe, exe, remove, force, apply, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn links_are_made_once_and_taken_out_again() {
        let (_tmp, exe, bin) = setup();
        link(&bin, &exe, &exe, false).unwrap();
        for tool in TOOLS {
            assert_eq!(look(&bin.join(tool), &exe), Found::Ours);
        }
        assert!(link(&bin, &exe, &exe, false).unwrap().iter().all(|l| l.contains("already")));
        unlink(&bin, &exe).unwrap();
        assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 0);
    }

    #[test]
    fn without_apply_the_plan_is_printed_and_nothing_is_changed() {
        let (_tmp, exe, bin) = setup();
        std::fs::write(bin.join("shuck"), "the go one").unwrap();
        let before = all(&bin);

        // A name that is taken: the plan says it is refused, and why.
        let refused = said(&bin, &exe, false, false, false);
        assert!(refused.contains("Nothing is changed now"), "{refused}");
        assert!(refused.contains("refused") && refused.contains("--force"), "{refused}");
        assert_eq!(all(&bin), before);

        let plan = said(&bin, &exe, false, true, false);
        assert!(plan.contains("keep      ") && plan.contains("shuck.bak"), "{plan}");
        assert!(
            plan.contains(&format!("link      {} -> ", bin.join("garlic").display())),
            "{plan}"
        );
        assert!(plan.ends_with("--force --apply\n") && plan.contains("5 steps to do"), "{plan}");
        assert_eq!(all(&bin), before, "a plan links nothing");

        let done = said(&bin, &exe, false, true, true);
        assert!(done.contains("kept as"), "{done}");
        assert_eq!(look(&bin.join("shuck"), &exe), Found::Ours);

        // Taking them out is planned first as well.
        let linked = all(&bin);
        let plan = said(&bin, &exe, true, false, false);
        assert!(plan.contains("restore   ") && plan.contains("remove    "), "{plan}");
        assert!(plan.contains("--remove --apply"), "{plan}");
        assert_eq!(all(&bin), linked);
        said(&bin, &exe, true, false, true);
        assert_eq!(all(&bin), before);
        assert!(said(&bin, &exe, true, false, false).contains("Nothing to do."));
    }

    #[test]
    fn an_original_is_never_overwritten_and_comes_back() {
        let (_tmp, exe, bin) = setup();
        std::fs::write(bin.join("shuck"), "the go one").unwrap();
        let refused = link(&bin, &exe, &exe, false).unwrap_err().to_string();
        assert!(refused.contains("shuck already there"), "{refused}");
        assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 1, "nothing else was linked");

        link(&bin, &exe, &exe, true).unwrap();
        assert_eq!(look(&bin.join("shuck"), &exe), Found::Ours);
        unlink(&bin, &exe).unwrap();
        assert_eq!(std::fs::read_to_string(bin.join("shuck")).unwrap(), "the go one");
    }

    #[test]
    fn links_survive_an_upgrade_that_moves_the_file() {
        let (tmp, _, bin) = setup();
        let root = tmp.path().canonicalize().unwrap();
        let version = |v: &str| {
            let dir = root.join(v);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("stockpot"), v).unwrap();
            let _ = std::fs::remove_file(bin.join("stockpot"));
            symlink(&dir.join("stockpot"), &bin.join("stockpot")).unwrap();
            dir.join("stockpot")
        };
        let old = version("v1");
        let to = launcher(&old, Some(&bin), None);
        assert_eq!(to, bin.join("stockpot"));
        std::fs::write(bin.join("garlic"), "the old one").unwrap();
        link(&bin, &old, &to, true).unwrap();
        // One made to the versioned file itself, as a direct run would.
        std::fs::remove_file(bin.join("shuck")).unwrap();
        symlink(&old, &bin.join("shuck")).unwrap();

        std::fs::remove_dir_all(root.join("v1")).unwrap();
        let new = version("v2");
        assert_eq!(std::fs::read_to_string(bin.join("garlic")).unwrap(), "v2");
        link(&bin, &new, &to, false).unwrap();
        assert_eq!(std::fs::read_to_string(bin.join("shuck")).unwrap(), "v2");
        unlink(&bin, &new).unwrap();
        assert_eq!(std::fs::read_to_string(bin.join("garlic")).unwrap(), "the old one");
    }

    #[test]
    fn an_old_backup_stops_everything_before_it_starts() {
        let (_tmp, exe, bin) = setup();
        for name in ["garlic", "shuck", "shuck.bak"] {
            std::fs::write(bin.join(name), name).unwrap();
        }
        assert!(link(&bin, &exe, &exe, true).is_err());
        assert_eq!(std::fs::read_to_string(bin.join("garlic")).unwrap(), "garlic");
        assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 3);
    }

    /// The review's finding: `link --remove` put any `NAME.bak` in the
    /// tool's place, also one that was there before `link` ever ran.
    #[test]
    fn a_backup_that_link_did_not_make_is_never_restored() {
        let (_tmp, exe, bin) = setup();
        std::fs::write(bin.join("garlic.bak"), "somebody's notes").unwrap();
        let before = all(&bin);
        // No `garlic` is in the way, and still nothing is linked.
        let refused = link(&bin, &exe, &exe, false).unwrap_err().to_string();
        assert!(
            refused.contains("garlic.bak already there, and link did not make it"),
            "{refused}"
        );
        assert!(link(&bin, &exe, &exe, true).is_err(), "--force does not change that");
        assert_eq!(all(&bin), before);
        // So taking the links out has nothing of anybody else's to restore.
        unlink(&bin, &exe).unwrap();
        assert_eq!(all(&bin), before);
        assert!(!bin.join("garlic").exists());
    }

    #[test]
    fn removing_leaves_other_programs_alone() {
        let (_tmp, exe, bin) = setup();
        std::fs::write(bin.join("devup"), "bash").unwrap();
        unlink(&bin, &exe).unwrap();
        assert!(bin.join("devup").exists());
    }
}
