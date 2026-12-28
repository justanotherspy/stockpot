//! Plugins and marketplaces: what is installed, what each settings file
//! switches on, what is synced from the account, and what each plugin
//! brings, counted from its files. No plugin's code is run to find out.

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

use serde_json::Value;
use shuck_core::plain::one_line;

use super::{
    hooks, items, mcp,
    settings::{Loaded, unreadable},
};
use crate::{
    mask,
    model::{
        Brings, Hook, Install, Marketplace, McpServer, Origin, Plugin, Problem, Scope, Source,
        Switch, decide,
    },
    read::{self, clip},
    roots::Roots,
};

/// The longest description kept for a plugin.
const MAX_DESCRIPTION: usize = 300;

/// One plugin's files, and the parts of it that are read whole.
#[derive(Debug)]
pub(crate) struct Parts {
    /// The plugin, by id.
    pub id: String,
    /// The plugin's own name, which its skills and servers carry.
    pub name: String,
    /// Where its files are.
    pub dir: PathBuf,
    /// Its hooks.
    pub hooks: Vec<Hook>,
    /// Its MCP servers.
    pub mcp: Vec<McpServer>,
}

/// Everything found about plugins.
#[derive(Debug, Default)]
pub(crate) struct Found {
    /// The plugins, in id order.
    pub plugins: Vec<Plugin>,
    /// The marketplaces, in name order.
    pub marketplaces: Vec<Marketplace>,
    /// The files of every plugin that has some here.
    pub parts: Vec<Parts>,
    /// Files that could not be read.
    pub problems: Vec<Problem>,
}

/// What is known about one plugin before its files are looked at.
#[derive(Debug, Default)]
struct Known {
    installs: Vec<Install>,
    switches: Vec<Switch>,
    synced: Option<Synced>,
}

/// A plugin synced from the account.
#[derive(Debug)]
struct Synced {
    dir: PathBuf,
    description: Option<String>,
    version: Option<String>,
}

/// Reads the plugin records and every plugin's files.
pub(crate) fn find(roots: &Roots, loaded: &Loaded) -> Found {
    let mut found = Found::default();
    let folder = roots.config.join("plugins");
    let mut known: BTreeMap<String, Known> = BTreeMap::new();

    let record = folder.join("installed_plugins.json");
    match read::object(&record) {
        Ok(doc) => {
            let plugins =
                doc.as_ref().and_then(|doc| doc.get("plugins")).and_then(Value::as_object);
            for (id, installs) in plugins.into_iter().flatten() {
                let installs = installs.as_array().into_iter().flatten().map(install).collect();
                known.entry(one_line(id)).or_default().installs = installs;
            }
        }
        Err(why) => found.problems.push(unreadable(Source::user(record), &why)),
    }
    for file in &loaded.files {
        let switches = file.at("/enabledPlugins").and_then(Value::as_object);
        for (id, on) in switches.into_iter().flatten() {
            if let Some(on) = on.as_bool() {
                let switch = Switch { source: file.source.clone(), on };
                known.entry(one_line(id)).or_default().switches.push(switch);
            }
        }
    }
    for (name, synced) in synced(&folder.join("synced")) {
        known.entry(format!("{name}@synced")).or_default().synced = Some(synced);
    }

    for (id, known) in known {
        let (plugin, parts) = plugin(id, known, roots);
        found.plugins.push(plugin);
        found.parts.extend(parts);
    }
    found.marketplaces = marketplaces(&folder, loaded, &found.plugins, &mut found.problems);
    found
}

/// One record of `installed_plugins.json`.
fn install(record: &Value) -> Install {
    let text = |key: &str| record.get(key).and_then(Value::as_str).map(one_line);
    let path = record.get("installPath").and_then(Value::as_str).map(PathBuf::from);
    Install {
        scope: match record.get("scope").and_then(Value::as_str) {
            Some("project") => Scope::Project,
            Some("local") => Scope::Local,
            Some("managed") => Scope::Managed,
            _ => Scope::User,
        },
        project: record.get("projectPath").and_then(Value::as_str).map(PathBuf::from),
        version: text("version"),
        missing: path.as_ref().is_some_and(|path| !path.is_dir()),
        path,
        installed_at: text("installedAt"),
        last_updated: text("lastUpdated"),
    }
}

/// The plugins synced from the account: each a folder with a manifest of
/// its own, described once more in the sync's list.
fn synced(folder: &Path) -> Vec<(String, Synced)> {
    let mut found = Vec::new();
    for sync in read::folders(folder) {
        let listed = read::object(&sync.join("manifest.json")).ok().flatten();
        let listed: Vec<&Value> = listed
            .as_ref()
            .and_then(|doc| doc.get("plugins"))
            .and_then(Value::as_array)
            .map(|plugins| plugins.iter().collect())
            .unwrap_or_default();
        for dir in read::folders(&sync) {
            let Some(manifest) = manifest(&dir) else { continue };
            let text = |doc: &Value, key: &str| doc.get(key).and_then(Value::as_str).map(one_line);
            let Some(name) = text(&manifest, "name") else { continue };
            // The sync's list knows the plugin by an id its folder's note carries.
            let mut note = dir.clone().into_os_string();
            note.push(".meta.json");
            let server_id = read::object(Path::new(&note)).ok().flatten();
            let server_id = server_id.as_ref().and_then(|note| note.get("server_plugin_id"));
            let entry = listed
                .iter()
                .find(|entry| server_id.is_some() && entry.get("pluginId") == server_id);
            let either = |key: &str| text(&manifest, key).or_else(|| text(entry?, key));
            let synced = Synced {
                description: either("description").map(|text| clip(&text, MAX_DESCRIPTION)),
                version: either("version"),
                dir,
            };
            found.push((name, synced));
        }
    }
    found
}

/// A plugin's own manifest.
fn manifest(dir: &Path) -> Option<Value> {
    read::object(&dir.join(".claude-plugin").join("plugin.json")).ok().flatten()
}

/// One plugin, and its files when they are here.
fn plugin(id: String, known: Known, roots: &Roots) -> (Plugin, Option<Parts>) {
    let (name, marketplace) = id.rsplit_once('@').unwrap_or((id.as_str(), ""));
    let (name, marketplace) = (name.to_owned(), marketplace.to_owned());
    let origin = match (marketplace.as_str(), &known.synced) {
        (_, Some(_)) | ("synced", _) => Origin::Synced,
        ("builtin", _) => Origin::Builtin,
        ("", _) => Origin::Other,
        _ => Origin::Marketplace,
    };
    // The files of the install that counts in the main project, else of any.
    let dir = known.synced.as_ref().map(|synced| synced.dir.clone()).or_else(|| {
        let here =
            |install: &&Install| install.project.as_deref().is_none_or(|p| p == roots.project);
        let usable = |install: &&Install| !install.missing && install.path.is_some();
        known
            .installs
            .iter()
            .filter(usable)
            .find(here)
            .or_else(|| known.installs.iter().find(usable))
            .and_then(|install| install.path.clone())
    });
    let own = dir.as_deref().and_then(manifest);
    let text = |key: &str| own.as_ref()?.get(key)?.as_str().map(one_line);
    let parts = dir.map(|dir| parts(&id, &name, dir, own.as_ref()));
    let brings = parts.as_ref().map_or_else(Brings::default, |parts| brings(parts, own.as_ref()));
    let (enabled, decided_by) = decide(&known.switches, &roots.project, origin);
    let synced = known.synced.as_ref();
    let plugin = Plugin {
        version: text("version")
            .or_else(|| synced?.version.clone())
            .or_else(|| known.installs.iter().find_map(|install| install.version.clone())),
        description: text("description")
            .map(|text| clip(&text, MAX_DESCRIPTION))
            .or_else(|| synced?.description.clone()),
        id,
        name,
        marketplace,
        origin,
        installs: known.installs,
        switches: known.switches,
        enabled,
        decided_by,
        brings,
    };
    (plugin, parts)
}

/// The hooks and MCP servers in a plugin's folder.
fn parts(id: &str, name: &str, dir: PathBuf, own: Option<&Value>) -> Parts {
    // A manifest may hold its hooks or servers itself, or name another file for them.
    let named = |key: &str, default: &str| -> Option<(PathBuf, Value)> {
        match own.and_then(|own| own.get(key)) {
            Some(Value::Object(inline)) => {
                let file = dir.join(".claude-plugin").join("plugin.json");
                Some((file, Value::Object(inline.clone())))
            }
            Some(Value::String(path)) => {
                let file = dir.join(inside(path)?);
                Some((file.clone(), read::object(&file).ok()??))
            }
            _ => {
                let file = dir.join(default);
                Some((file.clone(), read::object(&file).ok()??))
            }
        }
    };
    let hooks = named("hooks", "hooks/hooks.json")
        .map(|(file, doc)| {
            // The file wraps its events in `hooks`; a manifest's own object is the events.
            let events = doc.get("hooks").filter(|inner| inner.is_object()).unwrap_or(&doc);
            hooks::in_object(events, &Source::plugin(file, id), "/hooks")
        })
        .unwrap_or_default();
    let mcp = named("mcpServers", ".mcp.json")
        .map(|(file, doc)| {
            let servers = doc.get("mcpServers").filter(|inner| inner.is_object()).unwrap_or(&doc);
            mcp::in_map(Some(servers), &Source::plugin(file, id), &format!("plugin:{name}:"))
        })
        .unwrap_or_default();
    Parts { id: id.to_owned(), name: name.to_owned(), dir, hooks, mcp }
}

/// A path a manifest names, when it stays inside the plugin's folder.
fn inside(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    path.components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        .then(|| path.to_path_buf())
}

/// What a plugin brings, counted.
fn brings(parts: &Parts, own: Option<&Value>) -> Brings {
    let (skills, commands, agents) = items::count(&parts.dir);
    let length = |value: Option<&Value>| match value {
        Some(Value::Array(list)) => list.len(),
        Some(Value::Object(map)) => map.len(),
        _ => 0,
    };
    let hooks_file = read::object(&parts.dir.join("hooks").join("hooks.json")).ok().flatten();
    let modules = length(hooks_file.as_ref().and_then(|doc| doc.get("modules")))
        .max(length(own.and_then(|own| own.get("modules"))));
    let monitors = read::json(&parts.dir.join("monitors").join("monitors.json")).ok().flatten();
    Brings {
        skills,
        commands,
        agents,
        hooks: parts.hooks.len(),
        modules,
        mcp_servers: parts.mcp.len(),
        monitors: length(monitors.as_ref()),
        output_styles: read::files_ending(&parts.dir.join("output-styles"), ".md").len(),
    }
}

/// The marketplaces Claude Code has fetched, and the ones a settings file names.
fn marketplaces(
    folder: &Path,
    loaded: &Loaded,
    plugins: &[Plugin],
    problems: &mut Vec<Problem>,
) -> Vec<Marketplace> {
    let mut found: BTreeMap<String, Marketplace> = BTreeMap::new();
    let blank = |name: &str| Marketplace {
        name: name.to_owned(),
        kind: String::new(),
        location: String::new(),
        declared: Vec::new(),
        known: false,
        last_updated: None,
        auto_update: None,
        plugins: Vec::new(),
        offers: Vec::new(),
    };
    let record = folder.join("known_marketplaces.json");
    match read::object(&record) {
        Ok(doc) => {
            for (name, entry) in doc.as_ref().and_then(Value::as_object).into_iter().flatten() {
                let name = one_line(name);
                let market = found.entry(name.clone()).or_insert_with(|| blank(&name));
                (market.kind, market.location) = place(entry.get("source"));
                market.known = true;
                market.last_updated =
                    entry.get("lastUpdated").and_then(Value::as_str).map(one_line);
                market.auto_update = entry.get("autoUpdate").and_then(Value::as_bool);
                // Its list, where Claude Code keeps what it fetched. Only read.
                let kept = entry
                    .get("installLocation")
                    .and_then(Value::as_str)
                    .map_or_else(|| folder.join("marketplaces").join(&name), PathBuf::from);
                market.offers = offers(&kept);
            }
        }
        Err(why) => problems.push(unreadable(Source::user(record), &why)),
    }
    for file in &loaded.files {
        let named = file.at("/extraKnownMarketplaces").and_then(Value::as_object);
        for (name, entry) in named.into_iter().flatten() {
            let name = one_line(name);
            let market = found.entry(name.clone()).or_insert_with(|| blank(&name));
            if market.kind.is_empty() {
                (market.kind, market.location) = place(entry.get("source"));
            }
            market.auto_update = market.auto_update.or_else(|| entry.get("autoUpdate")?.as_bool());
            market.declared.push(file.source.clone());
        }
    }
    for plugin in plugins.iter().filter(|plugin| !plugin.installs.is_empty()) {
        if let Some(market) = found.get_mut(&plugin.marketplace) {
            market.plugins.push(plugin.id.clone());
        }
    }
    found.into_values().collect()
}

/// The names of the plugins a fetched marketplace lists, in name order.
/// A list that is not there or does not parse offers nothing.
fn offers(kept: &Path) -> Vec<String> {
    let list = read::object(&kept.join(".claude-plugin/marketplace.json")).ok().flatten();
    let mut names: Vec<String> = list
        .as_ref()
        .and_then(|list| list.get("plugins")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(|plugin| plugin.get("name")?.as_str())
        .map(one_line)
        .filter(|name| !name.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The kind of a marketplace's source and where it is, safe to show.
fn place(source: Option<&Value>) -> (String, String) {
    let text = |key: &str| source?.get(key)?.as_str().map(one_line);
    let kind = text("source").unwrap_or_else(|| "unknown".to_owned());
    let location = text("repo")
        .or_else(|| text("url").map(|url| mask::url(&url)))
        .or_else(|| text("path"))
        .unwrap_or_default();
    (kind, location)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::gather::settings::load;

    fn write(path: &Path, value: &Value) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
    }

    /// A config root with one installed plugin that brings one of everything.
    fn kitchen() -> (tempfile::TempDir, Roots) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("cfg");
        let repo = dir.path().join("repo");
        let plugin = cfg.join("plugins/cache/mk/soup/1.2.0");
        write(
            &cfg.join("plugins/installed_plugins.json"),
            &json!({"version": 2, "plugins": {
                "soup@mk": [{"scope": "user", "installPath": plugin, "version": "1.2.0",
                             "installedAt": "2026-01-01T00:00:00Z", "lastUpdated": "2026-02-01T00:00:00Z"}],
                "gone@mk": [{"scope": "project", "projectPath": repo, "installPath": cfg.join("nowhere"), "version": "0.1.0"}]
            }}),
        );
        write(
            &cfg.join("plugins/known_marketplaces.json"),
            &json!({"mk": {"source": {"source": "github", "repo": "cook/mk"}, "lastUpdated": "2026-03-01T00:00:00Z"}}),
        );
        write(
            &plugin.join(".claude-plugin/plugin.json"),
            &json!({"name": "soup", "version": "1.2.0", "description": "Hot \u{1b}[31msoup"}),
        );
        write(
            &plugin.join("hooks/hooks.json"),
            &json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "${CLAUDE_PLUGIN_ROOT}/stop.sh"}]}]}}),
        );
        write(
            &plugin.join(".mcp.json"),
            &json!({"mcpServers": {"ladle": {"command": "ladle", "env": {"LADLE_KEY": "s3cret"}}}}),
        );
        write(
            &plugin.join("monitors/monitors.json"),
            &json!([{"name": "watch", "command": "soup watch"}]),
        );
        std::fs::create_dir_all(plugin.join("skills/stir")).unwrap();
        std::fs::write(plugin.join("skills/stir/SKILL.md"), "---\nname: stir\n---\n").unwrap();
        std::fs::create_dir_all(plugin.join("commands")).unwrap();
        std::fs::write(plugin.join("commands/taste.md"), "Taste it.\n").unwrap();
        write(
            &cfg.join("settings.json"),
            &json!({"enabledPlugins": {"soup@mk": true, "ghost@mk": true, "cc-plugin-privacy@builtin": false},
                    "extraKnownMarketplaces": {"mk": {"source": {"source": "github", "repo": "cook/mk"}},
                                               "side": {"source": {"source": "git", "url": "https://cook:pw@git.example/side.git"}}}}),
        );
        write(
            &repo.join(".claude/settings.local.json"),
            &json!({"enabledPlugins": {"soup@mk": false}}),
        );
        let roots = Roots::at(cfg, repo);
        (dir, roots)
    }

    #[test]
    fn a_plugin_is_what_the_records_the_switches_and_its_files_say() {
        let (_dir, roots) = kitchen();
        let found = find(&roots, &load(&roots));
        assert!(found.problems.is_empty(), "{:?}", found.problems);
        let ids: Vec<&str> = found.plugins.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["cc-plugin-privacy@builtin", "ghost@mk", "gone@mk", "soup@mk"]);
        let soup = &found.plugins[3];
        assert_eq!((soup.name.as_str(), soup.marketplace.as_str()), ("soup", "mk"));
        assert_eq!(soup.origin, Origin::Marketplace);
        assert_eq!(soup.version.as_deref(), Some("1.2.0"));
        assert_eq!(soup.description.as_deref(), Some("Hot [31msoup"));
        assert!(soup.installed());
        assert_eq!(
            soup.brings,
            Brings {
                skills: 1,
                commands: 1,
                hooks: 1,
                mcp_servers: 1,
                monitors: 1,
                ..Brings::default()
            }
        );
        assert!(soup.brings.runs_code());
        assert_eq!(soup.brings.code_in_words(), "1 hook, 1 MCP server, 1 monitor");
        // The local settings of the main project say off, and they outweigh the user's.
        assert!(!soup.enabled);
        assert_eq!(soup.decided_by, Some(Scope::Local));
        assert!(soup.enabled_in(Path::new("/another/repo")));
        // Switched on and never installed.
        let ghost = &found.plugins[1];
        assert!(ghost.enabled && !ghost.installed());
        // Installed on paper only.
        let gone = &found.plugins[2];
        assert!(gone.installs[0].missing);
        assert_eq!(gone.installs[0].scope, Scope::Project);
        assert!(!gone.enabled, "a marketplace plugin nobody switched on is off");
        let builtin = &found.plugins[0];
        assert_eq!(builtin.origin, Origin::Builtin);
        assert!(builtin.installed() && !builtin.enabled);
    }

    #[test]
    fn a_plugins_hooks_and_servers_are_read_and_its_secrets_are_not_kept() {
        let (_dir, roots) = kitchen();
        let found = find(&roots, &load(&roots));
        assert_eq!(found.parts.len(), 1);
        let parts = &found.parts[0];
        assert_eq!(parts.id, "soup@mk");
        assert_eq!(parts.hooks[0].source.plugin.as_deref(), Some("soup@mk"));
        assert_eq!(parts.hooks[0].pointer, "/hooks/Stop/0/hooks/0");
        assert_eq!(parts.mcp[0].name, "plugin:soup:ladle");
        assert!(!format!("{found:?}").contains("s3cret"));
    }

    #[test]
    fn marketplaces_come_from_the_record_and_from_settings() {
        let (_dir, roots) = kitchen();
        let found = find(&roots, &load(&roots));
        let names: Vec<&str> = found.marketplaces.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["mk", "side"]);
        let (mk, side) = (&found.marketplaces[0], &found.marketplaces[1]);
        assert!(mk.known);
        assert_eq!((mk.kind.as_str(), mk.location.as_str()), ("github", "cook/mk"));
        assert_eq!(mk.plugins, ["gone@mk", "soup@mk"]);
        assert_eq!(mk.declared.len(), 1);
        assert!(mk.offers.is_empty(), "its list is not on this machine");
        assert!(!side.known, "named in settings, never fetched");
        assert_eq!(side.location, format!("https://{}@git.example/side.git", mask::MASK));
    }

    #[test]
    fn a_fetched_marketplace_says_what_it_offers() {
        let (_dir, roots) = kitchen();
        let kept = roots.config.join("plugins/marketplaces/mk");
        write(
            &kept.join(".claude-plugin/marketplace.json"),
            &json!({"name": "mk", "plugins": [
                {"name": "soup", "source": "./soup"},
                {"name": "bread\u{1b}[31m", "source": "./bread"},
                {"source": "./nameless"},
                {"name": "soup", "source": "./again"},
            ]}),
        );
        let found = find(&roots, &load(&roots));
        assert_eq!(found.marketplaces[0].offers, ["bread[31m", "soup"], "plain, once each");
        // A list that does not parse offers nothing, and breaks nothing.
        std::fs::write(kept.join(".claude-plugin/marketplace.json"), "{ nope").unwrap();
        assert!(find(&roots, &load(&roots)).marketplaces[0].offers.is_empty());
    }

    #[test]
    fn a_synced_plugin_is_found_in_its_folder_and_is_on_unless_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("cfg");
        let sync = cfg.join("plugins/synced/aaaa_bbbb");
        write(
            &sync.join("manifest.json"),
            &json!({"plugins": [{"pluginId": "plugin_01", "name": "design", "description": "From the list", "version": "0007"}]}),
        );
        write(&sync.join("0001/.claude-plugin/plugin.json"), &json!({"name": "design"}));
        write(&sync.join("0001.meta.json"), &json!({"server_plugin_id": "plugin_01"}));
        write(
            &sync.join("named/.claude-plugin/plugin.json"),
            &json!({"name": "data", "description": "Its own words", "version": "2"}),
        );
        write(&cfg.join("settings.json"), &json!({"enabledPlugins": {"data@synced": false}}));
        let roots = Roots::at(cfg, dir.path().join("repo"));
        let found = find(&roots, &load(&roots));
        let (data, design) = (&found.plugins[0], &found.plugins[1]);
        assert_eq!((design.id.as_str(), design.origin), ("design@synced", Origin::Synced));
        assert_eq!(design.description.as_deref(), Some("From the list"));
        assert_eq!(design.version.as_deref(), Some("0007"));
        assert!(design.enabled && design.decided_by.is_none());
        assert_eq!(data.description.as_deref(), Some("Its own words"));
        assert!(!data.enabled);
    }

    #[test]
    fn a_record_that_does_not_parse_is_a_problem_and_the_rest_is_still_read() {
        let (_dir, roots) = kitchen();
        std::fs::write(roots.config.join("plugins/installed_plugins.json"), "{ nope").unwrap();
        let found = find(&roots, &load(&roots));
        assert_eq!(found.problems.len(), 1);
        assert_eq!(found.problems[0].kind, "parse");
        assert!(found.problems[0].what.contains("installed_plugins.json"));
        // The switches in the settings still name the plugins.
        assert!(found.plugins.iter().any(|p| p.id == "soup@mk" && !p.installed()));
        assert_eq!(found.marketplaces.len(), 2);
    }

    #[test]
    fn a_manifest_cannot_point_outside_its_plugin() {
        assert_eq!(inside("./hooks/extra.json"), Some(PathBuf::from("./hooks/extra.json")));
        assert_eq!(inside("../../etc/passwd"), None);
        assert_eq!(inside("/etc/passwd"), None);
    }
}
