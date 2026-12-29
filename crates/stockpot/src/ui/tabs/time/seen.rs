//! What the Time tab knows of garlic: its state and its settings as they
//! are on disk, read off the screen's thread and never written.

use std::time::Duration;

use garlic::{
    commands::status_json,
    config::{Config, read_config},
    paths::Paths,
    remote::Remote,
    state::{State, load_state},
};
use ratatui::{Frame, layout::Rect};

use super::{
    address::host,
    watch::{self, Pace},
};
use crate::{
    num,
    ui::kit::{draw::empty, text::plain},
};

/// How old a look at garlic may get: a turn in flight is counted from the
/// clock, so a look only has to catch what a hook wrote.
const PACE: Pace = Pace { in_sight: Duration::from_secs(2), out_of_sight: Duration::from_secs(60) };

/// garlic's shared backend, as far as it may be shown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) enum Backend {
    /// Not set: this machine keeps its own time.
    #[default]
    Unset,
    /// One of the two variables is there and this one is not.
    Half(&'static str),
    /// Both are set.
    Set {
        /// Where it is: the host only.
        host: String,
        /// Why garlic never contacts it, when it will not.
        refused: Option<String>,
    },
}

impl Backend {
    /// The backend that `GARLIC_URL` and a token (present or not) add up to.
    /// The token itself never comes this far.
    pub(super) fn from(url: Option<&str>, token: bool) -> Self {
        let url = url.map(str::trim).filter(|url| !url.is_empty());
        match (url, token) {
            (None, false) => Self::Unset,
            (None, true) => Self::Half("GARLIC_URL"),
            (Some(_), false) => Self::Half("GARLIC_TOKEN"),
            (Some(url), true) => Self::Set {
                host: host(url),
                // A stand-in token: only the address decides this.
                refused: Remote::new(url, "-")
                    .and_then(|remote| remote.refusal().map(plain))
                    .map(|why| why.split(',').next().unwrap_or_default().to_owned()),
            },
        }
    }

    /// The backend this process's environment names.
    pub(super) fn from_env() -> Self {
        let set = |name: &str| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
        Self::from(set("GARLIC_URL").as_deref(), set("GARLIC_TOKEN").is_some())
    }

    /// Whether `garlic sync` has somewhere to go.
    pub(super) const fn usable(&self) -> bool {
        matches!(self, Self::Set { refused: None, .. })
    }
}

/// Where the tab reads from: garlic's folder, a clock, the backend.
#[derive(Debug, Clone)]
pub(super) struct Source {
    /// Where garlic keeps its files.
    pub paths: Paths,
    /// The time, in Unix seconds.
    pub now: fn() -> f64,
    /// How far this machine's clock is from UTC, in seconds east.
    pub zone: fn() -> i64,
    /// The shared backend.
    pub backend: Backend,
}

impl Source {
    /// This machine's garlic, the wall clock and the environment's backend.
    pub(super) fn real() -> Self {
        Self {
            paths: Paths::resolve(),
            now: garlic::cli::unix_now,
            zone: local_offset,
            backend: Backend::from_env(),
        }
    }
}

/// How far this machine's clock is from UTC at this moment, in seconds east.
fn local_offset() -> i64 {
    i64::from(jiff::tz::TimeZone::system().to_offset(jiff::Timestamp::now()).seconds())
}

/// One look at garlic.
#[derive(Debug, Clone)]
pub(super) struct Seen {
    /// Whether garlic has ever written its state here. Without it nothing
    /// was tracked on this machine yet.
    pub tracking: bool,
    /// The day so far and the days before it.
    pub state: State,
    /// The settings in force.
    pub config: Config,
    /// Whether those were read from a file, or are garlic's defaults.
    pub config_file: bool,
    /// How far this machine's clock was from UTC at the look, in seconds
    /// east: what turns a moment into a time of day.
    pub offset: i64,
}

/// Reads garlic's settings and state, and asks `zone` where the clock
/// stands. Nothing is created or changed.
pub(super) fn look(paths: &Paths, zone: fn() -> i64) -> Seen {
    let config = read_config(paths);
    let tracking = paths.state().is_file();
    let state = load_state(paths, config.reset_hour);
    Seen { tracking, state, config, config_file: paths.config().is_file(), offset: zone() }
}

/// Today as of one moment.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Day {
    /// Minutes with anyone at work, counted once.
    pub total: f64,
    /// The day's target in minutes: the last nudge.
    pub target: i64,
    /// Minutes only the person was at it.
    pub only_you: f64,
    /// Minutes the person and an agent were at it at once.
    pub both: f64,
    /// Minutes only agents ran.
    pub only_agents: f64,
    /// Agents generating at this moment.
    pub agents_running: usize,
    /// Every nudge of the day, in minutes, rising.
    pub thresholds: Vec<i64>,
    /// The nudges already given.
    pub given: Vec<i64>,
    /// The nudge that comes next, if one is left.
    pub next: Option<i64>,
    /// Whether nudges are off for today.
    pub paused: bool,
}

impl Day {
    /// Whether the day is past its last nudge.
    pub(super) fn over(&self) -> bool {
        self.target > 0 && self.total >= float(self.target)
    }

    /// The minutes until the next nudge is due; zero when it already is.
    pub(super) fn until_next(&self) -> Option<f64> {
        self.next.map(|next| (float(next) - self.total).max(0.0))
    }
}

impl Seen {
    /// Today's figures as of `now` (Unix seconds), a turn in flight counted
    /// up to that moment. They are garlic's own: what `garlic status --json`
    /// would print.
    pub(super) fn day(&self, now: f64) -> Day {
        let status = status_json(&self.state, &self.config, now);
        let number =
            |key: &str| status.get(key).and_then(serde_json::Value::as_f64).unwrap_or_default();
        let mut thresholds = self.config.nudge_thresholds_minutes.clone();
        thresholds.sort_unstable();
        Day {
            total: number("accumulated_minutes"),
            target: garlic::history::target_minutes(&self.config),
            only_you: number("user_only_minutes"),
            both: number("both_minutes"),
            only_agents: number("agent_only_minutes"),
            agents_running: status
                .get("agents_running")
                .and_then(serde_json::Value::as_u64)
                .and_then(|count| usize::try_from(count).ok())
                .unwrap_or_default(),
            thresholds,
            given: self.state.nudges_given.clone(),
            next: status.get("next_threshold").and_then(serde_json::Value::as_i64),
            paused: self.state.ignored,
        }
    }
}

/// Whole minutes as a number to do sums with.
pub(super) const fn float(minutes: i64) -> f64 {
    num::i64_to_f64(minutes)
}

/// A figure in minutes as whole minutes, rounded down as garlic prints it.
pub(super) const fn whole(minutes: f64) -> i64 {
    if minutes.is_finite() { num::f64_to_i64(minutes.max(0.0).floor()) } else { 0 }
}

/// The tab's look at garlic, kept fresh, with where it reads from.
pub(super) struct Watch {
    source: Source,
    inner: watch::Watch<Seen>,
}

impl Watch {
    /// A watch over `source` that has not looked yet.
    pub(super) fn new(source: Source) -> Self {
        let (paths, zone) = (source.paths.clone(), source.zone);
        Self { source, inner: watch::Watch::new(PACE, move || look(&paths, zone)) }
    }

    /// What the last look found.
    pub(super) const fn seen(&self) -> Option<&Seen> {
        self.inner.get()
    }

    /// The time, in Unix seconds.
    pub(super) fn now(&self) -> f64 {
        (self.source.now)()
    }

    /// The shared backend.
    pub(super) const fn backend(&self) -> &Backend {
        &self.source.backend
    }

    /// Where garlic keeps its files.
    pub(super) const fn paths(&self) -> &Paths {
        &self.source.paths
    }

    /// The page was drawn: it is in sight.
    pub(super) fn drawn(&mut self) {
        self.inner.drawn();
    }

    /// Whether the page was drawn a moment ago.
    pub(super) fn in_sight(&self) -> bool {
        self.inner.in_sight()
    }

    /// The page came into sight: look, unless a look is fresh.
    pub(super) fn shown(&mut self) {
        self.inner.shown();
    }

    /// Looks now, whatever is known: something was just changed.
    pub(super) fn again(&mut self) {
        self.inner.again();
    }

    /// Takes in a look that came back and starts the next one when it is
    /// due. Whether there is news to draw.
    pub(super) fn tick(&mut self) -> bool {
        self.inner.tick()
    }

    /// A watch that has already looked, for tests.
    #[cfg(test)]
    pub(super) fn looked(source: Source) -> Self {
        let seen = look(&source.paths, source.zone);
        Self::holding(source, seen)
    }

    /// A watch that holds `seen` as if it had just read it, for tests.
    #[cfg(test)]
    pub(super) fn holding(source: Source, seen: Seen) -> Self {
        let (paths, zone) = (source.paths.clone(), source.zone);
        Self { source, inner: watch::Watch::holding(PACE, move || look(&paths, zone), seen) }
    }
}

/// The page for a machine garlic has never counted on: how tracking starts.
pub(super) fn fresh(f: &mut Frame<'_>, area: Rect) {
    empty(
        f,
        area,
        "No time on the clock yet",
        "garlic starts counting when Claude Code tells it that a turn began. The Claude tab \
         wires that up (its setup adds the hooks). After that, send a prompt and the day shows \
         up here by itself. Press enter to go there.",
    );
}

#[cfg(test)]
pub(super) mod testing {
    //! A garlic folder in a temporary directory, for the tab's tests.

    use garlic::{
        intervals::{Interval, Kind, OpenCursor},
        state::{HistoryEntry, save_state},
    };
    use tempfile::TempDir;

    use super::*;

    /// The moment the tests happen at: a fixed clock.
    pub(crate) const NOW: f64 = 1_776_168_000.0;

    /// The fixed clock.
    pub(crate) fn now() -> f64 {
        NOW
    }

    /// A clock that stands on UTC.
    pub(crate) fn zone() -> i64 {
        0
    }

    /// A source over an empty temporary folder: a fresh machine.
    pub(crate) fn source() -> (TempDir, Source) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::with_dir(dir.path().join(".garlic"));
        (dir, Source { paths, now, zone, backend: Backend::Unset })
    }

    /// A day with `you` minutes of the person alone, then `agents` minutes of
    /// one agent alone, both closed, plus a history.
    // The sums stay as written: `mul_add` rounds once, and the day's figures are compared exactly.
    #[allow(clippy::suboptimal_flops)]
    pub(crate) fn state(you: f64, agents: f64, history: &[(&str, f64)]) -> State {
        // The day garlic says it is, so that a look does not close it.
        let today = garlic::state::current_date(Config::default().reset_hour);
        let start = NOW - (you + agents) * 60.0 - 600.0;
        let mut intervals = Vec::new();
        if you > 0.0 {
            intervals.push(Interval {
                session_id: "one".to_owned(),
                kind: Kind::User,
                start,
                end: start + you * 60.0,
            });
        }
        if agents > 0.0 {
            intervals.push(Interval {
                session_id: "one".to_owned(),
                kind: Kind::Agent,
                start: start + you * 60.0,
                end: start + (you + agents) * 60.0,
            });
        }
        State {
            date: today,
            accumulated_minutes: you + agents,
            intervals,
            history: history
                .iter()
                .map(|(date, minutes)| HistoryEntry { date: (*date).to_owned(), minutes: *minutes })
                .collect(),
            ..State::default()
        }
    }

    /// An agent turn that began `minutes` ago and is still running.
    // The sum stays as written: `mul_add` rounds once, and the day's figures are compared exactly.
    #[allow(clippy::suboptimal_flops)]
    pub(crate) fn running(minutes: f64) -> OpenCursor {
        OpenCursor { session_id: "two".to_owned(), kind: Kind::Agent, start: NOW - minutes * 60.0 }
    }

    /// Writes `state` where `source` reads.
    pub(crate) fn save(source: &Source, state: &State) {
        save_state(&source.paths, state).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::{testing::*, *};

    #[test]
    fn a_folder_garlic_never_wrote_to_reads_as_not_tracking_and_stays_empty() {
        let (dir, source) = source();
        let seen = look(&source.paths, source.zone);
        assert!(!seen.tracking);
        assert_eq!(seen.config, Config::default());
        assert_eq!(seen.day(NOW).total, 0.0);
        // Looking made nothing: not the folder, not a config, not a lock.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_day_is_split_three_ways_and_adds_up() {
        let (_dir, source) = source();
        save(&source, &state(45.0, 30.0, &[]));
        let seen = look(&source.paths, source.zone);
        assert!(seen.tracking);
        let day = seen.day(NOW);
        assert_eq!(day.total, 75.0);
        assert_eq!((day.only_you, day.both, day.only_agents), (45.0, 0.0, 30.0));
        assert_eq!(day.target, 240);
        assert_eq!(day.next, Some(30));
        assert_eq!(day.until_next(), Some(0.0));
        assert_eq!(day.agents_running, 0);
        assert!(!day.over() && !day.paused);
    }

    #[test]
    fn a_turn_in_flight_moves_the_figures_with_the_clock() {
        let (_dir, source) = source();
        let mut state = state(10.0, 0.0, &[]);
        state.open.push(running(5.0));
        state.nudges_given = vec![30, 60];
        save(&source, &state);
        let seen = look(&source.paths, source.zone);
        let day = seen.day(NOW);
        assert_eq!(day.agents_running, 1);
        assert!((day.total - 15.0).abs() < 1e-6, "{}", day.total);
        assert!((day.only_agents - 5.0).abs() < 1e-6);
        assert_eq!(day.next, Some(90));
        // Two minutes later the same look says two minutes more.
        let later = seen.day(NOW + 120.0);
        assert!((later.total - 17.0).abs() < 1e-6, "{}", later.total);
        assert_eq!(later.until_next(), Some(73.0));
    }

    #[test]
    fn past_the_last_nudge_the_day_is_over_its_target() {
        let (_dir, source) = source();
        let mut state = state(200.0, 50.0, &[]);
        state.nudges_given = Config::default().nudge_thresholds_minutes;
        state.ignored = true;
        save(&source, &state);
        let day = look(&source.paths, source.zone).day(NOW);
        assert!(day.over());
        assert_eq!(day.next, None);
        assert_eq!(day.until_next(), None);
        assert!(day.paused);
    }

    #[test]
    fn the_backend_shows_its_host_and_never_more() {
        assert_eq!(Backend::from(None, false), Backend::Unset);
        assert_eq!(Backend::from(Some("  "), false), Backend::Unset);
        assert_eq!(
            Backend::from(Some("https://g.example.com"), false),
            Backend::Half("GARLIC_TOKEN")
        );
        assert_eq!(Backend::from(None, true), Backend::Half("GARLIC_URL"));
        let set = Backend::from(Some("https://ada:pw@g.example.com/v1?k=s"), true);
        assert_eq!(set, Backend::Set { host: "g.example.com".to_owned(), refused: None });
        assert!(set.usable());
        // Plain http to another machine would show the token to the network.
        let Backend::Set { host, refused } = Backend::from(Some("http://g.example.com"), true)
        else {
            panic!("both are set");
        };
        assert_eq!(host, "g.example.com");
        assert_eq!(refused.as_deref(), Some("GARLIC_URL must start with https://"));
        assert!(Backend::from(Some("http://127.0.0.1:8787"), true).usable());
    }

    #[test]
    fn minutes_round_down_as_garlic_prints_them() {
        assert_eq!(whole(59.9), 59);
        assert_eq!(whole(-3.0), 0);
        assert_eq!(whole(f64::NAN), 0);
        assert_eq!(float(240), 240.0);
    }

    #[test]
    fn a_watch_reads_nothing_until_its_page_was_opened() {
        let (_dir, source) = source();
        let mut watch = Watch::new(source);
        assert!(!watch.tick());
        assert!(watch.seen().is_none() && !watch.in_sight());
        watch.shown();
        assert!(watch.in_sight());
        while !watch.tick() {
            std::thread::yield_now();
        }
        assert!(watch.seen().is_some_and(|seen| !seen.tracking));
    }
}
