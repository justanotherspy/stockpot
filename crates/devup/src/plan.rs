//! What a run would do with each module, worked out without running anything.

use std::{path::Path, time::SystemTime};

use color_eyre::eyre::Result;
use serde::Serialize;

use crate::{
    env::Env,
    format,
    manifest::{Manifest, Module},
};

/// What a run would do with a module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanState {
    /// It would run. Also the answer when only the module's script can tell
    /// whether its tool is installed.
    Due,
    /// Its last success is younger than its cadence.
    Fresh,
    /// Its tool is not installed, so it would be skipped.
    Missing,
}

/// One module of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanItem {
    /// The module's name.
    pub name: String,
    /// What the module updates.
    pub description: String,
    /// What the run would do with it.
    pub state: PlanState,
    /// Seconds since its last success, whatever the state, when there was one.
    pub age_seconds: Option<u64>,
    /// How long a success counts for, as the manifest says it.
    pub cadence: Option<String>,
}

/// Plans a bare run, or with `names` a run of exactly those modules, which
/// ignores cadence.
pub fn plan(manifest: &Manifest, env: &Env, names: Option<&[String]>) -> Result<Vec<PlanItem>> {
    let state_dir = env.state_dir()?;
    let modules: Vec<&Module> = names.map_or_else(
        || manifest.modules.iter().collect(),
        |names| names.iter().filter_map(|name| manifest.get(name)).collect(),
    );
    Ok(modules
        .into_iter()
        .map(|module| {
            let state = if names.is_none() && fresh(module, &state_dir).is_some() {
                PlanState::Fresh
            } else if known_missing(module, manifest, env) {
                PlanState::Missing
            } else {
                PlanState::Due
            };
            PlanItem {
                name: module.name.clone(),
                description: module.description.clone(),
                state,
                age_seconds: age(module, &state_dir).map(|age| u64::try_from(age).unwrap_or(0)),
                cadence: module.cadence.clone(),
            }
        })
        .collect())
}

/// The age in seconds of a module's last success and its cadence, when a bare
/// run would skip it for that. A stamp from the future does not count: the
/// clock was wrong when it was written.
pub fn fresh<'m>(module: &'m Module, state_dir: &Path) -> Option<(i64, &'m str)> {
    let cadence = module.cadence.as_deref()?;
    let window = format::cadence_seconds(cadence)?;
    let age = age(module, state_dir)?;
    (0..window).contains(&age).then_some((age, cadence))
}

/// Seconds since a module's last success. Negative when the clock went back.
fn age(module: &Module, state_dir: &Path) -> Option<i64> {
    let stamp = state_dir.join(&module.name).metadata().ok().filter(std::fs::Metadata::is_file)?;
    Some(epoch(SystemTime::now())?.saturating_sub(epoch(stamp.modified().ok()?)?))
}

/// A time in whole seconds since the epoch.
fn epoch(time: SystemTime) -> Option<i64> {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).ok(),
        Err(before) => i64::try_from(before.duration().as_secs()).ok()?.checked_neg(),
    }
}

/// Whether a run is sure to skip the module as not installed.
fn known_missing(module: &Module, manifest: &Manifest, env: &Env) -> bool {
    let tools = match (&module.script, &module.requires) {
        (Some(script), None) => {
            manifest.script(script).text().and_then(|text| guard(&text)).into_iter().collect()
        }
        _ => module.required_tools(),
    };
    tools.iter().any(|tool| !env.has_tool(tool))
}

/// The tool a script's first `command -v` line guards on, when that line is
/// exactly `command -v <tool> >/dev/null || return 90` (or `exit 90`).
/// Anything cleverer, such as a fallback path, is for the script to decide.
fn guard(script: &str) -> Option<String> {
    let line = script
        .lines()
        .map(str::trim)
        .find(|line| !line.starts_with('#') && line.contains("command -v"))?;
    let words: Vec<&str> = line.split_whitespace().filter(|word| *word != "2>&1").collect();
    match words.as_slice() {
        ["command", "-v", tool, ">/dev/null", "||", "return" | "exit", "90"]
            if tool.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c)) =>
        {
            Some((*tool).to_owned())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, time::Duration};

    use super::*;
    use crate::manifest::{SCRIPTS, Source};

    #[test]
    fn guards_are_read_only_when_plain() {
        assert_eq!(guard("f() {\n    command -v go >/dev/null || return 90\n}"), Some("go".into()));
        assert_eq!(guard("command -v a >/dev/null 2>&1 || exit 90"), Some("a".into()));
        assert_eq!(guard("# command -v x >/dev/null || exit 90\n"), None);
        assert_eq!(guard("x=\"$(command -v claude 2>/dev/null)\" || return 90"), None);
        assert_eq!(guard("command -v \"$t\" >/dev/null || return 90"), None);
        assert_eq!(guard("command -v unzip >/dev/null || { echo no; return 1; }"), None);
    }

    /// Which embedded scripts the plan can see through, so that a script that
    /// changes its guard shows up here.
    #[test]
    fn the_embedded_guards() {
        let opaque: Vec<&str> = SCRIPTS
            .iter()
            .filter(|(path, text)| path.ends_with(".sh") && guard(text).is_none())
            .map(|(path, _)| *path)
            .collect();
        assert_eq!(
            opaque,
            [
                "modules/blesh.sh",
                "modules/claude.sh",
                "modules/lib.sh",
                "modules/nerd-fonts.sh",
                "modules/node.sh",
                "modules/restic.sh",
                "modules/skills.sh"
            ]
        );
    }

    #[test]
    fn states() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("m.json"),
            r#"{"fresh": {"cadence": "1d", "update": []},
                "stale": {"cadence": "1h", "requires": [], "update": []},
                "never": {"cadence": "1h", "requires": [], "update": []},
                "gone": {"description": "d", "update": []},
                "unknown": {"script": "modules/blesh.sh"},
                "guarded": {"script": "modules/helm.sh"}}"#,
        )
        .unwrap();
        let state = root.join("state/devup");
        fs::create_dir_all(&state).unwrap();
        for (name, age) in [("fresh", 7200), ("stale", 7200), ("gone", 60)] {
            let file = fs::File::create(state.join(name)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
        }
        let env = Env {
            state_home: Some(root.join("state")),
            path: Some(root.join("empty").into()),
            ..Env::default()
        };
        let manifest = Manifest::read(Source::File(root.join("m.json"))).unwrap();
        let items = plan(&manifest, &env, None).unwrap();
        let states: Vec<(&str, PlanState, bool)> =
            items.iter().map(|i| (i.name.as_str(), i.state, i.age_seconds.is_some())).collect();
        assert_eq!(
            states,
            [
                ("fresh", PlanState::Fresh, true),
                ("stale", PlanState::Due, true),
                ("never", PlanState::Due, false),
                ("gone", PlanState::Missing, true),
                ("unknown", PlanState::Due, false),
                ("guarded", PlanState::Missing, false),
            ]
        );
        assert!((7200..7210).contains(&items[0].age_seconds.unwrap()));
        assert_eq!(items[0].cadence.as_deref(), Some("1d"));
        // Named modules ignore cadence.
        let named = plan(&manifest, &env, Some(&["stale".into(), "fresh".into()])).unwrap();
        assert_eq!(named[0].state, PlanState::Due);
        assert_eq!(named[1].state, PlanState::Missing);
    }
}
