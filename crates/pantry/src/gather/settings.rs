//! The settings files of every scope, read once, and what each one says:
//! its switches, its permission rules, its status line.

use std::path::Path;

use serde_json::Value;
use shuck_core::plain::one_line;

use crate::{
    mask,
    model::{Level, Problem, Scope, Setting, Settings, Source, StatusLine},
    read::{self, clip},
    roots::{Roots, local_settings, project_settings},
};

/// Switches worth seeing: on or off, or one word.
const SWITCHES: [&str; 13] = [
    "disableAllHooks",
    "allowManagedHooksOnly",
    "enableAllProjectMcpServers",
    "allowManagedMcpServersOnly",
    "disableClaudeAiConnectors",
    "disableBundledSkills",
    "disableSkillShellExecution",
    "syncClaudeAiSkills",
    "syncClaudeAiPlugins",
    "autoMemoryEnabled",
    "outputStyle",
    "model",
    "cleanupPeriodDays",
];

/// Lists worth seeing: who is on them, or how many.
const LISTS: [&str; 6] = [
    "enabledMcpjsonServers",
    "disabledMcpjsonServers",
    "allowedMcpServers",
    "deniedMcpServers",
    "claudeMdExcludes",
    "skillOverrides",
];

/// The longest value shown for a setting.
const MAX_VALUE: usize = 80;

/// One settings file as it was read.
#[derive(Debug)]
pub(crate) struct File {
    /// The file and its scope.
    pub source: Source,
    /// Whether it is there.
    pub exists: bool,
    /// What it holds. `None` when it is absent or does not parse.
    pub doc: Option<Value>,
}

impl File {
    /// The value at a JSON pointer.
    pub fn at(&self, pointer: &str) -> Option<&Value> {
        self.doc.as_ref()?.pointer(pointer)
    }
}

/// Every settings file, and the state file.
#[derive(Debug)]
pub(crate) struct Loaded {
    /// Managed files first, then the user's, then each repository's two.
    pub files: Vec<File>,
    /// `~/.claude.json`, when it is there and parses.
    pub state: Option<Value>,
    /// What could not be read.
    pub problems: Vec<Problem>,
}

/// A file that is there and is not what it should be.
pub(crate) fn unreadable(source: Source, why: &str) -> Problem {
    Problem {
        level: Level::Error,
        kind: "parse",
        what: format!("{} {why}. Claude Code and the pantry both pass it by.", shown(&source.file)),
        fix: Some("Open the file and mend it. Nothing is rewritten until it parses.".to_owned()),
        source: Some(source),
    }
}

/// A path as it may be printed.
pub(crate) fn shown(path: &Path) -> String {
    one_line(&path.to_string_lossy())
}

/// Reads every settings file the roots name.
pub(crate) fn load(roots: &Roots) -> Loaded {
    let mut loaded = Loaded { files: Vec::new(), state: None, problems: Vec::new() };
    let mut managed = vec![roots.managed.join("managed-settings.json")];
    managed.extend(read::files_ending(&roots.managed.join("managed-settings.d"), ".json"));
    // What the organisation's server sent, kept by Claude Code in the config root.
    managed.push(roots.config.join("remote-settings.json"));
    for path in managed {
        loaded.read(Source::managed(path));
    }
    loaded.read(Source::user(roots.config.join("settings.json")));
    for project in roots.projects() {
        loaded.read(Source::of(Scope::Project, project_settings(project), project));
        loaded.read(Source::of(Scope::Local, local_settings(project), project));
    }
    match read::object(&roots.state) {
        Ok(state) => loaded.state = state,
        Err(why) => loaded.problems.push(unreadable(Source::user(&roots.state), &why)),
    }
    loaded
}

impl Loaded {
    fn read(&mut self, source: Source) {
        let (exists, doc) = match read::object(&source.file) {
            Ok(doc) => (doc.is_some(), doc),
            Err(why) => {
                self.problems.push(unreadable(source.clone(), &why));
                (true, None)
            }
        };
        self.files.push(File { source, exists, doc });
    }

    /// The files that count in a repository, the weightiest last.
    pub fn for_project(&self, project: &Path) -> Vec<&File> {
        let mut files: Vec<&File> =
            self.files.iter().filter(|file| file.source.applies_to(project)).collect();
        files.sort_by_key(|file| file.source.scope.weight());
        files
    }

    /// The value the weightiest file in a repository gives a key, and that file.
    pub fn effective<'a, T>(
        &'a self,
        project: &Path,
        get: impl Fn(&'a File) -> Option<T>,
    ) -> Option<(T, &'a Source)> {
        self.for_project(project)
            .into_iter()
            .filter_map(|file| Some((get(file)?, &file.source)))
            .next_back()
    }

    /// Whether all hooks are switched off in a repository, and by which file.
    pub fn hooks_off(&self, project: &Path) -> Option<&Source> {
        self.effective(project, |file| file.at("/disableAllHooks")?.as_bool())
            .and_then(|(off, source)| off.then_some(source))
    }

    /// What the state file keeps for a repository.
    pub fn state_of(&self, project: &Path) -> Option<&Value> {
        let projects = self.state.as_ref()?.get("projects")?.as_object()?;
        projects.get(project.to_string_lossy().as_ref()).or_else(|| {
            let real = std::fs::canonicalize(project).ok()?;
            projects.get(real.to_string_lossy().as_ref())
        })
    }
}

/// The strings in an array at a pointer.
pub(crate) fn strings(doc: Option<&Value>, pointer: &str) -> Vec<String> {
    doc.and_then(|doc| doc.pointer(pointer))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// What one settings file says, for the list.
pub(crate) fn summary(file: &File) -> Settings {
    let count = |pointer: &str| file.at(pointer).and_then(Value::as_array).map_or(0, Vec::len);
    let mut switches: Vec<Setting> = SWITCHES
        .iter()
        .filter_map(|name| Some((*name, scalar(file.doc.as_ref()?.get(*name)?)?)))
        .chain(
            LISTS.iter().filter_map(|name| Some((*name, members(file.doc.as_ref()?.get(*name)?)?))),
        )
        .map(|(name, value)| Setting { name: name.to_owned(), value })
        .collect();
    if let Some(mode) = file.at("/permissions/defaultMode").and_then(scalar) {
        switches.push(Setting { name: "permissions.defaultMode".to_owned(), value: mode });
    }
    let env = file
        .at("/env")
        .and_then(Value::as_object)
        .map(|env| env.keys().map(|name| one_line(name)).collect())
        .unwrap_or_default();
    Settings {
        source: file.source.clone(),
        exists: file.exists,
        switches,
        allow: count("/permissions/allow"),
        ask: count("/permissions/ask"),
        deny: count("/permissions/deny"),
        env,
    }
}

/// A flag, a number or a word, as text.
fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => Some(clip(&one_line(text), MAX_VALUE)),
        _ => None,
    }
}

/// The names in a list or the keys of a map, or how many there are when
/// they are not names.
fn members(value: &Value) -> Option<String> {
    let names: Vec<String> = match value {
        Value::Array(items) if items.iter().all(Value::is_string) => {
            items.iter().filter_map(Value::as_str).map(one_line).collect()
        }
        Value::Array(items) => return Some(format!("{} entries", items.len())),
        Value::Object(map) => map.keys().map(|key| one_line(key)).collect(),
        _ => return None,
    };
    Some(if names.is_empty() { "none".to_owned() } else { clip(&names.join(", "), MAX_VALUE) })
}

/// Every status line that is set, with the one in use marked.
pub(crate) fn status_lines(loaded: &Loaded, roots: &Roots) -> Vec<StatusLine> {
    let line = |file: &File| file.at("/statusLine").filter(|line| line.is_object()).is_some();
    loaded
        .files
        .iter()
        .filter(|file| line(file))
        .map(|file| {
            let get = |key: &str| file.at("/statusLine")?.get(key)?.as_str();
            // A file's own repository decides for it; the user's and the
            // managed files are judged in the main one.
            let project = file.source.project.as_deref().unwrap_or(&roots.project);
            let winner =
                loaded.effective(project, |other| line(other).then_some(())).map(|(_, s)| s);
            let off_because = match (winner, loaded.hooks_off(project)) {
                (Some(winner), _) if *winner != file.source => Some(format!(
                    "the {} settings set their own, and the weightier file wins",
                    winner.scope
                )),
                (_, Some(off)) => Some(format!(
                    "all hooks are switched off in {}, the status line with them",
                    shown(&off.file)
                )),
                _ => None,
            };
            StatusLine {
                kind: one_line(get("type").unwrap_or("command")),
                command: mask::command(&one_line(get("command").unwrap_or_default())),
                source: file.source.clone(),
                active: off_because.is_none(),
                off_because,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn file(scope: Scope, doc: Value) -> File {
        let source = match scope {
            Scope::User => Source::user("/cfg/settings.json"),
            Scope::Managed => Source::managed("/etc/managed-settings.json"),
            other => Source::of(other, format!("/repo/.claude/{other}.json"), Path::new("/repo")),
        };
        File { source, exists: true, doc: Some(doc) }
    }

    fn loaded(files: Vec<File>) -> Loaded {
        Loaded { files, state: None, problems: Vec::new() }
    }

    #[test]
    fn the_weightiest_file_that_speaks_decides() {
        let all = loaded(vec![
            file(Scope::User, json!({"disableAllHooks": true})),
            file(Scope::Project, json!({})),
            file(Scope::Local, json!({"disableAllHooks": false})),
        ]);
        assert_eq!(all.hooks_off(Path::new("/repo")), None, "local says they are on");
        // Another repository has only the user's word.
        assert_eq!(all.hooks_off(Path::new("/other")).map(|s| s.scope), Some(Scope::User));
        let managed = loaded(vec![
            file(Scope::Managed, json!({"disableAllHooks": true})),
            file(Scope::Local, json!({"disableAllHooks": false})),
        ]);
        assert_eq!(managed.hooks_off(Path::new("/repo")).map(|s| s.scope), Some(Scope::Managed));
    }

    #[test]
    fn a_summary_counts_rules_and_names_env_without_its_values() {
        let settings = summary(&file(
            Scope::User,
            json!({
                "permissions": {"allow": ["Bash(just)", "Read"], "deny": ["Read(.env)"], "defaultMode": "acceptEdits"},
                "env": {"GITHUB_TOKEN": "ghp_supersecret"},
                "disableAllHooks": true,
                "outputStyle": "Concise",
                "disabledMcpjsonServers": ["linear", "sem\u{1b}grep"],
                "allowedMcpServers": [{"serverName": "x"}],
                "skillOverrides": {"hey": "off"},
                "somethingElse": 1
            }),
        ));
        assert_eq!((settings.allow, settings.ask, settings.deny), (2, 0, 1));
        assert_eq!(settings.env, ["GITHUB_TOKEN"]);
        let shown: Vec<(&str, &str)> =
            settings.switches.iter().map(|s| (s.name.as_str(), s.value.as_str())).collect();
        assert_eq!(
            shown,
            [
                ("disableAllHooks", "true"),
                ("outputStyle", "Concise"),
                ("disabledMcpjsonServers", "linear, semgrep"),
                ("allowedMcpServers", "1 entries"),
                ("skillOverrides", "hey"),
                ("permissions.defaultMode", "acceptEdits"),
            ]
        );
        assert!(!format!("{settings:?}").contains("supersecret"));
    }

    #[test]
    fn one_status_line_is_drawn_and_the_others_say_why_not() {
        let roots = Roots::at("/cfg", "/repo");
        let all = loaded(vec![
            file(Scope::User, json!({"statusLine": {"type": "command", "command": "garnish"}})),
            file(
                Scope::Local,
                json!({"statusLine": {"type": "command", "command": "TOKEN=abc mine"}}),
            ),
        ]);
        let lines = status_lines(&all, &roots);
        assert_eq!(lines.len(), 2);
        let (user, local) = (&lines[0], &lines[1]);
        assert!(!user.active && local.active);
        assert!(user.off_because.as_deref().unwrap().contains("local"), "{user:?}");
        assert_eq!(local.command, format!("TOKEN={} mine", mask::MASK));

        let off = loaded(vec![file(
            Scope::User,
            json!({"statusLine": {"command": "garnish"}, "disableAllHooks": true}),
        )]);
        let lines = status_lines(&off, &roots);
        assert!(!lines[0].active);
        assert!(lines[0].off_because.as_deref().unwrap().contains("all hooks are switched off"));
    }
}
