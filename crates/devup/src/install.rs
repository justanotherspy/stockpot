//! Putting tools in place that are not on this machine yet: which ones there
//! are, how each would be installed, and in what order. Nothing here runs
//! anything, [`crate::engine`] does.

use std::fmt::Write as _;

use serde::Serialize;

use crate::{
    env::Env,
    format::{self, BOLD, DIM, GREEN, RESET, YELLOW},
    manifest::{Install, Manifest, Module},
    plan,
};

/// The script that holds the makers' own installers.
pub(crate) const INSTALLERS: &str = "modules/install.sh";

/// A tool that is not here and how it would be installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstallItem {
    /// The module's name, which is what to type.
    pub name: String,
    /// What the module keeps up to date.
    pub description: String,
    /// Where the tool comes from and where it goes.
    pub how: String,
    /// The other tools of the list it needs, which are installed before it.
    pub also: Vec<String>,
    /// The packages it needs from the system, for it and for those.
    pub packages: Vec<String>,
    /// Whether it asks for the password.
    pub sudo: bool,
    /// Why it cannot be installed on this machine, when it cannot.
    pub cannot: Option<String>,
}

/// What kind of machine this is, as far as installing goes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Machine {
    /// Whether it is a Mac, where Homebrew installs what it has.
    pub mac: bool,
    /// Whether its processor is Intel's or AMD's.
    pub intel: bool,
}

impl Machine {
    /// This one.
    pub(crate) fn this() -> Self {
        Self { mac: crate::mac(), intel: std::env::consts::ARCH == "x86_64" }
    }
}

/// What puts one tool in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way<'a> {
    /// Homebrew, by the name it has there.
    Brew(&'a str),
    /// apt, by the name of the package.
    Apt(&'a str),
    /// The maker's own installer, by its name in [`INSTALLERS`].
    Installer(&'a str),
    /// The module's own script.
    Script(&'a str),
}

/// The steps for one tool, those of the tools it needs left out.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Steps<'a> {
    pub way: Way<'a>,
    /// The modules that have to be installed before it.
    pub before: Vec<&'a Module>,
    /// The system's packages that have to be installed before it.
    pub packages: Vec<&'a str>,
}

/// How `module` gets on `machine`, or `None` when it does not.
fn way<'a>(module: &'a Module, install: &'a Install, machine: Machine) -> Option<Way<'a>> {
    let other = if machine.mac { "linux" } else { "macos" };
    let brew = install.brew.as_deref().filter(|_| machine.mac).map(Way::Brew);
    brew.or_else(|| {
        if module.on.as_deref() == Some(other) {
            return None;
        }
        let apt = install.apt.as_deref().map(Way::Apt);
        apt.or_else(|| install.installer.as_deref().map(Way::Installer))
            .or_else(|| module.script.as_deref().map(Way::Script))
    })
}

/// The steps that put `module` in place, as things are now.
pub(crate) fn steps<'a>(
    module: &'a Module,
    manifest: &'a Manifest,
    env: &Env,
    machine: Machine,
) -> Option<Steps<'a>> {
    let install = module.install.as_ref()?;
    let way = way(module, install, machine)?;
    let mut before = Vec::new();
    let mut packages = Vec::new();
    // Homebrew and apt bring along what a package needs.
    let by_hand = matches!(way, Way::Installer(_) | Way::Script(_));
    for want in install.wants.iter().filter(|want| by_hand && !env.has_tool(want)) {
        let tool = manifest.get(want).filter(|tool| tool.install.is_some());
        match tool {
            Some(tool) => before.push(tool),
            None => packages.push(package(want, machine)),
        }
    }
    let brews = machine.mac && (matches!(way, Way::Brew(_)) || !packages.is_empty());
    if brews && !env.has_tool("brew") {
        before.splice(0..0, manifest.get("brew"));
    }
    packages.dedup();
    Some(Steps { way, before, packages })
}

/// The package that has the command `tool`.
fn package(tool: &str, machine: Machine) -> &str {
    match (tool, machine.mac) {
        ("xz", false) => "xz-utils",
        ("bunzip2", _) => "bzip2",
        ("fc-cache", _) => "fontconfig",
        ("fusermount3", _) => "fuse3",
        ("gpg" | "gpgv", true) => "gnupg",
        _ => tool,
    }
}

/// `modules` with what each of them needs before it, every one once.
pub(crate) fn in_order<'a>(
    modules: &[&'a Module],
    manifest: &'a Manifest,
    env: &Env,
    machine: Machine,
) -> Vec<&'a Module> {
    let mut found = Vec::new();
    let mut open = Vec::new();
    for module in modules {
        add(module, manifest, env, machine, &mut open, &mut found);
    }
    found
}

/// Adds `module` to `found` after what it needs. `open` are the ones whose
/// needs are being followed, so that two that need each other end somewhere.
fn add<'a>(
    module: &'a Module,
    manifest: &'a Manifest,
    env: &Env,
    machine: Machine,
    open: &mut Vec<&'a str>,
    found: &mut Vec<&'a Module>,
) {
    let known = |found: &[&Module]| found.iter().any(|other| other.name == module.name);
    if known(found) || open.contains(&module.name.as_str()) {
        return;
    }
    open.push(&module.name);
    for before in steps(module, manifest, env, machine).map_or_default(|s| s.before) {
        add(before, manifest, env, machine, open, found);
    }
    open.pop();
    found.push(module);
}

/// The tools that are not here and have a way to be installed.
pub(crate) fn missing(manifest: &Manifest, env: &Env) -> Vec<InstallItem> {
    let machine = Machine::this();
    let modules = manifest.modules.iter().filter(|module| plan::absent(module, manifest, env));
    modules.filter_map(|module| item(module, manifest, env, machine)).collect()
}

/// How `module` would be installed. `None` when restock does not install it
/// on this kind of machine.
pub(crate) fn item(
    module: &Module,
    manifest: &Manifest,
    env: &Env,
    machine: Machine,
) -> Option<InstallItem> {
    let own = steps(module, manifest, env, machine)?;
    let order = in_order(&[module], manifest, env, machine);
    let mut packages: Vec<String> = Vec::new();
    let mut sudo = false;
    let mut cannot = None;
    for module in &order {
        let Some(steps) = steps(module, manifest, env, machine) else { continue };
        for package in &steps.packages {
            if !packages.iter().any(|known| known == package) {
                packages.push((*package).to_owned());
            }
        }
        let install = module.install.as_ref();
        sudo |= match steps.way {
            Way::Brew(_) => false,
            Way::Apt(_) => true,
            Way::Installer(_) => install.is_some_and(|install| install.sudo),
            Way::Script(_) => plan::asks_for_password(module, manifest),
        };
        sudo |= !machine.mac && !steps.packages.is_empty();
        if let Way::Script(script) = steps.way
            && !machine.intel
            && manifest.script(script).text().is_some_and(|text| plan::calls(&text, "intel_only"))
        {
            cannot = Some(format!(
                "{} is only installed on Intel and AMD processors, and this machine has another",
                module.name
            ));
        }
    }
    if !machine.mac || env.has_tool("brew") || order.iter().any(|module| module.name == "brew") {
        // Homebrew is here, comes along, or is not needed.
    } else if matches!(own.way, Way::Brew(_)) || !packages.is_empty() {
        cannot = Some("it needs Homebrew: https://brew.sh".to_owned());
    }
    let how = match own.way {
        Way::Brew(name) => format!("Homebrew's {name}"),
        Way::Apt(name) => format!("the {name} package, with apt"),
        Way::Installer(_) | Way::Script(_) => {
            module.install.as_ref().map_or_default(|install| install.how.clone())
        }
    };
    let also = order.iter().filter(|other| other.name != module.name);
    Some(InstallItem {
        name: module.name.clone(),
        description: module.description.clone(),
        how,
        also: also.map(|module| module.name.clone()).collect(),
        packages,
        sudo,
        cannot,
    })
}

/// The list as `--install` prints it.
pub(crate) fn text(items: &[InstallItem]) -> String {
    let width = items.iter().map(|item| item.name.chars().count()).max().unwrap_or(0);
    let mut text = format::header("install");
    for item in items {
        let name = crate::plain(&item.name);
        if let Some(cannot) = &item.cannot {
            let cannot = crate::plain(cannot);
            let _ = writeln!(text, "  {YELLOW}-{RESET} {name:<width$} {YELLOW}{cannot}{RESET}");
            continue;
        }
        let how = crate::plain(&item.how);
        let _ = writeln!(text, "  {GREEN}+{RESET} {BOLD}{name:<width$}{RESET} {how}");
        let mut notes = Vec::new();
        if !item.also.is_empty() {
            notes.push(format!("installs {} first", item.also.join(", ")));
        }
        if !item.packages.is_empty() {
            notes.push(format!("adds the packages {}", item.packages.join(", ")));
        }
        if item.sudo {
            notes.push("asks for your password".to_owned());
        }
        if !notes.is_empty() {
            let notes = crate::plain(&notes.join("; "));
            let _ = writeln!(text, "    {:<width$} {DIM}{notes}{RESET}", "");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::manifest::Source;

    const LINUX: Machine = Machine { mac: false, intel: true };
    const MAC: Machine = Machine { mac: true, intel: false };

    /// A machine with nothing but `tools`.
    fn with(tools: &[&str]) -> (tempfile::TempDir, Env) {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        fs::create_dir(&bin).unwrap();
        for tool in tools {
            std::os::unix::fs::symlink("/bin/sh", bin.join(tool)).unwrap();
        }
        let env =
            Env { home: Some(tmp.path().to_path_buf()), path: Some(bin.into()), ..Env::default() };
        (tmp, env)
    }

    fn get(name: &str, env: &Env, machine: Machine) -> Option<InstallItem> {
        let manifest = Manifest::read(Source::Embedded).unwrap();
        item(manifest.get(name).unwrap(), &manifest, env, machine)
    }

    #[test]
    fn what_a_tool_needs_comes_before_it() {
        let (_tmp, env) = with(&["curl"]);
        let gocryptfs = get("gocryptfs", &env, LINUX).unwrap();
        assert_eq!(gocryptfs.also, ["go"]);
        assert_eq!(gocryptfs.packages, ["jq", "fuse3"]);
        assert!(gocryptfs.sudo);
        let bun = get("bun", &env, LINUX).unwrap();
        assert_eq!(bun.packages, ["jq", "unzip"]);
        assert!(bun.sudo, "for the packages");
        let (_tmp, env) = with(&["curl", "jq", "unzip"]);
        assert!(!get("bun", &env, LINUX).unwrap().sudo);
        let claude = get("claude", &env, LINUX).unwrap();
        assert!(claude.packages.is_empty() && claude.also.is_empty() && !claude.sudo);
    }

    #[test]
    fn a_mac_gets_what_homebrew_has() {
        let (_tmp, env) = with(&["curl", "brew"]);
        let kubectl = get("kubectl", &env, MAC).unwrap();
        assert_eq!(kubectl.how, "Homebrew's kubernetes-cli");
        assert!(kubectl.also.is_empty() && kubectl.packages.is_empty() && !kubectl.sudo);
        assert_eq!(kubectl.cannot, None);
        assert_eq!(get("restic", &env, MAC).unwrap().packages, ["jq", "gnupg", "bzip2"]);
        assert_eq!(get("gocryptfs", &env, MAC), None);
        assert_eq!(get("flatpak", &env, MAC), None);
        assert_eq!(get("brew", &env, LINUX), None);

        let (_tmp, env) = with(&["curl"]);
        let kubectl = get("kubectl", &env, MAC).unwrap();
        assert_eq!(kubectl.also, ["brew"]);
        assert!(kubectl.sudo, "Homebrew's own installer asks");
        assert_eq!(get("claude", &env, MAC).unwrap().also, Vec::<String>::new());
    }

    #[test]
    fn a_build_for_another_processor_is_not_offered() {
        let (_tmp, env) = with(&["curl", "jq"]);
        let arm = Machine { mac: false, intel: false };
        assert!(get("kubectl", &env, arm).unwrap().cannot.is_some());
        assert!(get("gocryptfs", &env, arm).unwrap().cannot.is_some(), "its go is not");
        assert_eq!(get("bun", &env, arm).unwrap().cannot, None);
        assert_eq!(get("kubectl", &env, LINUX).unwrap().cannot, None);
    }

    #[test]
    fn modules_that_need_each_other_end_somewhere() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("m.json");
        fs::write(
            &file,
            r#"{"a": {"update": [], "install": {"installer": "a", "wants": ["b"]}},
                "b": {"update": [], "install": {"installer": "b", "wants": ["a", "a"]}}}"#,
        )
        .unwrap();
        let manifest = Manifest::read(Source::File(file)).unwrap();
        let all: Vec<&Module> = manifest.modules.iter().collect();
        let (_tmp, env) = with(&[]);
        let names: Vec<&str> =
            in_order(&all, &manifest, &env, LINUX).iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["b", "a"]);
    }

    /// What is here in another way is not offered a second time.
    #[test]
    fn only_what_is_not_here_is_missing() {
        let manifest = Manifest::read(Source::Embedded).unwrap();
        let names = |env: &Env| -> Vec<String> {
            missing(&manifest, env).into_iter().map(|item| item.name).collect()
        };
        let (_tmp, env) = with(&["go", "node", "cargo", "aws"]);
        let found = names(&env);
        for here in ["go", "node", "rust", "awscli", "apt", "gobin", "skills"] {
            assert!(!found.iter().any(|name| name == here), "{here}");
        }
        for gone in ["claude", "uv", "bun", "blesh", "restic"] {
            assert!(found.iter().any(|name| name == gone), "{gone}");
        }
        let (tmp, env) = with(&[]);
        assert!(names(&env).iter().any(|name| name == "node"));
        fs::create_dir(tmp.path().join(".nvm")).unwrap();
        fs::write(tmp.path().join(".nvm/nvm.sh"), "").unwrap();
        assert!(!names(&env).iter().any(|name| name == "node"));
    }
}
