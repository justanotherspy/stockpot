//! The local protocol: one JSON request per line, one JSON response per line,
//! connection closed after the exchange. Both ends ship in the same binary, so
//! there is no version negotiation to get wrong.

use std::{path::PathBuf, time::Duration};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{event::Event, watch::Watch};

/// Names a request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    /// Is the daemon alive, and which version.
    #[default]
    Ping,
    /// The whole picture.
    Status,
    /// Follow something.
    Watch,
    /// Stop following it.
    Unwatch,
    /// Drain a consumer's pending events, optionally waiting for one.
    Events,
    /// Move a consumer's cursor without delivering.
    Seek,
    /// Re-check now, for the moment right after a push.
    Poke,
    /// Shut down.
    Stop,
}

/// One client call.
// One field per switch of the wire format, which older clients also speak.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    /// What is asked.
    pub op: Op,
    /// What to follow, for [`Op::Watch`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch: Option<Watch>,
    /// An existing watch, for [`Op::Unwatch`] and [`Op::Poke`] ("" for all).
    pub id: String,
    /// The identity whose cursor moves. Empty means "read without consuming".
    pub consumer: String,
    /// Narrows [`Op::Events`] to one working tree's watches. Empty with no
    /// session means no filtering.
    pub scope: String,
    /// Narrows [`Op::Events`] to a Claude Code session's watches. An event
    /// matches when either this or the scope names it: the scope is where the
    /// caller is, the session is who it is, and only the second survives moving.
    pub session: String,
    /// At most this many events (0 for no cap).
    pub limit: usize,
    /// Block [`Op::Events`] this many milliseconds when nothing is pending.
    pub wait_ms: u64,
    /// Overrides the cursor for [`Op::Events`], gives it for [`Op::Seek`].
    pub since: u64,
    /// Narrows [`Op::Seek`] to a consumer never seen before.
    pub if_new: bool,
    /// Takes `since` literally in [`Op::Seek`], zero included. Otherwise zero
    /// means "the present".
    pub exact: bool,
    /// The whole retained journal rather than what is pending.
    pub all: bool,
    /// Read without moving the cursor.
    pub peek: bool,
}

/// The daemon's reply.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Response {
    /// Whether the request was carried out.
    pub ok: bool,
    /// Why not.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// The daemon's version, for [`Op::Ping`].
    #[serde(skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// For [`Op::Status`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// The stored watch, for [`Op::Watch`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watch: Option<Watch>,
    /// For [`Op::Events`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
    /// The journal's high-water mark, or where a seek landed.
    pub cursor: u64,
    /// A sentence about what was done.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
}

impl Response {
    /// A successful reply with nothing in it yet.
    #[must_use]
    pub fn done() -> Self {
        Self { ok: true, ..Self::default() }
    }

    /// A failed reply.
    #[must_use]
    pub fn failed(error: impl Into<String>) -> Self {
        Self { error: error.into(), ..Self::default() }
    }
}

/// The daemon's whole state, as `shuck monitor status` reports it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    /// Whether there is a daemon behind this answer.
    pub running: bool,
    /// The daemon's process id.
    pub pid: u32,
    /// The daemon's version.
    pub version: String,
    /// When it came up.
    pub started_at: Option<Timestamp>,
    /// How long ago that was, in nanoseconds, as the Go tool reported it.
    pub uptime: u64,
    /// What it has been told to follow.
    pub watches: Vec<Watch>,
    /// What those resolve to: the things actually polled.
    pub targets: Vec<TargetStatus>,
    /// The journal's high-water mark.
    pub events: u64,
    /// How many of them the asking consumer has not seen.
    #[serde(skip_serializing_if = "is_zero")]
    pub pending: usize,
    /// The token's remaining REST quota; 0 when it could not be read.
    pub rate_remaining: u64,
    /// The token's REST quota; 0 when it could not be read.
    pub rate_limit: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "serde passes a reference")]
const fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde hands the field over by reference")]
const fn is_false(b: &bool) -> bool {
    !*b
}

/// One polled pull request's state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TargetStatus {
    /// `owner/repo#42`.
    pub target: String,
    /// "passed" (every check passed), "finished" (nothing failed, but a check
    /// was cancelled or never ran), "failed", or "" while checks run or none
    /// have registered. Only `green` says the checks are green.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub verdict: String,
    /// Every check had passed at the last poll, said or not.
    #[serde(skip_serializing_if = "is_false")]
    pub green: bool,
    /// The commit the checks belong to.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub head_sha: String,
    /// open, draft, merged or closed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lifecycle: String,
    /// When it was last polled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_polled: Option<Timestamp>,
    /// When it is next due.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_poll: Option<Timestamp>,
    /// The most recent poll failure.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_error: String,
    /// The watches that resolve to it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub watches: Vec<String>,
}

/// How a client finds the daemon. Written once it is listening and removed when
/// it exits, so its presence is a hint, never a promise.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Endpoint {
    /// The unix socket.
    pub address: PathBuf,
    /// The daemon's process id.
    pub pid: u32,
}

/// The local transport: a unix socket in a `0700` directory, so the filesystem
/// says who may connect and there is no credential to manage.
#[cfg(unix)]
pub mod transport {
    use std::{
        fs::File,
        io,
        path::{Path, PathBuf},
    };

    /// One connection.
    pub type Conn = std::os::unix::net::UnixStream;
    /// The daemon's listener.
    pub type Listener = std::os::unix::net::UnixListener;

    /// The longest socket path every platform takes (macOS allows 103 bytes,
    /// Linux 107).
    const MAX_PATH: usize = 103;

    /// Dials the daemon.
    ///
    /// # Errors
    /// When nothing is listening on `path`, or it cannot be named as a socket
    /// address.
    pub fn connect(path: &Path) -> io::Result<Conn> {
        let (_dir, path) = reachable(path)?;
        Conn::connect(path)
    }

    /// Binds the socket.
    ///
    /// # Errors
    /// When `path` is taken or cannot be created, or it cannot be named as a
    /// socket address.
    pub fn bind(path: &Path) -> io::Result<Listener> {
        let (_dir, path) = reachable(path)?;
        Listener::bind(path)
    }

    /// A spelling of `path` short enough for a socket address. Linux can name
    /// the directory by an open file, which has to stay open while it is used.
    fn reachable(path: &Path) -> io::Result<(Option<File>, PathBuf)> {
        let length = path.as_os_str().len();
        if length <= MAX_PATH {
            return Ok((None, path.to_owned()));
        }
        #[cfg(target_os = "linux")]
        if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
            use std::os::fd::AsRawFd as _;
            let dir = File::open(dir)?;
            let short = Path::new("/proc/self/fd").join(dir.as_raw_fd().to_string()).join(name);
            return Ok((Some(dir), short));
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} is too long for a socket ({length} bytes, {MAX_PATH} at most): set \
                 STOCKPOT_CACHE_DIR to a shorter directory",
                path.display()
            ),
        ))
    }
}

/// The stand-in where there are no unix sockets: everything fails, saying so.
#[cfg(not(unix))]
pub mod transport {
    use std::{io, path::Path};

    /// One connection.
    pub type Conn = std::net::TcpStream;
    /// The daemon's listener.
    pub type Listener = std::net::TcpListener;

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "the shuck monitor needs unix sockets, which this platform does not have",
        )
    }

    /// Always fails.
    pub fn connect(_: &Path) -> io::Result<Conn> {
        Err(unsupported())
    }

    /// Always fails.
    pub fn bind(_: &Path) -> io::Result<Listener> {
        Err(unsupported())
    }
}

/// A duration as the milliseconds the protocol carries.
#[must_use]
pub fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}
