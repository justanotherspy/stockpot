//! The running monitor: the watches, the per-target poll state, the journal,
//! and the loop that keeps them current.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use color_eyre::Result;
use jiff::{SignedDuration, Timestamp, Zoned};
use shuck_core::{pins::Resolver, plain::one_line};

use crate::{
    event::{Event, Kind},
    git::{self, Checkout, read_checkout},
    github::GitHub,
    journal::Journal,
    pins::{PinState, RepoPinState},
    poll::{Poller, PrState, SaveLog, cache_log, pr_url},
    protocol::Endpoint,
    server,
    sets::MAX_REMEMBERED,
    standing::{Record, Standing, file_for, tree_of},
    store::{
        ACTIVE_INTERVAL, DEFAULT_WATCH_TTL, Paths, RESOLVE_INTERVAL, TARGET_GRACE, after,
        ensure_dir, read_json, since, write_json,
    },
    watch::{Registry, Watch, WatchKind},
};

/// How often the daemon wakes to see whether anything is due. Not the poll
/// interval: it is what makes a branch switch show up at once.
const TICK: Duration = Duration::from_secs(1);
/// How often the inspection cache is swept. The daemon writes job logs there
/// without ever running a report command, so it has to sweep too.
const CACHE_PURGE_INTERVAL: SignedDuration = SignedDuration::from_secs(60 * 60);
/// How old an entry has to be to be reclaimed. An event names a cached log's
/// path and expects it to still be there when someone reads it.
const CACHE_PURGE_TTL: Duration = Duration::from_hours(24);

/// Where the daemon's diagnostics go.
#[derive(Clone, Default)]
pub struct Log(Option<Arc<Mutex<Box<dyn Write + Send>>>>);

impl Log {
    /// A log that writes timestamped lines to `out`.
    #[must_use]
    pub fn to(out: Box<dyn Write + Send>) -> Self {
        Self(Some(Arc::new(Mutex::new(out))))
    }

    /// Writes one line. A log that cannot be written costs only the line.
    ///
    /// Much of what is logged was written by others (a title, GitHub's error
    /// text, a path), so it is kept to one line that steers no terminal: a
    /// message cannot forge a second entry, and the log is safe to print.
    pub fn line(&self, message: &str) {
        if let Some(out) = &self.0 {
            let at = Zoned::now().strftime("%Y-%m-%dT%H:%M:%S%:z").to_string();
            let _ = writeln!(
                out.lock().unwrap_or_else(PoisonError::into_inner),
                "{at} {}",
                one_line(message)
            );
        }
    }
}

/// Makes the resolver for one pin audit.
pub type PinResolver = Box<dyn Fn() -> Box<dyn Resolver> + Send + Sync>;

/// Configures a daemon run.
pub struct Options {
    /// How long a watch survives without a client asking about it. Zero is the
    /// default; negative means never expire.
    pub watch_ttl: SignedDuration,
    /// Stop once there is nothing left to watch.
    pub exit_when_idle: bool,
    /// Lines of a file around a review comment; 0 for the default.
    pub context_lines: usize,
    /// Turn off the workflow pin audit.
    pub no_pins: bool,
    /// Whether a tree's branch has opted into hearing about its pins, by
    /// touching a workflow.
    pub pin_subscribed: fn(&Path) -> bool,
    /// Makes what resolves an action to its latest release, one per audit
    /// because a resolver remembers what it was told. Without one an unpinned
    /// reference is still reported, just with no suggested fix.
    pub pin_resolver: Option<PinResolver>,
    /// Reads what a watched tree points at. It refuses a checkout that
    /// belongs to another user.
    pub read_checkout: fn(&Path) -> Result<Checkout, git::Error>,
    /// Where a drilled job log is kept.
    pub save_log: SaveLog,
    /// Reclaim old entries of the inspection cache.
    pub sweep_cache: bool,
    /// Receives diagnostics.
    pub log: Log,
    /// Reported to clients, so a stale daemon can be spotted.
    pub version: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            watch_ttl: SignedDuration::ZERO,
            exit_when_idle: false,
            context_lines: 0,
            no_pins: false,
            pin_subscribed: crate::pins::branch_touches_workflows,
            pin_resolver: None,
            read_checkout,
            save_log: cache_log,
            sweep_cache: true,
            log: Log::default(),
            version: String::new(),
        }
    }
}

/// Everything that changes while the daemon runs, behind one lock.
pub(crate) struct State {
    pub watches: Registry,
    pub targets: BTreeMap<String, PrState>,
    /// Paces each watched tree's audit.
    pub pins: BTreeMap<String, PinState>,
    /// What was already said about each repository, which several worktrees
    /// can share.
    pub pin_repos: BTreeMap<String, RepoPinState>,
    pub journal: Journal,
    pub stopping: bool,
    /// The state files last written; `None` until the first sync.
    standings: Option<BTreeMap<PathBuf, Record>>,
    next_purge: Option<Timestamp>,
    cleaned: bool,
}

/// The running monitor.
pub struct Daemon {
    pub(crate) opts: Options,
    pub(crate) paths: Paths,
    pub(crate) poller: Poller,
    state: Mutex<State>,
    /// Signalled on every published event and on shutdown.
    pub(crate) wake: Condvar,
    pub(crate) started_at: Timestamp,
}

/// Runs a daemon in the default state directory until it is stopped or runs out
/// of watches.
///
/// # Errors
/// [`server::AlreadyRunning`] when one is up already, and otherwise when the
/// state directory, the journal or the socket cannot be set up.
pub fn run(opts: Options, client: Box<dyn GitHub>) -> Result<()> {
    Arc::new(Daemon::new(&crate::store::dir()?, opts, client)?).serve()
}

impl Daemon {
    /// Loads whatever a previous run left in `dir`.
    ///
    /// # Errors
    /// When `dir` cannot be made, or the journal or the cursors in it cannot
    /// be read. The other state files start empty when they cannot be.
    pub fn new(dir: &Path, mut opts: Options, client: Box<dyn GitHub>) -> Result<Self> {
        if opts.watch_ttl.is_zero() {
            opts.watch_ttl = DEFAULT_WATCH_TTL;
        }
        ensure_dir(dir)?;
        let paths = Paths::new(dir);
        let targets: Vec<PrState> = read_json(&paths.targets).unwrap_or_default();
        let pins: Vec<PinState> = read_json(&paths.pins).unwrap_or_default();
        let pin_repos: Vec<RepoPinState> = read_json(&paths.pin_repos).unwrap_or_default();
        let state = State {
            watches: Registry::load(&paths.watches),
            targets: targets.into_iter().map(|t| (t.target.clone(), t)).collect(),
            pins: pins.into_iter().map(|p| (p.path.clone(), p)).collect(),
            pin_repos: pin_repos.into_iter().map(|p| (p.repo.clone(), p)).collect(),
            journal: Journal::open(&paths)?,
            stopping: false,
            standings: None,
            next_purge: None,
            cleaned: false,
        };
        Ok(Self {
            poller: Poller {
                client,
                context_lines: opts.context_lines,
                save_log: opts.save_log,
                log: opts.log.clone(),
            },
            opts,
            paths,
            state: Mutex::new(state),
            wake: Condvar::new(),
            started_at: Timestamp::now(),
        })
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Binds the socket, serves clients, and runs rounds until stopped. The
    /// rounds run on their own thread, so a stop is immediate even while one is
    /// waiting on the network.
    ///
    /// # Errors
    /// [`server::AlreadyRunning`] when another daemon holds the socket, and
    /// otherwise when the socket cannot be bound or the endpoint file written.
    pub fn serve(self: &Arc<Self>) -> Result<()> {
        let listener = server::listen(&self.paths.socket)?;
        let pid = std::process::id();
        let endpoint = Endpoint { address: self.paths.socket.clone(), pid };
        write_json(&self.paths.endpoint, &endpoint)?;
        self.opts.log.line(&format!(
            "monitor {} started (pid {pid}) on unix {}",
            self.opts.version,
            self.paths.socket.display()
        ));

        let accepting = Arc::clone(self);
        std::thread::spawn(move || accepting.accept(&listener));
        let polling = Arc::clone(self);
        std::thread::spawn(move || {
            while !polling.pause(TICK) {
                polling.round(Timestamp::now());
            }
        });

        let mut state = self.lock();
        while !state.stopping {
            state = self.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        drop(state);
        self.cleanup();
        self.opts.log.line("monitor stopping");
        Ok(())
    }

    /// Waits out `d` or a shutdown, whichever is first. True on shutdown.
    pub(crate) fn pause(&self, d: Duration) -> bool {
        let state = self.lock();
        self.wake
            .wait_timeout_while(state, d, |s| !s.stopping)
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .stopping
    }

    /// Asks the daemon to stop.
    pub fn shutdown(&self) {
        self.lock().stopping = true;
        self.wake.notify_all();
    }

    /// Whether the daemon is on its way down.
    #[must_use]
    pub fn stopping(&self) -> bool {
        self.lock().stopping
    }

    /// Removes the files that advertise a running daemon, once: a second daemon
    /// may have taken the socket's name since. Leaving them after a crash is
    /// survivable, because a client falls back on asking.
    pub(crate) fn cleanup(&self) {
        let mut state = self.lock();
        if !std::mem::replace(&mut state.cleaned, true) {
            let _ = fs::remove_file(&self.paths.endpoint);
            let _ = fs::remove_file(&self.paths.socket);
        }
    }

    /// One wake-up: re-read the watched trees, retire watches nobody is using,
    /// poll whatever is due, and keep the side files current. Asks the daemon to
    /// stop when nothing is left to watch and it was started on demand.
    // The stop is decided and announced under one lock.
    #[allow(clippy::significant_drop_tightening)]
    pub fn round(&self, now: Timestamp) {
        self.retarget(now);
        self.expire(now);
        for st in self.due(now) {
            if self.stopping() {
                return;
            }
            let (updated, events) = self.poller.poll(st, now);
            self.store(updated, events);
        }
        if self.stopping() {
            return;
        }
        self.sync_standings(&mut self.lock());
        self.audit_pins(now);
        self.sweep_cache(now);

        let mut state = self.lock();
        if self.opts.exit_when_idle && state.watches.is_empty() {
            self.opts.log.line("nothing left to watch");
            // Under the same lock as the check, so a watch registered in between
            // is either counted or refused, never accepted and dropped.
            state.stopping = true;
            self.wake.notify_all();
        }
    }

    /// Re-reads every tree watch and follows it: a branch switch, a new worktree
    /// or a PR opening for the branch all land here.
    pub(crate) fn retarget(&self, now: Timestamp) {
        let trees: Vec<Watch> = {
            let state = self.lock();
            state.watches.iter().filter(|w| w.kind == WatchKind::Tree).cloned().collect()
        };
        for watch in trees {
            self.retarget_one(&watch, now);
        }
        self.prune_targets(&mut self.lock(), now);
    }

    fn retarget_one(&self, w: &Watch, now: Timestamp) {
        let checkout = match (self.opts.read_checkout)(Path::new(&w.path)) {
            Ok(checkout) => checkout,
            Err(err) => {
                let note = format!("{err:#}");
                self.update_watch(&w.id, |cur| {
                    // A tree that is someone else's names nothing to poll. What an
                    // earlier read took from it, or a daemon from before the
                    // owner was looked at, is dropped with it.
                    if err.is_foreign() {
                        (cur.owner, cur.repo, cur.branch) = Default::default();
                        cur.number = 0;
                    }
                    set_note(cur, Kind::Error, &note, now)
                });
                return;
            }
        };
        if checkout.branch.is_empty() {
            self.update_watch(&w.id, |cur| {
                (cur.owner, cur.repo) = (checkout.owner, checkout.repo);
                cur.branch.clear();
                cur.number = 0;
                let note = "HEAD is detached; no branch to match a PR against";
                set_note(cur, Kind::Target, note, now)
            });
            return;
        }

        // Nothing moved: the common case, and it cost one HEAD read. A watch
        // with no PR yet asks again on the resolve interval, not every tick.
        let settled =
            (&w.owner, &w.repo, &w.branch) == (&checkout.owner, &checkout.repo, &checkout.branch);
        let recent = w.resolved.is_some_and(|at| since(now, at) < RESOLVE_INTERVAL);
        // A finished pull request is worth asking past: the same branch may
        // have opened another.
        let over = self
            .lock()
            .targets
            .get(&w.target())
            .is_some_and(|t| matches!(t.lifecycle.as_str(), "merged" | "closed"));
        if settled && (recent || (w.number != 0 && !over)) {
            return;
        }

        let found = self.poller.client.find_open_pr(
            &checkout.owner,
            &checkout.repo,
            &checkout.owner,
            &checkout.branch,
        );
        self.update_watch(&w.id, |cur| {
            let moved = (&cur.owner, &cur.repo, &cur.branch)
                != (&checkout.owner, &checkout.repo, &checkout.branch);
            let previous = cur.target();
            (cur.owner, cur.repo) = (checkout.owner, checkout.repo);
            cur.branch.clone_from(&checkout.branch);
            cur.resolved = Some(now);
            // A branch with no PR yet and a lookup that failed are opposite
            // situations: calling the second the first would send someone looking
            // for a PR instead of at their token.
            let number = match found {
                Ok(Some(number)) => number,
                Ok(None) => {
                    cur.number = 0;
                    let note = format!("no open PR for {}", checkout.branch);
                    return set_note(cur, Kind::Target, &note, now);
                }
                Err(err) => {
                    cur.number = 0;
                    let note = format!("could not look up the PR for {}: {err:#}", checkout.branch);
                    return set_note(cur, Kind::Error, &note, now);
                }
            };
            cur.note.clear();
            if cur.number == number && !moved {
                return None;
            }
            cur.number = number;
            let target = cur.target();
            let title = if previous.is_empty() || previous == target {
                format!("now watching {target} for {}", cur.branch)
            } else {
                format!("switched from {previous} to {target} ({})", cur.branch)
            };
            Some(Event {
                watch: cur.id.clone(),
                url: pr_url(&cur.owner, &cur.repo, number),
                ..Event::new(now, Kind::Target, &target, title)
            })
        });
    }

    /// Changes a watch under the lock and journals the event that made, if any.
    // The guard is in use to the last line, which journals under it.
    #[allow(clippy::significant_drop_tightening)]
    pub(crate) fn update_watch(&self, id: &str, change: impl FnOnce(&mut Watch) -> Option<Event>) {
        let mut state = self.lock();
        let Some(watch) = state.watches.get_mut(id) else { return };
        let before = watch.clone();
        let event = change(watch);
        if *watch != before {
            state.watches.save();
        }
        self.publish(&mut state, event);
    }

    /// Retires watches that went the TTL without anyone asking.
    // The watches go and their state is forgotten under one lock.
    #[allow(clippy::significant_drop_tightening)]
    fn expire(&self, now: Timestamp) {
        let mut state = self.lock();
        let dropped = state.watches.expire(self.opts.watch_ttl, now);
        for watch in &dropped {
            self.opts.log.line(&format!("watch {} expired", watch.id));
        }
        if !dropped.is_empty() {
            self.forget_unwatched(&mut state, now);
        }
    }

    /// Drops the state kept for things nothing watches any more.
    pub(crate) fn forget_unwatched(&self, state: &mut State, now: Timestamp) {
        self.prune_targets(state, now);
        let trees: BTreeSet<&str> = state.watches.iter().map(|w| w.path.as_str()).collect();
        let before = state.pins.len();
        state.pins.retain(|path, _| trees.contains(path.as_str()));
        if state.pins.len() != before {
            self.save_pins(state);
        }
        self.sync_standings(state);
    }

    /// The poll state of every target that has reached its deadline, creating it
    /// for one seen for the first time.
    pub(crate) fn due(&self, now: Timestamp) -> Vec<PrState> {
        let mut state = self.lock();
        let State { watches, targets, .. } = &mut *state;
        let mut out: BTreeMap<String, PrState> = BTreeMap::new();
        for w in watches.iter().filter(|w| w.number != 0 && !w.owner.is_empty()) {
            let key = w.target();
            let st = targets.entry(key.clone()).or_insert_with(|| PrState {
                target: key.clone(),
                owner: w.owner.clone(),
                repo: w.repo.clone(),
                number: w.number,
                ..PrState::default()
            });
            if st.next_poll.is_some_and(|at| at > now) {
                continue;
            }
            // Claim the slot. The real deadline comes from the poll's result.
            st.next_poll = Some(after(now, ACTIVE_INTERVAL));
            st.poked = false;
            out.insert(key, st.clone());
        }
        drop(state);
        out.into_values().collect()
    }

    /// Writes a completed round's state back and journals its events.
    ///
    /// A round runs without the lock, so what happened to the target meanwhile is
    /// in the stored state: a poke that arrived mid-poll must not be pushed back
    /// to the round's own deadline, and reviews read since stay read. Events go
    /// first: that order can repeat one after a crash, the other would lose it.
    // The guard is in use to the last line, which saves what it holds.
    #[allow(clippy::significant_drop_tightening)]
    pub(crate) fn store(&self, mut st: PrState, events: Vec<Event>) {
        let mut state = self.lock();
        if state.stopping {
            return;
        }
        self.publish(&mut state, events);
        let Some(existing) = state.targets.get_mut(&st.target) else { return };
        if existing.poked {
            st.next_poll = existing.next_poll;
            st.failures = 0;
            st.poked = false;
        }
        st.unread_reviews = std::mem::take(&mut existing.unread_reviews);
        *existing = st;
        self.save_targets(&state);
    }

    /// Drops poll state no watch points at, after [`TARGET_GRACE`]: a watch
    /// loses its number both when you switch branches and when one lookup fails,
    /// and forgetting what was reported on the second would replay it.
    fn prune_targets(&self, state: &mut State, now: Timestamp) {
        let live: BTreeSet<String> =
            state.watches.iter().filter(|w| w.number != 0).map(Watch::target).collect();
        let mut changed = false;
        state.targets.retain(|key, st| {
            let before = st.unreferenced;
            st.unreferenced = if live.contains(key) { None } else { before.or(Some(now)) };
            let keep = st.unreferenced.is_none_or(|at| since(now, at) <= TARGET_GRACE);
            changed |= !keep || st.unreferenced != before;
            keep
        });
        if changed {
            self.save_targets(state);
        }
    }

    /// Appends events to the journal and wakes anyone waiting on one.
    pub(crate) fn publish(&self, state: &mut State, events: impl IntoIterator<Item = Event>) {
        for event in events {
            let stored = state.journal.append(event);
            self.opts.log.line(&format!(
                "event {} {} {}: {}",
                stored.id,
                stored.kind.as_str(),
                stored.target,
                stored.title
            ));
            if stored.is_review()
                && let Some(st) = state.targets.get_mut(&stored.target)
            {
                st.unread_reviews.push(stored.id);
                let drop = st.unread_reviews.len().saturating_sub(MAX_REMEMBERED);
                st.unread_reviews.drain(..drop);
            }
            self.wake.notify_all();
        }
    }

    /// Notes that a reader was handed these events.
    pub(crate) fn mark_read(&self, state: &mut State, events: &[Event]) {
        let mut changed = false;
        for event in events.iter().filter(|e| e.is_review()) {
            if let Some(st) = state.targets.get_mut(&event.target) {
                let before = st.unread_reviews.len();
                st.unread_reviews.retain(|id| *id != event.id);
                changed |= st.unread_reviews.len() != before;
            }
        }
        if changed {
            self.save_targets(state);
            self.sync_standings(state);
        }
    }

    pub(crate) fn save_targets(&self, state: &State) {
        let _ = write_json(&self.paths.targets, &state.targets.values().collect::<Vec<_>>());
    }

    pub(crate) fn save_pins(&self, state: &State) {
        let _ = write_json(&self.paths.pins, &state.pins.values().collect::<Vec<_>>());
    }

    pub(crate) fn save_pin_repos(&self, state: &State) {
        let _ = write_json(&self.paths.pin_repos, &state.pin_repos.values().collect::<Vec<_>>());
    }

    /// Writes the per-checkout state files that status lines read, touching only
    /// those that changed and removing the ones nothing stands behind.
    pub(crate) fn sync_standings(&self, state: &mut State) {
        let mut live = BTreeMap::new();
        for w in state.watches.iter().filter(|w| w.kind == WatchKind::Tree && w.number != 0) {
            let Some(st) = state.targets.get(&w.target()).filter(|t| t.last_polled.is_some())
            else {
                continue;
            };
            if let Some(tree) = tree_of(Path::new(&w.path)) {
                let file = file_for(&self.paths, &tree);
                let branch = w.branch.clone();
                live.insert(file, Record { tree, branch, standing: Standing::of(st) });
            }
        }
        if state.standings.as_ref() == Some(&live) {
            return;
        }
        let _ = ensure_dir(&self.paths.standings);
        // The first sync also clears what an earlier daemon left behind.
        let old = state.standings.take().unwrap_or_else(|| {
            let files = fs::read_dir(&self.paths.standings).into_iter().flatten().flatten();
            files.map(|f| (f.path(), Record::default())).collect()
        });
        for (file, record) in &live {
            if old.get(file) != Some(record) {
                let _ = write_json(file, record);
            }
        }
        for file in old.keys().filter(|f| !live.contains_key(*f)) {
            let _ = fs::remove_file(file);
        }
        state.standings = Some(live);
    }

    /// Reclaims entries of the inspection cache nothing touched in a day.
    fn sweep_cache(&self, now: Timestamp) {
        {
            let mut state = self.lock();
            if !self.opts.sweep_cache || state.next_purge.is_some_and(|at| now < at) {
                return;
            }
            state.next_purge = Some(after(now, CACHE_PURGE_INTERVAL));
        }
        if let Err(err) = shuck_gh::cache::purge(CACHE_PURGE_TTL, "") {
            self.opts.log.line(&format!("cache sweep: {err:#}"));
        }
    }
}

/// Whether two messages say the same. GitHub signs a rate limit refusal with a
/// new request id every time.
pub(crate) fn same_error(a: &str, b: &str) -> bool {
    let gist = |text: &str| text.split("request ID").next().unwrap_or_default().to_owned();
    gist(a) == gist(b)
}

/// Records why a watch is not resolving, with an event only when the reason
/// changes. The event names the working tree, not the repository: every worktree
/// of a repository shares that, and would be handed the others' notes.
fn set_note(w: &mut Watch, kind: Kind, note: &str, now: Timestamp) -> Option<Event> {
    let known = same_error(&w.note, note);
    note.clone_into(&mut w.note);
    if known {
        return None;
    }
    let subject = if w.path.is_empty() { w.target() } else { w.path.clone() };
    let title = format!("{}: {note}", w.path);
    Some(Event { watch: w.id.clone(), ..Event::new(now, kind, &subject, title) })
}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod tests;
