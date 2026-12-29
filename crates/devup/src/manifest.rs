//! The module manifest: where it comes from and what an entry says.

use std::path::{Path, PathBuf};

use color_eyre::eyre::{Result, WrapErr, eyre};
use serde_json::Value;

use crate::env::Env;

/// The manifest built into the binary.
const EMBEDDED: &str = include_str!("../modules.json");

/// Every file under `modules/`, by the path the manifest uses. `lib.sh` is
/// sourced by the others.
pub const SCRIPTS: &[(&str, &str)] = &[
    ("modules/awscli.asc", include_str!("../modules/awscli.asc")),
    ("modules/restic.asc", include_str!("../modules/restic.asc")),
    ("modules/awscli.sh", include_str!("../modules/awscli.sh")),
    ("modules/blesh.sh", include_str!("../modules/blesh.sh")),
    ("modules/brew.sh", include_str!("../modules/brew.sh")),
    ("modules/cargobins.sh", include_str!("../modules/cargobins.sh")),
    ("modules/claude.sh", include_str!("../modules/claude.sh")),
    ("modules/go.sh", include_str!("../modules/go.sh")),
    ("modules/flatpak.sh", include_str!("../modules/flatpak.sh")),
    ("modules/gobin.sh", include_str!("../modules/gobin.sh")),
    ("modules/gocryptfs.sh", include_str!("../modules/gocryptfs.sh")),
    ("modules/golangci-lint.sh", include_str!("../modules/golangci-lint.sh")),
    ("modules/hadolint.sh", include_str!("../modules/hadolint.sh")),
    ("modules/helm.sh", include_str!("../modules/helm.sh")),
    ("modules/hey.sh", include_str!("../modules/hey.sh")),
    ("modules/install.sh", include_str!("../modules/install.sh")),
    ("modules/kubectl.sh", include_str!("../modules/kubectl.sh")),
    ("modules/kustomize.sh", include_str!("../modules/kustomize.sh")),
    ("modules/lazygit.sh", include_str!("../modules/lazygit.sh")),
    ("modules/lib.sh", include_str!("../modules/lib.sh")),
    ("modules/nerd-fonts.sh", include_str!("../modules/nerd-fonts.sh")),
    ("modules/node.sh", include_str!("../modules/node.sh")),
    ("modules/nvim.sh", include_str!("../modules/nvim.sh")),
    ("modules/ollama.sh", include_str!("../modules/ollama.sh")),
    ("modules/restic.sh", include_str!("../modules/restic.sh")),
    ("modules/shellcheck.sh", include_str!("../modules/shellcheck.sh")),
    ("modules/skills.sh", include_str!("../modules/skills.sh")),
    ("modules/starship.sh", include_str!("../modules/starship.sh")),
];

/// Where a manifest was read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The copy built into the binary.
    Embedded,
    /// A manifest file named by `DEVUP_MANIFEST` or the user's config.
    File(PathBuf),
    /// `modules.json` in the checkout `DEVUP_DIR` names.
    Checkout(PathBuf),
}

/// Where a module's script is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Script {
    /// A file on disk, run in place.
    Disk(PathBuf),
    /// Built into the binary, by its manifest path.
    Embedded(&'static str, &'static str),
    /// Neither: the path that was looked for.
    Missing(PathBuf),
}

impl Script {
    /// The script's text, when it can be read.
    #[must_use]
    pub fn text(&self) -> Option<String> {
        match self {
            Self::Disk(path) => std::fs::read_to_string(path).ok(),
            Self::Embedded(_, text) => Some((*text).to_owned()),
            Self::Missing(_) => None,
        }
    }
}

/// How `--install` puts a tool in place that is not there. The module's own
/// script does it, unless this names another way.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Install {
    /// The maker's own installer, by its name in `modules/install.sh`.
    pub installer: Option<String>,
    /// Where the tool comes from and where it goes, for people.
    pub how: String,
    /// The commands that must be there first. One that a module installs
    /// brings that module along, the others come from the system's packages.
    pub wants: Vec<String>,
    /// A tool that stands for this one: with it here, nothing is missing.
    pub unless: Option<String>,
    /// The system package it is on Linux, instead of a script.
    pub apt: Option<String>,
    /// What Homebrew calls it, which is how a Mac gets it.
    pub brew: Option<String>,
    /// Whether it asks for the password, where only the entry can tell.
    pub sudo: bool,
}

/// One entry of the manifest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Module {
    /// The entry's key, which is what a user types.
    pub name: String,
    /// What the module updates.
    pub description: String,
    /// How long a success counts for in a bare run: `12h`, `1d`, `2w`.
    pub cadence: Option<String>,
    /// The one system it is for, `linux` or `macos`, where the entry says so.
    pub on: Option<String>,
    /// The tool it updates where that has its own way to stay up to date. One
    /// that Homebrew installed is Homebrew's to update, so then the module is
    /// skipped.
    pub own: Option<String>,
    /// The commands that must exist, when the entry names any.
    pub requires: Option<Vec<String>>,
    /// Any one of these must be there, or there is nothing to update: a file
    /// or folder, which may start with `~`, `$DATA`, `$NVM` or `$GOPATH` (see
    /// [`Env::place`]), or a tool on `PATH` by its name.
    pub needs: Vec<String>,
    /// The commands that update the tool, run in one shell.
    pub update: Vec<String>,
    /// The script that updates the tool, instead of `update`.
    pub script: Option<String>,
    /// The command that prints the tool's bash completions.
    pub completions: Option<String>,
    /// Whether it asks for the password, where the entry says so. Without
    /// that, the plan reads it from the commands and the script.
    pub sudo: Option<bool>,
    /// How to put the tool in place, where restock can.
    pub install: Option<Install>,
}

impl Module {
    /// Reads one manifest entry.
    fn parse(name: &str, entry: &Value) -> Self {
        let text = |value: &Value| given(value).map(raw);
        // A command or a requirement is a line, so one with line breaks is
        // several, as in the original's `jq -r | while read`.
        let lines = |value: &Value| -> Vec<String> {
            let items =
                value.as_array().map_or_else(|| vec![raw(value)], |a| a.iter().map(raw).collect());
            items.iter().flat_map(|item| item.split('\n')).map(str::to_owned).collect()
        };
        let field = |key: &str| entry.get(key).unwrap_or(&Value::Null);
        Self {
            name: name.to_owned(),
            description: text(field("description")).unwrap_or_default(),
            cadence: text(field("cadence")),
            on: text(field("on")),
            own: text(field("own")),
            requires: given(field("requires")).map(lines),
            needs: given(field("needs")).map_or_default(lines),
            update: given(field("update")).map_or_default(lines),
            // The original asks whether it is empty, not whether it is there.
            script: text(field("script")).filter(|script| !script.is_empty()),
            completions: text(field("completions").get("generate").unwrap_or(&Value::Null)),
            sudo: field("sudo").as_bool(),
            install: field("install").as_object().map(|install| {
                let field = |key: &str| install.get(key).unwrap_or(&Value::Null);
                Install {
                    installer: text(field("installer")),
                    how: text(field("how")).unwrap_or_default(),
                    wants: given(field("wants")).map_or_default(lines),
                    unless: text(field("unless")),
                    apt: text(field("apt")),
                    brew: text(field("brew")),
                    sudo: field("sudo").as_bool().unwrap_or_default(),
                }
            }),
        }
    }

    /// The commands a declarative module needs: its `requires`, or its name.
    #[must_use]
    pub fn required_tools(&self) -> Vec<String> {
        self.requires.clone().unwrap_or_else(|| vec![self.name.clone()])
    }
}

/// `value`, unless it is null or false (which jq's `//` treats as absent).
fn given(value: &Value) -> Option<&Value> {
    (!matches!(value, Value::Null | Value::Bool(false))).then_some(value)
}

/// A value as `jq -r` prints it: a string bare, anything else as JSON.
fn raw(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// The modules in run order, and where they came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// Where the manifest was read from.
    pub source: Source,
    /// The entries, in document order.
    pub modules: Vec<Module>,
}

impl Manifest {
    /// Finds and reads the manifest: `DEVUP_MANIFEST`, then
    /// `~/.config/stockpot/devup.json` when it exists, then `modules.json` in
    /// `DEVUP_DIR`, then the embedded one. A variable that names a missing
    /// file is an error, never a silent fallback.
    ///
    /// # Errors
    ///
    /// When the chosen file cannot be read or is not a JSON object of objects.
    pub fn load(env: &Env) -> Result<Self> {
        Ok(Self::read(Source::find(env)?)?.for_this_system(crate::mac()))
    }

    /// The manifest with the modules for every system. What only a Linux
    /// module updates can be installed on a Mac too, by Homebrew.
    ///
    /// # Errors
    ///
    /// As for [`Manifest::load`].
    pub fn whole(env: &Env) -> Result<Self> {
        Self::read(Source::find(env)?)
    }

    /// The manifest without the modules that are for another system.
    #[must_use]
    pub fn for_this_system(mut self, mac: bool) -> Self {
        let here = if mac { "macos" } else { "linux" };
        self.modules.retain(|module| module.on.as_deref().is_none_or(|on| on == here));
        self
    }

    /// Reads the manifest at `source`.
    ///
    /// # Errors
    ///
    /// As for [`Manifest::load`].
    pub fn read(source: Source) -> Result<Self> {
        let Some(path) = source.path() else {
            return Self::parse(EMBEDDED, source);
        };
        if !path.is_file() {
            return Err(eyre!("manifest not found: {}", path.display()));
        }
        let text = std::fs::read_to_string(&path)
            .wrap_err_with(|| format!("cannot read {}", path.display()))?;
        Self::parse(&text, source).wrap_err_with(|| format!("bad manifest {}", path.display()))
    }

    /// Reads a manifest from its text.
    fn parse(text: &str, source: Source) -> Result<Self> {
        let value: Value = serde_json::from_str(text).wrap_err("not valid JSON")?;
        let entries = value.as_object().ok_or_else(|| eyre!("not a JSON object"))?;
        let modules = entries
            .iter()
            .map(|(name, entry)| {
                if entry.is_object() {
                    Ok(Module::parse(name, entry))
                } else {
                    Err(eyre!("module '{name}' is not a JSON object"))
                }
            })
            .collect::<Result<_>>()?;
        Ok(Self { source, modules })
    }

    /// The module called `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Module> {
        self.modules.iter().find(|module| module.name == name)
    }

    /// Finds a module's script: next to the manifest first, then embedded.
    #[must_use]
    pub fn script(&self, script: &str) -> Script {
        let on_disk = self.source.dir().map(|dir| dir.join(script));
        if let Some(path) = &on_disk
            && path.is_file()
        {
            return Script::Disk(path.clone());
        }
        match SCRIPTS.iter().find(|(path, _)| *path == script) {
            Some((path, text)) => Script::Embedded(path, text),
            None => Script::Missing(on_disk.unwrap_or_else(|| PathBuf::from(script))),
        }
    }
}

impl Source {
    /// Which manifest `env` selects.
    ///
    /// # Errors
    ///
    /// When the current directory is needed to resolve a relative path and
    /// cannot be read.
    pub fn find(env: &Env) -> Result<Self> {
        let absolute = |path: &Path| {
            std::path::absolute(path).wrap_err_with(|| format!("cannot resolve {}", path.display()))
        };
        if let Some(path) = &env.manifest {
            return Ok(Self::File(absolute(path)?));
        }
        if let Some(path) = env.user_manifest().filter(|path| path.is_file()) {
            return Ok(Self::File(absolute(&path)?));
        }
        if let Some(dir) = &env.dir {
            return Ok(Self::Checkout(absolute(dir)?));
        }
        Ok(Self::Embedded)
    }

    /// The manifest file, unless it is the embedded one.
    #[must_use]
    pub fn path(&self) -> Option<PathBuf> {
        match self {
            Self::Embedded => None,
            Self::File(path) => Some(path.clone()),
            Self::Checkout(dir) => Some(dir.join("modules.json")),
        }
    }

    /// The directory the manifest's scripts are looked up in.
    fn dir(&self) -> Option<&Path> {
        match self {
            Self::Embedded => None,
            Self::File(path) => path.parent(),
            Self::Checkout(dir) => Some(dir),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn embedded() -> Manifest {
        Manifest::read(Source::Embedded).unwrap()
    }

    /// The structural checks of the original's `test/check.sh`.
    #[test]
    fn the_embedded_manifest_is_well_formed() {
        let raw: Value = serde_json::from_str(EMBEDDED).unwrap();
        let raw = raw.as_object().unwrap();
        let names: Vec<&str> = raw.keys().map(String::as_str).collect();
        assert_eq!(names[0], "apt", "OS packages come before the tools built on them");
        let manifest = embedded();
        let parsed: Vec<&str> = manifest.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(parsed, names);
        assert_eq!(names.len(), 31);
        for (name, entry) in raw {
            let entry = entry.as_object().unwrap();
            assert_ne!(entry.contains_key("update"), entry.contains_key("script"), "{name}");
            for key in entry.keys() {
                assert!(
                    [
                        "description",
                        "requires",
                        "needs",
                        "update",
                        "script",
                        "completions",
                        "cadence",
                        "sudo",
                        "on",
                        "own",
                        "install"
                    ]
                    .contains(&key.as_str()),
                    "{name}.{key}"
                );
            }
            let on = entry.get("on").map(|on| on.as_str().unwrap());
            assert!(matches!(on, None | Some("linux" | "macos")), "{name}");
            // Without one it would be due again the moment it had run.
            let cadence = entry.get("cadence").and_then(Value::as_str).unwrap_or_default();
            assert!(crate::format::cadence_seconds(cadence).is_some(), "{name}");
        }
    }

    /// Every module that needs apt, or fetches a build for Linux only, stays
    /// off a Mac, where Homebrew leads.
    #[test]
    fn each_system_gets_its_own_modules() {
        let names = |mac| -> Vec<String> {
            embedded().for_this_system(mac).modules.into_iter().map(|module| module.name).collect()
        };
        let (linux, mac) = (names(false), names(true));
        assert_eq!((linux.len(), linux[0].as_str()), (30, "apt"));
        assert!(!linux.contains(&"brew".to_owned()));
        assert_eq!(
            mac,
            [
                "brew",
                "rust",
                "cargobins",
                "gobin",
                "restic",
                "golangci-lint",
                "node",
                "uv",
                "bun",
                "blesh",
                "gh-extensions",
                "sprite",
                "hey",
                "skills",
                "claude",
                "grok"
            ]
        );
        for module in embedded().for_this_system(true).modules {
            let text = module.script.as_deref().and_then(|script| {
                SCRIPTS.iter().find(|(path, _)| *path == script).map(|(_, text)| *text)
            });
            let lines = module.update.iter().map(String::as_str).chain(text);
            for line in lines {
                for linux in ["sudo ", "intel_only", "apt "] {
                    assert!(!line.contains(linux), "{}: {linux}", module.name);
                }
            }
        }
    }

    /// After `stockpot link` these names are stockpot itself, which Homebrew or
    /// cargo upgrades as one. A module that asks one of them to upgrade itself
    /// is refused by it, and so fails on every run.
    #[test]
    fn no_module_asks_stockpot_to_upgrade_itself() {
        let own = ["stockpot", "garlic", "garnish", "shuck", "restock", "devup"];
        for module in &embedded().modules {
            assert!(!own.contains(&module.name.as_str()), "{}", module.name);
            for command in &module.update {
                let tool = command.split_whitespace().next().unwrap_or_default();
                assert!(!own.contains(&tool), "{}: {command}", module.name);
            }
        }
    }

    /// A script that is fetched and handed to sh with nothing to check it
    /// against is trusted with whatever it runs as. Where that is root, the
    /// module's line in the plan says so before anyone says yes.
    #[test]
    fn a_module_that_runs_an_unchecked_script_as_root_says_so() {
        let manifest = embedded();
        let mut found = Vec::new();
        for module in &manifest.modules {
            let text = module
                .script
                .as_deref()
                .and_then(|script| SCRIPTS.iter().find(|(path, _)| *path == script))
                .map_or("", |(_, text)| *text);
            if module.sudo == Some(true) && text.contains("run_installer ") {
                assert!(module.description.contains("not checked"), "{}", module.description);
                found.push(module.name.as_str());
            }
        }
        assert_eq!(found, ["ollama"]);
    }

    /// What `--install` needs to know is there, and what it says is true.
    #[test]
    fn every_way_to_install_is_complete() {
        let manifest = embedded();
        let installers = SCRIPTS.iter().find(|(path, _)| *path == "modules/install.sh").unwrap().1;
        let mut without = Vec::new();
        for module in &manifest.modules {
            let name = &module.name;
            let Some(install) = &module.install else {
                without.push(name.as_str());
                continue;
            };
            assert_eq!(install.how.is_empty(), install.apt.is_some(), "{name}");
            if let Some(installer) = &install.installer {
                let line = installers
                    .lines()
                    .find(|line| line.trim_start().starts_with(&format!("{installer}) ")))
                    .unwrap_or_else(|| panic!("no installer for {name}"));
                let unchecked = line.contains("installer http");
                assert_eq!(install.how.contains("not checked"), unchecked, "{name}");
            } else if install.apt.is_none() {
                let text = manifest.script(module.script.as_deref().unwrap()).text().unwrap();
                assert!(text.contains("installing"), "{name}'s script never installs");
            }
        }
        // These only refresh what something else put there.
        assert_eq!(without, ["apt", "cargobins", "gobin", "gh-extensions", "skills"]);
    }

    #[test]
    fn every_script_in_the_manifest_is_embedded() {
        let manifest = embedded();
        let scripts: Vec<&str> =
            manifest.modules.iter().filter_map(|m| m.script.as_deref()).collect();
        assert_eq!(scripts.len(), 24);
        for script in &scripts {
            let Script::Embedded(_, text) = manifest.script(script) else {
                panic!("{script} is not embedded");
            };
            // The engine runs an embedded script with bash.
            assert!(text.starts_with("#!/usr/bin/env bash\n"), "{script}");
        }
        // And the other way round: nothing embedded is left over.
        for (path, _) in SCRIPTS {
            assert!(
                Path::new(path).extension().is_some_and(|extension| extension == "asc")
                    || ["modules/lib.sh", "modules/install.sh"].contains(path)
                    || scripts.contains(path),
                "{path} is unused"
            );
        }
    }

    #[test]
    fn every_file_in_modules_is_embedded() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("modules");
        for entry in std::fs::read_dir(dir).unwrap() {
            let name = format!("modules/{}", entry.unwrap().file_name().to_str().unwrap());
            assert!(SCRIPTS.iter().any(|(path, _)| *path == name), "{name} is not embedded");
        }
    }

    #[test]
    fn a_manifest_on_disk_wins_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let write = |path: &str, name: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!(r#"{{"{name}": {{"update": []}}}}"#)).unwrap();
            path
        };
        let first = |env: &Env| Manifest::load(env).unwrap().modules[0].name.clone();
        let mut env = Env { home: Some(root.join("home")), ..Env::default() };
        assert_eq!(first(&env), "apt");
        write("checkout/modules.json", "checkout");
        env.dir = Some(root.join("checkout"));
        assert_eq!(first(&env), "checkout");
        write("home/.config/stockpot/devup.json", "user");
        assert_eq!(first(&env), "user");
        env.manifest = Some(write("explicit.json", "explicit"));
        assert_eq!(first(&env), "explicit");
        env.manifest = Some(root.join("absent.json"));
        let error = Manifest::load(&env).unwrap_err().to_string();
        assert!(error.starts_with("manifest not found: "), "{error}");
    }

    #[test]
    fn scripts_are_looked_up_next_to_the_manifest_then_embedded() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("modules")).unwrap();
        std::fs::write(tmp.path().join("modules/go.sh"), "mine").unwrap();
        let path = tmp.path().join("m.json");
        std::fs::write(&path, "{}").unwrap();
        let manifest = Manifest::read(Source::File(path)).unwrap();
        assert_eq!(manifest.script("modules/go.sh").text().unwrap(), "mine");
        assert!(matches!(manifest.script("modules/helm.sh"), Script::Embedded(..)));
        assert_eq!(
            manifest.script("modules/no.sh"),
            Script::Missing(tmp.path().join("modules/no.sh"))
        );
    }

    #[test]
    fn a_malformed_manifest_is_an_error() {
        for bad in ["", "[]", "{\"a\": 1}", "{"] {
            assert!(Manifest::parse(bad, Source::Embedded).is_err(), "{bad}");
        }
    }

    #[test]
    fn entries_read_like_jq_reads_them() {
        let text = r#"{"a": {"requires": "x", "update": ["one\ntwo", "three"], "cadence": null},
                       "b": {"requires": ["x", "y"], "script": false,
                             "completions": {"generate": "g"}}}"#;
        let manifest = Manifest::parse(text, Source::Embedded).unwrap();
        let (a, b) = (&manifest.modules[0], &manifest.modules[1]);
        assert_eq!(a.requires.as_deref().unwrap(), ["x"]);
        assert_eq!(a.update, ["one", "two", "three"]);
        assert_eq!(a.cadence, None);
        assert_eq!(b.required_tools(), ["x", "y"]);
        assert_eq!(b.script, None);
        assert_eq!(b.completions.as_deref(), Some("g"));
        // An empty script is no script: the entry's commands run.
        let empty = r#"{"a": {"script": "", "update": ["one"]}}"#;
        assert_eq!(Manifest::parse(empty, Source::Embedded).unwrap().modules[0].script, None);
    }
}
