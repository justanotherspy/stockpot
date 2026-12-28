//! The client's side of the local socket, including starting the daemon.

use std::{
    ffi::OsString,
    io::{BufRead as _, BufReader, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use color_eyre::{Result, eyre::eyre};

use crate::{
    event::Event,
    protocol::{Op, Request, Response, Status, transport::connect},
    store::{MAX_WAIT, Paths, ensure_dir},
    watch::Watch,
};

/// How long a daemon this client started has to answer.
const START_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a request may take beyond the wait it asked for.
const REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// Nothing is listening. The one failure a caller treats differently: it is
/// what starting a daemon would fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotRunning(String);

impl std::fmt::Display for NotRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no shuck monitor is running ({})", self.0)
    }
}

impl std::error::Error for NotRunning {}

/// Talks to the daemon, starting one when nothing is listening.
#[derive(Debug, Clone)]
pub struct Client {
    paths: Paths,
    /// Start a daemon when there is none.
    pub auto_start: bool,
    /// The token a daemon started by this client polls with.
    pub token: String,
    /// The longest any single call may take, when set.
    pub timeout: Option<Duration>,
}

impl Client {
    /// A client for the default state directory.
    ///
    /// # Errors
    /// When the state directory cannot be found or made.
    pub fn new() -> Result<Self> {
        Self::new_in(&crate::store::dir()?)
    }

    /// A client for an explicit state directory.
    ///
    /// # Errors
    /// When `dir` cannot be made, or made readable by its owner alone.
    pub fn new_in(dir: &Path) -> Result<Self> {
        ensure_dir(dir)?;
        let paths = Paths::new(dir);
        Ok(Self { paths, auto_start: true, token: String::new(), timeout: None })
    }

    /// The daemon's own log.
    #[must_use]
    pub fn log_path(&self) -> &Path {
        &self.paths.log
    }

    /// The monitor's state directory.
    #[must_use]
    pub fn state_dir(&self) -> &Path {
        &self.paths.dir
    }

    /// Performs one request, starting the daemon when that is what it lacks.
    ///
    /// # Errors
    /// [`NotRunning`] when nothing is listening and none may be started, and
    /// otherwise when a daemon could not be started, did not answer in time,
    /// answered something that is no response, or refused the request.
    pub fn call(&self, req: &Request) -> Result<Response> {
        match self.send(req) {
            Err(err) if self.auto_start && err.downcast_ref::<NotRunning>().is_some() => {
                self.start()?;
                self.send(req)
            }
            result => result,
        }
    }

    /// One round trip over a fresh connection.
    fn send(&self, req: &Request) -> Result<Response> {
        let mut conn = connect(&self.paths.socket).map_err(|err| NotRunning(err.to_string()))?;
        let budget = Duration::from_millis(req.wait_ms).min(MAX_WAIT).saturating_add(REPLY_TIMEOUT);
        let budget = self.timeout.map_or(budget, |t| t.min(budget));
        conn.set_read_timeout(Some(budget))?;
        conn.set_write_timeout(Some(budget))?;
        let mut raw = serde_json::to_vec(req)?;
        raw.push(b'\n');
        let mut line = Vec::new();
        // A daemon that goes away mid-exchange was not running either: the next
        // one will answer.
        conn.write_all(&raw)
            .and_then(|()| BufReader::new(&conn).read_until(b'\n', &mut line))
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                    eyre!("the shuck monitor did not answer within {budget:?}")
                }
                _ => NotRunning(err.to_string()).into(),
            })?;
        if line.is_empty() {
            return Err(NotRunning("the connection closed without an answer".to_owned()).into());
        }
        let response: Response = serde_json::from_slice(&line)
            .map_err(|err| eyre!("malformed monitor message: {err}"))?;
        if response.ok { Ok(response) } else { Err(eyre!("monitor: {}", response.error)) }
    }

    /// Runs this same binary as the daemon, detached, and waits for it to
    /// answer. Losing the race to another client is fine: the socket is the
    /// lock, and the winner's daemon answers.
    fn start(&self) -> Result<()> {
        let exe = std::env::current_exe()?;
        let mut command = daemon_command(&exe, std::env::args_os().next());
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // A daemon must not hold the directory it happened to be started from,
        // so a relative state directory has to be spelled out for it.
        let state = std::path::absolute(&self.paths.dir)?;
        command.current_dir(&state);
        if let Some(base) = state.parent().filter(|_| state.ends_with("monitor")) {
            command.env("STOCKPOT_CACHE_DIR", base);
        }
        if !self.token.is_empty() {
            command.env("GITHUB_TOKEN", &self.token);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            // Its own group, so a Ctrl-C meant for this command is not for it.
            command.process_group(0);
        }
        let mut child = command.spawn().map_err(|err| eyre!("start the shuck monitor: {err}"))?;
        // Reaped if it exits first, so a long-lived client leaves no zombie.
        let (exited, gone) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = child.wait();
            let _ = exited.send(());
        });

        let started = Instant::now();
        let mut pause = Duration::from_millis(15);
        while started.elapsed() < START_TIMEOUT {
            let dead = gone.recv_timeout(pause).is_ok();
            // One that lost the race to another daemon exits too, so ask first.
            if self.send(&Request { op: Op::Ping, ..Request::default() }).is_ok() {
                return Ok(());
            }
            if dead {
                return Err(eyre!(
                    "the shuck monitor stopped as soon as it started (see {})",
                    self.paths.log.display()
                ));
            }
            pause = pause.saturating_mul(2).min(Duration::from_millis(200));
        }
        Err(eyre!(
            "the shuck monitor did not come up within {}s (see {})",
            START_TIMEOUT.as_secs(),
            self.paths.log.display()
        ))
    }

    /// Reports what the daemon is doing.
    ///
    /// # Errors
    /// When the call fails ([`Client::call`]) or the answer holds no status.
    pub fn status(&self, consumer: &str) -> Result<Status> {
        let consumer = consumer.to_owned();
        let response = self.call(&Request { op: Op::Status, consumer, ..Request::default() })?;
        response.status.ok_or_else(|| eyre!("monitor: the daemon returned no status"))
    }

    /// Registers something to follow and returns the stored watch.
    ///
    /// # Errors
    /// When the call fails ([`Client::call`]).
    pub fn watch(&self, watch: Watch) -> Result<Option<Watch>> {
        let req = Request { op: Op::Watch, watch: Some(watch), ..Request::default() };
        Ok(self.call(&req)?.watch)
    }

    /// Stops following a watch.
    ///
    /// # Errors
    /// When the call fails ([`Client::call`]).
    pub fn unwatch(&self, id: &str) -> Result<()> {
        self.call(&Request { op: Op::Unwatch, id: id.to_owned(), ..Request::default() })?;
        Ok(())
    }

    /// Reads a consumer's events. `req.op` is filled in here.
    ///
    /// # Errors
    /// When the call fails ([`Client::call`]).
    pub fn events(&self, req: &Request) -> Result<(Vec<Event>, u64)> {
        let response = self.call(&Request { op: Op::Events, ..req.clone() })?;
        Ok((response.events, response.cursor))
    }

    /// Moves a consumer's cursor to the present.
    ///
    /// # Errors
    /// When the call fails ([`Client::call`]).
    pub fn seek(&self, consumer: &str) -> Result<u64> {
        self.move_cursor(consumer, false, None)
    }

    /// Starts a consumer nobody has used at the present, and leaves one that
    /// exists where it is. Returns where the cursor stands.
    ///
    /// # Errors
    /// When the call fails ([`Client::call`]).
    pub fn seek_new(&self, consumer: &str) -> Result<u64> {
        self.move_cursor(consumer, true, None)
    }

    /// [`Client::seek_new`] to an explicit position, zero included.
    ///
    /// # Errors
    /// When the call fails ([`Client::call`]).
    pub fn seek_new_at(&self, consumer: &str, at: u64) -> Result<u64> {
        self.move_cursor(consumer, true, Some(at))
    }

    fn move_cursor(&self, consumer: &str, if_new: bool, at: Option<u64>) -> Result<u64> {
        let response = self.call(&Request {
            op: Op::Seek,
            consumer: consumer.to_owned(),
            if_new,
            since: at.unwrap_or(0),
            exact: at.is_some(),
            ..Request::default()
        })?;
        Ok(response.cursor)
    }

    /// Brings the next check forward for one watch, or for all with "".
    ///
    /// # Errors
    /// When the call fails ([`Client::call`]).
    pub fn poke(&self, id: &str) -> Result<String> {
        let req = Request { op: Op::Poke, id: id.to_owned(), ..Request::default() };
        Ok(self.call(&req)?.message)
    }

    /// Shuts the daemon down. Never starts one to do it.
    ///
    /// # Errors
    /// [`NotRunning`] when nothing is listening, and otherwise when the daemon
    /// did not answer in time or refused.
    pub fn stop(&self) -> Result<()> {
        self.send(&Request { op: Op::Stop, ..Request::default() })?;
        Ok(())
    }
}

/// The command that runs this binary as the daemon. The same file can be the
/// whole of stockpot or be called through a `shuck` link, and the two take the
/// monitor's arguments at different depths.
fn daemon_command(exe: &Path, argv0: Option<OsString>) -> Command {
    let mut command = Command::new(exe);
    let called = argv0.map(PathBuf::from);
    let as_shuck = [called.as_deref(), Some(exe)]
        .into_iter()
        .flatten()
        .any(|p| p.file_stem().is_some_and(|name| name == "shuck"));
    if as_shuck {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            command.arg0("shuck");
        }
    } else {
        command.arg("shuck");
    }
    command.args(["monitor", "run", "--detached"]);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_daemon_is_started_the_way_this_binary_was_called() {
        let args = |exe: &str, argv0: &str| -> Vec<String> {
            let command = daemon_command(Path::new(exe), Some(argv0.into()));
            command.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
        };
        let direct = ["monitor", "run", "--detached"];
        assert_eq!(args("/opt/stockpot", "/usr/bin/shuck"), direct);
        assert_eq!(args("/usr/bin/shuck", "shuck"), direct);
        assert_eq!(args("/opt/stockpot", "stockpot"), ["shuck", "monitor", "run", "--detached"]);
    }

    #[test]
    fn a_missing_daemon_is_told_apart_from_a_failed_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut client = Client::new_in(dir.path()).unwrap();
        client.auto_start = false;
        let err = client.status("").unwrap_err();
        assert!(err.downcast_ref::<NotRunning>().is_some());
        assert!(err.to_string().starts_with("no shuck monitor is running ("), "{err}");
    }
}
