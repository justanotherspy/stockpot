//! The doctor: what is wrong with the setup, found by looking at the
//! inventory and at whether the programs it names exist. Nothing is run.

use std::path::{Component, Path, PathBuf};

use crate::{
    change::Change,
    gather::settings::shown,
    mask,
    model::{Hook, Inventory, Level, Origin, Problem, Scope, Source},
    roots::{Roots, find_program, runnable},
};

/// Words a shell runs by itself: no program on `PATH` is needed for them.
const SHELL_WORDS: [&str; 30] = [
    "if", "then", "for", "while", "until", "case", "do", "test", "cd", "echo", "printf", "exec",
    "eval", "export", "source", "set", "unset", "true", "false", "exit", "return", "read",
    "command", "type", "time", "trap", "wait", "ulimit", "umask", "builtin",
];

/// Programs that run the file named after them.
const INTERPRETERS: [&str; 12] = [
    "sh", "bash", "zsh", "dash", "fish", "python", "python3", "node", "bun", "deno", "ruby", "perl",
];

/// Everything wrong with the setup: what could not be read, and what was
/// read and will not work. The worst comes first.
#[must_use]
pub fn doctor(inventory: &Inventory) -> Vec<Problem> {
    let mut problems = inventory.problems.clone();
    plugins(inventory, &mut problems);
    hooks(inventory, &mut problems);
    servers(inventory, &mut problems);
    status_lines(inventory, &mut problems);
    problems.sort_by_key(|problem| problem.level);
    problems
}

/// The command that carries `change` out, spelled for the repository the
/// thing is in, so that a fix means the same wherever it is run from.
fn mend(change: &Change, project: Option<&Path>, roots: &Roots) -> String {
    let there =
        project.map_or_else(|| roots.clone(), |project| roots.clone().with_project(project));
    format!("{} --apply", mask::command_line("stockpot", &change.words(&there)))
}

/// Whether a person can change what a scope holds: not an administrator's
/// file, and not what a plugin brings.
const fn own(scope: Scope) -> bool {
    matches!(scope, Scope::User | Scope::Project | Scope::Local)
}

/// Plugins switched on that are not there, and installs whose files are gone.
fn plugins(inventory: &Inventory, problems: &mut Vec<Problem>) {
    for plugin in &inventory.plugins {
        if plugin.origin == Origin::Marketplace && !plugin.installed() {
            for switch in plugin.switches.iter().filter(|switch| switch.on) {
                problems.push(Problem {
                    level: Level::Warning,
                    kind: "plugin-not-installed",
                    what: format!(
                        "The plugin {} is switched on in {} but is not installed.",
                        plugin.id,
                        shown(&switch.source.file)
                    ),
                    source: Some(switch.source.clone()),
                    fix: Some(not_installed(&plugin.id, &switch.source, &inventory.roots)),
                });
            }
        }
        for install in plugin.installs.iter().filter(|install| install.missing) {
            let path = install.path.as_deref().map_or_default(shown);
            let again = Change::Install { id: plugin.id.clone(), scope: install.scope };
            problems.push(Problem {
                level: Level::Error,
                kind: "plugin-files-missing",
                what: format!(
                    "The plugin {} is on record as installed, but its files are gone: {path}",
                    plugin.id
                ),
                source: None,
                fix: Some(if own(install.scope) {
                    let there = install.project.as_deref();
                    format!("Install it again: {}", mend(&again, there, &inventory.roots))
                } else {
                    "Its install is an administrator's to mend.".to_owned()
                }),
            });
        }
    }
}

/// What to do about a plugin a settings file switches on and nobody installed.
fn not_installed(id: &str, switch: &Source, roots: &Roots) -> String {
    let install = Change::Install { id: id.to_owned(), scope: Scope::User };
    let install = mend(&install, None, roots);
    if !own(switch.scope) {
        return format!("Install it: {install}");
    }
    let off = Change::Plugin { id: id.to_owned(), on: false, scope: switch.scope };
    let off = mend(&off, switch.project.as_deref(), roots);
    format!("Install it ({install}) or switch it off there ({off}).")
}

/// Hooks whose program is not there, and hooks wired twice.
fn hooks(inventory: &Inventory, problems: &mut Vec<Problem>) {
    let roots = &inventory.roots;
    let running: Vec<&Hook> = inventory.hooks.iter().filter(|hook| hook.active).collect();
    for hook in running.iter().filter(|hook| hook.kind == "command") {
        let project = hook.source.project.as_deref().unwrap_or(&roots.project);
        // A plugin's hook file sits in `hooks/` below the plugin's folder.
        let plugin_root =
            hook.source.plugin.as_ref().and_then(|_| hook.source.file.parent()?.parent());
        if let Some(missing) = missing_program(&hook.runs, roots, project, plugin_root) {
            problems.push(Problem {
                level: Level::Warning,
                kind: "hook-program",
                what: format!(
                    "The {} hook {} in {} runs {missing}.",
                    hook.event,
                    hook.id,
                    shown(&hook.source.file)
                ),
                source: Some(hook.source.clone()),
                fix: Some(if own(hook.source.scope) {
                    format!("Install the program, or take the hook out: {}", out(hook, roots))
                } else {
                    "Install the program it needs, or switch off what brings the hook.".to_owned()
                }),
            });
        }
    }
    // The same hook twice in one repository's view of things.
    for (at, hook) in running.iter().enumerate() {
        let same = |other: &&&Hook| {
            (&other.event, &other.matcher, &other.kind, &other.runs)
                == (&hook.event, &hook.matcher, &hook.kind, &hook.runs)
                && both_apply(&hook.source, &other.source)
        };
        if running.iter().take(at).any(|earlier| same(&earlier)) {
            continue;
        }
        let twins: Vec<&&Hook> = running.iter().skip(at.saturating_add(1)).filter(same).collect();
        if let Some(twin) = twins.first() {
            let files = std::iter::once(hook)
                .chain(twins.iter().copied())
                .map(|hook| format!("{} ({})", shown(&hook.source.file), hook.id))
                .collect::<Vec<_>>()
                .join(", ");
            problems.push(Problem {
                level: Level::Warning,
                kind: "hook-twice",
                what: format!(
                    "The same {} hook is wired {} times: {files}.",
                    hook.event,
                    twins.len().saturating_add(1)
                ),
                source: Some(twin.source.clone()),
                fix: Some(if own(twin.source.scope) {
                    format!("One is enough. To take one out: {}", out(twin, roots))
                } else {
                    "One is enough. Take out the one that is yours to change.".to_owned()
                }),
            });
        }
    }
}

/// The command that takes a hook out of its file.
fn out(hook: &Hook, roots: &Roots) -> String {
    mend(&Change::RemoveHook { id: hook.id.clone() }, hook.source.project.as_deref(), roots)
}

/// Whether two things can both count in the same repository.
fn both_apply(a: &Source, b: &Source) -> bool {
    match (&a.project, &b.project) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// MCP servers defined under one name in two scopes.
fn servers(inventory: &Inventory, problems: &mut Vec<Problem>) {
    for server in &inventory.mcp {
        let Some(winner) = server.shadowed_by else { continue };
        problems.push(Problem {
            level: Level::Warning,
            kind: "mcp-twice",
            what: format!(
                "The MCP server {} is defined twice: the {} one in {} is hidden by a {winner} one.",
                server.name,
                server.source.scope,
                shown(&server.source.file)
            ),
            source: Some(server.source.clone()),
            fix: Some(if own(server.source.scope) {
                let remove = Change::RemoveMcp {
                    name: server.name.clone(),
                    scope: Some(server.source.scope),
                };
                format!(
                    "Keep one. To take this one out: {}",
                    mend(&remove, server.source.project.as_deref(), &inventory.roots)
                )
            } else {
                "Keep one. This one is not yours to take out, so it is the other that goes."
                    .to_owned()
            }),
        });
    }
}

/// A status line whose program is not there.
fn status_lines(inventory: &Inventory, problems: &mut Vec<Problem>) {
    let roots = &inventory.roots;
    for line in inventory.status_lines.iter().filter(|line| line.active && line.kind == "command") {
        let project = line.source.project.as_deref().unwrap_or(&roots.project);
        if let Some(missing) = missing_program(&line.command, roots, project, None) {
            problems.push(Problem {
                level: Level::Warning,
                kind: "statusline-program",
                what: format!("The status line in {} runs {missing}.", shown(&line.source.file)),
                source: Some(line.source.clone()),
                fix: Some(if own(line.source.scope) {
                    let clear = Change::StatusLine { command: None, scope: line.source.scope };
                    format!(
                        "Install the program, or clear the status line: {}",
                        mend(&clear, line.source.project.as_deref(), roots)
                    )
                } else {
                    "Install the program. The file is an administrator's to change.".to_owned()
                }),
            });
        }
    }
}

/// What a command needs that is not on this machine, in words: "`x`, which
/// is not on PATH". `None` when the program is there, and also when the
/// command is too clever to judge without running it.
pub(crate) fn missing_program(
    command: &str,
    roots: &Roots,
    project: &Path,
    plugin_root: Option<&Path>,
) -> Option<String> {
    let words = words(command);
    let mut words = words.iter().skip_while(|word| assignment(word));
    let program = words.next()?;
    let known = |word: &str| -> Option<PathBuf> { expand(word, roots, project, plugin_root) };
    let name = Path::new(program).file_name()?.to_string_lossy().into_owned();
    if SHELL_WORDS.contains(&program.as_str()) || program.starts_with(['[', '(', '{', '!']) {
        return None;
    }
    if program.contains('/') || program.starts_with(['~', '$']) {
        let path = known(program)?;
        if !path.exists() {
            return Some(format!("`{}`, which is not there", shown(&path)));
        }
        if !runnable(&path) {
            return Some(format!("`{}`, which is not a program that can be run", shown(&path)));
        }
    } else if find_program(program, &roots.path).is_none() {
        // With no PATH to look in there is nothing to say.
        return (!roots.path.is_empty()).then(|| format!("`{program}`, which is not on PATH"));
    }
    // `bash script.sh`: the script has to be there too.
    if INTERPRETERS.contains(&name.as_str()) {
        let script = words.next().filter(|word| !word.starts_with('-') && word.contains('/'))?;
        let path = known(script)?;
        return (!path.exists()).then(|| format!("`{}`, which is not there", shown(&path)));
    }
    None
}

/// Whether a word is `NAME=value` in front of a command.
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// A command line cut into words the way a shell would at its simplest:
/// at spaces, with quotes holding a word together. It stops at the first
/// `;`, `|` or `&`, since what follows is another command.
fn words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in command.chars() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, ';' | '|' | '&') => break,
            (None, _) if c.is_whitespace() => {
                if started || !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            // Anything else is part of the word, inside quotes or outside.
            _ => word.push(c),
        }
    }
    if started || !word.is_empty() {
        words.push(word);
    }
    words
}

/// A path in a command with the variables Claude Code fills in, filled in.
/// `None` when it holds anything else that only a shell can work out.
fn expand(
    word: &str,
    roots: &Roots,
    project: &Path,
    plugin_root: Option<&Path>,
) -> Option<PathBuf> {
    let home = roots.home.as_deref();
    let replaced = [
        ("${CLAUDE_PROJECT_DIR}", Some(project)),
        ("$CLAUDE_PROJECT_DIR", Some(project)),
        ("${CLAUDE_PLUGIN_ROOT}", plugin_root),
        ("$CLAUDE_PLUGIN_ROOT", plugin_root),
        ("${HOME}", home),
        ("$HOME", home),
    ]
    .iter()
    .try_fold(word.to_owned(), |text, (name, value)| {
        if !text.contains(name) {
            return Some(text);
        }
        Some(text.replace(name, &value.as_ref()?.to_string_lossy()))
    })?;
    let replaced = match replaced.strip_prefix("~/") {
        Some(rest) => home?.join(rest).to_string_lossy().into_owned(),
        None => replaced,
    };
    if replaced.contains(['$', '`', '*', '?', '~']) {
        return None;
    }
    // A relative path is taken from the repository Claude Code is started in.
    let path = Path::new(&replaced);
    let rest = path.components().filter(|part| !matches!(part, Component::CurDir));
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        project.join(rest.collect::<PathBuf>())
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::gather::{
        inventory,
        tests::{kitchen, put, put_json},
    };

    /// The kitchen with a `PATH` of one folder that holds these programs.
    fn stocked(programs: &[&str]) -> (tempfile::TempDir, Roots) {
        use std::os::unix::fs::PermissionsExt as _;
        let (dir, mut roots) = kitchen();
        let bin = dir.path().join("bin");
        for program in programs {
            put(&bin.join(program), "#!/bin/sh\n");
            std::fs::set_permissions(bin.join(program), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        roots.path = vec![bin];
        roots.home = Some(dir.path().join("home"));
        (dir, roots)
    }

    fn kinds(problems: &[Problem]) -> Vec<&'static str> {
        problems.iter().map(|problem| problem.kind).collect()
    }

    #[test]
    fn a_setup_with_everything_in_place_has_only_the_ghost_to_report() {
        use std::os::unix::fs::PermissionsExt as _;
        let (_dir, roots) = stocked(&["curl", "garlic", "bash", "garnish"]);
        // The plugin's hook script is there and can be run.
        let script = roots.config.join("plugins/cache/mk/soup/1.2.0/check.sh");
        put(&script, "#!/bin/sh\n");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let problems = doctor(&inventory(&roots));
        assert_eq!(kinds(&problems), ["plugin-not-installed", "mcp-twice"], "{problems:#?}");
        assert!(problems[0].what.contains("ghost@mk"));
        assert!(
            problems[0]
                .fix
                .as_deref()
                .unwrap()
                .contains("stockpot pantry install ghost@mk --scope user --apply")
        );
        assert!(problems[1].what.contains("The MCP server notes is defined twice"));
        assert!(problems[1].what.contains("hidden by a local one"));
    }

    #[test]
    fn a_hook_whose_program_or_script_is_gone_is_found() {
        let (_dir, roots) = stocked(&["curl", "bash", "garnish"]);
        std::fs::remove_file(roots.project.join(".claude/hooks/start.sh")).unwrap();
        let problems = doctor(&inventory(&roots));
        let hooks: Vec<&Problem> = problems.iter().filter(|p| p.kind == "hook-program").collect();
        assert_eq!(hooks.len(), 3, "{hooks:#?}");
        assert!(hooks[0].what.contains("runs `garlic`, which is not on PATH"), "{}", hooks[0].what);
        assert!(hooks[0].fix.as_deref().unwrap().contains("stockpot pantry hook remove "));
        assert!(
            hooks[1].what.contains(".claude/hooks/start.sh`, which is not there"),
            "{}",
            hooks[1].what
        );
        // The plugin's script, named through CLAUDE_PLUGIN_ROOT.
        assert!(
            hooks[2].what.contains("soup/1.2.0/check.sh`, which is not there"),
            "{}",
            hooks[2].what
        );
        assert!(!hooks[2].fix.as_deref().unwrap().contains("hook remove"));
    }

    /// Run from the main repository, a fix without its `--dir` would not
    /// find a hook that another repository wires.
    #[test]
    fn a_fix_names_the_repository_the_thing_is_in() {
        let (dir, roots) = stocked(&["curl", "garlic", "bash", "garnish"]);
        let other = dir.path().join("other");
        put_json(
            &other.join(".claude/settings.json"),
            &json!({
                "statusLine": {"type": "command", "command": "no-such-line"},
                "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "no-such-hook"}]}]}
            }),
        );
        let problems = doctor(&inventory(&roots));
        let fix = |kind: &str| {
            let found = problems.iter().find(|p| p.kind == kind && p.what.contains("no-such"));
            found.unwrap_or_else(|| panic!("{kind}: {problems:#?}")).fix.clone().unwrap()
        };
        let there = format!("--dir {} --apply", other.display());
        assert!(fix("hook-program").contains("stockpot pantry hook remove "));
        assert!(fix("hook-program").ends_with(&there), "{}", fix("hook-program"));
        assert!(fix("statusline-program").contains("statusline clear --scope project"));
        assert!(fix("statusline-program").ends_with(&there), "{}", fix("statusline-program"));
    }

    #[test]
    fn the_same_hook_wired_twice_is_found_once() {
        let (_dir, roots) = stocked(&["curl", "garlic", "bash", "garnish"]);
        // The project wires what the user already wires, and the user wires it twice.
        let twice = json!({"hooks": {"SessionStart": [{"matcher": "startup", "hooks": [
            {"type": "command", "command": "garlic hook session-start", "timeout": 5}]}]}});
        put_json(&roots.project.join(".claude/settings.local.json"), &twice);
        let problems = doctor(&inventory(&roots));
        let twins: Vec<&Problem> = problems.iter().filter(|p| p.kind == "hook-twice").collect();
        assert_eq!(twins.len(), 1, "{twins:#?}");
        assert!(twins[0].what.contains("The same SessionStart hook is wired 2 times"));
        assert_eq!(twins[0].source.as_ref().unwrap().scope, Scope::Local);
    }

    #[test]
    fn a_status_line_pointing_nowhere_is_found() {
        let (_dir, roots) = stocked(&["curl", "garlic", "bash"]);
        let problems = doctor(&inventory(&roots));
        let line = problems.iter().find(|p| p.kind == "statusline-program").unwrap();
        assert!(line.what.contains("runs `garnish`, which is not on PATH"));
        // A status line that hooks being off has silenced is not looked at.
        put_json(
            &roots.project.join(".claude/settings.local.json"),
            &json!({"disableAllHooks": true}),
        );
        let problems = doctor(&inventory(&roots));
        assert!(!kinds(&problems).contains(&"statusline-program"));
        assert!(!kinds(&problems).contains(&"hook-program"));
    }

    #[test]
    fn files_that_do_not_parse_come_first() {
        let (_dir, roots) = stocked(&[]);
        put(&roots.project.join(".claude/settings.json"), "nope");
        let problems = doctor(&inventory(&roots));
        assert_eq!(problems[0].kind, "parse");
        assert_eq!(problems[0].level, Level::Error);
        assert!(problems.windows(2).all(|pair| pair[0].level <= pair[1].level), "the worst first");
    }

    #[test]
    fn a_command_is_only_judged_when_it_is_plain_enough_to_judge() {
        let dir = tempfile::tempdir().unwrap();
        let mut roots = Roots::at(dir.path().join("cfg"), dir.path().join("repo"));
        roots.path = vec![dir.path().join("bin")];
        roots.home = Some(dir.path().join("home"));
        let project = roots.project.clone();
        let judge = |command: &str| missing_program(command, &roots, &project, None);
        assert_eq!(judge("nope --flag").as_deref(), Some("`nope`, which is not on PATH"));
        assert_eq!(judge("FOO=1 BAR=2 nope").as_deref(), Some("`nope`, which is not on PATH"));
        assert_eq!(
            judge("\"/opt/my tools/run\" x").as_deref(),
            Some("`/opt/my tools/run`, which is not there")
        );
        assert!(judge("~/bin/tool").unwrap().contains("home/bin/tool`, which is not there"));
        assert!(
            judge("./scripts/x.sh").unwrap().contains("repo/scripts/x.sh`, which is not there")
        );
        // Shell words, other variables and substitutions are left alone.
        for clever in [
            "if true; then nope; fi",
            "cd x && nope",
            "$TOOL run",
            "$(which nope) x",
            "[ -f x ] && nope",
            "",
            "  ",
        ] {
            assert_eq!(judge(clever), None, "{clever}");
        }
        // With no PATH at all nothing is said about a bare name.
        roots.path.clear();
        assert_eq!(missing_program("nope", &roots, &project, None), None);
    }
}
