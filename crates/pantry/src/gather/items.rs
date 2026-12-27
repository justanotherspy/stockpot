//! Skills, commands and agents: Markdown files with a name, found in the
//! folders Claude Code reads them from. Only their first lines are read.

use std::path::{Path, PathBuf};

use shuck_core::plain::one_line;

use crate::{
    model::{Item, ItemKind, Scope, Source},
    read,
};

/// How far below `commands/` a command may sit.
const COMMAND_DEPTH: usize = 2;

/// The most files one folder gives. A folder is not a database.
const MAX_ITEMS: usize = 500;

/// Where one kind of item is looked for, and whose it is.
pub(crate) struct Place<'a> {
    /// The folder that holds `skills/`, `commands/` and `agents/`.
    pub dir: &'a Path,
    /// Whose it is, given the file.
    pub source: &'a dyn Fn(PathBuf) -> Source,
    /// What goes before a name: `plugin:` for a plugin's, nothing otherwise.
    pub prefix: &'a str,
    /// Whether Claude Code loads what is here.
    pub active: bool,
}

/// The skills, commands and agents in one place.
pub(crate) fn in_place(place: &Place<'_>) -> (Vec<Item>, Vec<Item>, Vec<Item>) {
    let skills = read::folders(&place.dir.join("skills"))
        .into_iter()
        .take(MAX_ITEMS)
        .filter_map(|folder| {
            let file = folder.join("SKILL.md");
            let front = read::front(&file)?;
            Some(item(place, ItemKind::Skill, front, &file, &folder))
        })
        .collect();
    let markdown = |folder: &str, kind: ItemKind, depth: usize| {
        files_below(&place.dir.join(folder), depth)
            .into_iter()
            .take(MAX_ITEMS)
            .filter_map(|file| Some(item(place, kind, read::front(&file)?, &file, &file)))
            .collect::<Vec<_>>()
    };
    (
        skills,
        markdown("commands", ItemKind::Command, COMMAND_DEPTH),
        markdown("agents", ItemKind::Agent, 1),
    )
}

/// How many skills, commands and agents a folder holds, without reading them.
pub(crate) fn count(dir: &Path) -> (usize, usize, usize) {
    let skills = read::folders(&dir.join("skills"))
        .iter()
        .filter(|folder| folder.join("SKILL.md").is_file())
        .count();
    (
        skills,
        files_below(&dir.join("commands"), COMMAND_DEPTH).len(),
        files_below(&dir.join("agents"), 1).len(),
    )
}

/// One item. `named` is what gives it a name when its front matter does
/// not: the skill's folder, or the file.
fn item(place: &Place<'_>, kind: ItemKind, front: read::Front, file: &Path, named: &Path) -> Item {
    let stem =
        named.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    // A command is called by its file, whatever its front matter says.
    let name = match kind {
        ItemKind::Command => stem,
        ItemKind::Skill | ItemKind::Agent => front.name.unwrap_or(stem),
    };
    Item {
        kind,
        name: format!("{}{}", place.prefix, one_line(&name)),
        description: front.description,
        source: (place.source)(file.to_path_buf()),
        link: read::link(named),
        setting: None,
        shadowed_by: None,
        active: place.active,
    }
}

/// The Markdown files in a folder and, to `depth` levels, in its folders.
fn files_below(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut found = read::files_ending(dir, ".md");
    if depth > 1 {
        for folder in read::folders(dir) {
            found.extend(files_below(&folder, depth.saturating_sub(1)));
        }
    }
    found
}

/// Marks the items another scope's item of the same name hides. A skill of
/// the person's own beats a project's; with agents it is the project's
/// that wins. Plugins' names carry their plugin, so they never clash.
pub(crate) fn shadow(items: &mut [Item], project: &Path) {
    let rank = |item: &Item| match (item.kind, item.source.scope) {
        (_, Scope::Managed) => 3,
        (ItemKind::Agent, Scope::Project | Scope::Local) | (ItemKind::Skill, Scope::User) => 2,
        (ItemKind::Agent, Scope::User) | (ItemKind::Skill, Scope::Project | Scope::Local) => 1,
        _ => 0,
    };
    let winners: Vec<(String, Scope, u8)> = items
        .iter()
        .filter(|item| item.kind != ItemKind::Command && item.source.applies_to(project))
        .map(|item| (item.name.clone(), item.source.scope, rank(item)))
        .collect();
    for item in items.iter_mut().filter(|item| item.kind != ItemKind::Command) {
        let mine = rank(item);
        item.shadowed_by = winners
            .iter()
            .filter(|(name, _, theirs)| *name == item.name && *theirs > mine)
            .max_by_key(|(.., theirs)| *theirs)
            .map(|(_, scope, _)| *scope);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_folder_gives_its_skills_commands_and_agents() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path();
        write(
            &at.join("skills/release/SKILL.md"),
            "---\nname: release\ndescription: Cut a release\n---\n",
        );
        write(&at.join("skills/unnamed/SKILL.md"), "Just text.\n");
        write(&at.join("skills/empty/notes.md"), "not a skill");
        write(&at.join("commands/garlic.md"), "---\nname: ignored\n---\nRun garlic.\n");
        write(&at.join("commands/git/sync.md"), "Sync.\n");
        write(&at.join("commands/a/b/too-deep.md"), "No.\n");
        write(
            &at.join("agents/reviewer.md"),
            "---\nname: security-reviewer\ndescription: Reads diffs\n---\n",
        );
        write(&at.join("agents/notes.txt"), "no");
        let source = |file: PathBuf| Source::user(file);
        let place = Place { dir: at, source: &source, prefix: "", active: true };
        let (skills, commands, agents) = in_place(&place);
        let names = |items: &[Item]| items.iter().map(|i| i.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&skills), ["release", "unnamed"]);
        assert_eq!(skills[0].description.as_deref(), Some("Cut a release"));
        assert_eq!(skills[0].source.file, at.join("skills/release/SKILL.md"));
        assert_eq!(skills[1].description.as_deref(), Some("Just text."));
        assert_eq!(names(&commands), ["garlic", "sync"]);
        assert_eq!(names(&agents), ["security-reviewer"]);
        assert_eq!(count(at), (2, 2, 1));
        // A plugin's are called by the plugin.
        let place = Place { dir: at, source: &source, prefix: "hey:", active: false };
        let (skills, ..) = in_place(&place);
        assert_eq!(skills[0].name, "hey:release");
        assert!(!skills[0].active);
    }

    #[cfg(unix)]
    #[test]
    fn a_skill_that_is_a_link_says_where_it_leads() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("elsewhere/hey");
        write(&real.join("SKILL.md"), "---\nname: hey\n---\n");
        std::fs::create_dir_all(dir.path().join("cfg/skills")).unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join("cfg/skills/hey")).unwrap();
        let source = |file: PathBuf| Source::user(file);
        let cfg = dir.path().join("cfg");
        let (skills, ..) =
            in_place(&Place { dir: &cfg, source: &source, prefix: "", active: true });
        assert_eq!(skills[0].link.as_deref(), Some(real.as_path()));
    }

    #[test]
    fn the_same_name_in_two_scopes_has_one_winner() {
        let repo = Path::new("/repo");
        let make = |kind, scope: Scope| Item {
            kind,
            name: "x".to_owned(),
            description: None,
            source: if scope == Scope::User {
                Source::user("/u")
            } else {
                Source::of(scope, "/p", repo)
            },
            link: None,
            setting: None,
            shadowed_by: None,
            active: true,
        };
        let mut items = [
            make(ItemKind::Skill, Scope::User),
            make(ItemKind::Skill, Scope::Project),
            make(ItemKind::Agent, Scope::User),
            make(ItemKind::Agent, Scope::Project),
            make(ItemKind::Command, Scope::User),
            make(ItemKind::Command, Scope::Project),
        ];
        // Skills and agents are told apart before they are compared.
        let (skills, rest) = items.split_at_mut(2);
        shadow(skills, repo);
        let (agents, commands) = rest.split_at_mut(2);
        shadow(agents, repo);
        shadow(commands, repo);
        let hidden: Vec<Option<Scope>> = items.iter().map(|i| i.shadowed_by).collect();
        assert_eq!(hidden, [None, Some(Scope::User), Some(Scope::Project), None, None, None]);
    }
}
