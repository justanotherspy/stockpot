//! Carrying a plan out. A file is only changed when it still is what the
//! plan was made from, a backup is left beside it, and the write goes
//! through a temporary file. A command is `claude` itself, run in the
//! project with nothing on its standard input, and what it prints is
//! passed on with anything that could steer a terminal taken out.

use std::{
    collections::HashSet,
    io::{Read as _, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use color_eyre::{
    Result,
    eyre::{WrapErr as _, eyre},
};
use shuck_core::plain::plain;

use crate::{
    edit::{self, Op, Style},
    gather::settings::shown,
    mask,
    plan::{How, Plan, off_limits},
    read,
    roots::{CONFIG_DIR_ENV, Roots},
};

/// How long one `claude` command may take. An install clones a repository.
const COMMAND_LIMIT: Duration = Duration::from_secs(600);

/// The most of a command's output that is kept.
const MAX_OUTPUT: usize = 256 * 1024;

/// Carries a plan out, step by step, saying what it does as it goes. A
/// plan with a refused step is not started. The first step that fails
/// stops the rest: what was done before it stays done, and is said.
///
/// # Errors
///
/// When the plan is refused, a file has changed since the plan was made,
/// a file cannot be written, or `claude` fails.
pub fn apply(plan: &Plan, roots: &Roots, out: &mut impl Write) -> Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    apply_at(plan, roots, out, stamp, COMMAND_LIMIT)
}

/// [`apply`] with the clock and the patience handed in.
pub(crate) fn apply_at(
    plan: &Plan,
    roots: &Roots,
    out: &mut impl Write,
    stamp: u64,
    limit: Duration,
) -> Result<()> {
    if let Some(why) = plan.refused() {
        return Err(eyre!("nothing was done, because one step is refused: {why}"));
    }
    let mut backed_up: HashSet<PathBuf> = HashSet::new();
    let mut done = 0_usize;
    for step in &plan.steps {
        match &step.how {
            How::Nothing { why } => writeln!(out, "as it is  {}: {why}", step.title)?,
            How::Refused { .. } => {}
            How::Edit { file, hash, ops } => {
                let first = backed_up.insert(file.clone());
                let backup = rewrite(file, hash.as_deref(), ops, roots, stamp, first)
                    .map_err(|why| eyre!("{why}"))
                    .wrap_err_with(|| after(done))?;
                writeln!(out, "done      {}", step.title)?;
                if let Some(backup) = backup {
                    writeln!(out, "          backup: {}", shown(&backup))?;
                }
                done = done.saturating_add(1);
            }
            How::Command { program, args, dir } => {
                writeln!(out, "running   {}", mask::command_line(&shown(program), args))?;
                let said = run(program, args, dir, roots, limit).wrap_err_with(|| after(done))?;
                for line in plain(&said.output).lines().filter(|line| !line.trim().is_empty()) {
                    writeln!(out, "          {line}")?;
                }
                if !said.ok {
                    return Err(eyre!(
                        "`claude {}` did not succeed ({})",
                        args.first().map_or("", String::as_str),
                        said.how_it_ended
                    ))
                    .wrap_err_with(|| after(done));
                }
                writeln!(out, "done      {}", step.title)?;
                done = done.saturating_add(1);
            }
        }
    }
    match done {
        0 => writeln!(out, "Nothing needed doing.")?,
        1 => writeln!(out, "1 step done.")?,
        n => writeln!(out, "{n} steps done.")?,
    }
    Ok(())
}

/// What was done before the step that failed.
fn after(done: usize) -> String {
    match done {
        0 => "nothing was changed".to_owned(),
        1 => "stopped after 1 step, which stays done".to_owned(),
        n => format!("stopped after {n} steps, which stay done"),
    }
}

/// Changes one file the way its step was planned.
fn rewrite(
    file: &Path,
    planned: Option<&str>,
    ops: &[Op],
    roots: &Roots,
    stamp: u64,
    backup: bool,
) -> Result<Option<PathBuf>, String> {
    if let Some(why) = off_limits(file, roots) {
        return Err(why);
    }
    let bytes = read::bytes(file).map_err(|why| format!("{} {why}", shown(file)))?;
    let now = bytes.as_deref().map(edit::hash);
    if now.as_deref() != planned {
        return Err(format!(
            "{} is not what it was when the plan was made, so it is left alone. Make a new plan.",
            shown(file)
        ));
    }
    let mut doc = match &bytes {
        Some(bytes) => Some(read::parse(bytes).map_err(|why| format!("{} {why}", shown(file)))?),
        None => None,
    };
    for op in ops {
        edit::carry_out(&mut doc, op).map_err(|why| format!("{}: {why}", shown(file)))?;
    }
    let doc = doc.ok_or_else(|| format!("{} would be left empty", shown(file)))?;
    let style = bytes.as_deref().map_or_else(Style::default, Style::of);
    edit::replace(file, &style.render(&doc)?, bytes.as_deref(), stamp, backup)
}

/// What a command said and how it ended.
struct Said {
    output: String,
    ok: bool,
    how_it_ended: String,
}

/// Runs one `claude` command and waits for it, but not for ever.
fn run(
    program: &Path,
    args: &[String],
    dir: &Path,
    roots: &Roots,
    limit: Duration,
) -> Result<Said> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The child looks at the same config root the plan was made for.
    if roots.config_from_env {
        command.env(CONFIG_DIR_ENV, &roots.config);
    } else {
        command.env_remove(CONFIG_DIR_ENV);
    }
    let mut child = command.spawn().wrap_err_with(|| format!("cannot start {}", shown(program)))?;
    // Both pipes are read while it runs, so a chatty child never blocks.
    // What is over the limit is read and dropped.
    let (heard, hears) = mpsc::channel::<Vec<u8>>();
    let listen = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        let heard = heard.clone();
        std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(mut pipe) = pipe {
                let mut chunk = [0_u8; 8192];
                while let Ok(n) = pipe.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    if text.len() < MAX_OUTPUT {
                        text.extend(chunk.iter().take(n));
                    }
                }
            }
            let _ = heard.send(text);
        });
    };
    listen(child.stdout.take().map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>));
    listen(child.stderr.take().map(|pipe| Box::new(pipe) as Box<dyn std::io::Read + Send>));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if started.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // A child that was stopped may have left one of its own holding the
    // pipes open: that one is not waited for.
    let patience =
        if status.is_some() { Duration::from_secs(5) } else { Duration::from_millis(200) };
    let output: Vec<u8> =
        (0..2).filter_map(|_| hears.recv_timeout(patience).ok()).flatten().collect();
    Ok(Said {
        output: String::from_utf8_lossy(&output).into_owned(),
        ok: status.is_some_and(|status| status.success()),
        how_it_ended: status.map_or_else(
            || format!("no answer after {} seconds, so it was stopped", limit.as_secs()),
            |status| {
                status
                    .code()
                    .map_or_else(|| "stopped by a signal".to_owned(), |code| format!("exit {code}"))
            },
        ),
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use serde_json::{Value, json};

    use super::*;
    use crate::{
        change::Change,
        gather::{
            inventory,
            tests::{kitchen, put, put_json},
        },
        model::{McpState, Scope},
        plan::{Risk, plan},
    };

    const LIMIT: Duration = Duration::from_secs(20);

    /// Plans these changes for the kitchen and carries them out.
    fn cook(roots: &Roots, changes: &[Change]) -> (Plan, Result<String>) {
        let made = plan(changes, &inventory(roots));
        let mut out = Vec::new();
        let result = apply_at(&made, roots, &mut out, 42, LIMIT);
        (made, result.map(|()| String::from_utf8(out).unwrap()))
    }

    fn json_of(path: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// Every file under a folder with its contents, to prove nothing moved.
    fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = Vec::new();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    all.push((path.clone(), std::fs::read(&path).unwrap()));
                }
            }
        }
        all.sort();
        all
    }

    /// A stub `claude` on a private path: it writes down what it was given
    /// and where, and then does as the script says.
    fn stub_claude(roots: &mut Roots, dir: &Path, script: &str) -> PathBuf {
        let log = dir.join("claude.log");
        let stub = dir.join("bin/claude");
        put(
            &stub,
            &format!(
                "#!/bin/sh\necho \"args: $*\" >> '{log}'\necho \"cwd: $(pwd)\" >> '{log}'\necho \"config: $CLAUDE_CONFIG_DIR\" >> '{log}'\n{script}\n",
                log = log.display()
            ),
        );
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        roots.claude = Some(stub);
        log
    }

    #[test]
    fn planning_changes_nothing_at_all() {
        let (dir, mut roots) = kitchen();
        stub_claude(&mut roots, dir.path(), "exit 0");
        let before = snapshot(dir.path());
        let inventory = inventory(&roots);
        let every = [
            Change::Plugin { id: "soup@mk".to_owned(), on: false, scope: Scope::User },
            Change::Install { id: "new@mk".to_owned(), scope: Scope::User },
            Change::Update { id: "soup@mk".to_owned(), scope: None },
            Change::Uninstall { id: "soup@mk".to_owned(), scope: None, keep_data: false },
            Change::AddMarketplace { source: "cook/other".to_owned(), scope: Scope::User },
            Change::RemoveMarketplace { name: "mk".to_owned() },
            Change::Mcp { name: "linear".to_owned(), on: true },
            Change::Mcp { name: "semgrep".to_owned(), on: true },
            Change::RemoveMcp { name: "docs".to_owned(), scope: None },
            Change::RemoveMcp { name: "notes".to_owned(), scope: Some(Scope::User) },
            Change::Hooks { on: false, scope: Scope::Local },
            Change::RemoveHook { id: inventory.hooks[0].id.clone() },
            Change::StatusLine {
                command: Some("stockpot garnish".to_owned()),
                scope: Scope::Project,
            },
        ];
        let made = plan(&every, &inventory);
        assert_eq!(made.refused(), None, "{made:#?}");
        assert!(made.acts() >= every.len(), "every change does something: {made:#?}");
        assert_eq!(snapshot(dir.path()), before, "a plan must not touch a file or run a thing");
        assert!(!dir.path().join("claude.log").exists(), "claude was started to make a plan");
    }

    #[test]
    fn a_plugin_is_switched_in_one_place_and_the_rest_of_the_file_stays() {
        let (_dir, roots) = kitchen();
        let file = roots.config.join("settings.json");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let before = std::fs::read_to_string(&file).unwrap();
        let (made, said) = cook(
            &roots,
            &[Change::Plugin { id: "soup@mk".to_owned(), on: false, scope: Scope::User }],
        );
        let said = said.unwrap();
        let How::Edit { ops, hash, .. } = &made.steps[0].how else { panic!("{made:#?}") };
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].pointer, "/enabledPlugins/soup@mk");
        assert_eq!(
            (ops[0].before.clone(), ops[0].after.clone()),
            (Some(json!(true)), Some(json!(false)))
        );
        assert_eq!(hash.as_deref(), Some(edit::hash(before.as_bytes()).as_str()));
        assert_eq!(made.steps[0].risk, Risk::Changes);
        assert_eq!(
            made.steps[0].undo.as_deref(),
            Some("stockpot pantry enable soup@mk --scope user --apply")
        );
        // The project's settings still say on, and the plan says so.
        assert!(
            made.steps[0].notes[0].contains("The project settings say on and outweigh this file"),
            "{:?}",
            made.steps[0].notes
        );

        // Only that one value differs, the keys are in the order they were, the mode is kept.
        let after = std::fs::read_to_string(&file).unwrap();
        assert_eq!(after, before.replace("\"soup@mk\": true", "\"soup@mk\": false"));
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        // The backup beside it is the file as it was, with the same mode.
        let backup = roots.config.canonicalize().unwrap().join("settings.json.bak-42");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), before);
        assert_eq!(std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(said.contains("done      Turn off soup@mk in your user settings"), "{said}");
        assert!(said.contains("settings.json.bak-42"), "{said}");
        assert!(said.ends_with("1 step done.\n"), "{said}");
        // Done twice, there is nothing left to do.
        let (again, said) = cook(
            &roots,
            &[Change::Plugin { id: "soup@mk".to_owned(), on: false, scope: Scope::User }],
        );
        assert!(matches!(again.steps[0].how, How::Nothing { .. }));
        assert!(said.unwrap().ends_with("Nothing needed doing.\n"));
    }

    #[test]
    fn a_file_that_moved_since_the_plan_is_left_alone() {
        let (_dir, roots) = kitchen();
        let made = plan(&[Change::Hooks { on: false, scope: Scope::User }], &inventory(&roots));
        let file = roots.config.join("settings.json");
        let moved = std::fs::read_to_string(&file).unwrap().replace("opus", "sonnet");
        std::fs::write(&file, &moved).unwrap();
        let error = apply_at(&made, &roots, &mut Vec::new(), 42, LIMIT).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("is not what it was when the plan was made"), "{error}");
        assert!(error.contains("nothing was changed"), "{error}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), moved);
        assert!(!roots.config.join("settings.json.bak-42").exists());
    }

    #[test]
    fn a_file_that_does_not_parse_is_refused_not_rewritten() {
        let (_dir, roots) = kitchen();
        let file = roots.config.join("settings.json");
        put(&file, "{ \"hooks\": // tidy me\n}");
        let (made, said) = cook(&roots, &[Change::Hooks { on: false, scope: Scope::User }]);
        assert!(made.refused().unwrap().contains("is not valid JSON"), "{made:#?}");
        assert!(made.refused().unwrap().contains("Mend it first"));
        assert!(format!("{:#}", said.unwrap_err()).contains("nothing was done"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ \"hooks\": // tidy me\n}");
    }

    #[test]
    fn managed_settings_and_claudes_own_records_are_never_written() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let made = plan(&[Change::Hooks { on: false, scope: Scope::Managed }], &found);
        let why = made.refused().unwrap();
        assert!(why.contains("Managed settings are read-only here"), "{why}");
        assert!(why.contains("Only whoever administers this machine can change them"), "{why}");
        for file in [
            roots.config.join("plugins/installed_plugins.json"),
            roots.config.join("plugins/known_marketplaces.json"),
            roots.config.join(".credentials.json"),
            roots.config.join("plugins/cache/mk/soup/1.2.0/hooks/hooks.json"),
            roots.config.join("plugins/marketplaces/mk/x.json"),
            roots.config.join("plugins/synced/a_b/manifest.json"),
            roots.managed.join("managed-settings.json"),
            roots.config.join("remote-settings.json"),
        ] {
            assert!(off_limits(&file, &roots).is_some(), "{}", file.display());
            // Even a plan made by hand cannot get such a file written.
            let op = Op { pointer: "/x".to_owned(), before: None, after: Some(json!(1)) };
            let hash = std::fs::read(&file).ok().map(|bytes| edit::hash(&bytes));
            assert!(rewrite(&file, hash.as_deref(), &[op], &roots, 42, true).is_err());
        }
        assert_eq!(off_limits(&roots.config.join("settings.json"), &roots), None);
        assert_eq!(off_limits(&roots.state, &roots), None);
        // A plugin's hook cannot be taken out of the plugin's files.
        let theirs = found.hooks.iter().find(|hook| hook.source.scope == Scope::Plugin).unwrap();
        let made = plan(&[Change::RemoveHook { id: theirs.id.clone() }], &found);
        assert!(made.refused().unwrap().contains("comes with the plugin soup@mk"));
    }

    #[test]
    fn a_plugin_that_would_run_code_says_so_before_it_is_turned_on() {
        let (_dir, roots) = kitchen();
        put_json(
            &roots.project.join(".claude/settings.json"),
            &json!({"enabledPlugins": {"soup@mk": false}}),
        );
        let made = plan(
            &[Change::Plugin { id: "soup@mk".to_owned(), on: true, scope: Scope::Project }],
            &inventory(&roots),
        );
        assert_eq!(
            made.steps[0].runs_code.as_deref(),
            Some("Turning it on lets it run code that does not run now: 1 hook, 1 MCP server.")
        );
        // Turning something off runs nothing new.
        let off = plan(
            &[Change::Plugin { id: "soup@mk".to_owned(), on: false, scope: Scope::User }],
            &inventory(&roots),
        );
        assert_eq!(off.steps[0].runs_code, None);
        // A plugin nobody installed is not switched on.
        let ghost = plan(
            &[Change::Plugin { id: "ghost@mk".to_owned(), on: true, scope: Scope::Local }],
            &inventory(&roots),
        );
        assert!(ghost.refused().unwrap().contains("ghost@mk is not installed"));
        let typo = plan(
            &[Change::Plugin { id: "sopu@mk".to_owned(), on: true, scope: Scope::User }],
            &inventory(&roots),
        );
        assert!(typo.refused().unwrap().contains("No plugin called sopu@mk"));
    }

    #[test]
    fn a_new_settings_file_is_made_with_only_what_was_asked() {
        let dir = tempfile::tempdir().unwrap();
        let roots = Roots::at(dir.path().join("cfg"), dir.path().join("repo"));
        let (made, said) = cook(&roots, &[Change::Hooks { on: false, scope: Scope::Local }]);
        said.unwrap();
        let How::Edit { hash, ops, .. } = &made.steps[0].how else { panic!() };
        assert_eq!(*hash, None, "the file must still be missing when the step runs");
        assert_eq!(ops[0].pointer, "");
        let file = roots.project.join(".claude/settings.local.json");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\n  \"disableAllHooks\": true\n}\n");
        // And back on: the key goes, the file stays.
        let (_, said) = cook(&roots, &[Change::Hooks { on: true, scope: Scope::Local }]);
        said.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{}\n");
    }

    #[test]
    fn switching_hooks_on_says_how_many_wake_up() {
        let dir = tempfile::tempdir().unwrap();
        let roots = Roots::at(dir.path().join("cfg"), dir.path().join("repo"));
        let hook = json!({"hooks": [{"type": "command", "command": "true"}]});
        let file = roots.config.join("settings.json");
        let woken = |hooks: Value| {
            put_json(&file, &json!({"disableAllHooks": true, "hooks": hooks}));
            let made = plan(&[Change::Hooks { on: true, scope: Scope::User }], &inventory(&roots));
            made.steps[0].runs_code.clone().unwrap()
        };
        let one = woken(json!({"Stop": [hook]}));
        assert!(one.contains("The 1 hook that is asleep now may run again"), "{one}");
        let two = woken(json!({"Stop": [hook], "SessionStart": [hook]}));
        assert!(two.contains("The 2 hooks that are asleep now may run again"), "{two}");
    }

    #[test]
    fn two_changes_to_one_file_are_planned_one_after_the_other() {
        let (_dir, roots) = kitchen();
        let found = inventory(&roots);
        let stop = found.hooks.iter().find(|hook| hook.event == "Stop").unwrap();
        let start = found
            .hooks
            .iter()
            .find(|hook| hook.event == "SessionStart" && hook.source.scope == Scope::User)
            .unwrap();
        let (made, said) = cook(
            &roots,
            &[
                Change::RemoveHook { id: stop.id.clone() },
                Change::RemoveHook { id: start.id.clone() },
                Change::StatusLine { command: None, scope: Scope::User },
            ],
        );
        let said = said.unwrap();
        let pointers: Vec<&str> = made
            .steps
            .iter()
            .map(|step| match &step.how {
                How::Edit { ops, .. } => ops[0].pointer.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        // The first takes its event with it; the second finds `hooks` holding one event only.
        assert_eq!(pointers, ["/hooks/Stop", "/hooks", "/statusLine"]);
        assert!(said.ends_with("3 steps done.\n"), "{said}");
        assert_eq!(said.matches("backup:").count(), 1, "one backup of one file: {said}");
        let after = json_of(&roots.config.join("settings.json"));
        assert!(after.get("hooks").is_none() && after.get("statusLine").is_none());
        assert_eq!(after["model"], "opus");
        // The plan never shows the token the hook carried.
        let shown = format!("{made:?}") + &serde_json::to_string(&made).unwrap() + &said;
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(
            made.steps[0].notes[0].contains("Authorization: Bearer ••••"),
            "{:?}",
            made.steps[0].notes
        );
    }

    #[test]
    fn an_mcp_server_is_switched_for_one_project() {
        let (_dir, roots) = kitchen();
        // The user's server is off here by the state file's list: on again.
        let (made, said) = cook(&roots, &[Change::Mcp { name: "linear".to_owned(), on: true }]);
        said.unwrap();
        let How::Edit { file, ops, .. } = &made.steps[0].how else { panic!("{made:#?}") };
        assert_eq!(*file, roots.state);
        let key = edit::pointer(&[
            "projects",
            &roots.project.to_string_lossy(),
            "disabledMcpServers",
            "0",
        ]);
        assert_eq!(ops[0].pointer, key);
        assert!(
            made.steps[0]
                .runs_code
                .as_deref()
                .unwrap()
                .contains("connect to https://mcp.linear.app/mcp")
        );
        assert!(made.steps[0].notes[0].contains("Claude Code's own state file"));
        assert_eq!(inventory(&roots).mcp[0].state, McpState::On);
        // Nothing else in the state file moved.
        assert_eq!(json_of(&roots.state)["numStartups"], 7);

        // A server from the shared file: off the rejected list, onto the approved one.
        let (made, said) = cook(&roots, &[Change::Mcp { name: "semgrep".to_owned(), on: true }]);
        said.unwrap();
        assert_eq!(made.acts(), 1, "{made:#?}");
        let local = json_of(&roots.project.join(".claude/settings.local.json"));
        assert_eq!(
            local,
            json!({"disabledMcpjsonServers": [], "enabledMcpjsonServers": ["semgrep"]})
        );
        assert!(
            made.steps[0]
                .runs_code
                .as_deref()
                .unwrap()
                .contains("start this program in the project: uvx semgrep-mcp")
        );
        let semgrep = |roots: &Roots| {
            inventory(roots).mcp.iter().find(|s| s.name == "semgrep").unwrap().state
        };
        assert_eq!(semgrep(&roots), McpState::On);
        // And off again: one name on one list, in the local settings only.
        let (made, said) = cook(&roots, &[Change::Mcp { name: "semgrep".to_owned(), on: false }]);
        said.unwrap();
        let How::Edit { file, ops, .. } = &made.steps[0].how else { panic!("{made:#?}") };
        assert!(file.ends_with(".claude/settings.local.json"));
        assert_eq!(ops[0].pointer, "/disabledMcpjsonServers/0");
        assert_eq!(semgrep(&roots), McpState::Off);

        // A server of one's own, off for this project: a new list in the state file.
        let (made, said) = cook(&roots, &[Change::Mcp { name: "notes".to_owned(), on: false }]);
        said.unwrap();
        let How::Edit { ops, .. } = &made.steps[0].how else { panic!("{made:#?}") };
        assert!(ops[0].pointer.ends_with("/disabledMcpServers/0"), "{ops:?}");
        // A plugin's server is the plugin's business.
        let found = inventory(&roots);
        let theirs =
            plan(&[Change::Mcp { name: "plugin:soup:ladle".to_owned(), on: false }], &found);
        assert!(theirs.refused().unwrap().contains("comes with the plugin soup@mk"));
        let none = plan(&[Change::Mcp { name: "nope".to_owned(), on: false }], &found);
        assert!(none.refused().unwrap().contains("No MCP server called nope"));
    }

    #[test]
    fn a_shared_mcp_server_is_removed_from_its_file_with_a_backup() {
        let (_dir, roots) = kitchen();
        let file = roots.project.join(".mcp.json");
        let before = std::fs::read_to_string(&file).unwrap();
        let (made, said) =
            cook(&roots, &[Change::RemoveMcp { name: "semgrep".to_owned(), scope: None }]);
        said.unwrap();
        assert_eq!(made.steps[0].risk, Risk::Changes);
        assert!(made.steps[0].notes.iter().any(|note| note.contains("Do not commit it")));
        assert_eq!(
            json_of(&file),
            json!({"mcpServers": {"docs": {"type": "sse", "url": "https://docs.example/sse?key=s3cret-url"}}})
        );
        let backup = roots.project.canonicalize().unwrap().join(".mcp.json.bak-42");
        assert_eq!(std::fs::read_to_string(backup).unwrap(), before);
        assert!(!(format!("{made:?}") + &serde_json::to_string(&made).unwrap()).contains("s3cret"));
    }

    #[test]
    fn a_command_step_runs_claude_in_the_project_and_passes_on_what_it_says() {
        let (dir, mut roots) = kitchen();
        let log = stub_claude(
            &mut roots,
            dir.path(),
            "printf 'installed \\033[31mfine\\033[0m\\n'; exit 0",
        );
        let (made, said) =
            cook(&roots, &[Change::Install { id: "new@mk".to_owned(), scope: Scope::Project }]);
        let said = said.unwrap();
        let How::Command { program, args, dir: cwd } = &made.steps[0].how else {
            panic!("{made:#?}")
        };
        assert_eq!(program, roots.claude.as_ref().unwrap());
        assert_eq!(args, &["plugin", "install", "new@mk", "--scope", "project"]);
        assert_eq!(*cwd, roots.project);
        assert!(made.steps[0].runs_code.as_deref().unwrap().contains("fetches the plugin's code"));
        let log = std::fs::read_to_string(log).unwrap();
        assert!(log.contains("args: plugin install new@mk --scope project\n"), "{log}");
        assert!(
            log.contains(&format!("cwd: {}\n", roots.project.canonicalize().unwrap().display())),
            "{log}"
        );
        assert!(log.contains(&format!("config: {}\n", roots.config.display())), "{log}");
        assert!(
            said.contains("          installed [31mfine[0m\n"),
            "the escape character is gone: {said:?}"
        );
        assert!(!said.contains('\u{1b}'));
        assert!(said.ends_with("1 step done.\n"));
    }

    #[test]
    fn a_command_that_fails_stops_the_plan_and_says_what_stays_done() {
        let (dir, mut roots) = kitchen();
        stub_claude(&mut roots, dir.path(), "echo 'no such plugin' >&2; exit 1");
        let (_, said) = cook(
            &roots,
            &[
                Change::Hooks { on: false, scope: Scope::User },
                Change::Update { id: "soup@mk".to_owned(), scope: None },
                Change::Hooks { on: false, scope: Scope::Local },
            ],
        );
        let error = format!("{:#}", said.unwrap_err());
        assert!(error.contains("stopped after 1 step, which stays done"), "{error}");
        assert!(error.contains("`claude plugin` did not succeed (exit 1)"), "{error}");
        assert_eq!(json_of(&roots.config.join("settings.json"))["disableAllHooks"], true);
        assert!(
            json_of(&roots.project.join(".claude/settings.local.json"))
                .get("disableAllHooks")
                .is_none()
        );
    }

    #[test]
    fn a_command_that_never_answers_is_stopped() {
        let (dir, mut roots) = kitchen();
        stub_claude(&mut roots, dir.path(), "sleep 30");
        let made =
            plan(&[Change::Update { id: "soup@mk".to_owned(), scope: None }], &inventory(&roots));
        let started = Instant::now();
        let error =
            apply_at(&made, &roots, &mut Vec::new(), 42, Duration::from_millis(200)).unwrap_err();
        assert!(
            format!("{error:#}").contains("no answer after 0 seconds, so it was stopped"),
            "{error:#}"
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn without_claude_a_command_step_is_refused_and_file_steps_still_work() {
        let (_dir, roots) = kitchen();
        assert_eq!(roots.claude, None);
        let found = inventory(&roots);
        let made = plan(&[Change::Install { id: "new@mk".to_owned(), scope: Scope::User }], &found);
        assert!(made.refused().unwrap().contains("there is none on PATH"));
        let made = plan(
            &[Change::Plugin { id: "soup@mk".to_owned(), on: false, scope: Scope::Local }],
            &found,
        );
        assert_eq!(made.refused(), None);
    }

    /// `claude plugin uninstall` means the user scope unless it is told, so
    /// a plan that left the scope out would fail on any other install.
    #[test]
    fn an_uninstall_names_the_one_install_it_means() {
        let (dir, mut roots) = kitchen();
        stub_claude(&mut roots, dir.path(), "exit 0");
        let other = dir.path().join("other");
        let installed = |installs: Value| {
            put_json(
                &roots.config.join("plugins/installed_plugins.json"),
                &json!({"version": 2, "plugins": {"soup@mk": installs}}),
            );
            let found = inventory(&roots);
            plan(
                &[Change::Uninstall { id: "soup@mk".to_owned(), scope: None, keep_data: true }],
                &found,
            )
        };
        let path = roots.config.join("plugins/cache/mk/soup/1.2.0");
        let install = |scope: &str, project: Option<&Path>| {
            let mut one = json!({"scope": scope, "installPath": path, "version": "1.2.0"});
            if let Some(project) = project {
                one["projectPath"] = json!(project);
            }
            one
        };

        let made = installed(json!([install("project", Some(&roots.project))]));
        let How::Command { args, dir: cwd, .. } = &made.steps[0].how else { panic!("{made:#?}") };
        assert_eq!(args, &["plugin", "uninstall", "soup@mk", "--scope", "project", "--keep-data"]);
        assert_eq!(cwd, &roots.project);
        assert!(made.steps[0].undo.as_deref().unwrap().contains("--scope project"));

        let made =
            installed(json!([install("user", None), install("local", Some(&roots.project))]));
        let why = made.refused().unwrap();
        assert!(why.contains("more than once here (user, local)"), "{why}");
        assert!(why.contains("--scope"), "{why}");

        // An install that belongs to another repository is not this one's to remove.
        let made = installed(json!([install("project", Some(&other))]));
        assert_eq!(made.acts(), 0, "{made:#?}");
        let How::Nothing { why } = &made.steps[0].how else { panic!("{made:#?}") };
        assert!(why.contains("--dir"), "{why}");
        assert!(why.contains("other"), "{why}");
    }

    #[test]
    fn what_cannot_be_undone_is_marked_and_secrets_stay_off_the_command_line() {
        let (dir, mut roots) = kitchen();
        stub_claude(&mut roots, dir.path(), "exit 0");
        let found = inventory(&roots);
        let made = plan(
            &[
                Change::Uninstall { id: "soup@mk".to_owned(), scope: None, keep_data: false },
                Change::Uninstall { id: "soup@mk".to_owned(), scope: None, keep_data: true },
                Change::RemoveMarketplace { name: "mk".to_owned() },
                Change::RemoveMcp { name: "notes".to_owned(), scope: Some(Scope::User) },
            ],
            &found,
        );
        let risks: Vec<Risk> = made.steps.iter().map(|step| step.risk).collect();
        assert_eq!(risks, [Risk::Destroys, Risk::Changes, Risk::Destroys, Risk::Destroys]);
        assert_eq!(made.risk(), Risk::Destroys);
        assert_eq!(made.steps[3].undo, None);
        assert!(made.steps[2].notes[0].contains("soup@mk"));
        let How::Command { args, .. } = &made.steps[3].how else { panic!() };
        assert_eq!(args, &["mcp", "remove", "notes", "--scope", "user"]);

        let secret = plan(
            &[Change::AddMarketplace {
                source: "https://cook:hunter2@git.example/mk.git".to_owned(),
                scope: Scope::User,
            }],
            &found,
        );
        assert!(secret.refused().unwrap().contains("a secret must never be put on a command line"));
        assert!(!format!("{secret:?}").contains("hunter2"));
        let dash = plan(&[Change::Install { id: "--yes".to_owned(), scope: Scope::User }], &found);
        assert!(dash.refused().unwrap().contains("starts with a dash"));
    }

    #[test]
    fn a_status_line_keeps_its_other_keys_and_says_it_runs_a_command() {
        let (_dir, roots) = kitchen();
        let (made, said) = cook(
            &roots,
            &[Change::StatusLine {
                command: Some("API_KEY=hunter2 stockpot garnish".to_owned()),
                scope: Scope::User,
            }],
        );
        said.unwrap();
        let How::Edit { ops, .. } = &made.steps[0].how else { panic!("{made:#?}") };
        assert_eq!(ops[0].pointer, "/statusLine/command");
        assert_eq!(
            json_of(&roots.config.join("settings.json"))["statusLine"],
            json!({"type": "command", "command": "API_KEY=hunter2 stockpot garnish", "padding": 0})
        );
        let runs = made.steps[0].runs_code.as_deref().unwrap();
        assert!(
            runs.ends_with("every time it draws its status line: API_KEY=•••• stockpot garnish"),
            "{runs}"
        );
        assert!(
            !(format!("{made:?}")
                + &serde_json::to_string(&made).unwrap()
                + &made.steps[0].how_lines().join("\n"))
                .contains("hunter2")
        );
    }
}
