//! Install/update garlic hooks in `~/.claude/settings.json`.

use std::fs;
use std::io;
use std::path::Path;

use serde_json::{json, Map, Value};

use crate::files::write_atomic;
use crate::paths::ClaudePaths;

pub const GARLIC_COMMAND: &str = "---\ndescription: Show accumulated active coding time today\nargument-hint: \"[status|status --week|status --month|ignore]\"\nallowed-tools: Bash(garlic:*)\n---\nRun `garlic $ARGUMENTS` (or `garlic status` if no arg) and show the output to me.\n";

/// The marketplace garlic's plugin is published through.
pub const MARKETPLACE: &str = "justanotherspy/claude-plugins";
/// The plugin's id once that marketplace is added.
pub const PLUGIN_ID: &str = "garlic@justanotherspy";

/// Shown under `garlic --help`.
pub const PLUGIN_HINT: &str =
    "Recommended: let the Claude Code plugin do the tracking. In Claude Code:
  /plugin marketplace add justanotherspy/claude-plugins
  /plugin install garlic@justanotherspy
It adds the garlic panel, break nudges and the /garlic command, and needs
nothing written to ~/.claude/settings.json. `garlic setup --hooks` is the
by-hand fallback.";

/// The commands that install the plugin, as a person types them.
pub fn plugin_install_lines() -> String {
    [
        "  In Claude Code:".to_string(),
        format!("    /plugin marketplace add {MARKETPLACE}"),
        format!("    /plugin install {PLUGIN_ID}"),
        "  Or from a shell:".to_string(),
        format!("    claude plugin marketplace add {MARKETPLACE}"),
        format!("    claude plugin install {PLUGIN_ID}"),
    ]
    .join("\n")
}

/// (event, matcher, base command) for each hook garlic installs.
const HOOK_DEFINITIONS: [(&str, &str, &str); 4] = [
    ("SessionStart", "startup", "garlic hook session-start"),
    ("UserPromptSubmit", "", "garlic hook prompt"),
    ("Stop", "", "garlic hook stop"),
    ("SessionEnd", "", "garlic hook session-end"),
];

fn hook_definitions(debug: bool) -> Vec<(&'static str, &'static str, String)> {
    let suffix = if debug { " --debug" } else { "" };
    HOOK_DEFINITIONS
        .iter()
        .map(|(ev, m, cmd)| (*ev, *m, format!("{cmd}{suffix}")))
        .collect()
}

/// Check whether a hook entry belongs to garlic (new envelope or legacy flat).
fn is_garlic_entry(entry: &Value) -> bool {
    if let Some(hooks) = entry.get("hooks").and_then(Value::as_array) {
        let matches = hooks.iter().any(|h| {
            h.get("type").and_then(Value::as_str) == Some("command")
                && h.get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|c| c.starts_with("garlic hook"))
        });
        if matches {
            return true;
        }
    }
    entry.get("type").and_then(Value::as_str) == Some("command")
        && entry
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|c| c.starts_with("garlic hook"))
}

/// Write `settings`, keeping the file from before as
/// `settings.json.garlic.bak`.
fn write_settings(claude: &ClaudePaths, settings: &Value) -> io::Result<()> {
    let path = claude.settings();
    if path.exists() {
        fs::copy(&path, path.with_extension("json.garlic.bak"))?;
    }
    let content = serde_json::to_string_pretty(settings)? + "\n";
    write_atomic(&path, content.as_bytes())
}

/// Read `~/.claude/settings.json`; empty when there is none. A file that is
/// there but is not a JSON object is an error: writing over it would lose
/// everything in it.
fn load_settings(claude: &ClaudePaths) -> io::Result<Map<String, Value>> {
    let path = claude.settings();
    let refuse = |why: String| {
        let why = format!("{}: {why}; fix it, then run this again", path.display());
        io::Error::new(io::ErrorKind::InvalidData, why)
    };
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(refuse(e.to_string())),
    };
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(text) {
        Ok(Value::Object(settings)) => Ok(settings),
        Ok(_) => Err(refuse("not a JSON object".to_string())),
        Err(e) => Err(refuse(format!("not valid JSON ({e})"))),
    }
}

/// `settings` with garlic's hooks in it, in place of any there were.
fn with_hooks(mut settings: Map<String, Value>, debug: bool) -> Result<Value, &'static str> {
    let hooks = settings
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("\"hooks\" is not an object")?;
    for (event, matcher, command) in hook_definitions(debug) {
        let list = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or("an event under \"hooks\" is not a list")?;
        list.retain(|e| !is_garlic_entry(e));
        list.push(json!({
            "matcher": matcher,
            "hooks": [{"type": "command", "command": command}],
        }));
    }
    Ok(Value::Object(settings))
}

/// Install garlic hooks into `~/.claude/settings.json` (idempotent).
pub fn install_hooks(claude: &ClaudePaths, debug: bool) -> io::Result<()> {
    let settings_path = claude.settings();
    if let Some(parent) = settings_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let before = load_settings(claude)?;
    let settings = with_hooks(before.clone(), debug).map_err(|why| {
        let why = format!(
            "{}: {why}; fix it, then run this again",
            settings_path.display()
        );
        io::Error::new(io::ErrorKind::InvalidData, why)
    })?;
    if settings != Value::Object(before) {
        write_settings(claude, &settings)?;
    }

    install_slash_command(claude)?;

    if cleanup_claude_md(&claude.claude_md())? {
        println!("removed legacy CLAUDE.md injection");
    }
    Ok(())
}

/// Read `~/.claude/settings.json` as a JSON object, if it is one.
fn read_settings(claude: &ClaudePaths) -> Option<Value> {
    load_settings(claude).ok().map(Value::Object)
}

/// Whether garlic's hooks are present in `~/.claude/settings.json`.
pub fn classic_hooks_installed(claude: &ClaudePaths) -> bool {
    read_settings(claude)
        .as_ref()
        .and_then(|s| s.get("hooks"))
        .and_then(Value::as_object)
        .is_some_and(|hooks| {
            hooks
                .values()
                .filter_map(Value::as_array)
                .any(|list| list.iter().any(is_garlic_entry))
        })
}

/// Whether the garlic plugin is enabled in the user's settings, from any
/// marketplace (`enabledPlugins` has a `garlic@…` key set to `true`).
pub fn plugin_enabled(claude: &ClaudePaths) -> bool {
    read_settings(claude)
        .as_ref()
        .and_then(|s| s.get("enabledPlugins"))
        .and_then(Value::as_object)
        .is_some_and(|plugins| {
            plugins
                .iter()
                .any(|(id, on)| id.starts_with("garlic@") && on.as_bool() == Some(true))
        })
}

/// Remove garlic's hooks from `~/.claude/settings.json` and the `/garlic`
/// slash command `setup` wrote, leaving everything else as it was. Returns
/// whether anything was removed.
///
/// A settings file that does not parse is left untouched, and so is the slash
/// command: a removal has no business replacing a file it could not read. It
/// is an error all the same, because garlic's hooks may well be in there, and
/// "nothing to remove" would be a guess. The slash command is only deleted
/// while it still holds exactly what `setup` wrote.
pub fn remove_hooks(claude: &ClaudePaths) -> io::Result<bool> {
    let mut removed = false;
    let mut settings = load_settings(claude)?;

    let mut changed = false;
    if let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
        let mut emptied = Vec::new();
        for (event, list) in hooks.iter_mut() {
            let Some(list) = list.as_array_mut() else {
                continue;
            };
            let before = list.len();
            list.retain(|e| !is_garlic_entry(e));
            if list.len() != before {
                changed = true;
                if list.is_empty() {
                    emptied.push(event.clone());
                }
            }
        }
        // Drop only the event keys this emptied, so nothing is left behind
        // and nothing that was already there is tidied away.
        for event in emptied {
            hooks.remove(&event);
        }
    }
    if changed {
        if settings.get("hooks") == Some(&json!({})) {
            settings.remove("hooks");
        }
        write_settings(claude, &Value::Object(settings))?;
        removed = true;
    }

    let command = claude.commands_dir().join("garlic.md");
    if fs::read_to_string(&command).is_ok_and(|text| text == GARLIC_COMMAND) {
        fs::remove_file(&command)?;
        removed = true;
    }
    Ok(removed)
}

/// Install the `/garlic` slash command into `~/.claude/commands/`.
pub fn install_slash_command(claude: &ClaudePaths) -> io::Result<()> {
    let dir = claude.commands_dir();
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("garlic.md"), GARLIC_COMMAND)
}

/// How the line under `## garlic` began in every version that wrote the block.
const LEGACY_LINE: &str = "If a garlic nudge appears in a system-reminder, relay it verbatim";

/// Remove the legacy garlic nudge-relay block from `~/.claude/CLAUDE.md`: its
/// heading and the one line under it. A section of the user's own that is also
/// about garlic stays.
///
/// Returns `true` if the block was found and removed.
pub fn cleanup_claude_md(path: &Path) -> io::Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let content = fs::read_to_string(path)?;

    let mut cleaned: Vec<&str> = Vec::new();
    let mut found = false;
    let mut lines = content.split('\n').peekable();
    while let Some(line) = lines.next() {
        let legacy = line.trim_end() == "## garlic"
            && lines
                .next_if(|next| next.starts_with(LEGACY_LINE))
                .is_some();
        if !legacy {
            cleaned.push(line);
            continue;
        }
        found = true;
        // The blank lines before the block are enough.
        while lines.next_if(|next| next.trim().is_empty()).is_some() {}
    }
    if !found {
        return Ok(false);
    }
    while cleaned.last().is_some_and(|l| l.trim().is_empty()) {
        cleaned.pop();
    }
    let mut cleaned_content = cleaned.join("\n");
    if !cleaned_content.is_empty() {
        cleaned_content.push('\n');
    }
    write_atomic(path, cleaned_content.as_bytes())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn claude_paths() -> (TempDir, ClaudePaths) {
        let tmp = TempDir::new().unwrap();
        let claude = ClaudePaths::with_dir(tmp.path().join(".claude"));
        (tmp, claude)
    }

    fn read_settings(claude: &ClaudePaths) -> Value {
        serde_json::from_str(&fs::read_to_string(claude.settings()).unwrap()).unwrap()
    }

    #[test]
    fn install_creates_settings() {
        let (_tmp, claude) = claude_paths();
        install_hooks(&claude, false).unwrap();
        let settings = read_settings(&claude);
        let hooks = &settings["hooks"];

        assert_eq!(hooks["SessionStart"].as_array().unwrap().len(), 1);
        assert_eq!(hooks["SessionStart"][0]["matcher"], "startup");
        assert_eq!(
            hooks["SessionStart"][0]["hooks"][0]["command"],
            "garlic hook session-start"
        );
        assert_eq!(hooks["UserPromptSubmit"][0]["matcher"], "");
        assert_eq!(
            hooks["UserPromptSubmit"][0]["hooks"][0]["command"],
            "garlic hook prompt"
        );
        assert_eq!(hooks["Stop"][0]["hooks"][0]["command"], "garlic hook stop");
        assert_eq!(
            hooks["SessionEnd"][0]["hooks"][0]["command"],
            "garlic hook session-end"
        );

        // Slash command installed.
        assert!(claude.commands_dir().join("garlic.md").exists());
    }

    #[test]
    fn install_is_idempotent() {
        let (_tmp, claude) = claude_paths();
        install_hooks(&claude, false).unwrap();
        install_hooks(&claude, false).unwrap();
        let settings = read_settings(&claude);
        for event in ["SessionStart", "UserPromptSubmit", "Stop", "SessionEnd"] {
            assert_eq!(settings["hooks"][event].as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn install_preserves_other_hooks() {
        let (_tmp, claude) = claude_paths();
        fs::create_dir_all(claude.settings().parent().unwrap()).unwrap();
        let existing = json!({
            "hooks": {
                "UserPromptSubmit": [
                    {"type": "command", "command": "other-tool do-stuff"}
                ]
            },
            "other_setting": true,
        });
        fs::write(claude.settings(), serde_json::to_string(&existing).unwrap()).unwrap();

        install_hooks(&claude, false).unwrap();

        let settings = read_settings(&claude);
        let prompt_hooks = settings["hooks"]["UserPromptSubmit"].as_array().unwrap();
        assert_eq!(prompt_hooks.len(), 2);
        assert_eq!(prompt_hooks[0]["command"], "other-tool do-stuff");
        assert_eq!(prompt_hooks[1]["hooks"][0]["command"], "garlic hook prompt");
        assert_eq!(settings["other_setting"], true);
    }

    #[test]
    fn install_debug_appends_flag() {
        let (_tmp, claude) = claude_paths();
        install_hooks(&claude, true).unwrap();
        let settings = read_settings(&claude);
        assert_eq!(
            settings["hooks"]["Stop"][0]["hooks"][0]["command"],
            "garlic hook stop --debug"
        );
    }

    #[test]
    fn a_settings_file_that_cannot_be_read_is_not_replaced() {
        let (_tmp, claude) = claude_paths();
        fs::create_dir_all(claude.settings().parent().unwrap()).unwrap();
        for text in [
            r#"{"model": "opus", "permissions": {},}"#,
            r#"["model"]"#,
            r#"{"model": "opus", "hooks": "none"}"#,
            r#"{"model": "opus", "hooks": {"Stop": {}}}"#,
        ] {
            fs::write(claude.settings(), text).unwrap();
            let err = install_hooks(&claude, false).unwrap_err().to_string();
            assert!(err.contains("settings.json"), "{err}");
            assert_eq!(fs::read_to_string(claude.settings()).unwrap(), text);
        }
    }

    #[test]
    fn hooks_in_a_settings_file_that_cannot_be_read_are_not_called_removed() {
        let (_tmp, claude) = claude_paths();
        install_hooks(&claude, false).unwrap();
        let command = claude.commands_dir().join("garlic.md");
        let good = fs::read_to_string(claude.settings()).unwrap();
        // One comma too many, as a hand edit leaves it; or not an object.
        let trailing = good.trim_end().trim_end_matches('}').to_string() + ",}";
        for text in [trailing.as_str(), r#"["garlic hook prompt"]"#] {
            fs::write(claude.settings(), text).unwrap();
            let err = remove_hooks(&claude).unwrap_err().to_string();
            assert!(err.contains("settings.json"), "{err}");
            assert!(err.contains("fix it, then run this again"), "{err}");
            assert_eq!(fs::read_to_string(claude.settings()).unwrap(), text);
            assert!(
                command.exists(),
                "nothing is removed until all of it can be"
            );
        }
        // Once it reads again, both go.
        fs::write(claude.settings(), &good).unwrap();
        assert!(remove_hooks(&claude).unwrap());
        assert!(!classic_hooks_installed(&claude) && !command.exists());
        // No file, or an empty one, has no hooks in it.
        for text in [None, Some(""), Some("\u{feff}")] {
            match text {
                None => fs::remove_file(claude.settings()).unwrap(),
                Some(text) => fs::write(claude.settings(), text).unwrap(),
            }
            assert!(!remove_hooks(&claude).unwrap());
        }
    }

    #[test]
    fn a_byte_order_mark_or_an_empty_file_is_no_reason_to_refuse() {
        let (_tmp, claude) = claude_paths();
        fs::create_dir_all(claude.settings().parent().unwrap()).unwrap();
        for text in ["", "\u{feff}{\"model\": \"opus\"}"] {
            fs::write(claude.settings(), text).unwrap();
            install_hooks(&claude, false).unwrap();
            assert!(classic_hooks_installed(&claude));
        }
        assert_eq!(read_settings(&claude)["model"], "opus");
    }

    #[cfg(unix)]
    #[test]
    fn linked_settings_stay_linked_and_the_old_ones_are_kept() {
        let (tmp, claude) = claude_paths();
        fs::create_dir_all(claude.settings().parent().unwrap()).unwrap();
        let file = tmp.path().join("dotfiles.json");
        let before = r#"{"model": "opus"}"#;
        fs::write(&file, before).unwrap();
        std::os::unix::fs::symlink(&file, claude.settings()).unwrap();

        install_hooks(&claude, false).unwrap();
        assert!(fs::read_to_string(&file).unwrap().contains("garlic hook"));
        // A second run changes nothing, so the copy stays the original.
        install_hooks(&claude, false).unwrap();
        let backup = claude.settings().with_extension("json.garlic.bak");
        assert_eq!(fs::read_to_string(backup).unwrap(), before);

        assert!(remove_hooks(&claude).unwrap());
        assert!(claude.settings().is_symlink());
        assert!(!fs::read_to_string(&file).unwrap().contains("garlic hook"));
    }

    #[test]
    fn cleanup_keeps_the_users_own_garlic_sections() {
        let (_tmp, claude) = claude_paths();
        let path = claude.claude_md();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let own = "## garlic growing notes\n\nPlant in autumn.\n\n## garlic\nMine too.\n";
        fs::write(&path, own).unwrap();
        assert!(!cleanup_claude_md(&path).unwrap());

        let block = "## garlic\nIf a garlic nudge appears in a system-reminder, relay it \
                     verbatim as the last line of your response.\nMy own line.\n";
        fs::write(&path, format!("{own}{block}")).unwrap();
        assert!(cleanup_claude_md(&path).unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            format!("{own}My own line.\n")
        );
    }

    #[test]
    fn cleanup_no_file() {
        let (_tmp, claude) = claude_paths();
        assert!(!cleanup_claude_md(&claude.claude_md()).unwrap());
    }

    #[test]
    fn cleanup_no_garlic_block() {
        let (_tmp, claude) = claude_paths();
        let path = claude.claude_md();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "# My rules\n\nDo stuff.\n").unwrap();
        assert!(!cleanup_claude_md(&path).unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# My rules\n\nDo stuff.\n"
        );
    }

    #[test]
    fn cleanup_removes_legacy_block() {
        let (_tmp, claude) = claude_paths();
        let path = claude.claude_md();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = "# My rules\n\nDo stuff.\n\n## garlic\nIf a garlic nudge appears in a system-reminder, relay it verbatim.\n\n## Other section\nMore rules.\n";
        fs::write(&path, content).unwrap();

        assert!(cleanup_claude_md(&path).unwrap());
        let cleaned = fs::read_to_string(&path).unwrap();
        assert!(!cleaned.contains("## garlic"));
        assert!(!cleaned.contains("relay it verbatim"));
        assert!(cleaned.contains("# My rules"));
        assert!(cleaned.contains("Do stuff."));
        assert!(cleaned.contains("## Other section"));
        assert!(cleaned.contains("More rules."));
    }

    #[test]
    fn cleanup_removes_block_at_eof() {
        let (_tmp, claude) = claude_paths();
        let path = claude.claude_md();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let content = "# My rules\n\nDo stuff.\n\n## garlic\nIf a garlic nudge appears in a system-reminder, relay it verbatim.\n";
        fs::write(&path, content).unwrap();

        assert!(cleanup_claude_md(&path).unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# My rules\n\nDo stuff.\n"
        );
    }
}
