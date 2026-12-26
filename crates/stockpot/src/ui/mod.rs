//! `stockpot ui`: every tool on one screen, a tab for each.
//!
//! `tools` says what the tabs are, `catalog` which commands there are, `app`
//! what the keys do, `screen` how it looks, `job` runs a command and `facts`
//! looks things up; `art` is for joy. This file joins them to the terminal.

mod app;
mod art;
mod catalog;
mod facts;
mod job;
mod screen;
mod tools;

use std::{
    io::{IsTerminal as _, Write as _},
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Once,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub use catalog::listing;
use color_eyre::{Result, eyre::bail};
use ratatui::{
    DefaultTerminal,
    crossterm::{
        event::{
            self, DisableBracketedPaste, DisableFocusChange, DisableMouseCapture,
            EnableBracketedPaste, EnableFocusChange, EnableMouseCapture,
        },
        execute, queue,
        terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate},
    },
};

use self::{
    app::{App, Popup, Tone},
    catalog::ENTRIES,
    facts::{Ask, Fact},
    job::Job,
};
use crate::{board, summary::directory, theme};

/// Runs the screen until somebody quits.
pub fn run(tool: Option<&str>, offline: bool, dir: Option<PathBuf>) -> Result<()> {
    let dir = directory(dir)?;
    let mut app = App::new(std::env::current_exe()?, dir.clone());
    let (name, motion) = facts::look();
    theme::pick(&name);
    app.motion = motion;
    if let Some(tool) = tool {
        let Some(tab) = tools::TOOLS.iter().position(|t| named(t, tool)) else {
            let names: Vec<_> = tools::TOOLS.iter().map(|t| t.name.to_lowercase()).collect();
            bail!("no tab called {tool} (one of: {})", names.join(", "));
        };
        app.tab(tab);
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("the screen needs a terminal (stockpot status prints the same as text)");
    }
    if facts::is_new() {
        app.popup = Some(Popup::Welcome { page: 0 });
    }

    let (look, saw) = board::look(dir, offline);
    let (ask, told) = facts::answer();
    ask.send(Ask::All)?;
    // Ctrl-C belongs to the command that has the terminal. As a handler and
    // not as "ignore", which the command would inherit.
    #[cfg(unix)]
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::new(AtomicBool::new(false)))?;
    // Being told to end is a way to quit: the terminal is put back and the
    // commands behind the screen end with it.
    let told_to_end = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    for signal in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGHUP] {
        signal_hook::flag::register(signal, Arc::clone(&told_to_end))?;
    }

    let mut terminal = enter()?;
    let done = (|| -> Result<()> {
        let mut stale = true;
        let mut drawn = Instant::now();
        while !app.quit && !told_to_end.load(Ordering::Relaxed) {
            while let Ok(snapshot) = saw.try_recv() {
                app.looking = false;
                app.saw(snapshot);
                stale = true;
            }
            while let Ok(fact) = told.try_recv() {
                match fact {
                    // From before something changed.
                    Fact::Space(number, _) if number != app.measure => {}
                    Fact::Space(_, space) => {
                        app.space = Some(space);
                        app.sizing = false;
                        app.entered = Instant::now();
                    }
                    Fact::Plan(plan) => app.plan = Some(plan),
                    Fact::Steps(steps) => app.steps = Some(steps),
                    Fact::Line(config) => {
                        app.line = Some(config);
                        // Drawn with the old one, or with none.
                        app.gallery = None;
                    }
                }
                stale = true;
            }
            let news = app.tick();
            let pace = app.pace();
            if stale || news || drawn.elapsed() >= pace {
                drawn = Instant::now();
                // The terminal shows it whole, never half drawn.
                queue!(std::io::stdout(), BeginSynchronizedUpdate)?;
                terminal.draw(|f| screen::draw(f, &mut app))?;
                execute!(std::io::stdout(), EndSynchronizedUpdate)?;
                stale = false;
            }
            // More output is likely on its way: look again soon.
            let wait = if news { Duration::from_millis(8) } else { pace };
            let wait = wait.saturating_sub(drawn.elapsed());
            if event::poll(wait)? {
                // All that waits, so that a held key never lags behind.
                loop {
                    stale |= app.event(&event::read()?);
                    if app.quit || app.launch.is_some() || !event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
            if let Some(at) = app.launch.take() {
                hand_over(&mut terminal, &mut app, at)?;
                app.changed = true;
                stale = true;
            }
            if let Some(text) = app.copy.take() {
                let mut out = std::io::stdout();
                write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
                out.flush()?;
            }
            if std::mem::take(&mut app.changed) {
                app.look = true;
                app.looking = true;
                ask.send(Ask::All)?;
                app.space = None;
                app.sizing = false;
                app.measure += 1;
            }
            if std::mem::take(&mut app.look_changed) {
                facts::keep_look(theme::now().name, app.motion);
            }
            if std::mem::take(&mut app.welcome_seen) {
                facts::welcomed();
            }
            if std::mem::take(&mut app.look) {
                look.send(())?;
            }
            if app.wants_space() {
                app.sizing = true;
                ask.send(Ask::Space(app.measure))?;
            }
        }
        Ok(())
    })();
    leave()?;
    done
}

/// Whether a tab goes by this name, its own or a command's.
fn named(tool: &tools::Tool, name: &str) -> bool {
    let name = name.to_lowercase();
    tool.name.to_lowercase().replace(' ', "-") == name
        || tool.name.to_lowercase() == name
        || tool.commands.split_whitespace().any(|command| command == name)
}

fn enter() -> Result<DefaultTerminal> {
    static HOOK: Once = Once::new();
    // Under ratatui's own hook, which puts back the rest.
    HOOK.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = execute!(
                std::io::stdout(),
                DisableMouseCapture,
                DisableBracketedPaste,
                DisableFocusChange
            );
            before(info);
        }));
    });
    // No `clear` here: it asks where the cursor is, which not every terminal
    // answers, and the first frame paints every cell anyway.
    let terminal = ratatui::try_init()?;
    let modes = (EnableMouseCapture, EnableBracketedPaste, EnableFocusChange);
    if let Err(e) = execute!(std::io::stdout(), modes.0, modes.1, modes.2) {
        leave()?;
        return Err(e.into());
    }
    Ok(terminal)
}

fn leave() -> Result<()> {
    execute!(std::io::stdout(), DisableMouseCapture, DisableBracketedPaste, DisableFocusChange)?;
    Ok(ratatui::try_restore()?)
}

/// Gives a command the whole terminal, then takes it back.
fn hand_over(terminal: &mut DefaultTerminal, app: &mut App, at: usize) -> Result<()> {
    let (Some(entry), Some(form)) = (ENTRIES.get(at), app.forms.get(at)) else { return Ok(()) };
    let args = form.args(entry);
    leave()?;
    let mut out = std::io::stdout();
    writeln!(out, "\x1b[1m$ stockpot {}\x1b[0m\n", screen::quoted(&args))?;
    let since = Instant::now();
    let status = Command::new(&app.exe).args(&args).current_dir(&app.dir).status();
    let took = since.elapsed();
    let code = match &status {
        Ok(status) => status.code(),
        Err(e) => {
            writeln!(out, "cannot start {}: {e}", app.exe.display())?;
            None
        }
    };
    let how = match code {
        Some(0) => "\x1b[32m✓ done\x1b[0m".to_owned(),
        Some(code) => format!("\x1b[31m✗ exit code {code}\x1b[0m"),
        None => "\x1b[31m✗ stopped\x1b[0m".to_owned(),
    };
    write!(out, "\n{how}  Press Enter to go back to stockpot. ")?;
    out.flush()?;
    std::io::stdin().read_line(&mut String::new())?;
    *terminal = enter()?;

    let mut job = Job::ended(code, took);
    job.push(b"This ran in the terminal, so its output is not kept here.");
    app.jobs.insert(at, job);
    if code == Some(0) {
        app.say(format!("{} finished", entry.name), Tone::Good);
        app.celebrate();
    } else {
        app.say(format!("{} did not finish", entry.name), Tone::Bad);
    }
    Ok(())
}

/// For the clipboard sequence, which every terminal takes in base64.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = (0..3)
            .fold(0, |bits: u32, at| bits << 8 | u32::from(chunk.get(at).copied().unwrap_or(0)));
        for at in 0..4 {
            let digit = usize::try_from(bits >> (18 - 6 * at) & 63).unwrap_or(0);
            let digit = DIGITS.get(digit).copied().unwrap_or(b'A');
            text.push(if at > chunk.len() { '=' } else { char::from(digit) });
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads() {
        let all = ["", "f", "fo", "foo", "foob"].map(|text| base64(text.as_bytes()));
        assert_eq!(all, ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
    }

    #[test]
    fn a_tab_goes_by_its_name_and_its_commands() {
        let tab = |name: &str| tools::TOOLS.iter().position(|tool| named(tool, name));
        assert_eq!(tab("laptop"), Some(tools::LAPTOP));
        assert_eq!(tab("restock"), Some(tools::LAPTOP));
        assert_eq!(tab("garnish"), Some(tools::LINE));
        assert_eq!(tab("status-line"), Some(tools::LINE));
        assert_eq!(tab("nope"), None);
    }
}
