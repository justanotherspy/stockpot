//! A command running behind the screen, and its output as styled rows.

use std::{
    ffi::OsStr,
    io::{BufRead as _, BufReader, Read},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthChar as _;

/// Lines taken in at a time, so that a flood of them never stops the screen.
const GULP: usize = 4096;

/// More output than this drops its beginning.
const KEPT: usize = 20_000;

/// How a job stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    /// Ended, with its exit code unless a signal ended it.
    Ended(Option<i32>),
}

pub struct Job {
    child: Option<Child>,
    output: mpsc::Receiver<Vec<u8>>,
    started: Instant,
    took: Duration,
    pub state: State,
    /// Set once somebody asked it to stop.
    pub stopped: bool,
    lines: Vec<Line<'static>>,
    /// `lines` wrapped to `width`.
    rows: Vec<Line<'static>>,
    width: usize,
    /// The first row in sight.
    pub top: usize,
    /// The row the last search ended on.
    pub found: Option<usize>,
    /// Keep the newest row in sight.
    pub follow: bool,
}

impl Job {
    /// Starts `program args` in `dir`, without a stdin.
    pub fn start(
        program: &OsStr,
        args: &[String],
        dir: &Path,
        width: usize,
    ) -> std::io::Result<Self> {
        let mut command = Command::new(program);
        // A group of its own: a Ctrl-C meant for the command that has the
        // terminal is not for this one.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command
            .args(args)
            .current_dir(dir)
            .env("COLUMNS", width.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (tell, output) = mpsc::sync_channel(GULP);
        if let Some(out) = child.stdout.take() {
            forward(out, tell.clone());
        }
        if let Some(err) = child.stderr.take() {
            forward(err, tell);
        }
        let mut job = Self::ended(None, Duration::ZERO);
        job.child = Some(child);
        job.output = output;
        job.state = State::Running;
        Ok(job)
    }

    /// A job that ran elsewhere: in the terminal, or not at all.
    pub fn ended(code: Option<i32>, took: Duration) -> Self {
        Self {
            child: None,
            output: mpsc::sync_channel(1).1,
            started: Instant::now(),
            took,
            state: State::Ended(code),
            stopped: false,
            lines: Vec::new(),
            rows: Vec::new(),
            width: 0,
            top: 0,
            found: None,
            follow: false,
        }
    }

    /// Takes in what the command wrote and whether it ended. Whether there was
    /// any news.
    pub fn pump(&mut self) -> bool {
        // Asked first, so that nothing written before the end is left out for
        // longer than one round.
        let ended = self.child.as_mut().and_then(|child| child.try_wait().ok().flatten());
        let mut news = ended.is_some();
        for _ in 0..GULP {
            let Ok(bytes) = self.output.try_recv() else { break };
            self.push(&bytes);
            news = true;
        }
        if let Some(status) = ended {
            self.child = None;
            self.took = self.started.elapsed();
            self.state = State::Ended(status.code());
        }
        news
    }

    /// Adds one line of output.
    pub fn push(&mut self, bytes: &[u8]) {
        let line = styled(&String::from_utf8_lossy(bytes));
        if self.width > 0 {
            self.rows.extend(wrap(&line, self.width));
        }
        self.lines.push(line);
        if self.lines.len() > KEPT {
            let gone = self.lines.drain(..KEPT / 10);
            if self.width > 0 {
                let gone: usize = gone.map(|line| wrap(&line, self.width).len()).sum();
                self.rows.drain(..gone.min(self.rows.len()));
                // Whoever reads further up keeps their place.
                self.top = self.top.saturating_sub(gone);
                self.found = self.found.and_then(|at| at.checked_sub(gone));
            }
        }
    }

    /// The output in rows of at most `width` cells.
    pub fn rows(&mut self, width: usize) -> &[Line<'static>] {
        if self.width != width {
            self.width = width;
            self.rows = self.lines.iter().flat_map(|line| wrap(line, width)).collect();
        }
        &self.rows
    }

    /// The output as plain text.
    pub fn text(&self) -> String {
        self.lines.iter().map(|line| format!("{line}\n")).collect()
    }

    pub fn took(&self) -> Duration {
        if self.state == State::Running { self.started.elapsed() } else { self.took }
    }

    /// Asks the command to end; a second time makes it.
    pub fn stop(&mut self) {
        let Some(child) = self.child.as_mut() else { return };
        if self.stopped || !signal(child.id(), "-TERM") {
            end(child);
        }
        self.stopped = true;
    }
}

impl Drop for Job {
    /// Nothing outlives the screen.
    fn drop(&mut self) {
        if self.child.is_none() {
            return;
        }
        self.stopped = false;
        self.stop();
        let patience = Instant::now();
        while let Some(child) = self.child.as_mut() {
            if !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            if patience.elapsed() > Duration::from_secs(2) {
                end(child);
                let _ = child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Sends a signal to a job and everything it started.
fn signal(group: u32, which: &str) -> bool {
    Command::new("kill")
        .args([which, "--", &format!("-{group}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

fn end(child: &mut Child) {
    signal(child.id(), "-KILL");
    let _ = child.kill();
}

/// Sends what `from` says, line by line, from a thread of its own.
fn forward(from: impl Read + Send + 'static, to: mpsc::SyncSender<Vec<u8>>) {
    std::thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut line = Vec::new();
        while matches!(from.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            if to.send(std::mem::take(&mut line)).is_err() {
                break;
            }
        }
    });
}

/// One line of output with its colours. Every other control sequence is left
/// out, and of a line drawn over itself only the last version stays.
pub fn styled(text: &str) -> Line<'static> {
    let text = text.trim_end_matches(['\n', '\r']);
    let text = text.rsplit('\r').next().unwrap_or_default();
    let mut spans = Vec::new();
    let mut style = Style::new();
    let mut run = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' if chars.next_if_eq(&'[').is_some() => {
                let mut codes = String::new();
                let end = loop {
                    match chars.next() {
                        Some(c @ '\x40'..='\x7e') => break c,
                        Some(c) => codes.push(c),
                        None => break ' ',
                    }
                };
                if end == 'm' {
                    if !run.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut run), style));
                    }
                    style = colour(style, &codes);
                }
            }
            // A title or a link: up to BEL, or ESC and a backslash.
            '\x1b' if chars.next_if_eq(&']').is_some() => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            '\x1b' => {
                chars.next();
            }
            '\t' => run.push_str("    "),
            c if c.is_control() => {}
            c => run.push(c),
        }
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, style));
    }
    Line::from(spans)
}

/// `style` after the numbers of one `ESC [ ... m`.
fn colour(mut style: Style, codes: &str) -> Style {
    let mut codes = codes.split([';', ':']).map(|code| code.parse::<u8>().unwrap_or(0));
    while let Some(code) = codes.next() {
        style = match code {
            0 => Style::new(),
            1 => style.add_modifier(Modifier::BOLD),
            2 => style.add_modifier(Modifier::DIM),
            3 => style.add_modifier(Modifier::ITALIC),
            4 => style.add_modifier(Modifier::UNDERLINED),
            7 => style.add_modifier(Modifier::REVERSED),
            22 => style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => style.remove_modifier(Modifier::ITALIC),
            24 => style.remove_modifier(Modifier::UNDERLINED),
            27 => style.remove_modifier(Modifier::REVERSED),
            30..=37 => style.fg(Color::Indexed(code - 30)),
            40..=47 => style.bg(Color::Indexed(code - 40)),
            90..=97 => style.fg(Color::Indexed(code - 82)),
            100..=107 => style.bg(Color::Indexed(code - 92)),
            39 => style.fg(Color::Reset),
            49 => style.bg(Color::Reset),
            38 | 48 => {
                let mut next = || codes.next().unwrap_or(0);
                let colour = match next() {
                    5 => Color::Indexed(next()),
                    2 => Color::Rgb(next(), next(), next()),
                    _ => return style,
                };
                if code == 38 { style.fg(colour) } else { style.bg(colour) }
            }
            _ => style,
        };
    }
    style
}

/// `line` cut into rows of at most `width` cells; an empty one is one row.
fn wrap(line: &Line<'static>, width: usize) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let mut row: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for span in &line.spans {
        let mut run = String::new();
        for c in span.content.chars() {
            let cells = c.width().unwrap_or(0);
            if used + cells > width && used > 0 {
                row.push(Span::styled(std::mem::take(&mut run), span.style));
                rows.push(Line::from(std::mem::take(&mut row)));
                used = 0;
            }
            run.push(c);
            used += cells;
        }
        row.push(Span::styled(run, span.style));
    }
    rows.push(Line::from(row));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line<'_>) -> String {
        line.spans.iter().map(|span| span.content.as_ref()).collect()
    }

    #[test]
    fn colours_stay_and_other_sequences_go() {
        let line =
            styled("a\x1b[1;31mb\x1b[0mc\x1b[2K\x1b]8;;http://x\x07d\x1b[38;2;1;2;3me\x1b[mf\n");
        assert_eq!(text(&line), "abcdef");
        let style = |at: usize| line.spans[at].style;
        assert_eq!(style(1), Style::new().fg(Color::Indexed(1)).add_modifier(Modifier::BOLD));
        assert_eq!(style(2), Style::new());
        assert_eq!(style(3).fg, Some(Color::Rgb(1, 2, 3)));
        assert_eq!(text(&styled("10%\r50%\r100%\r\n")), "100%");
        assert_eq!(text(&styled("cut short \x1b[3")), "cut short ");
    }

    #[test]
    fn rows_fit_and_lose_nothing() {
        let line = styled("ab\x1b[31mcdé日本語f");
        for width in 2..12 {
            let rows = wrap(&line, width);
            assert!(rows.iter().all(|row| row.width() <= width), "{width}");
            assert_eq!(rows.iter().map(text).collect::<String>(), "abcdé日本語f");
        }
        assert_eq!(wrap(&styled(""), 10).len(), 1);
    }

    fn wait(job: &mut Job) {
        let start = Instant::now();
        while job.state == State::Running && start.elapsed() < Duration::from_secs(10) {
            job.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(20));
        job.pump();
    }

    #[test]
    fn both_streams_and_the_exit_code_arrive() {
        let args = ["-c", "echo out; echo err >&2; printf tail; exit 3"].map(String::from);
        let mut job = Job::start("sh".as_ref(), &args, Path::new("/"), 40).unwrap();
        wait(&mut job);
        assert_eq!(job.state, State::Ended(Some(3)));
        let mut rows: Vec<String> = job.rows(40).iter().map(text).collect();
        rows.sort();
        assert_eq!(rows, ["err", "out", "tail"]);
    }

    #[test]
    fn a_job_can_be_stopped() {
        let mut job = Job::start("sleep".as_ref(), &["60".into()], Path::new("/"), 40).unwrap();
        job.pump();
        assert_eq!(job.state, State::Running);
        job.stop();
        wait(&mut job);
        assert_eq!(job.state, State::Ended(None));
    }
}
