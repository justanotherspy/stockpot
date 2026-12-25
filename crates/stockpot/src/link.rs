//! `stockpot link`: make this binary answer to the names of the tools it
//! replaces, so hooks, plugins and settings that call them keep working.

use std::path::{Path, PathBuf};

use color_eyre::{
    Result,
    eyre::{WrapErr, bail, eyre},
};

use crate::TOOLS;

/// What stands at one of the tool names.
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// A link to this binary.
    Ours,
    /// Something else: the original tool, most likely.
    Other,
}

/// Make the links, or take them out again.
pub fn run(dir: Option<PathBuf>, remove: bool, force: bool) -> Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let dir = match dir {
        Some(dir) => dir,
        None => exe.parent().ok_or_else(|| eyre!("{} has no directory", exe.display()))?.into(),
    };
    let lines = if remove { unlink(&dir, &exe)? } else { link(&dir, &exe, force)? };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// What is at `path` now.
pub fn look(path: &Path, exe: &Path) -> Found {
    if path.symlink_metadata().is_err() {
        return Found::Nothing;
    }
    if path.is_symlink() && path.canonicalize().is_ok_and(|p| p == exe) {
        Found::Ours
    } else {
        Found::Other
    }
}

fn backup(path: &Path) -> PathBuf {
    path.with_extension("bak")
}

fn link(dir: &Path, exe: &Path, force: bool) -> Result<Vec<String>> {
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
    let mut lines = Vec::new();
    for tool in TOOLS {
        let path = dir.join(tool);
        match look(&path, exe) {
            Found::Ours => {
                lines.push(format!("{} already links here", path.display()));
                continue;
            }
            Found::Other => {
                let bak = backup(&path);
                if bak.symlink_metadata().is_ok() {
                    bail!("{} exists, so {} was left alone", bak.display(), path.display());
                }
                std::fs::rename(&path, &bak)
                    .wrap_err_with(|| format!("moving {}", path.display()))?;
                lines.push(format!("{} kept as {}", path.display(), bak.display()));
            }
            Found::Nothing => {}
        }
        symlink(exe, &path).wrap_err_with(|| format!("linking {}", path.display()))?;
        lines.push(format!("{} -> {}", path.display(), exe.display()));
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
        link(&bin, &exe, false).unwrap();
        for tool in TOOLS {
            assert_eq!(look(&bin.join(tool), &exe), Found::Ours);
        }
        assert!(link(&bin, &exe, false).unwrap().iter().all(|l| l.contains("already")));
        unlink(&bin, &exe).unwrap();
        assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 0);
    }

    #[test]
    fn an_original_is_never_overwritten_and_comes_back() {
        let (_tmp, exe, bin) = setup();
        std::fs::write(bin.join("shuck"), "the go one").unwrap();
        let refused = link(&bin, &exe, false).unwrap_err().to_string();
        assert!(refused.contains("shuck already there"), "{refused}");
        assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 1, "nothing else was linked");

        link(&bin, &exe, true).unwrap();
        assert_eq!(look(&bin.join("shuck"), &exe), Found::Ours);
        unlink(&bin, &exe).unwrap();
        assert_eq!(std::fs::read_to_string(bin.join("shuck")).unwrap(), "the go one");
    }

    #[test]
    fn removing_leaves_other_programs_alone() {
        let (_tmp, exe, bin) = setup();
        std::fs::write(bin.join("devup"), "bash").unwrap();
        unlink(&bin, &exe).unwrap();
        assert!(bin.join("devup").exists());
    }
}
