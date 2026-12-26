//! `stockpot link`: make this binary answer to the names of the tools it
//! replaces, so hooks, plugins and settings that call them keep working.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
};

use color_eyre::{
    Result,
    eyre::{WrapErr, bail, eyre},
};

use crate::TOOLS;

/// What stands at one of the tool names.
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// A link to this binary, or one an earlier version of it left.
    Ours,
    /// Something else: the original tool, most likely.
    Other,
}

/// Make the links, or take them out again.
pub fn run(dir: Option<PathBuf>, remove: bool, force: bool) -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let to = launcher(&exe, dir.as_deref(), std::env::var_os("PATH").as_deref());
    let dir = match dir {
        Some(dir) => dir,
        None => to.parent().ok_or_else(|| eyre!("{} has no directory", to.display()))?.into(),
    };
    let lines = if remove { unlink(&dir, &exe)? } else { link(&dir, &exe, &to, force)? };
    let mut out = std::io::stdout().lock();
    for line in lines {
        writeln!(out, "{line}")?;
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
pub fn look(path: &Path, exe: &Path) -> Found {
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

fn link(dir: &Path, exe: &Path, to: &Path, force: bool) -> Result<Vec<String>> {
    let taken: Vec<String> = TOOLS
        .iter()
        .map(|t| dir.join(t))
        .filter(|p| look(p, exe) == Found::Other)
        .map(|p| p.display().to_string())
        .collect();
    if !taken.is_empty() && !force {
        bail!(
            "{} already there. Nothing changed. Use --force to keep each as NAME.bak and link \
             over it, or --dir for another directory",
            taken.join(", ")
        );
    }
    let kept: Vec<String> = taken
        .iter()
        .map(|p| backup(Path::new(p)))
        .filter(|bak| bak.symlink_metadata().is_ok())
        .map(|bak| bak.display().to_string())
        .collect();
    if !kept.is_empty() {
        bail!("{} already there from before. Nothing changed. Move it away first", kept.join(", "));
    }
    let mut lines = Vec::new();
    for tool in TOOLS {
        let path = dir.join(tool);
        let mut moved = None;
        match look(&path, exe) {
            Found::Ours if path.canonicalize().is_ok_and(|p| p == exe) => {
                lines.push(format!("{} already links here", path.display()));
                continue;
            }
            // Left by a version that has since moved or gone.
            Found::Ours => std::fs::remove_file(&path)?,
            Found::Other => {
                let bak = backup(&path);
                std::fs::rename(&path, &bak)
                    .wrap_err_with(|| format!("moving {}", path.display()))?;
                lines.push(format!("{} kept as {}", path.display(), bak.display()));
                moved = Some(bak);
            }
            Found::Nothing => {}
        }
        if let Err(error) = symlink(to, &path) {
            // Better the original than nothing by that name.
            if let Some(bak) = moved {
                let _ = std::fs::rename(bak, &path);
            }
            return Err(error).wrap_err_with(|| format!("linking {}", path.display()));
        }
        lines.push(format!("{} -> {}", path.display(), to.display()));
    }
    Ok(lines)
}

fn unlink(dir: &Path, exe: &Path) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    for tool in TOOLS {
        let path = dir.join(tool);
        if look(&path, exe) != Found::Ours {
            continue;
        }
        std::fs::remove_file(&path)?;
        let bak = backup(&path);
        if bak.symlink_metadata().is_ok() {
            std::fs::rename(&bak, &path)?;
            lines.push(format!("{} restored from {}", path.display(), bak.display()));
        } else {
            lines.push(format!("{} removed", path.display()));
        }
    }
    if lines.is_empty() {
        lines.push(format!("no links to this binary in {}", dir.display()));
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

    #[test]
    fn removing_leaves_other_programs_alone() {
        let (_tmp, exe, bin) = setup();
        std::fs::write(bin.join("devup"), "bash").unwrap();
        unlink(&bin, &exe).unwrap();
        assert!(bin.join("devup").exists());
    }
}
