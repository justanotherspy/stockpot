//! `stockpot doctor`: is everything wired, and what to do when it is not.
//! It only looks. Nothing in here changes a file or a setting.

use std::{path::PathBuf, process::ExitCode};

use pantry::{Inventory, Level, Roots, one_line};
use serde_json::Value;

use crate::{
    TOOLS,
    setup::{self, Options, Scene, State, Way},
    summary::Paint,
};

/// How a check went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    /// As it should be.
    Good,
    /// Works, but something is left out.
    Note,
    /// Broken.
    Bad,
}

/// One check: how it went, what of, and the details.
pub(crate) type Check = (Mark, &'static str, String);

/// Print every check. The exit code is 1 when something is broken.
pub(crate) fn run() -> ExitCode {
    use std::io::{IsTerminal as _, Write as _};
    let paint = Paint(std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none());
    let mut broken = false;
    for (mark, what, detail) in checks() {
        let mark = match mark {
            Mark::Good => paint.green("✓"),
            Mark::Note => paint.yellow("·"),
            Mark::Bad => {
                broken = true;
                paint.red("✗")
            }
        };
        // A reader that stopped reading is not a failure.
        let _ = writeln!(std::io::stdout(), "{mark} {what:<12} {detail}");
    }
    ExitCode::from(u8::from(broken))
}

/// Every check: how it went, what of, and the details.
pub(crate) fn checks() -> Vec<Check> {
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).unwrap_or_default();
    let mut all = vec![(
        Mark::Good,
        "binary",
        format!("stockpot {} at {}", env!("CARGO_PKG_VERSION"), exe.display()),
    )];

    if devup::wsl() {
        let said = "Linux inside Windows (WSL), so programs on the Windows drives are left alone";
        all.push((Mark::Good, "system", said.into()));
    }

    let path = devup::linux_path(&std::env::var_os("PATH").unwrap_or_default());
    let first = |name: &str| -> Option<PathBuf> {
        std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
    };
    if devup::mac() {
        let folders = devup::with_brew(&path);
        let mut brew = std::env::split_paths(&folders).map(|dir| dir.join("brew"));
        all.push(homebrew(brew.find(|p| p.is_file())));
    }
    for tool in TOOLS {
        all.push(match first(tool) {
            Some(p) if p.canonicalize().is_ok_and(|p| p == exe) => {
                (Mark::Good, tool, format!("{} is this binary", p.display()))
            }
            Some(p) => (
                Mark::Note,
                tool,
                format!(
                    "{} is another program (stockpot link --force plans replacing it)",
                    p.display()
                ),
            ),
            None => (Mark::Note, tool, format!("not on PATH by name (stockpot {tool} works)")),
        });
    }

    match Scene::from_process(None) {
        Ok(scene) => all.extend(claude_code(&scene, &pantry::inventory(&scene.roots))),
        Err(e) => all.push((Mark::Bad, "settings", format!("{e:#}"))),
    }

    all.push(match first("hey") {
        Some(_) => (Mark::Good, "mail", "hey is installed".into()),
        None => (Mark::Note, "mail", "hey is not installed, so the Imbox count is left out".into()),
    });
    let backup = freezer::backup();
    all.push((if backup.recent { Mark::Good } else { Mark::Note }, "backup", backup.detail));
    all.push(match devup::plan() {
        _ if !devup::supported() => (Mark::Note, "toolchain", devup::ELSEWHERE.into()),
        Ok(items) => (Mark::Good, "toolchain", format!("{} modules in the manifest", items.len())),
        Err(e) => (Mark::Bad, "toolchain", format!("{e:#}")),
    });
    all
}

/// How Homebrew stands on a Mac, where `restock` leans on it.
fn homebrew(brew: Option<PathBuf>) -> Check {
    brew.map_or_else(
        || (Mark::Note, "homebrew", "not installed, so restock skips it (https://brew.sh)".into()),
        |at| (Mark::Good, "homebrew", format!("{}", at.display())),
    )
}

/// The checks of Claude Code's side: what `stockpot setup` would find, and
/// the things that keep a wiring that is in place from working.
// One check after another, each with its own sentences: a list, not a knot.
#[allow(clippy::too_many_lines)]
pub(crate) fn claude_code(scene: &Scene, inventory: &Inventory) -> Vec<Check> {
    let found = setup::survey(scene, inventory, &Options::default());
    let item = |key: &str| found.items.iter().find(|item| item.key == key);
    let state = |key: &str| item(key).map_or(State::Done, |item| item.state);
    let detail = |key: &str| item(key).map_or_default(|item| item.detail.clone());
    let mut all = Vec::new();

    all.push(match state("claude") {
        State::Done => (Mark::Good, "claude", detail("claude")),
        _ => (Mark::Note, "claude", format!("{} (install Claude Code)", detail("claude"))),
    });

    let settings = setup::read(&scene.settings);
    all.push(match (&settings, state("time"), state("line")) {
        (Err(e), ..) => (Mark::Bad, "settings", format!("{e:#}")),
        (Ok(_), State::Done, State::Done) => {
            (Mark::Good, "settings", format!("{} {}", detail("time"), detail("line")))
        }
        (Ok(_), State::Done, _) => (
            Mark::Note,
            "settings",
            format!("{} {} (stockpot setup shows the plan)", detail("time"), detail("line")),
        ),
        (Ok(_), ..) => (
            Mark::Note,
            "settings",
            format!("{} So no time is counted (stockpot setup shows the plan)", detail("time")),
        ),
    });

    let hooks = settings.as_ref().map_or(0, setup::ours);
    let on = |name: &str| {
        inventory.plugins.iter().filter(|plugin| plugin.name == name && plugin.enabled).count()
    };
    let keepers = on("stockpot").saturating_add(on("garlic"));
    all.push(if on("stockpot") > 0 && hooks > 0 {
        (
            Mark::Bad,
            "counting",
            format!(
                "the plugin is on and {hooks} classic hook(s) are wired too, so the time is counted twice (stockpot setup plans taking the hooks out)"
            ),
        )
    } else if keepers > 1 {
        (
            Mark::Bad,
            "counting",
            "the stockpot plugin and the garlic plugin are both on, so the time is counted twice (stockpot setup plans switching garlic's off)".into(),
        )
    } else if state("time") != State::Done {
        (Mark::Note, "counting", "nothing counts the time yet".into())
    } else {
        let by = match found.way {
            Way::Plugin => "the plugin",
            Way::Hooks => "the classic hooks",
        };
        (Mark::Good, "counting", format!("the time is counted once, by {by}"))
    });

    // A wiring that is in place and still does nothing.
    let asleep = inventory
        .hooks
        .iter()
        .find(|hook| !hook.active && setup::runs_us(&hook.runs))
        .and_then(|hook| hook.off_because.clone());
    all.push(if inventory.hooks_off {
        (
            Mark::Bad,
            "hooks",
            "all hooks are switched off (disableAllHooks), so no time is counted and no status line is drawn (stockpot pantry hooks on plans switching them on)".into(),
        )
    } else if let Some(why) = asleep {
        (Mark::Bad, "hooks", format!("stockpot's hooks do not run: {why}"))
    } else {
        (Mark::Good, "hooks", "hooks are switched on".into())
    });

    all.push(match trusted(&scene.roots) {
        Some(true) => (Mark::Good, "trust", "Claude Code trusts this folder".into()),
        Some(false) => (
            Mark::Note,
            "trust",
            "Claude Code has not been told to trust this folder, so it draws no status line here (open claude here and accept)".into(),
        ),
        None => (
            Mark::Note,
            "trust",
            "Claude Code has not been opened in this folder yet, so it has not asked whether to trust it".into(),
        ),
    });

    all.push(match state("mcp") {
        State::Done => (Mark::Good, "mcp", detail("mcp")),
        _ if found.way == Way::Plugin => (
            Mark::Note,
            "mcp",
            "not there yet: it comes with the plugin (stockpot setup shows the plan)".into(),
        ),
        _ => (Mark::Note, "mcp", format!("{} (stockpot setup --mcp plans it)", detail("mcp"))),
    });

    let problems = pantry::doctor(inventory);
    let worst = problems.iter().map(|problem| problem.level).min();
    all.push(match (problems.first(), worst) {
        (Some(first), Some(level)) => (
            if level == Level::Error { Mark::Bad } else { Mark::Note },
            "pantry",
            format!(
                "{} thing(s) to look at in what Claude Code is set up with, the first: {} (stockpot pantry doctor lists them)",
                problems.len(),
                one_line(&first.what)
            ),
        ),
        _ => (Mark::Good, "pantry", "plugins, hooks, MCP servers and the status line all check out".into()),
    });

    all.push(match scene.token {
        Some("gh") => (Mark::Good, "github", "token from gh".into()),
        Some(key) => (Mark::Good, "github", format!("token from {key}")),
        None => (
            Mark::Bad,
            "github",
            "no token: set GITHUB_TOKEN or run gh auth login (shuck needs one)".into(),
        ),
    });
    all
}

/// The most of Claude Code's state file that is read for one answer.
const MAX_STATE: u64 = 32 * 1024 * 1024;

/// Whether Claude Code was told to trust the project. `None`: it has no
/// word about the folder, or its state file cannot be read.
fn trusted(roots: &Roots) -> Option<bool> {
    let meta = std::fs::metadata(&roots.state).ok()?;
    if !meta.is_file() || meta.len() > MAX_STATE {
        return None;
    }
    let state: Value = serde_json::from_slice(&std::fs::read(&roots.state).ok()?).ok()?;
    state.get("projects")?.get(roots.project.to_str()?)?.get("hasTrustDialogAccepted")?.as_bool()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_mac_without_homebrew_is_told_where_it_comes_from() {
        let (mark, _, said) = homebrew(None);
        assert!(mark == Mark::Note && said.contains("https://brew.sh"), "{said}");
        let (mark, _, said) = homebrew(Some("/opt/homebrew/bin/brew".into()));
        assert!(mark == Mark::Good && said == "/opt/homebrew/bin/brew", "{said}");
    }

    /// A config root and a project in a temporary folder, nothing wired.
    fn scene() -> (tempfile::TempDir, Scene) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let (cfg, repo) = (root.join("cfg"), root.join("repo"));
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let scene = Scene {
            settings: cfg.join("settings.json"),
            exe: root.join("stockpot"),
            claude_version: None,
            token: None,
            roots: Roots::at(cfg, repo),
        };
        (tmp, scene)
    }

    fn checked(scene: &Scene) -> Vec<Check> {
        claude_code(scene, &pantry::inventory(&scene.roots))
    }

    fn of<'a>(checks: &'a [Check], what: &str) -> (Mark, &'a str) {
        let (mark, _, detail) = checks.iter().find(|(_, name, _)| *name == what).unwrap();
        (*mark, detail.as_str())
    }

    #[test]
    fn an_empty_machine_has_notes_and_one_thing_broken() {
        let (_tmp, scene) = scene();
        let all = checked(&scene);
        let names: Vec<&str> = all.iter().map(|(_, name, _)| *name).collect();
        assert_eq!(
            names,
            ["claude", "settings", "counting", "hooks", "trust", "mcp", "pantry", "github"]
        );
        assert_eq!(of(&all, "claude").0, Mark::Note);
        let (mark, detail) = of(&all, "settings");
        assert_eq!(mark, Mark::Note);
        assert!(detail.ends_with("(stockpot setup shows the plan)"), "{detail}");
        assert_eq!(of(&all, "counting").0, Mark::Note);
        assert_eq!(of(&all, "trust").0, Mark::Note);
        assert_eq!(of(&all, "github").0, Mark::Bad, "no token is the one thing broken");
        // Looking wrote nothing.
        assert_eq!(std::fs::read_dir(&scene.roots.config).unwrap().count(), 0);
    }

    #[test]
    fn a_wiring_that_is_in_place_and_does_nothing_is_found() {
        let (_tmp, mut scene) = scene();
        scene.token = Some("GH_TOKEN");
        let hook = |word: &str| json!([{"hooks": [{"type": "command", "command": format!("stockpot hook {word}")}]}]);
        let settings = json!({
            "disableAllHooks": true,
            "statusLine": {"type": "command", "command": "stockpot line"},
            "hooks": {"Stop": hook("stop")},
            "enabledPlugins": {setup::PLUGIN: true}
        });
        std::fs::write(&scene.settings, settings.to_string()).unwrap();
        let state = json!({"projects": {scene.roots.project.to_str().unwrap(): {"hasTrustDialogAccepted": false}}});
        std::fs::write(&scene.roots.state, state.to_string()).unwrap();

        let all = checked(&scene);
        let (mark, detail) = of(&all, "hooks");
        assert_eq!(mark, Mark::Bad);
        assert!(detail.contains("disableAllHooks"), "{detail}");
        let (mark, detail) = of(&all, "trust");
        assert_eq!(mark, Mark::Note);
        assert!(detail.contains("trust this folder"), "{detail}");
        assert_eq!(of(&all, "github"), (Mark::Good, "token from GH_TOKEN"));

        // Trusted, and the hooks on again.
        let state = json!({"projects": {scene.roots.project.to_str().unwrap(): {"hasTrustDialogAccepted": true}}});
        std::fs::write(&scene.roots.state, state.to_string()).unwrap();
        let mut settings = settings;
        settings.as_object_mut().unwrap().remove("disableAllHooks");
        std::fs::write(&scene.settings, settings.to_string()).unwrap();
        let all = checked(&scene);
        assert_eq!(of(&all, "hooks").0, Mark::Good);
        assert_eq!(of(&all, "trust").0, Mark::Good);
    }

    #[test]
    fn the_plugin_and_the_hooks_together_are_counted_as_broken() {
        let (_tmp, scene) = scene();
        let cfg = &scene.roots.config;
        let home = cfg.join("plugins/cache/justanotherspy/stockpot/0.1.0");
        std::fs::create_dir_all(home.join(".claude-plugin")).unwrap();
        std::fs::write(home.join(".claude-plugin/plugin.json"), r#"{"name":"stockpot"}"#).unwrap();
        std::fs::write(
            cfg.join("plugins/installed_plugins.json"),
            json!({"version": 2, "plugins": {setup::PLUGIN: [{"scope": "user", "installPath": home}]}})
                .to_string(),
        )
        .unwrap();
        let settings = json!({
            "enabledPlugins": {setup::PLUGIN: true},
            "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "stockpot hook stop"}]}]}
        });
        std::fs::write(&scene.settings, settings.to_string()).unwrap();
        let all = checked(&scene);
        let (mark, detail) = of(&all, "counting");
        assert_eq!(mark, Mark::Bad, "{detail}");
        assert!(detail.contains("counted twice"), "{detail}");
    }

    #[test]
    fn a_settings_file_that_does_not_parse_is_broken_and_said() {
        let (_tmp, scene) = scene();
        std::fs::write(&scene.settings, "{oops").unwrap();
        let all = checked(&scene);
        let (mark, detail) = of(&all, "settings");
        assert_eq!(mark, Mark::Bad);
        assert!(detail.contains("not valid JSON"), "{detail}");
        assert_eq!(std::fs::read_to_string(&scene.settings).unwrap(), "{oops");
    }
}
