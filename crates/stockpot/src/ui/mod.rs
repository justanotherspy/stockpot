//! `stockpot ui`: all of stockpot on one screen, a tab for each part of the
//! machine it looks after.
//!
//! `tabs` says which tabs there are and holds their pages. `view` is what a
//! page is, `kit` what pages are made of, `sheet` what lies over them.
//! `shell` is the screen itself: the tab bar, the keys, the command list and
//! the terminal a command runs in (`term`). `catalog` knows every command
//! stockpot has, and `command` is the page that fills one in. `kept`
//! remembers the theme between visits, and `art` is for joy. This file joins
//! them to the terminal.

mod art;
mod catalog;
mod command;
#[allow(dead_code, reason = "the tabs still being built use the rest")]
mod kept;
#[allow(dead_code, reason = "the tabs still being built use the rest")]
mod kit;
mod sheet;
mod shell;
mod tabs;
mod term;
#[allow(dead_code, reason = "the tabs still being built use the rest")]
mod view;

use std::{
    io::{IsTerminal as _, Write as _},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Once,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(crate) use catalog::listing;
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

use self::shell::{Shell, World};
use crate::{board, summary::directory, theme};

/// How long the screen has to leave by itself once it was told to end.
const GRACE: Duration = Duration::from_secs(1);

/// Runs the screen until somebody quits.
pub(crate) fn run(tool: Option<&str>, offline: bool, dir: Option<PathBuf>) -> Result<()> {
    let dir = directory(dir)?;
    let tabs = tabs::all();
    let start = match tool {
        None => 0,
        Some(tool) => {
            if let Some(at) = tabs::named(&tabs, tool) {
                at
            } else {
                let ids: Vec<_> = tabs.iter().map(|tab| tab.id).collect();
                bail!("no tab called {tool} (one of: {})", ids.join(", "));
            }
        }
    };
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("the screen needs a terminal (stockpot status prints the same as text)");
    }

    let (name, motion) = kept::look();
    theme::pick(&name);
    let world = World::new(dir.clone(), std::env::current_exe()?, offline, motion);
    let mut shell = Shell::new(world, tabs);
    if start > 0 {
        shell.go(start);
    }
    if kept::is_new() {
        shell.welcome();
    }

    let (look, saw) = board::look(dir, offline);
    // Being told to end is a way to quit: the terminal is put back, and the
    // command behind the screen ends with it. Ctrl-C typed here never becomes
    // a signal (the terminal is raw), so an interrupt is from outside too.
    let told_to_end = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    for signal in
        [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM, signal_hook::consts::SIGHUP]
    {
        signal_hook::flag::register(signal, Arc::clone(&told_to_end))?;
    }

    let left = Arc::new(AtomicBool::new(false));
    see_out(Arc::clone(&told_to_end), Arc::clone(&left))?;

    let mut terminal = enter()?;
    let done = watch(&mut terminal, &mut shell, &look, &saw, &told_to_end);
    left.store(true, Ordering::Relaxed);
    // The command that still runs ends here, before the terminal is handed back.
    drop(shell);
    leave()?;
    done
}

/// Ends the program when it was told to end and the screen does not get there
/// by itself. A terminal that is gone reads as empty for ever, and the reader
/// of keys never comes back from it: without this, a closed window leaves a
/// process behind that keeps one processor busy. The command behind the
/// screen loses its terminal with the process, which ends it too.
// The loop this ends is stuck reading keys and never returns to `main`: only an exit ends it.
#[allow(clippy::exit)]
fn see_out(told_to_end: Arc<AtomicBool>, left: Arc<AtomicBool>) -> Result<()> {
    std::thread::Builder::new().name("see-out".into()).spawn(move || {
        while !told_to_end.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(250));
        }
        std::thread::sleep(GRACE);
        if !left.load(Ordering::Relaxed) {
            // As a shell reports a program that a hangup ended.
            std::process::exit(129);
        }
    })?;
    Ok(())
}

/// Draws, waits for a key, does what the screen asks for, until it is time
/// to leave.
fn watch(
    terminal: &mut DefaultTerminal,
    shell: &mut Shell,
    look: &std::sync::mpsc::Sender<()>,
    saw: &std::sync::mpsc::Receiver<crate::snapshot::Snapshot>,
    told_to_end: &AtomicBool,
) -> Result<()> {
    let mut stale = true;
    let mut drawn = Instant::now();
    while !shell.out.quit && !told_to_end.load(Ordering::Relaxed) {
        while let Ok(snapshot) = saw.try_recv() {
            shell.saw(snapshot);
            stale = true;
        }
        let news = shell.tick();
        let pace = shell.pace();
        if stale || news || drawn.elapsed() >= pace {
            drawn = Instant::now();
            // The terminal shows it whole, never half drawn.
            queue!(std::io::stdout(), BeginSynchronizedUpdate)?;
            terminal.draw(|f| shell.draw(f))?;
            execute!(std::io::stdout(), EndSynchronizedUpdate)?;
            stale = false;
        }
        // More output is likely on its way: look again soon.
        let wait = if news { Duration::from_millis(8) } else { pace };
        let wait = wait.saturating_sub(drawn.elapsed());
        if event::poll(wait)? {
            // All that waits, so that a held key never lags behind.
            loop {
                stale |= shell.event(&event::read()?);
                if shell.out.quit || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        if let Some(text) = shell.out.copy.take() {
            let mut out = std::io::stdout();
            write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
            out.flush()?;
        }
        if let Some(address) = shell.out.open.take() {
            open(&address);
        }
        if std::mem::take(&mut shell.out.refresh) && look.send(()).is_err() {
            // Nobody is looking any more: do not claim that somebody is.
            shell.world.looking = false;
        }
        if std::mem::take(&mut shell.out.look_changed) {
            kept::keep_look(theme::now().name, shell.world.motion);
        }
        if std::mem::take(&mut shell.out.welcomed) {
            kept::welcomed();
        }
    }
    Ok(())
}

/// Whether this is an address a browser can be handed: a web page, spelled
/// without anything a command line could trip over.
fn web_address(address: &str) -> bool {
    let rest = address.strip_prefix("https://").or_else(|| address.strip_prefix("http://"));
    rest.is_some_and(|rest| {
        !rest.is_empty()
            && !rest.starts_with('-')
            && address
                .chars()
                .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '\\' | '`'))
    })
}

/// Opens a web page in the browser. Anything else is left alone, and a
/// machine without a browser is no reason to stop.
fn open(address: &str) {
    if !web_address(address) {
        return;
    }
    for (opener, words) in openers(cfg!(target_os = "macos"), devup::wsl()) {
        let started = Command::new(opener)
            .args(*words)
            .arg(address)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if started.is_ok() {
            return;
        }
    }
}

/// A program that opens a web page, and the words before the address.
type Opener = (&'static str, &'static [&'static str]);

/// What opens a web page, first choice first. A Linux in WSL has no browser
/// of its own as a rule, so there it is Windows that is asked.
const fn openers(mac: bool, wsl: bool) -> &'static [Opener] {
    if mac {
        &[("open", &[])]
    } else if wsl {
        &[("wslview", &[]), ("rundll32.exe", &["url.dll,FileProtocolHandler"]), ("xdg-open", &[])]
    } else {
        &[("xdg-open", &[])]
    }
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

/// For the clipboard sequence, which every terminal takes in base64.
fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    for chunk in bytes.chunks(3) {
        let bits = (0..3)
            .fold(0, |bits: u32, at| bits << 8 | u32::from(chunk.get(at).copied().unwrap_or(0)));
        // Four digits of six bits each, the highest first.
        for (at, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            let digit = usize::try_from(bits.checked_shr(shift).unwrap_or(0) & 63).unwrap_or(0);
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
    fn in_wsl_windows_is_asked_to_open_a_page() {
        let names = |mac, wsl| openers(mac, wsl).iter().map(|(name, _)| *name).collect::<Vec<_>>();
        assert_eq!(names(true, false), ["open"]);
        assert_eq!(names(false, false), ["xdg-open"]);
        assert_eq!(names(false, true), ["wslview", "rundll32.exe", "xdg-open"]);
    }

    #[test]
    fn base64_pads() {
        let all = ["", "f", "fo", "foo", "foob"].map(|text| base64(text.as_bytes()));
        assert_eq!(all, ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
    }

    #[test]
    fn only_a_web_page_is_handed_to_the_browser() {
        for address in
            ["https://github.com/justanotherspy/stockpot/pull/4", "http://localhost:8080/x?a=b#c"]
        {
            assert!(web_address(address), "{address}");
        }
        for address in [
            "",
            "https://",
            "file:///etc/passwd",
            "/etc/passwd",
            "--help",
            "https://-x",
            "javascript:alert(1)",
            "https://example.com/a b",
            "https://example.com/\u{1b}[31m",
            "https://example.com/'x'",
            "https://example.com/é",
        ] {
            assert!(!web_address(address), "{address}");
        }
    }
}
