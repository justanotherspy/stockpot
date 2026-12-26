//! `stockpot setup`: wire the status line and hooks into Claude Code's
//! settings.json, or take the wiring out.
//!
//! The file is the user's: it is read whole first, refused when it does not
//! parse, changed only where a stockpot, garlic or garnish command belongs,
//! backed up, and replaced by a rename.

use std::{
    collections::BTreeSet,
    io::Write,
    path::{Path, PathBuf},
};

use color_eyre::{
    Result,
    eyre::{WrapErr, bail, eyre},
};
use serde_json::{Map, Value, json};

/// Claude Code's event, its matcher, and the word `stockpot hook` takes.
const HOOKS: [(&str, &str, &str); 6] = [
    ("SessionStart", "startup", "session-start"),
    ("SessionStart", "startup", WATCH),
    ("UserPromptSubmit", "", "prompt"),
    ("Stop", "", "stop"),
    ("SessionEnd", "", "session-end"),
    ("PostToolUse", "", "post-tool-use"),
];

/// Starts the CI monitor only. `session-start` does that too, so this is for
/// a session whose time the garlic plugin already keeps.
const WATCH: &str = "watch";

/// Change the settings file and say what changed.
pub fn run(settings: Option<PathBuf>, remove: bool, dry_run: bool) -> Result<()> {
    let path = settings.map_or_else(default_path, Ok)?;
    // A settings file that is a link (dotfiles) is changed where it points.
    let path = resolve(path);
    let before = read(&path)?;
    let mut after = before.clone();
    let mut notes = Vec::new();
    if remove {
        unwire(&mut after, &mut notes)?;
        let bak = path.with_extension("json.stockpot.bak");
        if after != before && bak.exists() {
            notes.push(format!(
                "a garlic or garnish wiring that setup took over is not put back; it is in {}",
                bak.display()
            ));
        }
    } else {
        wire(&mut after, &program(), &mut notes)?;
    }
    // Under --dry-run stdout is the file and nothing else.
    for note in &notes {
        if dry_run {
            writeln!(std::io::stderr(), "note: {note}")?;
        } else {
            writeln!(std::io::stdout(), "note: {note}")?;
        }
    }
    let mut out = std::io::stdout().lock();
    if after == before {
        writeln!(out, "{}: nothing to change", path.display())?;
        return Ok(());
    }
    let text = format!("{}\n", serde_json::to_string_pretty(&after)?);
    if dry_run {
        out.write_all(text.as_bytes())?;
        return Ok(());
    }
    // The backup is the file from before stockpot, also the second time.
    let untouched = matches!(wiring(&before), (line, 0) if !line.as_deref().is_some_and(runs_us));
    replace(&path, &text, untouched)?;
    writeln!(out, "{}: {}", path.display(), if remove { "unwired" } else { "wired" })?;
    if path.with_extension("json.stockpot.bak").exists() {
        writeln!(
            out,
            "the file from before stockpot: {}",
            path.with_extension("json.stockpot.bak").display()
        )?;
    }
    Ok(())
}

/// The file itself when `path` is a link, one that dangles included.
fn resolve(path: PathBuf) -> PathBuf {
    if let Ok(file) = path.canonicalize() {
        return file;
    }
    match (path.parent(), path.read_link()) {
        (Some(dir), Ok(to)) => dir.join(to),
        _ => path,
    }
}

/// `~/.claude/settings.json`, or under `CLAUDE_CONFIG_DIR`.
pub fn default_path() -> Result<PathBuf> {
    let dir = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => std::env::home_dir()
            .filter(|h| !h.as_os_str().is_empty())
            .ok_or_else(|| eyre!("no home directory; name the file with --settings"))?
            .join(".claude"),
    };
    Ok(dir.join("settings.json"))
}

/// The settings, an absent or empty file being an empty object.
pub fn read(path: &Path) -> Result<Value> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).wrap_err_with(|| path.display().to_string()),
    };
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(&text)
        .wrap_err_with(|| format!("{} is not valid JSON, so it was left alone", path.display()))?;
    if !value.is_object() {
        bail!("{} is not a JSON object, so it was left alone", path.display());
    }
    Ok(value)
}

/// How settings should call this binary: by name when that finds it.
fn program() -> String {
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).unwrap_or_default();
    let by_name = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("stockpot"))
            .find(|p| p.is_file())
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|p| p == exe)
    });
    if by_name { "stockpot".to_owned() } else { quote(&exe.display().to_string()) }
}

fn quote(path: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    if path.chars().all(plain) {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// The words of a command as written, a quoted part kept whole.
fn words(command: &str) -> Vec<&str> {
    let mut quote = None;
    command
        .split(|c: char| {
            match quote {
                Some(q) if c == q => quote = None,
                None if c == '\'' || c == '"' => quote = Some(c),
                _ => {}
            }
            quote.is_none() && c.is_whitespace()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// A command without the `NAME=value` words (and `env`) in front, and those.
fn split_env(command: &str) -> (String, &str) {
    let mut rest = command.trim_start();
    let mut env = Vec::new();
    while let Some(word) = words(rest).first().copied() {
        let name = word.split_once('=').map(|(name, _)| name);
        let assigns = name.is_some_and(|n| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if !assigns && word != "env" {
            break;
        }
        env.push(word);
        rest = rest.strip_prefix(word).unwrap_or_default().trim_start();
    }
    (env.join(" "), rest)
}

/// The `--config` among a garnish command's arguments, or `None` when there
/// is anything `stockpot line` does not take.
fn config_only(rest: &str) -> Option<String> {
    let mut kept = Vec::new();
    let mut all = words(rest).into_iter();
    while let Some(word) = all.next() {
        match word {
            "render" | "line" | "garnish" => {}
            "--config" => kept.extend([word, all.next()?]),
            _ if word.starts_with("--config=") => kept.push(word),
            _ => return None,
        }
    }
    Some(kept.join(" "))
}

/// The program a command runs, without its directory, and the rest of the
/// command. A quoted path may hold spaces.
fn split_command(command: &str) -> (&str, &str) {
    let (_, command) = split_env(command);
    let (path, rest) = match command.chars().next() {
        Some(q @ ('\'' | '"')) => {
            command.trim_start_matches(q).split_once(q).unwrap_or((command, ""))
        }
        _ => command.split_once(char::is_whitespace).unwrap_or((command, "")),
    };
    (path.rsplit('/').next().unwrap_or_default(), rest.trim())
}

/// Whether this is stockpot's own name, as installed or as downloaded
/// (`stockpot-linux`).
fn is_stockpot(name: &str) -> bool {
    name.starts_with("stockpot")
}

/// Whether a command runs this program.
fn runs_us(command: &str) -> bool {
    is_stockpot(split_command(command).0)
}

/// Whether a hook command is stockpot's, or garlic's own that it replaces.
fn is_our_hook(command: &str) -> bool {
    let (name, rest) = split_command(command);
    (is_stockpot(name) || name == "garlic") && rest.split_whitespace().next() == Some("hook")
}

/// The first command of a line, and the ones after it: what follows a `;`, a
/// `&&` or a line's end. `None` when the two cannot be taken apart, as with a
/// pipe. A `>&` is part of a command.
fn split_first(line: &str) -> Option<(&str, &str)> {
    let mut quote = None;
    let mut before = ' ';
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().map(|(_, next)| *next);
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, ';' | '\n') => return line.split_at_checked(at).map(|(a, b)| (a, after(b, 1))),
            (None, '&') if next == Some('&') => {
                return line.split_at_checked(at).map(|(a, b)| (a, after(b, 2)));
            }
            (None, '&') if before == '>' || next == Some('>') => {}
            (None, '&' | '|') => return None,
            _ => {}
        }
        before = c;
    }
    Some((line, ""))
}

fn after(text: &str, bytes: usize) -> &str {
    text.get(bytes..).unwrap_or_default().trim()
}

/// Whether a plugin that is on brings the hooks that keep the time.
pub fn hooks_from_plugin(settings: &Value) -> bool {
    plugin_on(settings, "stockpot") || plugin_on(settings, "garlic")
}

fn object<'a>(value: &'a mut Value, key: &str) -> Result<&'a mut Map<String, Value>> {
    value
        .as_object_mut()
        .ok_or_else(|| eyre!("the settings are not an object"))?
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| eyre!("`{key}` in the settings is not an object, so nothing was changed"))
}

/// Whether a plugin of this name is switched on.
fn plugin_on(settings: &Value, name: &str) -> bool {
    settings.get("enabledPlugins").and_then(Value::as_object).is_some_and(|plugins| {
        plugins
            .iter()
            .any(|(id, on)| id.split('@').next() == Some(name) && on.as_bool() == Some(true))
    })
}

fn wire(settings: &mut Value, program: &str, notes: &mut Vec<String>) -> Result<()> {
    let garlic_plugin = plugin_on(settings, "garlic");
    let shuck_plugin = plugin_on(settings, "shuck");
    let own_plugin = plugin_on(settings, "stockpot");

    status_line(settings, program, notes)?;
    for env in drop_hooks(settings, is_our_hook, notes)? {
        notes.push(format!(
            "a hook ran with {env}; put that under `env` in the settings to keep it"
        ));
    }
    if own_plugin {
        notes.push("the stockpot plugin is on and brings its own hooks, so none were added".into());
        return Ok(());
    }
    if garlic_plugin {
        notes.push(
            "the garlic plugin is on and keeps the time already, so its hooks were not added \
             (stockpot link lets it use this binary)"
                .into(),
        );
    }
    if shuck_plugin {
        notes.push("the shuck plugin is on, so its hook was not added".into());
    }
    for (event, matcher, word) in HOOKS {
        let covered = match word {
            WATCH => shuck_plugin || !garlic_plugin,
            "post-tool-use" => shuck_plugin,
            _ => garlic_plugin,
        };
        if covered {
            continue;
        }
        let hooks = object(settings, "hooks")?;
        let groups = hooks
            .entry(event)
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| eyre!("`hooks.{event}` is not a list, so nothing was changed"))?;
        groups.push(json!({
            "matcher": matcher,
            "hooks": [{
                "type": "command",
                "command": format!("{program} hook {word}"),
                "timeout": 10,
            }],
        }));
    }
    Ok(())
}

/// Point the status line at `stockpot line`, keeping a garnish `--config`.
/// Someone else's status line is left alone.
fn status_line(settings: &mut Value, program: &str, notes: &mut Vec<String>) -> Result<()> {
    let current = settings
        .pointer("/statusLine/command")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let rest = match split_command(&current) {
        ("" | "garlic", _) => Some(String::new()),
        ("garnish", rest) => config_only(rest),
        (name, rest) if is_stockpot(name) => config_only(rest),
        (other, _) => {
            notes.push(format!(
                "the status line runs {other}, which is not one of these tools, so it was kept"
            ));
            return Ok(());
        }
    };
    let Some(rest) = rest else {
        notes.push(format!(
            "the status line runs `{current}`, which `stockpot line` cannot stand in for, so it \
             was kept"
        ));
        return Ok(());
    };
    let (env, _) = split_env(&current);
    let line = object(settings, "statusLine")?;
    line.insert("type".into(), json!("command"));
    line.insert("command".into(), json!(format!("{env} {program} line {rest}").trim()));
    line.entry("refreshInterval").or_insert(json!(1));
    Ok(())
}

/// Take the hook commands `ours` picks out, and the groups and events left
/// empty by that. Returns the environment words the commands had in front.
///
/// What else such a command did stays, and is noted.
fn drop_hooks(
    settings: &mut Value,
    ours: fn(&str) -> bool,
    notes: &mut Vec<String>,
) -> Result<BTreeSet<String>> {
    let mut envs = BTreeSet::new();
    let Some(hooks) = settings.get_mut("hooks") else { return Ok(envs) };
    let hooks = hooks
        .as_object_mut()
        .ok_or_else(|| eyre!("`hooks` in the settings is not an object, so nothing was changed"))?;
    let mut emptied = Vec::new();
    for (event, groups) in hooks.iter_mut() {
        let Some(groups) = groups.as_array_mut() else { continue };
        let before = groups.len();
        groups.retain_mut(|group| {
            let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let had = list.len();
            list.retain_mut(|h| {
                let Some(command) = h.get("command").and_then(Value::as_str) else { return true };
                if !ours(command) {
                    return true;
                }
                let Some((first, rest)) = split_first(command) else {
                    notes.push(format!(
                        "the hook `{command}` does more than call stockpot, so it was kept: take \
                         it apart yourself, or it counts twice"
                    ));
                    return true;
                };
                envs.insert(split_env(first).0);
                if rest.is_empty() {
                    return false;
                }
                notes.push(format!("of the hook `{command}`, `{rest}` was kept"));
                let rest = json!(rest);
                if let Some(command) = h.get_mut("command") {
                    *command = rest;
                }
                true
            });
            had == list.len() || !list.is_empty()
        });
        if groups.is_empty() && before > 0 {
            emptied.push(event.clone());
        }
    }
    for event in emptied {
        hooks.shift_remove(&event);
    }
    if hooks.is_empty()
        && let Some(settings) = settings.as_object_mut()
    {
        settings.shift_remove("hooks");
    }
    envs.remove("");
    Ok(envs)
}

fn unwire(settings: &mut Value, notes: &mut Vec<String>) -> Result<()> {
    drop_hooks(settings, |c| runs_us(c) && is_our_hook(c), notes)?;
    let ours = settings.pointer("/statusLine/command").and_then(Value::as_str).is_some_and(runs_us);
    if ours && let Some(settings) = settings.as_object_mut() {
        settings.shift_remove("statusLine");
    }
    Ok(())
}

/// Write the file beside itself and rename it into place, keeping a copy of
/// a file stockpot had not touched yet.
fn replace(path: &Path, text: &str, untouched: bool) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let backup = path.with_extension("json.stockpot.bak");
    if untouched && path.exists() {
        std::fs::copy(path, &backup).wrap_err("keeping a backup")?;
    }
    let temp = path.with_extension(format!("json.stockpot.{}", std::process::id()));
    let put = || -> std::io::Result<()> {
        std::fs::write(&temp, text)?;
        if let Ok(meta) = std::fs::metadata(path) {
            std::fs::set_permissions(&temp, meta.permissions())?;
        }
        std::fs::rename(&temp, path)
    };
    put()
        .inspect_err(|_| drop(std::fs::remove_file(&temp)))
        .wrap_err_with(|| format!("replacing {}", path.display()))
}

/// What the settings run today, for `doctor`: the status line command and
/// how many of our hooks are in place.
pub fn wiring(settings: &Value) -> (Option<String>, usize) {
    let line = settings.pointer("/statusLine/command").and_then(Value::as_str).map(str::to_owned);
    let hooks = settings
        .get("hooks")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::values)
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|g| g.get("hooks").and_then(Value::as_array))
        .flatten()
        .filter_map(|h| h.get("command").and_then(Value::as_str))
        .filter(|c| runs_us(c))
        .count();
    (line, hooks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wired(mut settings: Value) -> (Value, Vec<String>) {
        let mut notes = Vec::new();
        wire(&mut settings, "stockpot", &mut notes).unwrap();
        (settings, notes)
    }

    #[test]
    fn a_fresh_file_gets_the_line_and_every_hook() {
        let (s, notes) = wired(json!({}));
        assert_eq!(s["statusLine"]["command"], "stockpot line");
        assert_eq!(s["hooks"]["Stop"][0]["hooks"][0]["command"], "stockpot hook stop");
        assert_eq!(s["hooks"].as_object().unwrap().len(), 5);
        assert!(notes.is_empty());
    }

    #[test]
    fn your_own_part_of_a_hook_stays() {
        for (command, left) in [
            ("stockpot hook stop; notify-send done", Some("notify-send done")),
            ("garlic hook stop 2>&1 && ~/bin/log.sh 'a;b' | cat", Some("~/bin/log.sh 'a;b' | cat")),
            ("garlic hook stop\necho hi", Some("echo hi")),
            ("garlic hook stop | tee log", Some("garlic hook stop | tee log")),
            ("garlic hook stop & x", Some("garlic hook stop & x")),
            ("garlic hook stop >/dev/null 2>&1", None),
            ("'/a;b/garlic' hook stop &>/dev/null", None),
        ] {
            let group = json!([{"hooks": [{"type": "command", "command": command}]}]);
            let (s, notes) = wired(json!({"hooks": {"Stop": group}}));
            let all: Vec<_> = s["hooks"]["Stop"]
                .as_array()
                .unwrap()
                .iter()
                .map(|g| g["hooks"][0]["command"].as_str().unwrap())
                .collect();
            let want: Vec<_> = left.into_iter().chain(["stockpot hook stop"]).collect();
            assert_eq!(all, want, "{command}");
            assert_eq!(notes.len(), usize::from(left.is_some()), "{notes:?}");
        }
    }

    #[test]
    fn a_status_line_keeps_working_however_it_was_spelled() {
        for (before, after) in [
            ("garnish render", "stockpot line"),
            ("garnish --config ~/g.toml render", "stockpot line --config ~/g.toml"),
            ("garnish --config='/a b/g.toml'", "stockpot line --config='/a b/g.toml'"),
            ("stockpot garnish --config ~/g.toml", "stockpot line --config ~/g.toml"),
            ("GARNISH_CONFIG=/x/g.toml garnish", "GARNISH_CONFIG=/x/g.toml stockpot line"),
            ("garnish preview --all", "garnish preview --all"),
        ] {
            let (s, _) = wired(json!({"statusLine": {"type": "command", "command": before}}));
            assert_eq!(s["statusLine"]["command"], after, "{before}");
        }
    }

    #[test]
    fn unwiring_leaves_the_originals_own_hooks() {
        let before = json!({"hooks": {"Stop": [
            {"matcher": "", "hooks": [{"type": "command", "command": "garlic hook stop"}]}
        ]}});
        let mut after = before.clone();
        unwire(&mut after, &mut Vec::new()).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn a_hook_with_a_variable_in_front_is_taken_over_and_said() {
        let command = "GARLIC_SYNC=blocking garlic hook stop";
        let (s, notes) = wired(json!({"hooks": {"Stop": [
            {"matcher": "", "hooks": [{"type": "command", "command": command}]}
        ]}}));
        assert_eq!(s["hooks"]["Stop"].as_array().unwrap().len(), 1);
        assert!(notes.iter().any(|n| n.contains("GARLIC_SYNC=blocking")), "{notes:?}");
    }

    #[test]
    fn wiring_twice_changes_nothing() {
        let (once, _) = wired(json!({"model": "opus"}));
        let (twice, _) = wired(once.clone());
        assert_eq!(once, twice);
    }

    #[test]
    fn garlics_hooks_and_garnishs_config_are_taken_over() {
        let (s, _) = wired(json!({
            "statusLine": {"type": "command", "command": "garnish --config ~/g.toml", "padding": 1},
            "hooks": {"Stop": [
                {"matcher": "", "hooks": [
                    {"type": "command", "command": "garlic hook stop"},
                    {"type": "command", "command": "say done"}
                ]}
            ]}
        }));
        assert_eq!(s["statusLine"]["command"], "stockpot line --config ~/g.toml");
        assert_eq!(s["statusLine"]["padding"], 1);
        let stop = s["hooks"]["Stop"].to_string();
        assert!(!stop.contains("garlic"), "{stop}");
        assert!(stop.contains("say done"), "{stop}");
    }

    #[test]
    fn the_plugins_are_not_doubled() {
        let (s, notes) = wired(json!({"enabledPlugins": {"garlic@justanotherspy": true}}));
        assert!(s["hooks"].get("Stop").is_none());
        assert!(s["hooks"].get("PostToolUse").is_some());
        // Only the monitor starts here: garlic's plugin counts the session.
        assert_eq!(s["hooks"]["SessionStart"][0]["hooks"][0]["command"], "stockpot hook watch");
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn a_strangers_status_line_is_kept() {
        let (s, notes) = wired(json!({"statusLine": {"command": "~/bin/mine.sh"}}));
        assert_eq!(s["statusLine"]["command"], "~/bin/mine.sh");
        assert_eq!(notes.len(), 1);
    }

    #[test]
    fn unwiring_leaves_only_what_was_the_users() {
        let mine = json!({"hooks": {"Stop": [{"hooks": [{"command": "say done"}]}]}, "model": "x"});
        let (mut s, _) = wired(mine.clone());
        unwire(&mut s, &mut Vec::new()).unwrap();
        assert_eq!(s, mine);
    }

    #[test]
    fn a_file_that_does_not_parse_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(&path, "{oops").unwrap();
        assert!(run(Some(path.clone()), false, false).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "{oops");
    }

    #[test]
    fn the_backup_is_the_file_from_before_stockpot() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        std::fs::write(&path, r#"{"model":"x"}"#).unwrap();
        run(Some(path.clone()), false, false).unwrap();
        run(Some(path.clone()), true, false).unwrap();
        let bak = path.canonicalize().unwrap().with_extension("json.stockpot.bak");
        assert_eq!(std::fs::read_to_string(bak).unwrap(), r#"{"model":"x"}"#);
        assert_eq!(read(&path).unwrap(), json!({"model": "x"}));
    }

    #[test]
    fn no_file_before_stockpot_means_no_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.json");
        run(Some(path.clone()), false, false).unwrap();
        run(Some(path.clone()), true, false).unwrap();
        let bak = path.canonicalize().unwrap().with_extension("json.stockpot.bak");
        assert!(!bak.exists(), "{}", std::fs::read_to_string(bak).unwrap());
    }

    #[test]
    fn a_program_in_a_folder_with_a_space_is_still_recognised() {
        let mut settings = json!({});
        wire(&mut settings, "'/my tools/stockpot'", &mut Vec::new()).unwrap();
        assert_eq!(
            settings.pointer("/statusLine/command"),
            Some(&json!("'/my tools/stockpot' line"))
        );
        let once = settings.clone();
        wire(&mut settings, "'/my tools/stockpot'", &mut Vec::new()).unwrap();
        assert_eq!(settings, once);
        unwire(&mut settings, &mut Vec::new()).unwrap();
        assert_eq!(settings, json!({}));
    }
}
