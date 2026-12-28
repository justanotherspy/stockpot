//! MCP servers: what a `mcpServers` map defines, with every secret masked
//! on the way in, and whether each one is used in a repository. None of
//! them is ever started to find out.

use std::path::Path;

use serde_json::Value;
use shuck_core::plain::one_line;

use super::settings::{Loaded, shown, strings};
use crate::{
    mask::{self, MASK},
    model::{Masked, McpKind, McpServer, McpState, Scope, Source},
};

/// Every server in a `mcpServers` map.
pub(crate) fn in_map(servers: Option<&Value>, source: &Source, prefix: &str) -> Vec<McpServer> {
    servers
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, definition)| definition.is_object())
        .map(|(name, definition)| server(&format!("{prefix}{name}"), definition, source.clone()))
        .collect()
}

/// One server as its definition describes it. It counts as on until the
/// lists that switch servers off have been looked at.
fn server(name: &str, definition: &Value, source: Source) -> McpServer {
    let text = |key: &str| definition.get(key).and_then(Value::as_str);
    let kind = match (text("type"), text("command"), text("url")) {
        (Some("stdio"), ..) | (None, Some(_), _) => McpKind::Stdio,
        (Some("http" | "streamable-http"), ..) | (None, None, Some(_)) => McpKind::Http,
        (Some("sse"), ..) => McpKind::Sse,
        _ => McpKind::Other,
    };
    let args: Vec<String> = definition
        .get("args")
        .and_then(Value::as_array)
        .map(|args| args.iter().filter_map(Value::as_str).map(one_line).collect())
        .unwrap_or_default();
    let target = match kind {
        McpKind::Stdio => mask::command_line(&one_line(text("command").unwrap_or_default()), &args),
        McpKind::Http | McpKind::Sse => mask::url(&one_line(text("url").unwrap_or_default())),
        McpKind::Other => one_line(text("type").unwrap_or("unknown")),
    };
    McpServer {
        name: one_line(name),
        kind,
        target,
        env: masked(definition.get("env")),
        headers: masked(definition.get("headers")),
        source,
        state: McpState::On,
        why: None,
        off_in: Vec::new(),
        shadowed_by: None,
    }
}

/// The names in an `env` or `headers` block, each with its value masked.
fn masked(block: Option<&Value>) -> Vec<Masked> {
    block
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(name, value)| Masked {
            name: one_line(name),
            value: value
                .as_str()
                .map_or_else(|| MASK.to_owned(), |text| mask::value(&one_line(text))),
        })
        .collect()
}

/// The lists that switch servers on and off in one repository.
#[derive(Debug, Default)]
pub(crate) struct Lists {
    /// `.mcp.json` servers somebody said no to, with the file that says so.
    pub rejected: Vec<(String, String)>,
    /// `.mcp.json` servers somebody said yes to.
    pub approved: Vec<String>,
    /// Whether every `.mcp.json` server is approved.
    pub approve_all: bool,
    /// Servers of any kind switched off for the repository.
    pub off: Vec<String>,
}

/// Reads the lists for a repository: from the settings files that count
/// there, and from what the state file keeps for it.
pub(crate) fn lists(loaded: &Loaded, project: &Path, state_file: &Path) -> Lists {
    let mut lists = Lists::default();
    for file in loaded.for_project(project) {
        let place = shown(&file.source.file);
        lists.rejected.extend(
            strings(file.doc.as_ref(), "/disabledMcpjsonServers")
                .into_iter()
                .map(|n| (n, place.clone())),
        );
        lists.approved.extend(strings(file.doc.as_ref(), "/enabledMcpjsonServers"));
    }
    lists.approve_all = loaded
        .effective(project, |file| file.at("/enableAllProjectMcpServers")?.as_bool())
        .is_some_and(|(all, _)| all);
    let state = loaded.state_of(project);
    let place = shown(state_file);
    lists
        .rejected
        .extend(strings(state, "/disabledMcpjsonServers").into_iter().map(|n| (n, place.clone())));
    lists.approved.extend(strings(state, "/enabledMcpjsonServers"));
    lists.off = strings(state, "/disabledMcpServers");
    lists
}

/// Whether a server is used in the repository these lists are for, and a
/// sentence about it when it is not simply on.
pub(crate) fn state(
    server: &McpServer,
    lists: &Lists,
    plugin_on: bool,
) -> (McpState, Option<String>) {
    let name = &server.name;
    if server.source.scope == Scope::Plugin && !plugin_on {
        return (McpState::Off, Some("its plugin is off".to_owned()));
    }
    if lists.off.contains(name) {
        return (McpState::Off, Some("switched off for this project".to_owned()));
    }
    if server.source.scope != Scope::Project {
        return (McpState::On, None);
    }
    if let Some((_, file)) = lists.rejected.iter().find(|(rejected, _)| rejected == name) {
        return (McpState::Off, Some(format!("rejected in {file}")));
    }
    if lists.approve_all || lists.approved.contains(name) {
        return (McpState::On, None);
    }
    (
        McpState::Pending,
        Some("from the shared .mcp.json: Claude Code asks before it uses it here".to_owned()),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn defined() -> Value {
        json!({
            "linear": {"type": "http", "url": "https://mcp.linear.app/mcp?team=soup",
                       "headers": {"Authorization": "Bearer ${LINEAR_API_KEY}"}},
            "semgrep": {"command": "uvx", "args": ["semgrep-mcp", "--token", "s3cret"],
                        "env": {"SEMGREP_APP_TOKEN": "abcdef", "DEBUG": 1}},
            "feed": {"type": "sse", "url": "https://cook:pw@feed.example/sse"},
            "odd": {"type": "carrier-pigeon"},
            "broken": "not an object"
        })
    }

    #[test]
    fn a_server_is_listed_without_any_of_its_secrets() {
        let found = in_map(Some(&defined()), &Source::user("/cfg/.claude.json"), "");
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["linear", "semgrep", "feed", "odd"]);
        let (linear, semgrep, feed, odd) = (&found[0], &found[1], &found[2], &found[3]);
        assert_eq!(linear.kind, McpKind::Http);
        assert_eq!(linear.target, format!("https://mcp.linear.app/mcp?team={MASK}"));
        assert_eq!(linear.headers[0].value, "Bearer ${LINEAR_API_KEY}");
        assert_eq!(semgrep.kind, McpKind::Stdio);
        assert_eq!(semgrep.target, format!("uvx semgrep-mcp --token {MASK}"));
        assert_eq!(
            semgrep.env.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            ["SEMGREP_APP_TOKEN", "DEBUG"]
        );
        assert!(semgrep.env.iter().all(|e| e.value == MASK));
        assert_eq!(feed.kind, McpKind::Sse);
        assert_eq!(feed.target, format!("https://{MASK}@feed.example/sse"));
        assert_eq!(odd.kind, McpKind::Other);
        let all = format!("{found:?}") + &serde_json::to_string(&found).unwrap();
        for secret in ["s3cret", "abcdef", "cook:pw", "soup"] {
            assert!(!all.contains(secret), "{secret} leaked: {all}");
        }
    }

    #[test]
    fn a_shared_server_waits_until_someone_says_yes() {
        let project = Source::of(Scope::Project, "/repo/.mcp.json", Path::new("/repo"));
        let server = &in_map(Some(&json!({"linear": {"command": "x"}})), &project, "")[0];
        assert_eq!(state(server, &Lists::default(), true).0, McpState::Pending);
        let approved = Lists { approved: vec!["linear".to_owned()], ..Lists::default() };
        assert_eq!(state(server, &approved, true), (McpState::On, None));
        let all = Lists { approve_all: true, ..Lists::default() };
        assert_eq!(state(server, &all, true), (McpState::On, None));
        // A no beats a yes.
        let both = Lists {
            approved: vec!["linear".to_owned()],
            rejected: vec![("linear".to_owned(), "/repo/.claude/settings.local.json".to_owned())],
            ..Lists::default()
        };
        let (is, why) = state(server, &both, true);
        assert_eq!(is, McpState::Off);
        assert_eq!(why.as_deref(), Some("rejected in /repo/.claude/settings.local.json"));
    }

    #[test]
    fn a_server_of_ones_own_is_on_until_it_is_switched_off_for_the_project() {
        let server = &in_map(Some(&json!({"mine": {"command": "x"}})), &Source::user("/s"), "")[0];
        assert_eq!(state(server, &Lists::default(), true), (McpState::On, None));
        let off = Lists { off: vec!["mine".to_owned()], ..Lists::default() };
        assert_eq!(state(server, &off, true).0, McpState::Off);
        let plugin = &in_map(
            Some(&json!({"srv": {"command": "x"}})),
            &Source::plugin("/p/.mcp.json", "hey@37signals"),
            "plugin:hey:",
        )[0];
        assert_eq!(plugin.name, "plugin:hey:srv");
        assert_eq!(state(plugin, &Lists::default(), false).0, McpState::Off);
        assert_eq!(state(plugin, &Lists::default(), true).0, McpState::On);
    }
}
