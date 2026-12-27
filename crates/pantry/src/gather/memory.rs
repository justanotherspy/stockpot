//! Memory files: the instructions Claude Code reads at the start of a
//! session. Only their names and sizes are taken, never their text.

use std::path::Path;

use shuck_core::plain::one_line;

use crate::{
    model::{MemoryFile, Scope, Source},
    read,
    roots::Roots,
};

/// How far below `rules/` a rule may sit.
const RULE_DEPTH: usize = 3;

/// Every memory file the roots hold.
pub(crate) fn find(roots: &Roots) -> Vec<MemoryFile> {
    let mut found = Vec::new();
    let managed = |file: &Path| Source::managed(file);
    let user = |file: &Path| Source::user(file);
    one(&mut found, &roots.managed.join("CLAUDE.md"), "CLAUDE.md", &managed);
    one(&mut found, &roots.config.join("CLAUDE.md"), "CLAUDE.md", &user);
    rules(&mut found, &roots.config.join("rules"), &user);
    for project in roots.projects() {
        let shared = |file: &Path| Source::of(Scope::Project, file, project);
        let local = |file: &Path| Source::of(Scope::Local, file, project);
        one(&mut found, &project.join("CLAUDE.md"), "CLAUDE.md", &shared);
        one(&mut found, &project.join(".claude").join("CLAUDE.md"), ".claude/CLAUDE.md", &shared);
        one(&mut found, &project.join("AGENTS.md"), "AGENTS.md", &shared);
        one(&mut found, &project.join("CLAUDE.local.md"), "CLAUDE.local.md", &local);
        rules(&mut found, &project.join(".claude").join("rules"), &shared);
    }
    found
}

/// One file, when it is there.
fn one(found: &mut Vec<MemoryFile>, file: &Path, name: &str, source: &dyn Fn(&Path) -> Source) {
    if let Ok(meta) = std::fs::metadata(file)
        && meta.is_file()
    {
        found.push(MemoryFile { name: one_line(name), source: source(file), bytes: meta.len() });
    }
}

/// The rules in a `rules/` folder and the folders in it.
fn rules(found: &mut Vec<MemoryFile>, dir: &Path, source: &dyn Fn(&Path) -> Source) {
    fn walk(dir: &Path, depth: usize, into: &mut Vec<std::path::PathBuf>) {
        into.extend(read::files_ending(dir, ".md"));
        if depth > 1 {
            for folder in read::folders(dir) {
                walk(&folder, depth.saturating_sub(1), into);
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, RULE_DEPTH, &mut files);
    for file in files {
        let name = file.strip_prefix(dir).unwrap_or(&file).to_string_lossy().into_owned();
        one(found, &file, &format!("rules/{name}"), source);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_files_are_named_and_weighed_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let (cfg, repo) = (dir.path().join("cfg"), dir.path().join("repo"));
        for (path, text) in [
            (cfg.join("CLAUDE.md"), "mine"),
            (cfg.join("rules/rust.md"), "no panics"),
            (repo.join("CLAUDE.md"), "the project's, a bit longer"),
            (repo.join("CLAUDE.local.md"), "x"),
            (repo.join(".claude/rules/area/ci.md"), "pin actions"),
            (repo.join(".claude/rules/notes.txt"), "not a rule"),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let found = find(&Roots::at(&cfg, &repo));
        let seen: Vec<(&str, Scope, u64)> =
            found.iter().map(|file| (file.name.as_str(), file.source.scope, file.bytes)).collect();
        assert_eq!(
            seen,
            [
                ("CLAUDE.md", Scope::User, 4),
                ("rules/rust.md", Scope::User, 9),
                ("CLAUDE.md", Scope::Project, 27),
                ("CLAUDE.local.md", Scope::Local, 1),
                ("rules/area/ci.md", Scope::Project, 11),
            ]
        );
        assert_eq!(found[2].source.project.as_deref(), Some(repo.as_path()));
    }
}
