//! The daemon's side of the local socket: binding it, and answering requests.

use std::{
    collections::BTreeSet,
    fmt, fs,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    path::Path,
    sync::{Arc, PoisonError},
    time::{Duration, Instant},
};

use color_eyre::{Result, eyre::WrapErr as _};
use jiff::Timestamp;

use crate::{
    daemon::{Daemon, State},
    event::Event,
    pins::pin_repo_key,
    protocol::{
        Op, Request, Response, Status, TargetStatus,
        transport::{Conn, Listener, bind, connect},
    },
    store::{MAX_WAIT, count},
    watch::{Watch, WatchKind, resolve_scope, session_scope},
};

/// How long a connection may sit silent, and how long a reply may take to write.
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// The longest request accepted. A real one is well under a kilobyte.
const MAX_REQUEST: u64 = 1 << 20;

/// A healthy daemon already holds the socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyRunning;

impl fmt::Display for AlreadyRunning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a shuck monitor is already running")
    }
}

impl std::error::Error for AlreadyRunning {}

/// Binds the socket, clearing a file left behind by a daemon that died.
///
/// The listener doubles as the lock, so "left behind" is established by
/// dialing: a socket that answers belongs to a live daemon and is not touched.
/// Every failure dials again first, because another daemon can win the race at
/// either step.
///
/// # Errors
/// [`AlreadyRunning`] when a live daemon answers on the socket, and otherwise
/// when the socket cannot be bound.
pub fn listen(path: &Path) -> Result<Listener> {
    // Held while a stale socket is replaced, so two daemons starting together
    // cannot each delete the other's.
    let turn = fs::File::create(path.with_extension("lock"));
    if let Ok(turn) = &turn {
        let _ = turn.lock();
    }
    let first = match bind(path) {
        Ok(listener) => return Ok(listener),
        Err(err) => err,
    };
    if connect(path).is_ok() {
        return Err(AlreadyRunning.into());
    }
    if first.kind() == std::io::ErrorKind::AddrInUse && fs::remove_file(path).is_ok() {
        match bind(path) {
            Ok(listener) => return Ok(listener),
            Err(_) if connect(path).is_ok() => return Err(AlreadyRunning.into()),
            Err(_) => {}
        }
    }
    Err(first).wrap_err_with(|| format!("listen on {}", path.display()))
}

impl Daemon {
    /// Serves client connections until the daemon stops.
    pub(crate) fn accept(self: &Arc<Self>, listener: &Listener) {
        while !self.stopping() {
            match listener.accept() {
                Ok((conn, _)) => {
                    let daemon = Arc::clone(self);
                    std::thread::spawn(move || daemon.handle_conn(conn));
                }
                // Out of file descriptors, say. Giving up would leave a bound
                // socket nobody serves, which also blocks the next daemon.
                Err(err) => {
                    self.opts.log.line(&format!("accept: {err}"));
                    if self.pause(Duration::from_millis(50)) {
                        return;
                    }
                }
            }
        }
    }

    /// Reads one request, answers it, and closes.
    fn handle_conn(&self, mut conn: Conn) {
        let _ = conn.set_read_timeout(Some(IO_TIMEOUT));
        let _ = conn.set_write_timeout(Some(IO_TIMEOUT));
        let mut line = Vec::new();
        let read = BufReader::new(&conn).take(MAX_REQUEST).read_until(b'\n', &mut line);
        // A daemon on its way down answers nobody: the client starts another.
        if !matches!(read, Ok(n) if n > 0) || self.stopping() {
            return;
        }
        let response = match serde_json::from_slice::<Request>(&line) {
            Ok(req) if req.op == Op::Stop => {
                // Stop advertising before saying so, or the next command would
                // reach a daemon that is about to vanish.
                self.cleanup();
                let done = Response { message: "monitor stopping".to_owned(), ..Response::done() };
                respond(&mut conn, &done);
                self.shutdown();
                return;
            }
            Ok(req) => {
                let response = self.handle(&req);
                if !respond(&mut conn, &response) && req.op == Op::Events && !req.peek {
                    self.take_back(&req.consumer, &response);
                }
                return;
            }
            Err(err) => Response::failed(format!("malformed monitor message: {err}")),
        };
        respond(&mut conn, &response);
    }

    /// Puts events back that were handed to a reader who had gone, unless the
    /// consumer has read on since.
    // The cursor moves and the readers are woken under one lock.
    #[allow(clippy::significant_drop_tightening)]
    fn take_back(&self, consumer: &str, response: &Response) {
        let Some(first) = response.events.first() else { return };
        let mut state = self.lock();
        if state.journal.cursor(consumer) == response.cursor {
            state.journal.seek(consumer, first.id.saturating_sub(1));
            self.wake.notify_all();
        }
    }

    /// Answers one request.
    #[must_use]
    pub fn handle(&self, req: &Request) -> Response {
        match req.op {
            Op::Ping => Response { version: self.opts.version.clone(), ..Response::done() },
            Op::Status => self.handle_status(req),
            Op::Watch => self.handle_watch(req),
            Op::Unwatch => self.handle_unwatch(req),
            Op::Events => self.handle_events(req),
            Op::Seek => self.handle_seek(req),
            Op::Poke => self.handle_poke(req),
            Op::Stop => {
                self.shutdown();
                Response { message: "monitor stopping".to_owned(), ..Response::done() }
            }
        }
    }

    fn handle_status(&self, req: &Request) -> Response {
        let mut status = {
            let mut state = self.lock();
            state.watches.touch_all();
            let watches: Vec<Watch> = state.watches.iter().cloned().collect();
            let on = |key: &str| {
                let resolved = watches.iter().filter(|w| w.number != 0 && w.target() == key);
                resolved.map(|w| w.id.clone()).collect()
            };
            let targets = state.targets.iter().map(|(key, st)| TargetStatus {
                target: key.clone(),
                verdict: st.verdict.clone(),
                green: st.green,
                head_sha: st.head_sha.clone(),
                lifecycle: st.lifecycle.clone(),
                last_polled: st.last_polled,
                next_poll: st.next_poll,
                last_error: st.last_error.clone(),
                watches: on(key),
            });
            Status {
                running: true,
                pid: std::process::id(),
                version: self.opts.version.clone(),
                started_at: Some(self.started_at),
                uptime: uptime(self.started_at),
                targets: targets.collect(),
                watches,
                events: state.journal.latest(),
                pending: state.journal.pending(&req.consumer),
                ..Status::default()
            }
        };
        // The probe is free but still a round trip, so a failure only leaves the
        // numbers at zero.
        if let Ok((left, limit)) = self.poller.client.rate_remaining() {
            (status.rate_remaining, status.rate_limit) = (left, limit);
        }
        Response { status: Some(status), ..Response::done() }
    }

    fn handle_watch(&self, req: &Request) -> Response {
        let Some(watch) = req.watch.clone().filter(|w| !w.id.is_empty()) else {
            return Response::failed("watch request carries no watch");
        };
        let stored = self.lock().watches.add(watch);
        Response { watch: Some(stored), ..Response::done() }
    }

    fn handle_unwatch(&self, req: &Request) -> Response {
        if req.id.is_empty() {
            return Response::failed("unwatch needs a watch id");
        }
        let mut state = self.lock();
        if state.watches.remove(&req.id).is_none() {
            return Response::failed(format!("no watch \"{}\"", req.id));
        }
        self.forget_unwatched(&mut state, Timestamp::now());
        drop(state);
        Response { message: format!("stopped watching {}", req.id), ..Response::done() }
    }

    fn handle_events(&self, req: &Request) -> Response {
        // What is left of the wait is counted from its start.
        let began = Instant::now();
        let wait = Duration::from_millis(req.wait_ms).min(MAX_WAIT);
        let mut state = self.lock();
        state.watches.touch_all();
        loop {
            let events = drain(&mut state, req);
            if !req.peek {
                self.mark_read(&mut state, &events);
            }
            let left = wait.saturating_sub(began.elapsed());
            if !events.is_empty() || req.all || left.is_zero() || state.stopping {
                return Response { events, cursor: state.journal.latest(), ..Response::done() };
            }
            // Nothing pending and the caller is willing to wait: this is how an
            // agent blocks on "tell me when CI finishes" without polling. The
            // lock is held from the read to the wait, so nothing slips between.
            state = self.wake.wait_timeout(state, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    fn handle_seek(&self, req: &Request) -> Response {
        let mut state = self.lock();
        let to = if req.since == 0 && !req.exact { state.journal.latest() } else { req.since };
        let cursor = if req.if_new {
            state.journal.seek_new(&req.consumer, to)
        } else {
            state.journal.seek(&req.consumer, to);
            to
        };
        drop(state);
        Response { cursor, ..Response::done() }
    }

    /// Brings a target's next poll forward to now.
    fn handle_poke(&self, req: &Request) -> Response {
        let mut state = self.lock();
        let State { watches, targets, .. } = &mut *state;
        let named = watches.get(&req.id).map(Watch::target);
        let mut poked = 0_usize;
        for (key, st) in targets.iter_mut() {
            if !req.id.is_empty() && *key != req.id && named.as_ref() != Some(key) {
                continue;
            }
            st.next_poll = Some(Timestamp::now());
            st.failures = 0;
            // A poll in flight carries the deadline it computed before this. The
            // flag tells the store to keep this one.
            st.poked = true;
            poked = poked.saturating_add(1);
        }
        // A tree without a pull request has no target yet: it is looked up again.
        let trees: Vec<String> = watches
            .iter()
            .filter(|w| w.kind == WatchKind::Tree && w.number == 0)
            .filter(|w| req.id.is_empty() || w.id == req.id)
            .map(|w| w.id.clone())
            .collect();
        for id in &trees {
            if let Some(watch) = watches.get_mut(id) {
                watch.resolved = None;
                poked = poked.saturating_add(1);
            }
        }
        watches.touch_all();
        drop(state);
        let message = format!("{} queued for an immediate check", count(poked, "target"));
        Response { message, ..Response::done() }
    }
}

/// Sends the answer, and says whether it could be written.
fn respond(conn: &mut Conn, response: &Response) -> bool {
    let Ok(mut raw) = serde_json::to_vec(response) else { return false };
    raw.push(b'\n');
    conn.write_all(&raw).and_then(|()| conn.flush()).is_ok()
}

fn uptime(started: Timestamp) -> u64 {
    let secs = Timestamp::now().duration_since(started).as_secs();
    u64::try_from(secs).unwrap_or(0).saturating_mul(1_000_000_000)
}

/// Reads a consumer's events, then narrows them to the asking session's own.
///
/// The filter runs strictly after the journal is read, because the read is what
/// moves the cursor: it lands past everything scanned, so a filtered-out event
/// can never come round again. A scoped read also scans without the caller's cap
/// and applies it to what survives, or three quiet worktrees could spend a
/// stream's whole batch and hide its own failure.
fn drain(state: &mut State, req: &Request) -> Vec<Event> {
    let filter = ScopeFilter::new(state, &req.scope, &req.session);
    let scan = if filter.is_some() { 0 } else { req.limit };
    let events = if req.all {
        state.journal.since(0, scan)
    } else if req.peek {
        let from = if req.since > 0 { req.since } else { state.journal.cursor(&req.consumer) };
        state.journal.since(from, scan)
    } else if req.since > 0 {
        let events = state.journal.since(req.since, scan);
        if let Some(last) = events.last() {
            state.journal.seek(&req.consumer, last.id);
        }
        events
    } else {
        state.journal.drain(&req.consumer, scan)
    };
    let Some(filter) = filter else { return events };
    let mut mine: Vec<Event> = events.into_iter().filter(|e| filter.matches(e)).collect();
    if req.limit > 0 {
        mine.drain(..mine.len().saturating_sub(req.limit));
    }
    mine
}

/// Decides whether an event belongs to a session.
///
/// An event stamped with a watch that exists belongs to whoever owns it,
/// whatever its target says. Otherwise its target decides. The unrecognized
/// cases fail toward delivery: what excludes an event is another scope claiming
/// it, never this one failing to recognize it.
struct ScopeFilter {
    known: BTreeSet<String>,
    own: BTreeSet<String>,
    claimed: BTreeSet<String>,
    mine: BTreeSet<String>,
}

impl ScopeFilter {
    fn new(state: &State, scope: &str, session: &str) -> Option<Self> {
        let resolved: Vec<String> = [resolve_scope(scope), session_scope(session)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        if resolved.is_empty() {
            return None;
        }
        let mut filter = Self {
            known: BTreeSet::new(),
            own: BTreeSet::new(),
            claimed: BTreeSet::new(),
            mine: BTreeSet::new(),
        };
        for w in state.watches.iter() {
            let keys = watch_keys(w);
            if w.in_any_scope(&resolved) {
                filter.own.insert(w.id.clone());
                filter.mine.extend(keys.iter().cloned());
            }
            filter.known.insert(w.id.clone());
            filter.claimed.extend(keys);
        }
        Some(filter)
    }

    fn matches(&self, e: &Event) -> bool {
        if self.known.contains(&e.watch) {
            return self.own.contains(&e.watch);
        }
        e.target.is_empty() || self.mine.contains(&e.target) || !self.claimed.contains(&e.target)
    }
}

/// The strings an event's target can carry for one watch: its pull request, the
/// repository a pin finding belongs to, and the tree a note is about. Only a
/// tree watch claims the repository, and only pin findings are addressed to one.
fn watch_keys(w: &Watch) -> Vec<String> {
    let mut keys = vec![w.target()];
    if w.kind == WatchKind::Tree {
        keys.push(pin_repo_key(w));
        keys.push(w.path.clone());
    }
    keys.retain(|k| !k.is_empty());
    keys
}
