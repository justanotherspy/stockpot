//! Runs modules one after the other and prints the summary.
//!
//! Each module is a process of its own, so no failure can stop the rest. The
//! commands of one declarative module share one bash, so a `cd` or a variable
//! set by one is there for the next.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fmt::Write as _,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
    time::{Instant, SystemTime},
};

use color_eyre::eyre::{Result, WrapErr, eyre};
use tempfile::TempDir;

use crate::{
    env::Env,
    format::{self, BOLD, DIM, GREEN, RED, RESET, YELLOW, shell_quote},
    install::{self, INSTALLERS, Machine, Way},
    interrupt::Interrupt,
    manifest::{Manifest, Module, SCRIPTS, Script},
    plan,
};

/// The exit code by which a module says its tool is not installed.
const NOT_INSTALLED: i32 = 90;

/// The functions behind a declarative module. The generated call follows it.
///
/// `brewed` is for a command that a tool from Homebrew refuses, because
/// Homebrew updates it.
///
/// The commands get the terminal as stdin: apt's confirmation must read the
/// keyboard. There is no trap for INT on purpose: with one, bash holds the
/// signal back until the command in the foreground ends, also when it arrives
/// just before that command starts and so never reaches it.
const PRELUDE: &str = r#"set -u
brewed() { # brewed <tool>
    case "$(readlink -f "$(command -v "$1")")" in
        */Cellar/* | */Caskroom/*) echo "$1 is Homebrew's to update" ;;
        *) return 1 ;;
    esac
}
install_completions() { # install_completions <module> <generate command>
    local gen="$2" dest
    [ -n "$gen" ] || return 0
    dest="${XDG_DATA_HOME:-$HOME/.local/share}/bash-completion/completions/$1"
    mkdir -p "${dest%/*}"
    if eval "$gen" > "$dest.tmp" 2>/dev/null && [ -s "$dest.tmp" ]; then
        if cmp -s "$dest.tmp" "$dest"; then rm -f "$dest.tmp"; return 0; fi
        mv "$dest.tmp" "$dest"
        echo "bash completions installed -> $dest"
    else
        rm -f "$dest.tmp"
        echo "completions generation failed for $1 (non-fatal)" >&2
    fi
    return 0
}
"#;

/// How a module ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// It succeeded.
    Ok,
    /// It was not run: its last success is recent. Holds the note to show.
    Fresh(String),
    /// There was nothing for it to update. Holds why.
    Skipped(String),
    /// It failed.
    Failed,
}

/// What a module's process came to.
enum Ended {
    /// It succeeded, failed or skipped.
    With(Outcome),
    /// Ctrl-C: nothing else may start.
    Interrupted,
}

/// A run in progress.
pub(crate) struct Engine<'a> {
    manifest: &'a Manifest,
    env: &'a Env,
    state_dir: PathBuf,
    interrupt: &'a Interrupt,
    /// Explicitly named modules always run, only bare runs honour cadence.
    forced: bool,
    /// The embedded scripts, written out when the first one is needed.
    scripts: Option<TempDir>,
    /// Held for as long as the engine lives. Modules do not inherit it.
    _lock: File,
}

impl<'a> Engine<'a> {
    /// Prepares a run. Fails when another one is under way.
    pub(crate) fn new(
        manifest: &'a Manifest,
        env: &'a Env,
        interrupt: &'a Interrupt,
        forced: bool,
    ) -> Result<Self> {
        let state_dir = env.state_dir()?;
        let lock = lock(&state_dir)?;
        Ok(Self { manifest, env, state_dir, interrupt, forced, scripts: None, _lock: lock })
    }

    /// Runs `selected` in order and prints the summary. Returns the number of
    /// failed modules, or `None` when Ctrl-C stopped the run.
    pub(crate) fn run(&mut self, selected: &[&Module]) -> Option<usize> {
        let mut results: HashMap<&str, (Outcome, u64)> = HashMap::new();
        for module in selected {
            if self.interrupt.seen() {
                return None;
            }
            if !self.forced
                && let Some((age, cadence)) = plan::fresh(module, &self.state_dir)
            {
                let note = format!("ran {} ago, cadence {cadence}", format::human_age(age));
                results.insert(&module.name, (Outcome::Fresh(note), 0));
                continue;
            }
            print(&format::header(&module.name));
            let start = Instant::now();
            let Ended::With(outcome) = self.run_module(module) else { return None };
            // One with a cadence that found nothing to do counts as looked at
            // too, unless the plan can say why it is skipped. Otherwise it
            // would be in every plan and never do anything.
            let looked = module.cadence.is_some()
                && matches!(outcome, Outcome::Skipped(_))
                && plan::why_skipped(module, self.manifest, self.env).is_none();
            if (outcome == Outcome::Ok || looked)
                && let Err(error) = self.stamp(&module.name)
            {
                complain(&format!(
                    "{}: cannot record the run of {}: {error}",
                    crate::me(),
                    module.name
                ));
            }
            results.insert(&module.name, (outcome, start.elapsed().as_secs()));
        }
        let (text, failed) = summary(selected, &results);
        print(&text);
        Some(failed)
    }

    /// Installs the tools of `modules`, which come in the order they need each
    /// other, and prints the summary. Returns as [`Self::run`] does.
    pub(crate) fn install(&mut self, modules: &[&Module], machine: Machine) -> Option<usize> {
        let mut results: HashMap<&str, (Outcome, u64)> = HashMap::new();
        let mut looked_up = false;
        for module in modules {
            if self.interrupt.seen() {
                return None;
            }
            print(&format::header(&module.name));
            let start = Instant::now();
            let Ended::With(outcome) = self.install_one(module, machine, &mut looked_up) else {
                return None;
            };
            if outcome == Outcome::Ok
                && let Err(error) = self.stamp(&module.name)
            {
                complain(&format!(
                    "{}: cannot record the run of {}: {error}",
                    crate::me(),
                    module.name
                ));
            }
            results.insert(&module.name, (outcome, start.elapsed().as_secs()));
        }
        let (text, failed) = summary(modules, &results);
        print(&text);
        print(&self.not_on_the_path(modules));
        Some(failed)
    }

    /// Installs one tool, after the packages it needs. `looked_up` says
    /// whether apt has read its lists in this run.
    fn install_one(&mut self, module: &Module, machine: Machine, looked_up: &mut bool) -> Ended {
        let failed = |why: &str| {
            complain(&format!("{}: {}: {why}", crate::me(), module.name));
            Ended::With(Outcome::Failed)
        };
        let Some(steps) = install::steps(module, self.manifest, self.env, machine) else {
            return failed("there is no way to install it here");
        };
        // They came first, so one that is still named did not make it.
        if let Some(before) = steps.before.first() {
            return failed(&format!("it needs {}, which is not here", before.name));
        }
        let mut packages = steps.packages;
        if let Way::Apt(name) | Way::Brew(name) = steps.way {
            packages.push(name);
        }
        let mut commands: Vec<Vec<&str>> = Vec::new();
        if !packages.is_empty() && machine.mac {
            commands.push([vec!["brew", "install"], packages].concat());
        } else if !packages.is_empty() {
            if !*looked_up {
                commands.push(vec!["sudo", "apt-get", "update", "-qq"]);
                *looked_up = true;
            }
            commands.push([vec!["sudo", "apt-get", "install", "-y"], packages].concat());
        }
        for command in commands {
            print(&format!("+ {}\n", command.join(" ")));
            let Some((program, args)) = command.split_first() else { continue };
            let status = self.start(program).args(args).status();
            if let Some(ended) = self.unless_done(module, status) {
                return ended;
            }
        }
        let status = match steps.way {
            Way::Apt(_) | Way::Brew(_) => None,
            Way::Installer(name) => {
                Some(self.script(INSTALLERS, |command| command.arg(name).env(INSTALL, "1")))
            }
            Way::Script(script) => Some(self.script(script, |command| command.env(INSTALL, "1"))),
        };
        if let Some(ended) = status.and_then(|status| self.unless_done(module, status)) {
            return ended;
        }
        if plan::absent(module, self.manifest, self.env) {
            return failed("its installer said nothing went wrong, but the tool is not here");
        }
        Ended::With(Outcome::Ok)
    }

    /// How a step that did not succeed ends the module, `None` when it did.
    fn unless_done(&self, module: &Module, status: io::Result<ExitStatus>) -> Option<Ended> {
        match status {
            Ok(status) if self.interrupt.stops_after(status) => Some(Ended::Interrupted),
            Ok(status) if status.success() => None,
            Ok(_) => Some(Ended::With(Outcome::Failed)),
            Err(error) => {
                complain(&format!("{}: cannot install {}: {error}", crate::me(), module.name));
                Some(Ended::With(Outcome::Failed))
            }
        }
    }

    /// What to add to the shell's startup file for the tools that are here
    /// now but that the terminal this was typed in would not find.
    fn not_on_the_path(&self, modules: &[&Module]) -> String {
        let given: Vec<PathBuf> =
            self.env.given_path.as_ref().map_or_default(|p| std::env::split_paths(p).collect());
        let mut folders: Vec<PathBuf> = Vec::new();
        for tool in modules.iter().flat_map(|module| plan::commands(module, self.manifest)) {
            let folder = self.env.find(&tool).and_then(|p| p.parent().map(Path::to_path_buf));
            folders.extend(folder.filter(|dir| !given.contains(dir) && !folders.contains(dir)));
        }
        if folders.is_empty() {
            return String::new();
        }
        let mut text = "\n  This terminal does not look in every folder something went to. \
                        Open a new one.\n  If a tool is not found there either, add this to your \
                        shell's startup file:\n"
            .to_owned();
        for folder in folders {
            let folder = crate::plain(&self.env.show(&folder));
            let folder =
                folder.strip_prefix("~/").map_or_else(|| folder.clone(), |f| format!("$HOME/{f}"));
            let _ = writeln!(text, "    export PATH=\"{folder}:$PATH\"");
        }
        text
    }

    /// Runs one module's process.
    fn run_module(&mut self, module: &Module) -> Ended {
        if module.own.as_deref().is_some_and(|own| self.env.from_brew(own)) {
            return Ended::With(self.skipped(module));
        }
        let status = match &module.script {
            Some(script) => {
                // The original never looked at `requires` here. Doing so keeps
                // the run in step with what the plan says.
                let missing = |tool: &String| !self.env.has_tool(tool);
                if module.requires.iter().flatten().any(missing) {
                    return Ended::With(self.skipped(module));
                }
                self.run_script(script)
            }
            None => self.start("bash").arg("-c").arg(declarative(module)).arg("devup").status(),
        };
        match status {
            Ok(status) if self.interrupt.stops_after(status) => Ended::Interrupted,
            Ok(status) => Ended::With(match status.code() {
                Some(0) => Outcome::Ok,
                Some(NOT_INSTALLED) => self.skipped(module),
                _ => Outcome::Failed,
            }),
            Err(error) => {
                complain(&format!("{}: cannot run {}: {error}", crate::me(), module.name));
                Ended::With(Outcome::Failed)
            }
        }
    }

    /// A module that skipped itself, with the reason a plan gives for it.
    fn skipped(&self, module: &Module) -> Outcome {
        let why = plan::why_skipped(module, self.manifest, self.env);
        Outcome::Skipped(why.unwrap_or_else(|| "nothing to update".to_owned()))
    }

    /// A module's process. It starts in the home directory: a checkout someone
    /// happens to stand in can name the cargo, and more, that would run there.
    fn start(&self, program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        // Only `--install` says this, never the shell it was typed in.
        command.env_remove(INSTALL);
        if let Some(path) = &self.env.path {
            command.env("PATH", path);
        }
        if let Some(home) = self.env.home.as_ref().filter(|home| home.is_dir()) {
            command.current_dir(home);
        }
        command
    }

    /// Runs a script module: a file on disk by itself, an embedded one through
    /// bash, which also works where the temp directory may not hold programs.
    fn run_script(&mut self, script: &str) -> io::Result<ExitStatus> {
        self.script(script, |command| command)
    }

    /// [`Self::run_script`] with the last touches of `ready` on the command.
    fn script(
        &mut self,
        script: &str,
        ready: impl Fn(&mut Command) -> &mut Command,
    ) -> io::Result<ExitStatus> {
        /// `ENOEXEC`: an executable without a `#!` line, which a shell runs.
        const NO_EXEC: i32 = 8;
        match self.manifest.script(script) {
            Script::Disk(path) => match ready(&mut self.start(&path)).status() {
                Err(error) if error.raw_os_error() == Some(NO_EXEC) => {
                    ready(self.start("bash").arg(&path)).status()
                }
                result => result,
            },
            Script::Embedded(path, _) => {
                let path = self.embedded_dir()?.join(path);
                ready(self.start("bash").arg(path)).status()
            }
            Script::Missing(path) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no such script: {}", path.display()),
            )),
        }
    }

    /// The private directory that holds the embedded scripts, `lib.sh` with
    /// them. It goes away with the engine.
    fn embedded_dir(&mut self) -> io::Result<&Path> {
        let dir = match self.scripts.take() {
            Some(dir) => dir,
            None => write_scripts()?,
        };
        Ok(self.scripts.insert(dir).path())
    }

    /// Records a success, which is what cadence counts from.
    fn stamp(&self, name: &str) -> io::Result<()> {
        fs::create_dir_all(&self.state_dir)?;
        let file = OpenOptions::new().create(true).append(true).open(self.state_dir.join(name))?;
        file.set_modified(SystemTime::now())
    }
}

/// Takes the lock that allows one run at a time: two would race on the same
/// trees in /usr/local and /opt. The original takes the same one.
pub(crate) fn lock(state_dir: &Path) -> Result<File> {
    let cannot = || format!("cannot write to {}", state_dir.display());
    fs::create_dir_all(state_dir).wrap_err_with(cannot)?;
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir.join(".lock"))
        .wrap_err_with(cannot)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(eyre!("another {} is already running", crate::me())),
        Err(TryLockError::Error(error)) => Err(error).wrap_err_with(cannot),
    }
}

/// Tells a script to install a tool that is not there instead of skipping it.
const INSTALL: &str = "DEVUP_INSTALL";

/// Runs one embedded script so that it installs its tool.
pub(crate) fn install(script: &str) -> io::Result<ExitStatus> {
    let scripts = write_scripts()?;
    let mut command = Command::new("bash");
    command.arg(scripts.path().join(script)).env(INSTALL, "1");
    if let Some(path) = Env::from_process().path {
        command.env("PATH", path);
    }
    if let Some(home) = std::env::home_dir().filter(|home| home.is_dir()) {
        command.current_dir(home);
    }
    command.status()
}

/// Writes every embedded script to a new directory only this user can enter.
fn write_scripts() -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("devup-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir()?;
    fs::create_dir(dir.path().join("modules"))?;
    for (path, text) in SCRIPTS {
        fs::write(dir.path().join(path), text)?;
    }
    Ok(dir)
}

/// The bash program of a declarative module: 90 when a requirement is not
/// there, otherwise the code of the first update command that fails.
fn declarative(module: &Module) -> String {
    let words =
        |items: &[String]| items.iter().map(|item| shell_quote(item)).collect::<Vec<_>>().join(" ");
    format!(
        r#"{PRELUDE}declarative_module() {{ # declarative_module <module>
    local req cmd
    for req in {requires}; do
        command -v "$req" >/dev/null || exit {NOT_INSTALLED}
    done
    for cmd in {update}; do
        printf '+ %s\n' "$cmd"
        eval "$cmd" || exit "$?"
    done
    install_completions "$1" {completions}
}}
declarative_module {name}
"#,
        requires = words(&module.required_tools()),
        update = words(&module.update),
        completions = shell_quote(module.completions.as_deref().unwrap_or_default()),
        name = shell_quote(&module.name),
    )
}

/// The summary block and the number of failed modules.
fn summary(selected: &[&Module], results: &HashMap<&str, (Outcome, u64)>) -> (String, usize) {
    let width = selected.iter().map(|module| module.name.chars().count()).max().unwrap_or(0);
    let (mut ok, mut fresh, mut skipped, mut failed) = (0_usize, 0_usize, 0_usize, 0_usize);
    let mut total = 0_u64;
    let mut text = format::header("summary");
    for module in selected {
        let name = module.name.as_str();
        let Some((outcome, seconds)) = results.get(name) else { continue };
        let took = format::duration(*seconds);
        total = total.saturating_add(*seconds);
        let (glyph, note) = match outcome {
            Outcome::Ok => {
                ok = ok.saturating_add(1);
                (format!("{GREEN}✓{RESET}"), took)
            }
            Outcome::Fresh(note) => {
                fresh = fresh.saturating_add(1);
                (format!("{DIM}·{RESET}"), format!("{DIM}fresh ({note}){RESET}"))
            }
            Outcome::Skipped(why) => {
                skipped = skipped.saturating_add(1);
                let why = crate::plain(why);
                (format!("{YELLOW}-{RESET}"), format!("{YELLOW}skipped ({why}){RESET}"))
            }
            Outcome::Failed => {
                failed = failed.saturating_add(1);
                (
                    format!("{RED}✗{RESET}"),
                    format!("{RED}FAILED{RESET} after {took} \u{2014} see output above"),
                )
            }
        };
        let _ = writeln!(text, "  {glyph} {name:<width$} {note}");
    }
    let _ = write!(text, "\n  {} modules · {GREEN}{ok} ok{RESET}", selected.len());
    if fresh > 0 {
        let _ = write!(text, " · {fresh} fresh");
    }
    if skipped > 0 {
        let _ = write!(text, " · {YELLOW}{skipped} skipped{RESET}");
    }
    if failed > 0 {
        let _ = write!(text, " · {RED}{failed} failed{RESET}");
    }
    let _ = writeln!(text, " · {}", format::duration(total));
    (text, failed)
}

/// Prints a plan the way the summary prints a run.
pub(crate) fn plan_text(items: &[plan::PlanItem]) -> String {
    use plan::PlanState;
    let width = items.iter().map(|item| item.name.chars().count()).max().unwrap_or(0);
    let (mut due, mut fresh, mut missing) = (0_usize, 0_usize, 0_usize);
    let mut text = format::header("plan");
    for item in items {
        let ago = item.age_seconds.map(|age| {
            format!("ran {} ago", format::human_age(i64::try_from(age).unwrap_or(i64::MAX)))
        });
        let (glyph, note) = match item.state {
            PlanState::Due => {
                due = due.saturating_add(1);
                // The password is the one thing a run stops and waits for.
                let notes: Vec<String> =
                    item.sudo.then(|| "sudo".to_owned()).into_iter().chain(ago).collect();
                let notes = match notes.as_slice() {
                    [] => String::new(),
                    notes => format!(" {DIM}({}){RESET}", notes.join(", ")),
                };
                (format!("{GREEN}>{RESET}"), format!("{BOLD}run{RESET}{notes}"))
            }
            PlanState::Fresh => {
                fresh = fresh.saturating_add(1);
                let cadence = item.cadence.as_deref().unwrap_or_default();
                let ago = ago.unwrap_or_default();
                (format!("{DIM}·{RESET}"), format!("{DIM}fresh ({ago}, cadence {cadence}){RESET}"))
            }
            PlanState::Missing => {
                missing = missing.saturating_add(1);
                let why = crate::plain(&item.why().unwrap_or_default());
                (format!("{YELLOW}-{RESET}"), format!("{YELLOW}skip ({why}){RESET}"))
            }
        };
        let _ = writeln!(text, "  {glyph} {:<width$} {note}", crate::plain(&item.name));
    }
    let _ = write!(text, "\n  {} modules · {GREEN}{due} to run{RESET}", items.len());
    if fresh > 0 {
        let _ = write!(text, " · {fresh} fresh");
    }
    if missing > 0 {
        let _ = write!(text, " · {YELLOW}{missing} to skip{RESET}");
    }
    text.push('\n');
    if due > 0 {
        text += "  A run looks for a newer version of each and installs what it finds.\n";
    }
    text
}

/// Writes to stdout at once, so that a child's output comes after it. A closed
/// stdout is not worth stopping an update for.
pub(crate) fn print(text: &str) {
    let mut out = io::stdout().lock();
    let colours = io::IsTerminal::is_terminal(&out)
        && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let text = if colours { text.into() } else { format::uncoloured(text) };
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// Writes one line to stderr, where what went wrong is said. A stderr that
/// cannot be written to is no reason to stop either: the line is dropped and
/// the run goes on.
pub(crate) fn complain(line: &str) {
    let _ = writeln!(io::stderr().lock(), "{line}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn embedded_scripts_land_in_a_private_directory() {
        use std::os::unix::fs::PermissionsExt;
        let dir = write_scripts().unwrap();
        let mode = dir.path().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert!(dir.path().join("modules/lib.sh").is_file());
        assert!(dir.path().join("modules/helm.sh").is_file());
    }

    /// A script finds `lib.sh` beside it the way the real ones look for it.
    #[test]
    fn embedded_scripts_can_source_the_library() {
        let dir = write_scripts().unwrap();
        let script = dir.path().join("modules/probe.sh");
        let source =
            ". \"$(dirname \"$(readlink -f \"$0\")\")/lib.sh\"\nver_norm v4.2.3+g43e8b7f\n";
        fs::write(&script, source).unwrap();
        let output = Command::new("bash").arg(script).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "4.2.3\n");
    }

    #[test]
    fn a_name_given_twice_counts_twice() {
        let module = Module { name: "a".into(), ..Module::default() };
        let results = HashMap::from([("a", (Outcome::Ok, 65))]);
        let (text, failed) = summary(&[&module, &module], &results);
        assert_eq!(failed, 0);
        assert!(text.ends_with(&format!("2 modules · {GREEN}2 ok{RESET} · 2m10s\n")), "{text}");
    }
}
