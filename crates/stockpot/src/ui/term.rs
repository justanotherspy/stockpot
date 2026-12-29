//! A command running in a terminal of its own, inside the screen.
//!
//! The command gets a real terminal (a pty), so whatever it asks, a sudo
//! password, a passphrase, a yes or no, it asks here and is answered here.
//! Nothing has to leave the screen to run, and nothing that runs can draw
//! outside the box it is given: its output goes through a terminal emulator
//! and only the cells that come out are painted.

use std::{
    io::{Read as _, Write as _},
    num::NonZeroU16,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use pty_process::blocking::Pty;
use ratatui::{
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Color, Modifier, Style},
};

use super::kit::text;
use crate::theme;

/// Rows of output kept above what is in sight.
const KEPT: usize = 5000;

/// Chunks of output taken in at a time, so that a flood never stops the screen.
const GULP: usize = 256;

/// How long the last words of a command that ended may take to arrive.
const LAST_WORDS: Duration = Duration::from_millis(400);

/// How long what a command started gets to end, once the command itself has
/// ended because it was asked to.
const PATIENCE: Duration = Duration::from_secs(2);

/// How a command stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    /// Still going.
    Running,
    /// Ended, with its exit code unless a signal ended it.
    Ended(Option<i32>),
}

/// One command and the terminal it runs in.
pub(super) struct Term {
    parser: vt100::Parser,
    pty: Option<Arc<Pty>>,
    child: Option<Child>,
    output: mpsc::Receiver<Vec<u8>>,
    started: Instant,
    took: Duration,
    /// The exit code, from when the command ended until its last words are in.
    ending: Option<(Option<i32>, Instant)>,
    /// How it stands.
    pub state: State,
    /// Set once somebody asked it to stop.
    pub stopped: bool,
    /// The group the command leads: itself and everything it started.
    group: u32,
    /// When what is left of a group that was asked to end is made to. Set
    /// only between a stop and the end of the whole group, so a command that
    /// ended by itself keeps what it left running.
    reap: Option<Instant>,
    size: (u16, u16),
}

impl Term {
    /// Starts `program args` in `dir`, in a terminal of `rows` by `cols`.
    pub(super) fn start(
        program: &Path,
        args: &[String],
        dir: &Path,
        env: &[(String, String)],
        (rows, cols): (u16, u16),
    ) -> std::io::Result<Self> {
        let (rows, cols) = (rows.max(2), cols.max(10));
        let other = |e: pty_process::Error| std::io::Error::other(e.to_string());
        let (pty, pts) = pty_process::blocking::open().map_err(other)?;
        pty.resize(pty_process::Size::new(rows, cols)).map_err(other)?;
        let mut command = pty_process::blocking::Command::new(program)
            .args(args)
            .current_dir(dir)
            // The size comes from the terminal, never from what this screen was told.
            .env_remove("COLUMNS")
            .env_remove("LINES")
            .env("TERM", "xterm-256color")
            .env("STOCKPOT_SCREEN", "1");
        for (name, value) in env {
            command = command.env(name, value);
        }
        let child = command.spawn(pts).map_err(other)?;
        let group = child.id();
        let pty = Arc::new(pty);
        let (tell, output) = mpsc::sync_channel(GULP);
        let reader = Arc::clone(&pty);
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            // Ends with the terminal: reading fails once nobody holds its other end.
            while let Ok(n @ 1..) = (&*reader).read(&mut buffer) {
                let Some(bytes) = buffer.get(..n) else { break };
                if tell.send(bytes.to_vec()).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            parser: vt100::Parser::new(nonzero(rows), nonzero(cols), KEPT),
            pty: Some(pty),
            child: Some(child),
            output,
            started: Instant::now(),
            took: Duration::ZERO,
            ending: None,
            state: State::Running,
            stopped: false,
            group,
            reap: None,
            size: (rows, cols),
        })
    }

    /// Takes in what the command wrote and whether it ended. Whether there was
    /// any news.
    pub(super) fn pump(&mut self) -> bool {
        let mut news = if self.ending.is_none()
            && let Some(status) = self.child.as_mut().and_then(|c| c.try_wait().ok().flatten())
        {
            self.child = None;
            self.ending = Some((status.code(), Instant::now()));
            // It ended because it was asked to: what it started has a moment
            // to follow, and is then made to. A clock with no later moment to
            // name makes it now.
            self.reap = self.stopped.then(|| {
                let now = Instant::now();
                now.checked_add(PATIENCE).unwrap_or(now)
            });
            true
        } else {
            false
        };
        if self.reap.is_some_and(|due| Instant::now() >= due) {
            self.finish();
        }
        let mut silent = false;
        for _ in 0..GULP {
            match self.output.try_recv() {
                Ok(bytes) => {
                    self.parser.process(&bytes);
                    news = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    silent = true;
                    break;
                }
            }
        }
        if let Some((code, at)) = self.ending
            && self.state == State::Running
            && (silent || at.elapsed() > LAST_WORDS)
        {
            self.took = self.started.elapsed();
            self.state = State::Ended(code);
            self.pty = None;
            news = true;
        }
        news
    }

    /// Gives the terminal another size.
    pub(super) fn resize(&mut self, rows: u16, cols: u16) {
        let (rows, cols) = (rows.max(2), cols.max(10));
        if self.size == (rows, cols) {
            return;
        }
        self.size = (rows, cols);
        self.parser.set_size(nonzero(rows), nonzero(cols));
        if let Some(pty) = &self.pty {
            let _ = pty.resize(pty_process::Size::new(rows, cols));
        }
    }

    /// Types `bytes` into the command.
    pub(super) fn send(&mut self, bytes: &[u8]) {
        if let Some(pty) = &self.pty {
            let _ = (&**pty).write_all(bytes);
        }
        self.parser.screen_mut().set_scrollback(0);
    }

    /// Types a key into the command.
    pub(super) fn key(&mut self, key: KeyEvent) {
        let bytes = key_bytes(key, self.parser.screen().application_cursor());
        if !bytes.is_empty() {
            self.send(&bytes);
        }
    }

    /// Types pasted text into the command, marked as a paste where it asked for that.
    pub(super) fn paste(&mut self, text: &str) {
        if self.parser.screen().bracketed_paste() {
            // The end mark inside the text would end the paste early.
            let text = text.replace("\x1b[201~", "");
            self.send(format!("\x1b[200~{text}\x1b[201~").as_bytes());
        } else {
            self.send(text.as_bytes());
        }
    }

    /// Moves what is in sight: up by `rows` (down when negative).
    pub(super) fn scroll(&mut self, rows: isize) {
        let screen = self.parser.screen_mut();
        let to = screen.scrollback().saturating_add_signed(rows).min(screen.scrollback_len());
        screen.set_scrollback(to);
    }

    /// Whether older output than the newest is in sight.
    pub(super) fn scrolled(&self) -> bool {
        self.parser.screen().scrollback() > 0
    }

    /// Everything the command wrote that is still kept, as plain text.
    pub(super) fn text(&mut self) -> String {
        let (rows, cols) = self.size;
        let screen = self.parser.screen_mut();
        let was = screen.scrollback();
        // Set far too high, it stops at the oldest row there is.
        screen.set_scrollback(usize::MAX);
        let mut above = screen.scrollback();
        let mut lines: Vec<String> = Vec::new();
        loop {
            screen.set_scrollback(above);
            lines.extend(screen.rows(0, cols));
            if above == 0 {
                break;
            }
            // The last page overlaps the one before by what it is short of.
            let step = usize::from(rows).min(above);
            let again = usize::from(rows).saturating_sub(step);
            above = above.saturating_sub(step);
            if again > 0 {
                screen.set_scrollback(above);
                lines.extend(screen.rows(0, cols).skip(again));
                break;
            }
        }
        screen.set_scrollback(was);
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
        lines.iter().fold(String::new(), |mut text, line| {
            text.push_str(line.trim_end());
            text.push('\n');
            text
        })
    }

    /// The last row that has something on it, for a one-line look at the command.
    pub(super) fn last_line(&self) -> String {
        let (_, cols) = self.size;
        let rows = self.parser.screen().rows(0, cols);
        rows.filter(|row| !row.trim().is_empty()).last().unwrap_or_default()
    }

    /// How long it has run, or ran.
    pub(super) fn took(&self) -> Duration {
        if self.state == State::Running { self.started.elapsed() } else { self.took }
    }

    /// Asks the command and everything it started to end; a second time
    /// makes them. A command that ended by itself is left alone, with
    /// whatever it left running.
    pub(super) fn stop(&mut self) {
        if self.child.is_none() && self.reap.is_none() {
            return;
        }
        if self.stopped || !signal(self.group, "-TERM") {
            self.finish();
        }
        self.stopped = true;
    }

    /// Ends the whole group now.
    fn finish(&mut self) {
        signal(self.group, "-KILL");
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
        }
        self.reap = None;
    }

    /// Paints the terminal into `area`, with its cursor when `focus` is on it.
    pub(super) fn draw(&self, buffer: &mut Buffer, area: Rect, focus: bool) {
        let screen = self.parser.screen();
        for row in 0..area.height {
            for col in 0..area.width {
                let Some(from) = screen.cell(row, col) else { continue };
                if from.is_wide_continuation() {
                    continue;
                }
                let Some(to) =
                    buffer.cell_mut((area.x.saturating_add(col), area.y.saturating_add(row)))
                else {
                    continue;
                };
                let mut style = Style::new()
                    .fg(colour(from.fgcolor()).unwrap_or_else(theme::text))
                    .bg(colour(from.bgcolor()).unwrap_or_else(theme::back));
                for (on, modifier) in [
                    (from.bold(), Modifier::BOLD),
                    (from.dim(), Modifier::DIM),
                    (from.italic(), Modifier::ITALIC),
                    (from.underline(), Modifier::UNDERLINED),
                    (from.inverse(), Modifier::REVERSED),
                ] {
                    if on {
                        style = style.add_modifier(modifier);
                    }
                }
                // A direction mark rides in the cell of the letter before it.
                let contents = from.contents();
                if !from.has_contents() {
                    to.set_symbol(" ");
                } else if contents.chars().any(text::steers) {
                    let kept: String = contents.chars().filter(|c| !text::steers(*c)).collect();
                    to.set_symbol(if kept.is_empty() { " " } else { &kept });
                } else {
                    to.set_symbol(contents);
                }
                to.set_style(style);
            }
        }
        let (row, col) = screen.cursor_position();
        let shown = focus
            && self.state == State::Running
            && !screen.hide_cursor()
            && screen.scrollback() == 0
            && row < area.height
            && col < area.width;
        if shown
            && let Some(cell) =
                buffer.cell_mut((area.x.saturating_add(col), area.y.saturating_add(row)))
        {
            cell.set_style(Style::new().fg(theme::back()).bg(theme::accent()));
        }
    }
}

impl Drop for Term {
    /// Nothing that was running outlives the screen: the command is asked to
    /// end, and after a moment it and whatever it started are made to.
    fn drop(&mut self) {
        if self.child.is_none() && self.reap.is_none() {
            return;
        }
        if self.child.is_some() {
            self.stopped = false;
            self.stop();
        }
        let patience = Instant::now();
        // The group, not its leader: a child that shrugs off the request is
        // still there when the leader has gone.
        while signal(self.group, "-0") {
            // A leader that ended is taken off the books, or the group would
            // look alive for as long as it is owed a wait.
            if self.child.as_mut().is_some_and(|child| !matches!(child.try_wait(), Ok(None))) {
                self.child = None;
                continue;
            }
            if patience.elapsed() > PATIENCE {
                signal(self.group, "-KILL");
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn nonzero(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

/// A terminal colour as one of this screen's, or `None` for "the usual one".
const fn colour(from: vt100::Color) -> Option<Color> {
    match from {
        vt100::Color::Default => None,
        vt100::Color::Idx(n) => Some(Color::Indexed(n)),
        vt100::Color::Rgb(r, g, b) => Some(Color::Rgb(r, g, b)),
    }
}

/// Sends a signal to a command and everything it started: it leads a session
/// of its own, so its number is the group's too.
fn signal(group: u32, which: &str) -> bool {
    Command::new("kill")
        .args([which, "--", &format!("-{group}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// What a terminal sends for a key.
pub(super) fn key_bytes(key: KeyEvent, application: bool) -> Vec<u8> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let arrow = |letter: char| {
        if application { format!("\x1bO{letter}") } else { format!("\x1b[{letter}") }.into_bytes()
    };
    let mut bytes = match key.code {
        KeyCode::Char(c) if ctrl => match c.to_ascii_lowercase() {
            c @ 'a'..='z' => vec![u8::try_from(c).unwrap_or(b'a').saturating_sub(b'a' - 1)],
            ' ' | '@' | '2' => vec![0],
            '[' | '3' => vec![0x1b],
            '\\' | '4' => vec![0x1c],
            ']' | '5' => vec![0x1d],
            '^' | '6' => vec![0x1e],
            '_' | '7' | '/' => vec![0x1f],
            '8' | '?' => vec![0x7f],
            _ => Vec::new(),
        },
        KeyCode::Char(c) => c.to_string().into_bytes(),
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => arrow('A'),
        KeyCode::Down => arrow('B'),
        KeyCode::Right => arrow('C'),
        KeyCode::Left => arrow('D'),
        KeyCode::Home => arrow('H'),
        KeyCode::End => arrow('F'),
        KeyCode::Insert => b"\x1b[2~".to_vec(),
        KeyCode::Delete => b"\x1b[3~".to_vec(),
        KeyCode::PageUp => b"\x1b[5~".to_vec(),
        KeyCode::PageDown => b"\x1b[6~".to_vec(),
        KeyCode::F(n) => match n {
            1 => b"\x1bOP".to_vec(),
            2 => b"\x1bOQ".to_vec(),
            3 => b"\x1bOR".to_vec(),
            4 => b"\x1bOS".to_vec(),
            5 => b"\x1b[15~".to_vec(),
            6 => b"\x1b[17~".to_vec(),
            7 => b"\x1b[18~".to_vec(),
            8 => b"\x1b[19~".to_vec(),
            9 => b"\x1b[20~".to_vec(),
            10 => b"\x1b[21~".to_vec(),
            11 => b"\x1b[23~".to_vec(),
            12 => b"\x1b[24~".to_vec(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    if alt && !bytes.is_empty() {
        bytes.insert(0, 0x1b);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(script: &str) -> Term {
        let args = ["-c".to_owned(), script.to_owned()];
        Term::start(Path::new("sh"), &args, Path::new("/"), &[], (10, 40)).unwrap()
    }

    fn wait(term: &mut Term) {
        let since = Instant::now();
        while term.state == State::Running {
            term.pump();
            assert!(since.elapsed() < Duration::from_secs(20), "it never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn output_and_the_exit_code_arrive() {
        let mut term = run("printf 'one\\ntwo\\n'; exit 3");
        wait(&mut term);
        assert_eq!(term.state, State::Ended(Some(3)));
        assert_eq!(term.text(), "one\ntwo\n");
        assert_eq!(term.last_line().trim(), "two");
    }

    #[test]
    fn the_command_has_a_terminal_of_the_size_given() {
        let mut term = run("test -t 0 && test -t 1 && stty size");
        wait(&mut term);
        assert_eq!(term.text(), "10 40\n");
    }

    #[test]
    fn what_is_typed_reaches_the_command() {
        let mut term = run("read -r answer; echo \"got $answer\"");
        term.send(b"yes\r");
        wait(&mut term);
        assert!(term.text().contains("got yes"), "{}", term.text());
    }

    #[test]
    fn a_long_output_can_be_read_back_whole() {
        let mut term = run("i=1; while [ $i -le 57 ]; do echo line $i; i=$((i+1)); done");
        wait(&mut term);
        let text = term.text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 57, "{text}");
        assert_eq!((lines[0], lines[56]), ("line 1", "line 57"));
        term.scroll(1000);
        assert!(term.scrolled());
        term.scroll(-1000);
        assert!(!term.scrolled());
    }

    #[test]
    fn a_command_can_be_stopped_with_all_it_started() {
        let mut term = run("sleep 300 & sleep 300");
        std::thread::sleep(Duration::from_millis(100));
        term.stop();
        wait(&mut term);
        assert_eq!(term.state, State::Ended(None));
    }

    /// Whether anything of the group `term` led is still there.
    fn lingers(group: u32) -> bool {
        signal(group, "-0")
    }

    #[test]
    fn what_a_stopped_command_started_goes_too_even_when_it_will_not_listen() {
        // The child ignores the request and the terminal closing; the shell that
        // started it does not.
        let mut term = run("(trap '' TERM HUP; exec sleep 300) & wait");
        let group = term.group;
        std::thread::sleep(Duration::from_millis(150));
        term.stop();
        wait(&mut term);
        assert!(lingers(group), "the child that would not listen is still there");
        let since = Instant::now();
        while lingers(group) {
            term.pump();
            assert!(since.elapsed() < PATIENCE + Duration::from_secs(10), "it was never made to");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_second_stop_ends_what_the_first_left() {
        let mut term = run("(trap '' TERM HUP; exec sleep 300) & wait");
        let group = term.group;
        std::thread::sleep(Duration::from_millis(150));
        term.stop();
        wait(&mut term);
        term.stop();
        let since = Instant::now();
        while lingers(group) {
            assert!(since.elapsed() < Duration::from_secs(10), "the second stop did nothing");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn closing_the_screen_takes_a_running_command_and_its_children_along() {
        let term = run("(trap '' TERM HUP; exec sleep 300) & trap '' TERM HUP; sleep 300");
        let group = term.group;
        std::thread::sleep(Duration::from_millis(150));
        drop(term);
        // The children were made to end, which takes the kernel a moment.
        let since = Instant::now();
        while lingers(group) {
            assert!(since.elapsed() < Duration::from_secs(5), "something outlived the screen");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_command_that_ended_by_itself_keeps_what_it_left_running() {
        let mut term = run("sleep 30 & echo started");
        let group = term.group;
        wait(&mut term);
        term.stop();
        for _ in 0..5 {
            term.pump();
        }
        assert!(lingers(group), "what it left running was ended");
        drop(term);
        assert!(lingers(group), "closing the screen ended what a finished command left");
        signal(group, "-KILL");
    }

    #[test]
    fn control_sequences_cannot_leave_the_box() {
        // Moves far away, clears the screen, sets a title: all of it stays in
        // the emulator, and what is painted is only cells of the box.
        let mut term = run("printf '\\033[999;999Hx\\033]0;title\\007\\033[2J\\033[Hsafe'");
        wait(&mut term);
        let area = Rect::new(5, 5, 20, 4);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 30, 12));
        term.draw(&mut buffer, area, true);
        for y in 0..12 {
            for x in 0..30 {
                let inside = (5..25).contains(&x) && (5..9).contains(&y);
                let symbol = buffer.cell((x, y)).unwrap().symbol();
                assert!(inside || symbol == " ", "({x},{y}) holds {symbol:?}");
                assert!(!symbol.contains('\x1b'));
            }
        }
        assert_eq!(buffer.cell((5, 5)).unwrap().symbol(), "s");
    }

    #[test]
    fn what_a_command_prints_cannot_turn_the_line_round() {
        // A right-to-left override rides in the cell of the letter before it.
        let mut term = run("printf 'ab\\342\\200\\256cd'");
        wait(&mut term);
        let kept = (0..4).any(|col| {
            term.parser.screen().cell(0, col).is_some_and(|c| c.contents().contains('\u{202e}'))
        });
        assert!(kept, "the emulator no longer keeps the mark: this test proves nothing");
        let area = Rect::new(0, 0, 20, 2);
        let mut buffer = Buffer::empty(area);
        term.draw(&mut buffer, area, false);
        let row: String =
            (0..4).map(|x| buffer.cell((x, 0)).unwrap().symbol().to_owned()).collect();
        assert_eq!(row, "abcd");
    }

    #[test]
    fn keys_become_what_a_terminal_sends() {
        let key = |code, modifiers| KeyEvent::new(code, modifiers);
        let none = KeyModifiers::NONE;
        assert_eq!(key_bytes(key(KeyCode::Char('c'), KeyModifiers::CONTROL), false), [3]);
        assert_eq!(key_bytes(key(KeyCode::Char('é'), none), false), "é".as_bytes());
        assert_eq!(key_bytes(key(KeyCode::Enter, none), false), b"\r");
        assert_eq!(key_bytes(key(KeyCode::Up, none), false), b"\x1b[A");
        assert_eq!(key_bytes(key(KeyCode::Up, none), true), b"\x1bOA");
        assert_eq!(key_bytes(key(KeyCode::Char('x'), KeyModifiers::ALT), false), b"\x1bx");
        assert_eq!(key_bytes(key(KeyCode::Backspace, none), false), [0x7f]);
    }
}
