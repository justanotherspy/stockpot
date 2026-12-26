//! What the tool pages show beside the snapshot, looked up off the screen's
//! thread.

use std::{path::PathBuf, sync::mpsc};

use garnish::{
    ansi::{ColorMode, Painter},
    config::Config,
    gallery::PRESETS,
    modules::SCHEMAS,
    setup::Preview,
};
use ratatui::text::Line;

use super::job::styled;
use crate::doctor::{self, Mark};

/// The step that wires the hooks and the status line.
pub const CLAUDE_CODE: &str = "Claude Code";

/// One thing that has to be in place.
#[derive(Debug, Clone)]
pub struct Step {
    pub ready: bool,
    pub name: &'static str,
    pub detail: String,
    /// The command that does it, when one can.
    pub fix: Option<&'static [&'static str]>,
}

#[derive(Debug)]
pub enum Fact {
    /// With the number it was asked for by.
    Space(u64, Vec<devup::Space>),
    Plan(Result<Vec<devup::PlanItem>, String>),
    Steps(Vec<Step>),
    Line(Box<Config>),
}

#[derive(Debug, Clone, Copy)]
pub enum Ask {
    /// Everything quick.
    All,
    /// Disk space, which takes a moment and reads a lot. The answer carries the
    /// number.
    Space(u64),
}

/// A thread that answers questions, so that the screen never waits.
pub fn answer() -> (mpsc::Sender<Ask>, mpsc::Receiver<Fact>) {
    let (ask, asked) = mpsc::channel();
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(what) = asked.recv() {
            let facts = match what {
                Ask::Space(number) => {
                    // On its own thread: the rest is not to wait for it.
                    let tell = tell.clone();
                    std::thread::spawn(move || tell.send(Fact::Space(number, devup::space())));
                    continue;
                }
                Ask::All => {
                    let line = garnish::config::load(None, &SCHEMAS).config;
                    let plan = if devup::supported() {
                        devup::plan().map_err(|e| format!("{e:#}"))
                    } else {
                        Err("restock only works on Pop!_OS".to_owned())
                    };
                    if tell.send(Fact::Line(Box::new(line))).is_err()
                        || tell.send(Fact::Plan(plan)).is_err()
                    {
                        return;
                    }
                    Fact::Steps(steps(doctor::checks()))
                }
            };
            if tell.send(facts).is_err() {
                return;
            }
        }
    });
    (ask, told)
}

/// `stockpot doctor`'s checks as steps to take.
fn steps(checks: Vec<(Mark, &'static str, String)>) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut apart = Vec::new();
    for (mark, what, detail) in checks {
        let ready = matches!(mark, Mark::Good);
        let (name, fix): (_, Option<&'static [&'static str]>) = match what {
            "binary" => continue,
            // The names are one step, not one each.
            tool if crate::TOOLS.contains(&tool) => {
                if !ready {
                    apart.push(tool);
                }
                continue;
            }
            "settings" => (CLAUDE_CODE, Some(&["setup"])),
            "github" => ("GitHub", None),
            "mail" => ("Mail count", None),
            "backup" => ("Backup", Some(&["freeze"])),
            "toolchain" => ("Updates", None),
            other => (other, None),
        };
        let fix = fix.filter(|_| !ready);
        // Which command does it is what Enter is for.
        let detail = match detail.split_once(" (stockpot ") {
            Some((before, _)) if fix.is_some() => before.to_owned(),
            _ => detail,
        };
        steps.push(Step { ready, name, detail, fix });
    }
    let detail = if apart.is_empty() {
        "garlic, garnish, shuck and restock all run this".to_owned()
    } else {
        format!("{} do not run this yet", apart.join(", "))
    };
    let fix: Option<&'static [&'static str]> =
        if apart.is_empty() { None } else { Some(&["link"]) };
    steps.insert(
        1.min(steps.len()),
        Step { ready: apart.is_empty(), name: "Short names", detail, fix },
    );
    steps
}

/// The status line as `config` draws it for an example session.
pub fn status_line(config: &Config, columns: usize) -> Vec<Line<'static>> {
    let painter = Painter { mode: ColorMode::TrueColor, links: false, dim: false };
    Preview::live()
        .render(config, columns)
        .lines
        .iter()
        .map(|placed| styled(&painter.paint(&placed.line.segments())))
        .collect()
}

/// A preset from the gallery, drawn.
#[derive(Debug)]
pub struct Preset {
    pub at: usize,
    pub name: &'static str,
    pub summary: &'static str,
    pub lines: Vec<Line<'static>>,
}

/// The preset by number, around the end.
pub fn preset(at: usize, columns: usize) -> Option<Preset> {
    let at = at % PRESETS.len().max(1);
    let preset = PRESETS.get(at)?;
    let (config, _) = garnish::config::parse(preset.source, &SCHEMAS);
    let lines = status_line(&config, columns);
    Some(Preset { at, name: preset.name, summary: preset.summary, lines })
}

pub fn presets() -> usize {
    PRESETS.len()
}

/// A file of the screen's own.
fn kept(name: &str) -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("stockpot").join(name))
}

/// Keeps it for the next visit. When that fails the next visit starts as the
/// first one did: no harm.
fn keep(name: &str, text: &str) {
    if let Some(path) = kept(name)
        && let Some(dir) = path.parent()
    {
        let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(path, text));
    }
}

/// Whether nobody has seen the welcome yet.
pub fn is_new() -> bool {
    kept("welcomed").is_some_and(|path| !path.exists())
}

pub fn welcomed() {
    keep("welcomed", "");
}

/// The theme's name, and whether things move, as they were left.
pub fn look() -> (String, bool) {
    let text = kept("look").and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
    let mut words = text.split_whitespace();
    (words.next().unwrap_or_default().to_owned(), words.next() != Some("still"))
}

pub fn keep_look(theme: &str, motion: bool) {
    keep("look", &format!("{theme} {}\n", if motion { "moving" } else { "still" }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_one_step_and_a_ready_one_needs_no_fix() {
        let steps = steps(vec![
            (Mark::Good, "binary", String::new()),
            (Mark::Good, "garlic", String::new()),
            (Mark::Note, "shuck", String::new()),
            (Mark::Good, "settings", "wired".into()),
            (Mark::Note, "backup", "never".into()),
        ]);
        let seen: Vec<_> = steps.iter().map(|s| (s.name, s.ready, s.fix.is_some())).collect();
        assert_eq!(
            seen,
            [("Claude Code", true, false), ("Short names", false, true), ("Backup", false, true)]
        );
        assert_eq!(steps[1].detail, "shuck do not run this yet");
    }

    #[test]
    fn every_preset_draws() {
        assert!(presets() > 5);
        for at in 0..presets() {
            let preset = preset(at, 100).unwrap();
            assert!(preset.lines.iter().any(|line| line.width() > 10), "{}", preset.name);
        }
    }
}
