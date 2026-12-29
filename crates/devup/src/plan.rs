//! What a run would do with each module, worked out without running anything.

use std::{path::Path, time::SystemTime};

use color_eyre::eyre::Result;
use serde::Serialize;

use crate::{
    env::Env,
    format,
    install::{self, Machine},
    manifest::{Manifest, Module, Script},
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
    /// Seconds until a bare run takes it up again, while it is fresh.
    pub due_in_seconds: Option<u64>,
    /// Whether it asks for the password: something it runs is run with sudo.
    pub sudo: bool,
    /// The tools it needs that are not installed, where the plan can tell.
    pub needs: Vec<String>,
    /// Why it would be skipped though its tools are here: the tool that runs
    /// is not the one it puts in place, or what it updates is not there.
    pub skip: Option<String>,
    /// Whether its tool is not here at all and `--install` can change that.
    pub install: bool,
    /// The commands a run of it would run, in order, when it has no script.
    pub commands: Vec<String>,
    /// The script a run of it would run instead: a file on disk by its path,
    /// a built-in one by the name the manifest gives it.
    pub script: Option<String>,
}

impl PlanItem {
    /// Why it would be skipped, in a few words.
    #[must_use]
    pub fn why(&self) -> Option<String> {
        reason(&self.needs, self.skip.clone())
    }
}

/// Why a run skips this module, when that can be told from what is installed.
/// The plan and the summary of a run both say it with these words.
pub(crate) fn why_skipped(module: &Module, manifest: &Manifest, env: &Env) -> Option<String> {
    let needs = missing_tools(module, manifest, env);
    reason(&needs, nothing_to_update(module, manifest, env))
}

fn reason(needs: &[String], skip: Option<String>) -> Option<String> {
    if needs.is_empty() { skip } else { Some(format!("{} not installed", needs.join(", "))) }
}

/// Plans a bare run, or with `names` a run of exactly those modules, which
/// ignores cadence.
pub(crate) fn plan(
    manifest: &Manifest,
    env: &Env,
    names: Option<&[String]>,
) -> Result<Vec<PlanItem>> {
    let state_dir = env.state_dir()?;
    let modules: Vec<&Module> = names.map_or_else(
        || manifest.modules.iter().collect(),
        |names| names.iter().filter_map(|name| manifest.get(name)).collect(),
    );
    // Read once: every script module is held against it.
    let helpers = sudo_helpers(manifest);
    let machine = Machine::this();
    Ok(modules
        .into_iter()
        .map(|module| {
            let waits = fresh(module, &state_dir).filter(|_| names.is_none());
            let needs = missing_tools(module, manifest, env);
            let skip = needs.is_empty().then(|| nothing_to_update(module, manifest, env)).flatten();
            let state = match (waits, needs.is_empty() && skip.is_none()) {
                (Some(_), _) => PlanState::Fresh,
                (None, false) => PlanState::Missing,
                (None, true) => PlanState::Due,
            };
            let window = module.cadence.as_deref().and_then(format::cadence_seconds);
            let script = module.script.as_deref().map(|script| match manifest.script(script) {
                Script::Disk(path) | Script::Missing(path) => path.display().to_string(),
                Script::Embedded(name, _) => name.to_owned(),
            });
            PlanItem {
                name: module.name.clone(),
                description: module.description.clone(),
                state,
                age_seconds: age(module, &state_dir).map(|age| u64::try_from(age).unwrap_or(0)),
                cadence: module.cadence.clone(),
                due_in_seconds: waits.zip(window).map(|((age, _), window)| {
                    u64::try_from(window.saturating_sub(age)).unwrap_or(0)
                }),
                sudo: needs_sudo(module, manifest, &helpers),
                install: absent(module, manifest, env)
                    && install::item(module, manifest, env, machine)
                        .is_some_and(|item| item.cannot.is_none()),
                needs,
                skip,
                commands: if script.is_some() { Vec::new() } else { module.update.clone() },
                script,
            }
        })
        .collect())
}

/// The age in seconds of a module's last success and its cadence, when a bare
/// run would skip it for that. A stamp from the future does not count: the
/// clock was wrong when it was written.
pub(crate) fn fresh<'m>(module: &'m Module, state_dir: &Path) -> Option<(i64, &'m str)> {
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

/// The tools whose absence makes a run sure to skip the module as not
/// installed. None when it would run, or when only its script can tell.
fn missing_tools(module: &Module, manifest: &Manifest, env: &Env) -> Vec<String> {
    tools(module, manifest).into_iter().filter(|tool| !env.has_tool(tool)).collect()
}

/// The tools a module cannot do without, where that can be told.
fn tools(module: &Module, manifest: &Manifest) -> Vec<String> {
    match (&module.script, &module.requires) {
        (Some(script), None) => {
            manifest.script(script).text().and_then(|text| guard(&text)).into_iter().collect()
        }
        _ => module.required_tools(),
    }
}

/// The commands a module's tool is run by, where that can be told.
pub(crate) fn commands(module: &Module, manifest: &Manifest) -> Vec<String> {
    let needs = module.needs.iter().filter(|need| !need.contains('/')).cloned();
    tools(module, manifest).into_iter().chain(needs).collect()
}

/// Whether what a module updates is not on this machine in any form. One that
/// came from somewhere else, such as Homebrew or mise, is here.
pub(crate) fn absent(module: &Module, manifest: &Manifest, env: &Env) -> bool {
    let stands_in = module.install.as_ref().and_then(|install| install.unless.as_deref());
    !stands_in.is_some_and(|tool| env.has_tool(tool))
        && (!missing_tools(module, manifest, env).is_empty() || all_gone(module, env))
}

/// Whether a module names what it updates and none of it is there. One that
/// cannot be told may well be there.
fn all_gone(module: &Module, env: &Env) -> bool {
    let gone = |need: &String| {
        if need.contains('/') {
            env.place(need).is_some_and(|place| !place.exists())
        } else {
            !env.has_tool(need)
        }
    };
    !module.needs.is_empty() && module.needs.iter().all(gone)
}

/// Why a run would skip a module whose tools are here, when that is sure.
fn nothing_to_update(module: &Module, manifest: &Manifest, env: &Env) -> Option<String> {
    if let Some(first) = module.needs.first().filter(|_| all_gone(module, env)) {
        return Some(env.place(first).map_or_else(
            || format!("{first} not installed"),
            |place| format!("no {}", env.show(&place)),
        ));
    }
    if let Some(own) = module.own.as_deref().filter(|own| env.from_brew(own)) {
        return Some(format!("{own} is Homebrew's to update"));
    }
    let text = manifest.script(module.script.as_deref()?).text()?;
    let (tool, places) = text.lines().find_map(ours)?;
    let found = env.find(tool)?;
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let its_own = places.iter().any(|place| real(Path::new(place)) == real(&found));
    (!its_own).then(|| format!("not its copy: {}", env.show(&found)))
}

/// The tool of an `ours <tool> <path>... || return 90` line of a script, and
/// the places the module keeps it in.
fn ours(line: &str) -> Option<(&str, Vec<&str>)> {
    let words = line.trim().strip_prefix("ours ")?.strip_suffix(" || return 90")?;
    let mut words = words.split_whitespace();
    Some((words.next()?, words.collect()))
}

/// Whether a run of the module asks for the password.
pub(crate) fn asks_for_password(module: &Module, manifest: &Manifest) -> bool {
    needs_sudo(module, manifest, &sudo_helpers(manifest))
}

/// Whether a run of the module asks for the password. The entry's own word
/// counts first. Without one: whether its commands, its script, or a function
/// of the library that its script calls, run sudo.
fn needs_sudo(module: &Module, manifest: &Manifest, helpers: &[String]) -> bool {
    if let Some(sudo) = module.sudo {
        return sudo;
    }
    let Some(script) = &module.script else {
        return module.update.iter().any(|line| calls(line, "sudo"));
    };
    manifest.script(script).text().is_some_and(|text| {
        calls(&text, "sudo") || helpers.iter().any(|helper| calls(&text, helper))
    })
}

/// The functions of the scripts' library that run sudo, themselves or
/// through another of them.
fn sudo_helpers(manifest: &Manifest) -> Vec<String> {
    let Some(library) = manifest.script("modules/lib.sh").text() else { return Vec::new() };
    let functions = functions(&library);
    let mut found: Vec<String> = Vec::new();
    // As often as a pass still finds one: a helper may call a helper.
    loop {
        let before = found.len();
        for (name, body) in &functions {
            let runs = calls(body, "sudo") || found.iter().any(|helper| calls(body, helper));
            if runs && !found.iter().any(|helper| helper == name) {
                found.push((*name).to_owned());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// The functions a bash file defines at its top level, each with its body:
/// from a line `name() {` to the next line that is only `}`.
fn functions(script: &str) -> Vec<(&str, String)> {
    let mut found = Vec::new();
    let mut open: Option<(&str, String)> = None;
    for line in script.lines() {
        match &mut open {
            Some(_) if line == "}" => found.extend(open.take()),
            Some((_, body)) => {
                body.push_str(line);
                body.push('\n');
            }
            None => {
                let name = line.split_once("() {").map(|(name, _)| name).filter(|name| {
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                });
                // The rest of the line is part of the body: `f() { sudo x; }`.
                open = name.map(|name| (name, line.to_owned() + "\n"));
                if line.trim_end().ends_with(" }") {
                    found.extend(open.take());
                }
            }
        }
    }
    found
}

/// Whether a line of `script` that is not a comment has `word` as a word of
/// its own, as a command has. Inside a message, `(sudo apt install x)` is not.
pub(crate) fn calls(script: &str, word: &str) -> bool {
    script
        .lines()
        .map(str::trim_start)
        .filter(|line| !line.starts_with('#'))
        .any(|line| line.split_whitespace().any(|part| part == word))
}

/// The tool a script's first `command -v` line guards on, when that line is
/// exactly `command -v <tool> >/dev/null || return 90` (or `exit 90`), with
/// `|| installing` before the last part where it can put the tool in place.
/// Anything cleverer, such as a fallback path, is for the script to decide.
fn guard(script: &str) -> Option<String> {
    let line = script
        .lines()
        .map(str::trim)
        .find(|line| !line.starts_with('#') && line.contains("command -v"))?;
    let line = line.replace(" || installing ||", " ||");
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

    /// Whether an embedded file is a shell script, by its extension.
    fn is_script(path: &str) -> bool {
        Path::new(path).extension().is_some_and(|extension| extension == "sh")
    }

    #[test]
    fn guards_are_read_only_when_plain() {
        assert_eq!(guard("f() {\n    command -v go >/dev/null || return 90\n}"), Some("go".into()));
        assert_eq!(guard("command -v a >/dev/null 2>&1 || exit 90"), Some("a".into()));
        let installs = "command -v b >/dev/null || installing || return 90";
        assert_eq!(guard(installs), Some("b".into()));
        assert_eq!(guard("# command -v x >/dev/null || exit 90\n"), None);
        assert_eq!(guard("x=\"$(command -v claude 2>/dev/null)\" || return 90"), None);
        assert_eq!(guard("command -v \"$t\" >/dev/null || return 90"), None);
        assert_eq!(guard("command -v unzip >/dev/null || { echo no; return 1; }"), None);
    }

    /// A tool from mise or the home directory, and a thing that is not there:
    /// the plan says what the run will do.
    #[test]
    fn what_would_be_skipped_is_not_counted_as_due() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let bin = home.join("mise/bin");
        fs::create_dir_all(&bin).unwrap();
        for tool in ["go", "aws", "gh"] {
            std::os::unix::fs::symlink("/bin/sh", bin.join(tool)).unwrap();
        }
        let mut env = Env { home: Some(home.clone()), path: Some(bin.into()), ..Env::default() };
        let manifest = Manifest::read(Source::Embedded).unwrap();
        let skipped = |env: &Env, name: &str| {
            let item = plan(&manifest, env, Some(&[name.to_owned()])).unwrap().remove(0);
            assert_eq!(item.state == PlanState::Missing, item.skip.is_some(), "{name}");
            item.skip
        };
        assert_eq!(skipped(&env, "go").unwrap(), "not its copy: ~/mise/bin/go");
        assert_eq!(skipped(&env, "awscli").unwrap(), "not its copy: ~/mise/bin/aws");
        assert_eq!(skipped(&env, "node").unwrap(), "no ~/.nvm/nvm.sh");
        assert_eq!(skipped(&env, "restic").unwrap(), "no ~/.local/share/stockpot/bin/restic");
        assert_eq!(skipped(&env, "gh-extensions").unwrap(), "no ~/.local/share/gh/extensions");
        assert_eq!(skipped(&env, "claude").unwrap(), "claude not installed");
        fs::create_dir_all(home.join(".claude/local")).unwrap();
        fs::write(home.join(".claude/local/claude"), "").unwrap();
        assert_eq!(skipped(&env, "claude"), None);
        // Go's own order: the variable, what `go env -w` wrote, then ~/go.
        assert_eq!(skipped(&env, "gobin").unwrap(), "no ~/go/bin");
        fs::create_dir_all(home.join(".config/go")).unwrap();
        fs::write(home.join(".config/go/env"), format!("GOPATH={}/there\n", home.display()))
            .unwrap();
        assert_eq!(skipped(&env, "gobin").unwrap(), "no ~/there/bin");
        fs::create_dir_all(home.join("mine/bin")).unwrap();
        env.gopath = Some(home.join("mine"));
        assert_eq!(skipped(&env, "gobin"), None);
        fs::create_dir_all(home.join("nvm")).unwrap();
        fs::write(home.join("nvm/nvm.sh"), "").unwrap();
        env.nvm_dir = Some(home.join("nvm"));
        assert_eq!(skipped(&env, "node"), None);
    }

    /// Every script that installs to a place of the system asks first whether
    /// the tool that runs is the one there.
    #[test]
    fn no_script_puts_a_second_copy_beside_a_tool() {
        for (path, text) in SCRIPTS {
            let installs = text.contains("sudo install ")
                || text.contains("swap_tree \"")
                || text.contains("sudo \"$tmp");
            if is_script(path) && installs && *path != "modules/lib.sh" {
                assert!(text.lines().any(|line| ours(line).is_some()), "{path}");
            }
        }
        assert_eq!(ours("    ours a /b /c || return 90"), Some(("a", vec!["/b", "/c"])));
        assert_eq!(ours("ours() { # ours <tool> <path>..."), None);
    }

    /// Which embedded scripts the plan can see through, so that a script that
    /// changes its guard shows up here.
    #[test]
    fn the_embedded_guards() {
        let opaque: Vec<&str> = SCRIPTS
            .iter()
            .filter(|(path, text)| is_script(path) && guard(text).is_none())
            .map(|(path, _)| *path)
            .collect();
        assert_eq!(
            opaque,
            [
                "modules/blesh.sh",
                "modules/claude.sh",
                "modules/install.sh",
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
        assert_eq!(named[1].due_in_seconds, None, "a named module does not wait");
    }

    /// What a plan says beside the state: what would run, what is missing,
    /// when a fresh module comes round again.
    #[test]
    fn what_a_step_carries() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("modules")).unwrap();
        fs::write(root.join("modules/own.sh"), "sudo true\n").unwrap();
        fs::write(
            root.join("m.json"),
            r#"{"fresh": {"cadence": "1d", "requires": [], "update": ["true"]},
                "plain": {"requires": ["no-such-tool", "sh"], "update": ["a one", "b two"]},
                "root": {"requires": [], "update": ["echo hi", "sudo apt-get update"]},
                "said": {"requires": [], "sudo": true, "update": ["curl x | sh"]},
                "denied": {"requires": [], "sudo": false, "update": ["sudo true"]},
                "talks": {"requires": [], "update": ["echo 'run (sudo apt install x)'"]},
                "script": {"script": "modules/own.sh"},
                "built": {"script": "modules/helm.sh"}}"#,
        )
        .unwrap();
        let state = root.join("state/devup");
        fs::create_dir_all(&state).unwrap();
        let stamp = fs::File::create(state.join("fresh")).unwrap();
        stamp.set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
        let env = Env {
            state_home: Some(root.join("state")),
            path: Some("/usr/bin:/bin".into()),
            ..Env::default()
        };
        let manifest = Manifest::read(Source::File(root.join("m.json"))).unwrap();
        let items = plan(&manifest, &env, None).unwrap();
        let by = |name: &str| items.iter().find(|i| i.name == name).unwrap();

        let wait = by("fresh").due_in_seconds.unwrap();
        assert!((82_790..=82_800).contains(&wait), "a day less the hour it ran ago: {wait}");
        assert_eq!(by("plain").due_in_seconds, None);

        assert_eq!(by("plain").needs, ["no-such-tool"]);
        assert_eq!(by("plain").state, PlanState::Missing);
        assert_eq!(by("plain").commands, ["a one", "b two"]);
        assert_eq!(by("plain").script, None);

        let sudo: Vec<&str> = items.iter().filter(|i| i.sudo).map(|i| i.name.as_str()).collect();
        assert_eq!(sudo, ["root", "said", "script", "built"]);

        assert_eq!(by("script").commands, Vec::<String>::new());
        assert_eq!(by("script").script, Some(root.join("modules/own.sh").display().to_string()));
        assert_eq!(by("built").script.as_deref(), Some("modules/helm.sh"));
    }

    /// The built-in modules that ask for the password, so that a script that
    /// starts to, or stops, shows up here and in what the plan tells people.
    #[test]
    fn the_embedded_modules_that_need_sudo() {
        let manifest = Manifest::read(Source::Embedded).unwrap();
        let helpers = sudo_helpers(&manifest);
        assert_eq!(helpers, ["restore_tree", "swap_tree"]);
        let sudo: Vec<&str> = manifest
            .modules
            .iter()
            .filter(|module| needs_sudo(module, &manifest, &helpers))
            .map(|module| module.name.as_str())
            .collect();
        assert_eq!(
            sudo,
            [
                "apt",
                "go",
                "gocryptfs",
                "kubectl",
                "helm",
                "kustomize",
                "lazygit",
                "hadolint",
                "shellcheck",
                "starship",
                "nvim",
                "ollama",
                "awscli"
            ]
        );
    }

    #[test]
    fn functions_and_calls() {
        let script = "# sudo in a comment\nfirst() {\n    sudo install \"$1\"\n}\n\
                      one() { echo \"${1}\"; }\nopen() { x=${1}\n    first \"$x\"\n}\n\
                      if true; then\n    echo no\nfi\n";
        let found = functions(script);
        let names: Vec<&str> = found.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, ["first", "one", "open"]);
        assert!(calls(&found[0].1, "sudo"));
        assert!(!calls(&found[1].1, "sudo"));
        assert!(calls(&found[2].1, "first"), "the body runs on past a brace in its first line");
        assert!(!calls("# sudo true\necho '(sudo apt install x)'\n", "sudo"));
        assert!(calls("  sudo -v\n", "sudo"));
        assert!(!calls("pseudo sudoers\n", "sudo"));
    }
}
