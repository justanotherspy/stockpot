//! Taking stock: every file Claude Code reads its setup from, read once,
//! into one [`Inventory`]. Reading is all that happens here: no `claude`,
//! no MCP server, no hook and no plugin is started to learn about it.

mod hooks;
mod items;
mod mcp;
mod memory;
mod plugins;
pub(crate) mod settings;

use std::path::{Path, PathBuf};

use serde_json::Value;
use shuck_core::plain::one_line;

pub(crate) use self::hooks::in_object as hooks_in;
use self::{
    items::Place,
    settings::{Loaded, shown, unreadable},
};
use crate::{
    model::{Hook, Inventory, Item, McpServer, McpState, Plugin, Problem, Scope, Source},
    read,
    roots::Roots,
};

/// Everything Claude Code is set up with, as its files say. A file that
/// does not parse becomes a problem in the answer, and the rest is still read.
#[must_use]
pub fn inventory(roots: &Roots) -> Inventory {
    let loaded = settings::load(roots);
    let mut found = plugins::find(roots, &loaded);
    let mut problems = loaded.problems.clone();
    problems.append(&mut found.problems);

    let hooks = hooks(roots, &loaded, &mut found.parts, &found.plugins);
    let mcp = servers(roots, &loaded, &mut found.parts, &found.plugins, &mut problems);
    let (skills, commands, agents) = items(roots, &loaded, &found.parts, &found.plugins);
    Inventory {
        roots: roots.clone(),
        plugins: found.plugins,
        marketplaces: found.marketplaces,
        skills,
        commands,
        agents,
        hooks,
        mcp,
        status_lines: settings::status_lines(&loaded, roots),
        settings: loaded
            .files
            .iter()
            .filter(|file| file.exists || file.source.scope != Scope::Managed)
            .map(settings::summary)
            .collect(),
        memory: memory::find(roots),
        hooks_off: loaded.hooks_off(&roots.project).is_some(),
        problems,
    }
}

/// Whether the plugin with this id is on in the main project.
fn plugin_on(plugins: &[Plugin], id: Option<&str>) -> bool {
    id.is_none_or(|id| plugins.iter().any(|plugin| plugin.id == id && plugin.enabled))
}

/// Every hook, with whether it runs.
fn hooks(
    roots: &Roots,
    loaded: &Loaded,
    parts: &mut [plugins::Parts],
    plugins: &[Plugin],
) -> Vec<Hook> {
    let mut hooks: Vec<Hook> = loaded
        .files
        .iter()
        .filter_map(|file| Some(hooks::in_object(file.at("/hooks")?, &file.source, "/hooks")))
        .flatten()
        .collect();
    for parts in parts {
        hooks.append(&mut parts.hooks);
    }
    let managed_says = |key: &str| {
        loaded
            .files
            .iter()
            .filter(|file| file.source.scope == Scope::Managed)
            .find(|file| file.at(key).and_then(Value::as_bool) == Some(true))
            .map(|file| &file.source)
    };
    for hook in &mut hooks {
        let project = hook.source.project.as_deref().unwrap_or(&roots.project);
        let managed = hook.source.scope == Scope::Managed;
        // Only an administrator's own switch stops an administrator's hook.
        let off =
            if managed { managed_says("/disableAllHooks") } else { loaded.hooks_off(project) };
        let why = if !plugin_on(plugins, hook.source.plugin.as_deref()) {
            Some("its plugin is off".to_owned())
        } else if let Some(off) = off {
            Some(format!("all hooks are switched off in {}", shown(&off.file)))
        } else if !managed && managed_says("/allowManagedHooksOnly").is_some() {
            Some("a managed setting allows managed hooks only".to_owned())
        } else {
            None
        };
        hook.active = why.is_none();
        hook.off_because = why;
    }
    hooks
}

/// Every MCP server, with whether it is used.
fn servers(
    roots: &Roots,
    loaded: &Loaded,
    parts: &mut [plugins::Parts],
    plugins: &[Plugin],
    problems: &mut Vec<Problem>,
) -> Vec<McpServer> {
    let mut servers = Vec::new();
    let mut file = |source: Source| -> Option<Value> {
        match read::object(&source.file) {
            Ok(doc) => doc,
            Err(why) => {
                problems.push(unreadable(source, &why));
                None
            }
        }
    };
    let managed = Source::managed(roots.managed.join("managed-mcp.json"));
    let managed_doc = file(managed.clone());
    let map = |doc: Option<&Value>| doc.and_then(|doc| doc.get("mcpServers")).cloned();
    servers.extend(mcp::in_map(map(managed_doc.as_ref()).as_ref(), &managed, ""));
    servers.extend(mcp::in_map(
        map(loaded.state.as_ref()).as_ref(),
        &Source::user(&roots.state),
        "",
    ));
    for project in roots.projects() {
        let local = Source::of(Scope::Local, &roots.state, project);
        servers.extend(mcp::in_map(map(loaded.state_of(project)).as_ref(), &local, ""));
        let shared = Source::of(Scope::Project, project.join(".mcp.json"), project);
        let doc = file(shared.clone());
        servers.extend(mcp::in_map(map(doc.as_ref()).as_ref(), &shared, ""));
    }
    for parts in parts {
        servers.append(&mut parts.mcp);
    }

    let lists: Vec<(&Path, mcp::Lists)> = roots
        .projects()
        .into_iter()
        .map(|project| (project, mcp::lists(loaded, project, &roots.state)))
        .collect();
    let lists_of =
        |project: &Path| lists.iter().find(|(known, _)| *known == project).map(|(_, lists)| lists);
    let denied: Vec<String> = loaded
        .files
        .iter()
        .filter(|file| file.source.scope == Scope::Managed)
        .filter_map(|file| file.at("/deniedMcpServers")?.as_array())
        .flatten()
        .filter_map(|entry| entry.get("serverName")?.as_str().map(one_line))
        .collect();
    let names: Vec<(String, Scope, Option<PathBuf>)> = servers
        .iter()
        .map(|server| (server.name.clone(), server.source.scope, server.source.project.clone()))
        .collect();
    let rank = |scope: Scope| match scope {
        Scope::Local => 3,
        Scope::Project => 2,
        Scope::User => 1,
        Scope::Managed | Scope::Plugin => 0,
    };
    for server in &mut servers {
        let project = server.source.project.clone().unwrap_or_else(|| roots.project.clone());
        let on = plugin_on(plugins, server.source.plugin.as_deref());
        let (state, why) = if server.source.scope != Scope::Managed && managed_doc.is_some() {
            (McpState::Blocked, Some(format!("{} decides which servers run", shown(&managed.file))))
        } else if denied.contains(&server.name) {
            (McpState::Blocked, Some("a managed setting denies it".to_owned()))
        } else {
            lists_of(&project).map_or((McpState::On, None), |lists| mcp::state(server, lists, on))
        };
        (server.state, server.why) = (state, why);
        // A server that is not one repository's own may be off in the others.
        if server.source.project.is_none() {
            server.off_in = lists
                .iter()
                .filter(|(repo, _)| *repo != roots.project.as_path())
                .filter(|(_, lists)| mcp::state(server, lists, on).0 == McpState::Off && on)
                .map(|(repo, _)| repo.to_path_buf())
                .collect();
        }
        // The nearest definition of a name is the one that is used.
        server.shadowed_by = names
            .iter()
            .filter(|(name, scope, _)| {
                *name == server.name && rank(*scope) > rank(server.source.scope)
            })
            .filter(|(.., theirs)| theirs.as_deref().is_none_or(|theirs| theirs == project))
            .max_by_key(|(_, scope, _)| rank(*scope))
            .map(|(_, scope, _)| *scope);
    }
    servers
}

/// Every skill, command and agent.
fn items(
    roots: &Roots,
    loaded: &Loaded,
    parts: &[plugins::Parts],
    plugins: &[Plugin],
) -> (Vec<Item>, Vec<Item>, Vec<Item>) {
    let mut all = (Vec::new(), Vec::new(), Vec::new());
    let mut take = |place: &Place<'_>| {
        let (mut skills, mut commands, mut agents) = items::in_place(place);
        all.0.append(&mut skills);
        all.1.append(&mut commands);
        all.2.append(&mut agents);
    };
    let user = |file: PathBuf| Source::user(file);
    take(&Place { dir: &roots.config, source: &user, prefix: "", active: true });
    for project in roots.projects() {
        let shared = |file: PathBuf| Source::of(Scope::Project, file, project);
        take(&Place { dir: &project.join(".claude"), source: &shared, prefix: "", active: true });
    }
    for parts in parts {
        let theirs = |file: PathBuf| Source::plugin(file, &parts.id);
        let prefix = format!("{}:", parts.name);
        let active = plugin_on(plugins, Some(&parts.id));
        take(&Place { dir: &parts.dir, source: &theirs, prefix: &prefix, active });
    }
    let (mut skills, commands, mut agents) = all;

    // `skillOverrides` in the main project: what each skill is held to.
    let held = loaded
        .effective(&roots.project, |file| file.at("/skillOverrides")?.as_object())
        .map(|(held, _)| held);
    for skill in &mut skills {
        skill.setting = held.and_then(|held| held.get(&skill.name)?.as_str()).map(one_line);
        skill.active &= skill.setting.as_deref() != Some("off");
    }
    items::shadow(&mut skills, &roots.project);
    items::shadow(&mut agents, &roots.project);
    (skills, commands, agents)
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;
    use crate::{mask::MASK, model::Level};

    /// Writes a file, and the folders it needs.
    pub(crate) fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// Writes a JSON file the way a person keeps one: two spaces, a newline.
    pub(crate) fn put_json(path: &Path, value: &Value) {
        put(path, &(serde_json::to_string_pretty(value).unwrap() + "\n"));
    }

    /// A whole setup in a temporary folder: a config root with a plugin, a
    /// main repository and a second one. Every secret in it holds `s3cret`.
    // One setup written out file by file, which every test reads whole.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn kitchen() -> (tempfile::TempDir, Roots) {
        let dir = tempfile::tempdir().unwrap();
        let (cfg, repo, other) =
            (dir.path().join("cfg"), dir.path().join("repo"), dir.path().join("other"));
        let plugin = cfg.join("plugins/cache/mk/soup/1.2.0");
        put_json(
            &cfg.join("settings.json"),
            &json!({
                "model": "opus",
                "permissions": {"allow": ["Bash(just check)"], "deny": ["Read(.env)"]},
                "env": {"API_TOKEN": "s3cret-env"},
                "enabledPlugins": {"soup@mk": true, "ghost@mk": true},
                "extraKnownMarketplaces": {"mk": {"source": {"source": "github", "repo": "cook/mk"}}},
                "statusLine": {"type": "command", "command": "garnish", "padding": 0},
                "hooks": {
                    "Stop": [{"hooks": [{"type": "command", "command": "curl -H 'Authorization: Bearer s3cret-hook' https://hooks.example/stop"}]}],
                    "SessionStart": [{"matcher": "startup", "hooks": [{"type": "command", "command": "garlic hook session-start", "timeout": 5}]}]
                }
            }),
        );
        put_json(
            &cfg.join(".claude.json"),
            &json!({
                "numStartups": 7,
                "mcpServers": {
                    "linear": {"type": "http", "url": "https://mcp.linear.app/mcp", "headers": {"Authorization": "Bearer s3cret-header"}},
                    "notes": {"command": "notes-mcp", "args": ["--token", "s3cret-arg"]}
                },
                "projects": {
                    (repo.to_string_lossy()): {
                        "mcpServers": {"notes": {"command": "notes-local", "env": {"NOTES_KEY": "s3cret-local"}}},
                        "disabledMcpServers": ["linear"],
                        "hasTrustDialogAccepted": true
                    },
                    (other.to_string_lossy()): {"disabledMcpServers": ["notes"]}
                }
            }),
        );
        put_json(
            &cfg.join("plugins/installed_plugins.json"),
            &json!({"version": 2, "plugins": {"soup@mk": [{"scope": "user", "installPath": plugin, "version": "1.2.0"}]}}),
        );
        put_json(
            &cfg.join("plugins/known_marketplaces.json"),
            &json!({"mk": {"source": {"source": "github", "repo": "cook/mk"}}}),
        );
        put_json(
            &plugin.join(".claude-plugin/plugin.json"),
            &json!({"name": "soup", "version": "1.2.0", "description": "Hot soup"}),
        );
        put_json(
            &plugin.join("hooks/hooks.json"),
            &json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "${CLAUDE_PLUGIN_ROOT}/check.sh"}]}]}}),
        );
        put_json(
            &plugin.join(".mcp.json"),
            &json!({"mcpServers": {"ladle": {"command": "ladle", "env": {"LADLE_KEY": "s3cret-plugin"}}}}),
        );
        put(
            &plugin.join("skills/stir/SKILL.md"),
            "---\nname: stir\ndescription: Stir the pot\n---\n",
        );
        put(
            &cfg.join("skills/release/SKILL.md"),
            "---\nname: release\ndescription: Cut a \u{1b}[31mrelease\n---\n",
        );
        put(&cfg.join("commands/garlic.md"), "Run garlic status.\n");
        put(
            &cfg.join("agents/reviewer.md"),
            "---\nname: reviewer\ndescription: Reads diffs\n---\n",
        );
        put(&cfg.join("CLAUDE.md"), "Be kind.\n");

        std::fs::create_dir_all(repo.join(".git")).unwrap();
        put_json(
            &repo.join(".claude/settings.json"),
            &json!({
                "enabledPlugins": {"soup@mk": true},
                "hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "bash \"${CLAUDE_PROJECT_DIR}/.claude/hooks/start.sh\""}]}]}
            }),
        );
        put(&repo.join(".claude/hooks/start.sh"), "#!/bin/sh\n");
        put_json(
            &repo.join(".claude/settings.local.json"),
            &json!({"disabledMcpjsonServers": ["semgrep"]}),
        );
        put_json(
            &repo.join(".mcp.json"),
            &json!({"mcpServers": {
                "semgrep": {"command": "uvx", "args": ["semgrep-mcp"], "env": {"SEMGREP_APP_TOKEN": "s3cret-project"}},
                "docs": {"type": "sse", "url": "https://docs.example/sse?key=s3cret-url"}
            }}),
        );
        put(
            &repo.join(".claude/skills/release/SKILL.md"),
            "---\nname: release\ndescription: The project's own\n---\n",
        );
        put(&repo.join("CLAUDE.md"), "Use just.\n");
        std::fs::create_dir_all(other.join(".git")).unwrap();
        put_json(&other.join(".claude/settings.json"), &json!({"disableAllHooks": true}));
        put_json(
            &other.join(".mcp.json"),
            &json!({"mcpServers": {"docs": {"command": "docs-mcp"}}}),
        );

        let roots = Roots::at(cfg, repo).with_repos([other]);
        (dir, roots)
    }

    #[test]
    fn the_inventory_holds_every_kind_of_thing_with_its_scope_and_file() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        assert!(found.problems.is_empty(), "{:?}", found.problems);

        let soup = found.plugin("soup@mk").unwrap();
        assert!(soup.enabled);
        assert_eq!(soup.decided_by, Some(Scope::Project));
        assert_eq!(found.marketplaces.len(), 1);

        let skills: Vec<(&str, Scope, bool)> = found
            .skills
            .iter()
            .map(|s| (s.name.as_str(), s.source.scope, s.shadowed_by.is_some()))
            .collect();
        assert_eq!(
            skills,
            [
                ("release", Scope::User, false),
                ("release", Scope::Project, true),
                ("soup:stir", Scope::Plugin, false)
            ]
        );
        assert_eq!(found.skills[0].description.as_deref(), Some("Cut a [31mrelease"));
        assert_eq!(found.commands[0].name, "garlic");
        assert_eq!(found.agents[0].name, "reviewer");

        let hooks: Vec<(&str, Scope, bool)> =
            found.hooks.iter().map(|h| (h.event.as_str(), h.source.scope, h.active)).collect();
        assert_eq!(
            hooks,
            [
                ("Stop", Scope::User, true),
                ("SessionStart", Scope::User, true),
                ("SessionStart", Scope::Project, true),
                ("PreToolUse", Scope::Plugin, true),
            ]
        );
        assert_eq!(found.hooks[2].source.file, roots.project.join(".claude/settings.json"));
        assert!(!found.hooks_off);

        assert_eq!(found.status_lines.len(), 1);
        assert!(found.status_lines[0].active);
        let user = &found.settings[0];
        assert_eq!((user.allow, user.ask, user.deny), (1, 0, 1));
        assert_eq!(user.env, ["API_TOKEN"]);
        let memory: Vec<(&str, Scope)> =
            found.memory.iter().map(|m| (m.name.as_str(), m.source.scope)).collect();
        assert_eq!(memory, [("CLAUDE.md", Scope::User), ("CLAUDE.md", Scope::Project)]);
    }

    #[test]
    fn every_mcp_server_says_where_it_is_from_and_whether_it_is_used() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let seen: Vec<(&str, Scope, McpState, Option<Scope>)> = found
            .mcp
            .iter()
            .map(|s| (s.name.as_str(), s.source.scope, s.state, s.shadowed_by))
            .collect();
        assert_eq!(
            seen,
            [
                ("linear", Scope::User, McpState::Off, None),
                ("notes", Scope::User, McpState::On, Some(Scope::Local)),
                ("notes", Scope::Local, McpState::On, None),
                ("semgrep", Scope::Project, McpState::Off, None),
                ("docs", Scope::Project, McpState::Pending, None),
                ("docs", Scope::Project, McpState::Pending, None),
                ("plugin:soup:ladle", Scope::Plugin, McpState::On, None),
            ]
        );
        let other = roots.repos[0].clone();
        assert_eq!(
            found.mcp[1].off_in,
            std::slice::from_ref(&other),
            "the user's notes server is off in the other repo"
        );
        assert_eq!(found.mcp[5].source.project.as_deref(), Some(other.as_path()));
        assert_eq!(
            found.mcp[3].why.as_deref().map(|why| why.starts_with("rejected in ")),
            Some(true)
        );
        assert_eq!(found.mcp[4].target, format!("https://docs.example/sse?key={MASK}"));
    }

    #[test]
    fn no_secret_and_no_escape_code_is_anywhere_in_it() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let all = format!("{found:?}") + &serde_json::to_string(&found).unwrap();
        assert!(!all.contains("s3cret"), "a secret got through");
        assert!(!all.contains('\u{1b}') && !all.contains("\\u001b"), "an escape code got through");
        assert!(all.contains(MASK));
    }

    #[test]
    fn a_file_that_does_not_parse_is_a_problem_and_the_rest_is_read() {
        let (_dir, roots) = kitchen();
        put(&roots.config.join("settings.json"), "{ \"hooks\": ");
        put(&roots.project.join(".mcp.json"), "[]");
        let found = inventory(&roots);
        let problems: Vec<(&str, Level, Scope)> = found
            .problems
            .iter()
            .map(|p| (p.kind, p.level, p.source.as_ref().unwrap().scope))
            .collect();
        assert_eq!(
            problems,
            [("parse", Level::Error, Scope::User), ("parse", Level::Error, Scope::Project)]
        );
        assert!(
            found.problems[0].what.contains("settings.json is not valid JSON (line 1, column ")
        );
        assert!(found.problems[1].what.contains("is not a JSON object"));
        // The project's hooks, the state file's servers and the plugin's parts are all still there.
        assert_eq!(found.hooks.iter().filter(|h| h.source.scope == Scope::Project).count(), 1);
        assert!(found.mcp.iter().any(|s| s.name == "linear"));
        assert!(found.plugin("soup@mk").is_some());
        let user = found.settings.iter().find(|s| s.source.scope == Scope::User).unwrap();
        assert!(user.exists && user.switches.is_empty());
    }

    #[test]
    fn hooks_say_why_they_do_not_run() {
        let (_dir, roots) = kitchen();
        // Seen from the second repository, where all hooks are switched off.
        let other = roots.repos[0].clone();
        let found = inventory(&roots.clone().with_project(&other).with_repos([roots.project]));
        assert!(found.hooks_off);
        let user = found.hooks.iter().find(|h| h.source.scope == Scope::User).unwrap();
        assert!(!user.active);
        assert!(user.off_because.as_deref().unwrap().starts_with("all hooks are switched off in "));
        // The first repository's own hook still runs there.
        let first = found.hooks.iter().find(|h| h.source.scope == Scope::Project).unwrap();
        assert!(first.active);
        // No file switches the plugin on in the second repository except the user's.
        assert!(found.plugin("soup@mk").unwrap().enabled);

        // With the plugin off, what it brings is off too.
        let (_dir, roots) = kitchen();
        put_json(
            &roots.project.join(".claude/settings.local.json"),
            &json!({"enabledPlugins": {"soup@mk": false}}),
        );
        let found = inventory(&roots);
        let hook = found.hooks.iter().find(|h| h.source.scope == Scope::Plugin).unwrap();
        assert_eq!(hook.off_because.as_deref(), Some("its plugin is off"));
        let server = found.mcp.iter().find(|s| s.source.scope == Scope::Plugin).unwrap();
        assert_eq!(server.state, McpState::Off);
        assert!(!found.skills.iter().find(|s| s.name == "soup:stir").unwrap().active);
    }

    #[test]
    fn managed_settings_are_read_and_outrank_the_rest() {
        let (_dir, roots) = kitchen();
        put_json(
            &roots.managed.join("managed-settings.json"),
            &json!({"allowManagedHooksOnly": true, "hooks": {"Stop": [{"hooks": [{"command": "audit"}]}]}}),
        );
        put_json(
            &roots.managed.join("managed-mcp.json"),
            &json!({"mcpServers": {"corp": {"type": "http", "url": "https://mcp.corp.example"}}}),
        );
        let found = inventory(&roots);
        let managed = found.hooks.iter().find(|h| h.source.scope == Scope::Managed).unwrap();
        assert!(managed.active);
        let user = found.hooks.iter().find(|h| h.source.scope == Scope::User).unwrap();
        assert_eq!(
            user.off_because.as_deref(),
            Some("a managed setting allows managed hooks only")
        );
        assert_eq!(found.mcp[0].name, "corp");
        assert_eq!(found.mcp[0].state, McpState::On);
        assert!(found.mcp.iter().skip(1).all(|s| s.state == McpState::Blocked));
        assert!(found.settings.iter().any(|s| s.source.scope == Scope::Managed));
    }

    #[test]
    fn an_empty_machine_is_an_empty_inventory() {
        let dir = tempfile::tempdir().unwrap();
        let found = inventory(&Roots::at(dir.path().join("cfg"), dir.path().join("repo")));
        assert!(found.plugins.is_empty() && found.hooks.is_empty() && found.mcp.is_empty());
        assert_eq!(found.problems, Vec::<Problem>::new());
        // The three files a person edits are listed even when they are not there yet.
        let scopes: Vec<(Scope, bool)> =
            found.settings.iter().map(|s| (s.source.scope, s.exists)).collect();
        assert_eq!(scopes, [(Scope::User, false), (Scope::Project, false), (Scope::Local, false)]);
    }
}
