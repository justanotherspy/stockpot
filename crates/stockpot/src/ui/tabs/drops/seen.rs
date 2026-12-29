//! What the Drops tab knows: the queue the server keeps on this machine, and
//! where a drop sent from here would go. Read off the screen's thread, and
//! only read.

use std::{
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    time::Duration,
};

use serve::{
    cli::DEFAULT_DROP_URL,
    dropbox::queue::{Entry, Queue},
};

use super::super::time::{
    address::{carries_secret, host, in_the_clear, loopback_addrs},
    watch::Pace,
};
use crate::ui::{kit::text::plain, view::Tone};

/// How old a look at the queue may get.
pub(super) const PACE: Pace =
    Pace { in_sight: Duration::from_secs(4), out_of_sight: Duration::from_secs(90) };
/// How long a knock on this machine's own door may take.
const KNOCK: Duration = Duration::from_millis(250);

/// Who says where drops go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Said {
    /// Nobody: it is the address the server listens on by itself.
    Nobody,
    /// The environment, in `STOCKPOT_DROP_URL`.
    Environment,
    /// The person, in the screen.
    Typed,
}

/// Where a drop sent from here goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Endpoint {
    /// The whole address. It is never drawn: only its host is.
    url: String,
    /// Who named it.
    pub said: Said,
}

impl Endpoint {
    /// The endpoint `STOCKPOT_DROP_URL` (as `named`) adds up to.
    pub(super) fn from(named: Option<&str>) -> Self {
        named.map(str::trim).filter(|url| !url.is_empty()).map_or_else(
            || Self { url: DEFAULT_DROP_URL.to_owned(), said: Said::Nobody },
            |url| Self { url: url.to_owned(), said: Said::Environment },
        )
    }

    /// An endpoint typed in the screen, or why it will not do. A typed one
    /// ends up on a command line, so it may carry nothing secret.
    pub(super) fn typed(text: &str) -> Result<Self, &'static str> {
        let url = plain(text.trim());
        let scheme = url.split_once("://").map(|(scheme, _)| scheme.to_ascii_lowercase());
        if !matches!(scheme.as_deref(), Some("http" | "https")) {
            return Err("An address starts with https:// or http://");
        }
        if host(&url).is_empty() {
            return Err("That address names no machine");
        }
        if carries_secret(&url) {
            return Err(
                "A password or a key in an address does not belong on a command line: put that address in STOCKPOT_DROP_URL instead",
            );
        }
        Ok(Self { url, said: Said::Typed })
    }

    /// Its host and port: all of it that may be shown.
    pub(super) fn host(&self) -> String {
        host(&self.url)
    }

    /// Its addresses on this machine; none when it is another one.
    pub(super) fn here(&self) -> Vec<SocketAddr> {
        loopback_addrs(&self.url)
    }

    /// Whether a drop sent there crosses a network unencrypted.
    pub(super) fn exposed(&self) -> bool {
        in_the_clear(&self.url) && self.here().is_empty()
    }

    /// The address to hand `stockpot drop --endpoint`: only one typed in the
    /// screen. The command finds the other two by itself.
    pub(super) fn to_pass(&self) -> Option<&str> {
        (self.said == Said::Typed).then_some(self.url.as_str())
    }
}

/// Where the tab reads from.
#[derive(Debug, Clone)]
pub(super) struct Source {
    /// The server's data folder on this machine, when a home is known.
    pub data_dir: Option<PathBuf>,
    /// Where drops sent from here go.
    pub endpoint: Endpoint,
    /// Whether a server started from this screen would know its Slack token
    /// and its Slack channel. Only whether: the values stay where they are.
    pub slack: (bool, bool),
    /// Whether anything listens at one of some addresses on this machine.
    pub answers: fn(&[SocketAddr]) -> bool,
    /// The time, in Unix seconds.
    pub now: fn() -> u64,
}

impl Source {
    /// This machine's queue, the environment's endpoint and the wall clock.
    pub(super) fn real() -> Self {
        let set = |name: &str| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
        Self {
            data_dir: serve::paths::default_data_dir(),
            endpoint: Endpoint::from(set("STOCKPOT_DROP_URL").as_deref()),
            slack: (set("SLACK_BOT_TOKEN").is_some(), set("SLACK_CHANNEL_ID").is_some()),
            answers,
            now: || jiff::Timestamp::now().as_second().try_into().unwrap_or(0),
        }
    }
}

/// Whether anything listens at one of `addrs`. Only this machine's own
/// addresses are knocked on, and nothing is said once the door opens.
pub(super) fn answers(addrs: &[SocketAddr]) -> bool {
    addrs
        .iter()
        .filter(|addr| addr.ip().is_loopback())
        .any(|addr| TcpStream::connect_timeout(addr, KNOCK).is_ok())
}

/// One drop in the queue, ready to draw: everything a sender wrote is
/// already plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Queued {
    /// Its id.
    pub id: String,
    /// The name it is signed with; none when it is anonymous.
    pub from: Option<String>,
    /// When the server took it in, in Unix seconds, when its stamp reads.
    pub at: Option<i64>,
    /// The stamp as the server wrote it.
    pub stamp: String,
    /// The message, line by line.
    pub message: Vec<String>,
    /// How often the server tried to pass it on and failed.
    pub tries: u32,
    /// Not tried again before this, in Unix seconds.
    pub not_before: u64,
    /// Whether the server gave up on it.
    pub dead: bool,
}

impl Queued {
    /// The drop in `entry`, made safe to draw.
    pub(super) fn of(entry: &Entry, dead: bool) -> Self {
        let payload = &entry.payload;
        Self {
            id: plain(&payload.id),
            from: payload
                .alias
                .as_deref()
                .filter(|_| !payload.anonymous)
                .map(plain)
                .filter(|name| !name.trim().is_empty()),
            at: payload.ts.parse::<jiff::Timestamp>().ok().map(jiff::Timestamp::as_second),
            stamp: plain(&payload.ts),
            message: payload.message.lines().map(plain).collect(),
            tries: entry.attempts,
            not_before: entry.not_before,
            dead,
        }
    }

    /// Who sent it, for a person to read.
    pub(super) fn who(&self) -> &str {
        self.from.as_deref().unwrap_or("anonymous")
    }

    /// The first line of the message that says anything.
    pub(super) fn opening(&self) -> &str {
        self.message.iter().map(|line| line.trim()).find(|line| !line.is_empty()).unwrap_or("")
    }

    /// The message as text to copy.
    pub(super) fn text(&self) -> String {
        self.message.join("\n")
    }

    /// How many seconds ago it came in, as of `now`.
    pub(super) fn age(&self, now: u64) -> Option<u64> {
        let at = u64::try_from(self.at?).ok()?;
        Some(now.saturating_sub(at))
    }

    /// How many seconds until the server tries it again; none when it is due.
    pub(super) fn held_for(&self, now: u64) -> Option<u64> {
        self.not_before.checked_sub(now).filter(|left| *left > 0 && !self.dead)
    }
}

/// One look at the queue and at the door.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Seen {
    /// Whether the server's folder is there: one has run on this machine.
    pub served: bool,
    /// Every drop it holds, newest first, the ones given up on among them.
    pub drops: Vec<Queued>,
    /// Files in the queue that are not drops.
    pub unreadable: usize,
    /// Whether something answers where drops go. Not asked (none) when that
    /// is another machine.
    pub answering: Option<bool>,
}

impl Seen {
    /// How many drops wait.
    pub(super) fn waiting(&self) -> usize {
        self.drops.iter().filter(|drop| !drop.dead).count()
    }

    /// How many were given up on.
    pub(super) fn dead(&self) -> usize {
        self.drops.iter().filter(|drop| drop.dead).count()
    }

    /// What is known of the door drops go through, and how good that news
    /// is. Only a door on this machine is ever knocked on.
    pub(super) fn door(&self, endpoint: &Endpoint) -> (String, Tone) {
        let host = endpoint.host();
        match self.answering {
            Some(true) => (format!("● the server answers on {host}"), Tone::Good),
            Some(false) => (format!("○ nothing answers on {host}"), Tone::Warn),
            None => (format!("drops go to {host}"), Tone::Plain),
        }
    }

    /// Whether there is a dead drop to speak of: a server ran here, one
    /// answers here, or the environment names one somewhere.
    pub(super) fn set_up(&self, endpoint: &Endpoint) -> bool {
        self.served || endpoint.said == Said::Environment || self.answering == Some(true)
    }
}

/// Reads the queue and knocks where drops go. Nothing is created or changed.
pub(super) fn look(source: &Source) -> Seen {
    let dir = source.data_dir.as_deref().filter(|dir| dir.is_dir());
    let listing = dir.map_or_default(|dir| Queue::at(dir).look());
    let mut drops: Vec<Queued> = listing
        .waiting
        .iter()
        .map(|entry| Queued::of(entry, false))
        .chain(listing.dead.iter().map(|entry| Queued::of(entry, true)))
        .collect();
    // Newest first; one whose stamp does not read goes last.
    drops.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
    let here = source.endpoint.here();
    Seen {
        served: dir.is_some(),
        drops,
        unreadable: listing.unreadable,
        answering: (!here.is_empty()).then(|| (source.answers)(&here)),
    }
}

#[cfg(test)]
pub(super) mod testing {
    //! A server's folder in a temporary directory, for the tab's tests.

    use serve::dropbox::schema::Payload;
    use tempfile::TempDir;

    use super::*;

    /// The moment the tests happen at: 2026-05-25 15:00:00 UTC.
    pub(crate) const NOW: u64 = 1_779_721_200;

    /// A source over a temporary directory with no server's folder in it:
    /// nothing answers, nothing is named.
    pub(crate) fn source() -> (TempDir, Source) {
        let dir = tempfile::tempdir().unwrap();
        let source = Source {
            data_dir: Some(dir.path().join("serve")),
            endpoint: Endpoint::from(None),
            slack: (false, false),
            answers: |_| false,
            now: || NOW,
        };
        (dir, source)
    }

    /// An entry that came in `minutes` before [`NOW`].
    pub(crate) fn entry(id: &str, minutes: u64, alias: Option<&str>, message: &str) -> Entry {
        let then = minutes.checked_mul(60).and_then(|seconds| NOW.checked_sub(seconds)).unwrap();
        let at = jiff::Timestamp::from_second(i64::try_from(then).unwrap()).unwrap();
        Entry::new(Payload {
            id: id.to_owned(),
            ts: at.strftime("%Y-%m-%dT%H:%M:%S.000Z").to_string(),
            message: message.to_owned(),
            anonymous: alias.is_none(),
            alias: alias.map(str::to_owned),
        })
    }

    /// Makes the server's folder with `waiting` in its queue and `dead` in
    /// its dead letters.
    pub(crate) fn serve(source: &Source, waiting: &[Entry], dead: &[Entry]) {
        let queue = Queue::open(source.data_dir.as_deref().unwrap()).unwrap();
        for entry in waiting {
            queue.put(entry).unwrap();
        }
        for entry in dead {
            queue.put(entry).unwrap();
            queue.bury(entry).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::{testing::*, *};

    #[test]
    fn where_drops_go_shows_its_host_and_never_more() {
        let default = Endpoint::from(None);
        assert_eq!((default.host().as_str(), default.said), ("127.0.0.1:8787", Said::Nobody));
        assert_eq!(default.here().len(), 1);
        assert!(!default.exposed(), "this machine is no network");
        assert_eq!(default.to_pass(), None);
        assert_eq!(Endpoint::from(Some("   ")), default);

        let named = Endpoint::from(Some(" https://ada:hunter2@drops.example.com/drop?k=abc "));
        assert_eq!((named.host().as_str(), named.said), ("drops.example.com", Said::Environment));
        assert!(named.here().is_empty() && !named.exposed());
        assert_eq!(named.to_pass(), None, "the command reads the environment itself");
        assert!(Endpoint::from(Some("http://drops.example.com/drop")).exposed());
    }

    #[test]
    fn a_typed_address_is_checked_before_it_may_reach_a_command_line() {
        let typed = Endpoint::typed("  https://drops.example.com/drop ").unwrap();
        assert_eq!(typed.to_pass(), Some("https://drops.example.com/drop"));
        assert_eq!((typed.host().as_str(), typed.said), ("drops.example.com", Said::Typed));
        assert!(Endpoint::typed("HTTP://192.168.1.4:8787/drop").unwrap().exposed());
        assert_eq!(
            Endpoint::typed("http://127.0.0.1:9000/drop\u{1b}[2J").unwrap().to_pass(),
            Some("http://127.0.0.1:9000/drop[2J")
        );
        for bad in [
            "",
            "drops.example.com/drop",
            "ftp://drops.example.com/drop",
            "https://",
            "https:///drop",
            "https://ada:hunter2@drops.example.com/drop",
            "https://drops.example.com/drop?key=abc",
        ] {
            assert!(Endpoint::typed(bad).is_err(), "{bad}");
        }
        let why = Endpoint::typed("https://k@drops.example.com/drop").unwrap_err();
        assert!(why.contains("STOCKPOT_DROP_URL") && !why.contains('@'), "{why}");
    }

    #[test]
    fn a_machine_no_server_ran_on_reads_as_such_and_stays_untouched() {
        let (dir, source) = source();
        let seen = look(&source);
        assert_eq!(seen, Seen { answering: Some(false), ..Seen::default() });
        assert!(!seen.set_up(&source.endpoint));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "a look makes nothing");
        // Somewhere else is named: set up, and that machine is not knocked on.
        let mut named = source;
        named.endpoint = Endpoint::from(Some("https://drops.example.com/drop"));
        named.answers = |_| panic!("another machine is never knocked on");
        let seen = look(&named);
        assert_eq!(seen.answering, None);
        assert!(seen.set_up(&named.endpoint));
    }

    #[test]
    fn the_queue_is_read_newest_first_with_the_dead_among_them() {
        let (_dir, mut source) = source();
        source.answers = |_| true;
        let mut tried = entry("b", 90, Some("Ada"), "second");
        tried.attempts = 2;
        tried.not_before = NOW + 40;
        serve(
            &source,
            &[entry("a", 5, None, "first\nand more"), tried],
            &[entry("c", 30, Some("Bob"), "third")],
        );
        std::fs::write(source.data_dir.as_ref().unwrap().join("queue/x.json"), "{half").unwrap();
        let seen = look(&source);
        assert!(seen.served && seen.set_up(&source.endpoint));
        assert_eq!(seen.answering, Some(true));
        assert_eq!((seen.waiting(), seen.dead(), seen.unreadable), (2, 1, 1));
        let ids: Vec<&str> = seen.drops.iter().map(|drop| drop.id.as_str()).collect();
        assert_eq!(ids, ["a", "c", "b"]);

        let [first, dead, held] = seen.drops.as_slice() else { panic!("three drops") };
        assert_eq!(
            (first.who(), first.opening(), first.age(NOW)),
            ("anonymous", "first", Some(300))
        );
        assert_eq!(first.text(), "first\nand more");
        assert_eq!(first.held_for(NOW), None);
        assert!(dead.dead && dead.who() == "Bob");
        assert_eq!((held.who(), held.tries, held.held_for(NOW)), ("Ada", 2, Some(40)));
        assert_eq!(held.held_for(NOW + 40), None);
        // The look itself moved nothing: the stray file is still in the queue.
        assert!(source.data_dir.as_ref().unwrap().join("queue/x.json").is_file());
    }

    #[test]
    fn what_a_sender_wrote_is_plain_before_it_is_kept() {
        let mut entry =
            entry("a", 1, Some("Mal\u{1b}[31mlory\u{7}"), "one\u{1b}[2J\r\ntwo\tx\u{9b}");
        entry.payload.ts = "soon\u{1b}[0m".to_owned();
        let queued = Queued::of(&entry, false);
        assert_eq!(queued.who(), "Mal[31mlory");
        assert_eq!(queued.message, ["one[2J", "two x"]);
        assert_eq!((queued.at, queued.stamp.as_str()), (None, "soon[0m"));
        assert_eq!(queued.age(NOW), None);
        let all = format!("{queued:?}");
        assert!(!all.chars().any(|c| c == '\u{1b}' || c == '\u{7}' || c == '\u{9b}'), "{all}");

        // A name on a drop marked anonymous is not shown, and an empty one is none.
        let mut hidden = super::testing::entry("b", 1, Some("Ada"), "x");
        hidden.payload.anonymous = true;
        assert_eq!(Queued::of(&hidden, false).who(), "anonymous");
        assert_eq!(
            Queued::of(&super::testing::entry("c", 1, Some("  "), "x"), false).who(),
            "anonymous"
        );
        assert_eq!(
            Queued::of(&super::testing::entry("d", 1, None, " \n\n hi \n"), true).opening(),
            "hi"
        );
    }

    #[test]
    fn only_this_machines_own_door_is_knocked_on() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let open = listener.local_addr().unwrap();
        assert!(answers(&[open]));
        drop(listener);
        assert!(!answers(&[open]));
        assert!(!answers(&[]));
        // An address that is not this machine is passed by, not tried.
        assert!(!answers(&["192.0.2.1:9".parse().unwrap()]));
    }
}
