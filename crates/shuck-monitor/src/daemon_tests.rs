//! The daemon without a network: who hears what, and what survives.

use std::time::Instant;

use super::*;
use crate::{
    client::{Client, NotRunning},
    protocol::{Op, Request, Response},
    server::{AlreadyRunning, listen},
    standing::last_known_in,
    testing::{Fake, checkout, write},
    watch::{parse_watch_spec, tree_watch_id},
};

struct Rig {
    state: tempfile::TempDir,
    trees: tempfile::TempDir,
    fake: Fake,
    daemon: Arc<Daemon>,
}

fn options() -> Options {
    Options { no_pins: true, sweep_cache: false, save_log: |_, _, _| None, ..Options::default() }
}

fn rig() -> Rig {
    let state = tempfile::tempdir().unwrap();
    let fake = Fake::new();
    let daemon = Arc::new(Daemon::new(state.path(), options(), Box::new(fake.clone())).unwrap());
    Rig { state, trees: tempfile::tempdir().unwrap(), fake, daemon }
}

impl Rig {
    fn tree(&self, name: &str, branch: &str) -> PathBuf {
        let dir = self.trees.path().join(name);
        checkout(&dir, "o", "r", branch);
        dir
    }

    fn follow(&self, dir: &Path) -> Watch {
        let watch = parse_watch_spec(&[], dir).unwrap();
        let req = Request { op: Op::Watch, watch: Some(watch), ..Request::default() };
        self.daemon.handle(&req).watch.unwrap()
    }

    fn say(&self, target: &str, watch: &str) -> u64 {
        let event = Event {
            watch: watch.to_owned(),
            ..Event::new(Timestamp::now(), Kind::CiFailed, target, format!("{target} broke"))
        };
        let mut state = self.daemon.lock();
        self.daemon.publish(&mut state, [event]);
        state.journal.latest()
    }

    fn read(&self, req: Request) -> Vec<String> {
        let response = self.daemon.handle(&Request { op: Op::Events, ..req });
        assert!(response.ok, "{}", response.error);
        response.events.into_iter().map(|e| e.title).collect()
    }

    fn read_as(&self, consumer: &str, scope: &Path) -> Vec<String> {
        let scope = scope.to_string_lossy().into_owned();
        self.read(Request { consumer: consumer.into(), scope, ..Request::default() })
    }
}

fn now() -> Timestamp {
    Timestamp::now()
}

#[test]
fn a_tree_is_followed_to_its_pull_request_and_back_off_it() {
    let rig = rig();
    let dir = rig.tree("a", "topic");
    let watch = rig.follow(&dir);
    rig.daemon.retarget(now());
    assert_eq!(rig.daemon.lock().watches.get(&watch.id).unwrap().note, "no open PR for topic");
    // Asked again only once a resolve interval.
    rig.daemon.retarget(now());
    assert_eq!(rig.fake.calls("find_open_pr"), 1);

    rig.fake.set(|c| c.open_pr = Some(7));
    rig.daemon.retarget(now() + SignedDuration::from_secs(61));
    assert_eq!(rig.daemon.lock().watches.get(&watch.id).unwrap().target(), "o/r#7");

    write(&dir.join(".git/HEAD"), "ref: refs/heads/other\n");
    rig.fake.set(|c| c.open_pr = Some(8));
    rig.daemon.retarget(now() + SignedDuration::from_secs(62));
    write(&dir.join(".git/HEAD"), "0123456789012345678901234567890123456789\n");
    rig.daemon.retarget(now() + SignedDuration::from_secs(63));
    let titles = rig.read(Request { all: true, ..Request::default() });
    let path = &watch.path;
    assert_eq!(
        titles,
        [
            format!("{path}: no open PR for topic"),
            // The original words it so when the watch had no pull request.
            "switched from o/r to o/r#7 (topic)".to_owned(),
            "switched from o/r#7 to o/r#8 (other)".to_owned(),
            format!("{path}: HEAD is detached; no branch to match a PR against"),
        ]
    );
}

#[test]
fn a_session_hears_its_own_sources_and_what_nobody_claims() {
    let rig = rig();
    let (a, b) = (rig.tree("a", "one"), rig.tree("b", "two"));
    let (wa, wb) = (rig.follow(&a), rig.follow(&b));
    for (id, number) in [(&wa.id, 1), (&wb.id, 2)] {
        rig.daemon.update_watch(id, |w| {
            (w.owner, w.repo, w.number) = ("o".into(), "r".into(), number);
            None
        });
    }
    rig.say("o/r#1", "");
    rig.say("o/r#2", "");
    rig.say("x/y#9", "");
    rig.say("anything", &wb.id);
    rig.say("o/r", "");
    assert_eq!(rig.read_as("sa", &a), ["o/r#1 broke", "x/y#9 broke", "o/r broke"]);
    assert_eq!(
        rig.read_as("sb", &b),
        ["o/r#2 broke", "x/y#9 broke", "anything broke", "o/r broke"]
    );
    // What was filtered out is behind the cursor, never waiting in front of it.
    assert_eq!(rig.read_as("sa", &a), Vec::<String>::new());
    assert_eq!(rig.daemon.lock().journal.pending("sa"), 0);
}

#[test]
fn a_nested_worktree_is_not_its_parents_business() {
    let rig = rig();
    let main = rig.tree("a", "main");
    let nested = rig.tree("a/.claude/worktrees/w", "w");
    let _ = rig.follow(&main);
    let inner = rig.follow(&nested);
    rig.say(&inner.path, "");
    assert_eq!(rig.read_as("main", &main), Vec::<String>::new());
    assert_eq!(rig.read_as("inner", &nested).len(), 1);
}

#[test]
fn a_session_scope_follows_the_session_into_another_tree() {
    let rig = rig();
    let dir = rig.tree("a", "one");
    let mut spec = parse_watch_spec(&[], &dir).unwrap();
    spec.add_session_scope("s-1");
    let watch = Request { op: Op::Watch, watch: Some(spec), ..Request::default() };
    let id = rig.daemon.handle(&watch).watch.unwrap().id;
    rig.say("t", &id);
    let elsewhere = rig.trees.path().to_string_lossy().into_owned();
    let read = |session: &str| {
        rig.read(Request {
            consumer: session.into(),
            session: session.into(),
            scope: elsewhere.clone(),
            ..Request::default()
        })
    };
    assert_eq!(read("s-1").len(), 1);
    assert_eq!(read("s-2"), Vec::<String>::new());
}

#[test]
fn a_cap_applies_to_what_is_the_readers_own() {
    let rig = rig();
    let (a, b) = (rig.tree("a", "one"), rig.tree("b", "two"));
    let (wa, wb) = (rig.follow(&a), rig.follow(&b));
    rig.say("mine", &wa.id);
    for _ in 0..5 {
        rig.say("theirs", &wb.id);
    }
    let scope = a.to_string_lossy().into_owned();
    let req = Request { consumer: "c".into(), scope, limit: 2, ..Request::default() };
    assert_eq!(rig.read(req), ["mine broke"]);
}

#[test]
fn a_derived_identity_starts_at_the_present_and_then_resumes() {
    let rig = rig();
    rig.say("old", "");
    let seek =
        Request { op: Op::Seek, consumer: "stream:x".into(), if_new: true, ..Request::default() };
    assert_eq!(rig.daemon.handle(&seek).cursor, 1);
    let read = || rig.read(Request { consumer: "stream:x".into(), ..Request::default() });
    assert_eq!(read(), Vec::<String>::new());
    rig.say("new", "");
    assert_eq!(rig.daemon.handle(&seek).cursor, 1, "a second seed must not skip anything");
    assert_eq!(read(), ["new broke"]);
    assert!(read().is_empty(), "an event is handed over once");
}

#[test]
fn a_waiting_read_returns_with_the_event_that_ends_it() {
    let rig = rig();
    let daemon = Arc::clone(&rig.daemon);
    let reader = std::thread::spawn(move || {
        daemon.handle(&Request {
            op: Op::Events,
            consumer: "c".into(),
            wait_ms: 20_000,
            ..Request::default()
        })
    });
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    rig.say("t", "");
    assert_eq!(reader.join().unwrap().events.len(), 1);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_poke_during_a_poll_is_not_lost() {
    let rig = rig();
    let watch = rig.follow(&rig.tree("a", "one"));
    rig.fake.set(|c| c.open_pr = Some(7));
    rig.daemon.retarget(now());
    let at = now();
    let polled = rig.daemon.due(at).remove(0);
    let poke = Request { op: Op::Poke, id: watch.id, ..Request::default() };
    assert_eq!(rig.daemon.handle(&poke).message, "1 target queued for an immediate check");
    let later = Some(at + SignedDuration::from_secs(900));
    rig.daemon.store(PrState { next_poll: later, failures: 3, ..polled }, Vec::new());
    assert_eq!(rig.daemon.due(now()).len(), 1);
}

#[test]
fn a_new_pull_request_on_a_reused_branch_is_found() {
    let rig = rig();
    let dir = rig.tree("a", "topic");
    rig.follow(&dir);
    rig.fake.set(|c| {
        c.open_pr = Some(7);
        c.pr = shuck_core::model::Pr {
            number: 7,
            head_sha: "abc".into(),
            state: "closed".into(),
            merged: true,
            ..shuck_core::model::Pr::default()
        };
    });
    rig.daemon.round(now());
    rig.fake.set(|c| c.open_pr = Some(8));
    rig.daemon.round(after(now(), SignedDuration::from_secs(3600)));
    let numbers: Vec<u64> = rig.daemon.lock().watches.iter().map(|w| w.number).collect();
    assert_eq!(numbers, [8]);
}

#[test]
fn the_last_standing_is_readable_without_the_daemon() {
    let rig = rig();
    let dir = rig.tree("a", "topic");
    let watch = rig.follow(&dir);
    assert_eq!(last_known_in(rig.state.path(), &dir), None);
    rig.fake.set(|c| {
        c.open_pr = Some(7);
        c.pr = shuck_core::model::Pr {
            number: 7,
            title: "Add the thing".into(),
            head_sha: "abc".into(),
            state: "open".into(),
            ..shuck_core::model::Pr::default()
        };
        c.running = vec![shuck_core::model::RunningJob {
            name: "test".into(),
            run_id: 1,
            run_attempt: 1,
            ..shuck_core::model::RunningJob::default()
        }];
    });
    rig.daemon.round(now());
    let standing = last_known_in(rig.state.path(), &dir).unwrap();
    assert_eq!((standing.number, standing.title.as_str()), (7, "Add the thing"));
    assert_eq!((standing.verdict.as_str(), standing.running), ("running", 1));
    // From a directory inside the checkout too.
    fs::create_dir_all(dir.join("src")).unwrap();
    assert!(last_known_in(rig.state.path(), &dir.join("src")).is_some());

    // Not so for a commit made here since.
    assert!(!last_known_in(rig.state.path(), &dir).unwrap().moved_on);
    write(&dir.join(".git/refs/heads/topic"), "def\n");
    assert!(last_known_in(rig.state.path(), &dir).unwrap().moved_on);
    write(&dir.join(".git/refs/heads/topic"), "abc\n");
    assert!(!last_known_in(rig.state.path(), &dir).unwrap().moved_on);

    // Another branch is another pull request.
    write(&dir.join(".git/HEAD"), "ref: refs/heads/other\n");
    assert_eq!(last_known_in(rig.state.path(), &dir), None);
    write(&dir.join(".git/HEAD"), "ref: refs/heads/topic\n");
    assert!(last_known_in(rig.state.path(), &dir).is_some());

    // A review nobody has been handed counts until somebody is.
    let review = Event::new(now(), Kind::ReviewComment, "o/r#7", "a comment".into());
    {
        let mut state = rig.daemon.lock();
        rig.daemon.publish(&mut state, [review]);
        rig.daemon.sync_standings(&mut state);
    }
    assert_eq!(last_known_in(rig.state.path(), &dir).unwrap().unread_reviews, 1);
    rig.read_as("c", &dir);
    assert_eq!(last_known_in(rig.state.path(), &dir).unwrap().unread_reviews, 0);

    let _ = rig.daemon.handle(&Request { op: Op::Unwatch, id: watch.id, ..Request::default() });
    assert_eq!(last_known_in(rig.state.path(), &dir), None);
}

#[test]
fn a_run_with_a_cancelled_job_is_never_green_in_the_status() {
    use shuck_core::model::{JobResult, Pr, RunningJob};
    let rig = rig();
    let dir = rig.tree("a", "topic");
    rig.follow(&dir);
    let start = now();
    rig.fake.set(|c| {
        c.open_pr = Some(7);
        c.pr = Pr { number: 7, head_sha: "abc".into(), state: "open".into(), ..Pr::default() };
        c.running = vec![RunningJob { name: "test".into(), run_id: 1, ..RunningJob::default() }];
    });
    rig.daemon.round(start);
    let status = |at: Timestamp| {
        let asked = rig.daemon.handle(&Request { op: Op::Status, ..Request::default() });
        crate::cli::render_status(&asked.status.unwrap(), at)
    };
    assert!(status(start).contains("o/r#7  CI running or not started"), "{}", status(start));

    // The run ends with one job passed and one cancelled.
    let cancelled = JobResult {
        id: 2,
        run_id: 1,
        name: "build".into(),
        status: "completed".into(),
        conclusion: "cancelled".into(),
        ..JobResult::default()
    };
    rig.fake.set(|c| {
        c.running.clear();
        c.passed = 1;
        c.cancelled = vec![cancelled];
    });
    let later = start + jiff::SignedDuration::from_secs(120);
    rig.daemon.round(later);
    let said = status(later);
    assert!(said.contains("o/r#7  CI finished, not verified"), "{said}");
    assert!(!said.contains("CI green"), "{said}");

    // The cancelled job is run again and passes between two rounds.
    rig.fake.set(|c| {
        c.passed = 2;
        c.cancelled.clear();
    });
    let last = later + jiff::SignedDuration::from_secs(600);
    rig.daemon.round(last);
    assert!(status(last).contains("o/r#7  CI green"), "{}", status(last));
    let titles = rig.read(Request { consumer: "c".into(), all: true, ..Request::default() });
    assert!(titles.iter().any(|t| t.starts_with("all checks passed")), "{titles:?}");
}

/// A log kept in memory.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Kept {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_title_can_neither_steer_the_terminal_nor_forge_a_log_line() {
    let kept = Kept::default();
    let state = tempfile::tempdir().unwrap();
    let opts = Options { log: Log::to(Box::new(kept.clone())), ..options() };
    let daemon = Daemon::new(state.path(), opts, Box::new(Fake::new())).unwrap();
    // An escape, an OSC that sets the window title, and a second entry.
    let title = "x\u{1b}[2J\u{1b}]0;owned\u{7}\n2026-01-01T00:00:00+00:00 event 9 forged";
    let event = Event::new(now(), Kind::CiFailed, "o/r#7\u{1b}[31m", title.to_owned());
    daemon.publish(&mut daemon.lock(), [event]);
    daemon.opts.log.line("list jobs for o/r#7: 502\r\n\u{9b}1mBad Gateway");

    let raw = String::from_utf8(kept.0.lock().unwrap().clone()).unwrap();
    assert_eq!(raw.lines().count(), 2, "{raw:?}");
    assert!(!raw.contains(['\u{1b}', '\u{7}', '\r', '\u{9b}']), "{raw:?}");
    assert!(raw.contains("event 1 ci.failed o/r#7[31m: x[2J]0;owned 2026-01-01"), "{raw:?}");
    assert!(raw.contains("list jobs for o/r#7: 502 1mBad Gateway"), "{raw:?}");

    // What `shuck monitor log` prints, of a log from before lines were kept
    // clean: the lines stay, what steers goes.
    let old = "2026-01-01T00:00:00+00:00 event 3 ci.failed o/r#7: \u{1b}]52;c;eA==\u{7}\nnext\n";
    let mut shown = Vec::new();
    shuck_core::plain::copy(old.as_bytes(), &mut shown).unwrap();
    let shown = String::from_utf8(shown).unwrap();
    assert_eq!(shown, "2026-01-01T00:00:00+00:00 event 3 ci.failed o/r#7: ]52;c;eA==\nnext\n");
}

#[test]
fn a_restarted_daemon_remembers_what_it_said() {
    let rig = rig();
    let watch = rig.follow(&rig.tree("a", "one"));
    rig.say("t", "");
    assert_eq!(rig.read(Request { consumer: "c".into(), ..Request::default() }).len(), 1);
    let again = Daemon::new(rig.state.path(), options(), Box::new(Fake::new())).unwrap();
    assert!(again.lock().watches.get(&watch.id).is_some());
    let read = Request { op: Op::Events, consumer: "c".into(), ..Request::default() };
    assert_eq!(again.handle(&read).events, Vec::<Event>::new());
    assert_eq!(again.lock().journal.latest(), 1);
}

#[test]
fn a_daemon_started_on_demand_leaves_with_its_last_watch() {
    let rig = rig();
    let opts =
        Options { exit_when_idle: true, watch_ttl: SignedDuration::from_secs(60), ..options() };
    let daemon = Daemon::new(rig.state.path(), opts, Box::new(rig.fake.clone())).unwrap();
    let watch = parse_watch_spec(&[], &rig.tree("a", "one")).unwrap();
    let _ = daemon.handle(&Request { op: Op::Watch, watch: Some(watch), ..Request::default() });
    daemon.round(now());
    assert!(!daemon.stopping());
    daemon.round(now() + SignedDuration::from_secs(120));
    assert!(daemon.stopping());
}

#[test]
fn the_socket_is_the_lock_and_a_dead_one_is_taken_over() {
    let rig = rig();
    let socket = rig.daemon.paths.socket.clone();
    drop(listen(&socket).unwrap());
    assert!(socket.exists(), "a dropped listener leaves its file, as a crash would");
    let _held = listen(&socket).unwrap();
    let err = listen(&socket).unwrap_err();
    assert!(err.downcast_ref::<AlreadyRunning>().is_some(), "{err:#}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_state_directory_too_deep_for_a_socket_address_still_works() {
    let root = tempfile::tempdir().unwrap();
    let deep = root.path().join("d".repeat(120));
    ensure_dir(&deep).unwrap();
    let socket = deep.join("daemon.sock");
    let _held = listen(&socket).unwrap();
    assert!(crate::protocol::transport::connect(&socket).is_ok());
    assert!(listen(&socket).unwrap_err().downcast_ref::<AlreadyRunning>().is_some());
}

#[test]
fn a_client_talks_to_a_served_daemon_until_it_stops_it() {
    let rig = rig();
    let daemon = Arc::clone(&rig.daemon);
    let serving = std::thread::spawn(move || daemon.serve());
    let mut client = Client::new_in(rig.state.path()).unwrap();
    client.auto_start = false;
    let dir = rig.tree("a", "one");
    let spec = parse_watch_spec(&[], &dir).unwrap();
    let mut answered = client.watch(spec.clone());
    for _ in 0..100 {
        if answered.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
        answered = client.watch(spec.clone());
    }
    assert_eq!(answered.unwrap().unwrap().id, tree_watch_id(&spec.path));
    let status = client.status("").unwrap();
    assert!(status.running);
    assert_eq!(status.watches.len(), 1);
    let err = client.unwatch("nope").unwrap_err();
    assert_eq!(err.to_string(), "monitor: no watch \"nope\"");
    client.stop().unwrap();
    serving.join().unwrap().unwrap();
    assert!(client.status("").unwrap_err().downcast_ref::<NotRunning>().is_some());
    assert!(!rig.daemon.paths.socket.exists());
    assert!(!rig.daemon.paths.endpoint.exists());
}

#[test]
fn requests_that_make_no_sense_are_refused_in_words() {
    let rig = rig();
    let ask = |op| -> Response { rig.daemon.handle(&Request { op, ..Request::default() }) };
    assert_eq!(ask(Op::Watch).error, "watch request carries no watch");
    assert_eq!(ask(Op::Unwatch).error, "unwatch needs a watch id");
}

/// Serves the rig's daemon and hands back a client that can reach it.
fn serve(rig: &Rig) -> (std::thread::JoinHandle<Result<()>>, Client) {
    let daemon = Arc::clone(&rig.daemon);
    let serving = std::thread::spawn(move || daemon.serve());
    let mut client = Client::new_in(rig.state.path()).unwrap();
    client.auto_start = false;
    for _ in 0..200 {
        if client.status("").is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    (serving, client)
}

#[test]
fn a_hook_follows_the_session_seeds_its_cursor_and_says_nothing() {
    let rig = rig();
    rig.say("before", "");
    let (serving, client) = serve(&rig);
    let dir = rig.tree("a", "topic");
    let hook = |event: &str, tool: &str, command: &str| {
        let payload = serde_json::json!({
            "session_id": "s-1",
            "cwd": dir,
            "tool_name": tool,
            "tool_input": { "command": command },
        });
        let mut out = Vec::new();
        let input = payload.to_string();
        crate::hook::run_hook_with(client.clone(), event, input.as_bytes(), &mut out);
        assert!(out.is_empty(), "{event}: {}", String::from_utf8_lossy(&out));
    };
    hook("user-prompt-submit", "", "");
    hook("post-tool-use", "Edit", "");
    assert_eq!(rig.daemon.lock().watches.len(), 1);
    assert_eq!(rig.daemon.lock().journal.cursor("s-1"), 0, "only a command seeds the cursor");
    hook("post-tool-use", "Bash", "ls");
    let seeded = rig.daemon.lock().journal.cursor("s-1");
    assert!(seeded >= 1);
    rig.say("after", "");
    hook("post-tool-use", "Bash", "git push");
    assert_eq!(rig.daemon.lock().journal.cursor("s-1"), seeded, "seeded once");
    hook("stop", "", "");
    client.stop().unwrap();
    serving.join().unwrap().unwrap();
}

#[test]
fn a_pin_finding_is_reported_once_per_repository_and_only_when_subscribed() {
    let (state, trees) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let scan = |subscribed: fn(&Path) -> bool| {
        let opts = Options { no_pins: false, pin_subscribed: subscribed, ..options() };
        let daemon = Daemon::new(state.path(), opts, Box::new(Fake::new())).unwrap();
        for name in ["one", "two"] {
            let dir = trees.path().join(name);
            checkout(&dir, "o", "r", name);
            write(
                &dir.join(".github/workflows/ci.yml"),
                "jobs:\n  t:\n    steps:\n      - uses: actions/checkout@v4\n",
            );
            let watch = parse_watch_spec(&[], &dir).unwrap();
            let _ =
                daemon.handle(&Request { op: Op::Watch, watch: Some(watch), ..Request::default() });
        }
        let at = now() + SignedDuration::from_secs(if subscribed(state.path()) { 700 } else { 0 });
        daemon.audit_pins(at);
        let events = daemon.lock().journal.since(0, 0);
        events.into_iter().map(|e| (e.target, e.title)).collect::<Vec<_>>()
    };
    assert_eq!(scan(|_| false), Vec::<(String, String)>::new());
    let title = ".github/workflows/ci.yml:4 uses actions/checkout@v4, which is not SHA-pinned";
    assert_eq!(scan(|_| true), [("o/r".to_owned(), title.to_owned())]);
}

#[test]
fn git_is_not_sent_into_a_tree_that_is_someone_elses() {
    // Whether a branch touches a workflow is a question for git, asked inside
    // the tree. Who owns the tree is settled before that.
    let (state, trees) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let dir = trees.path().join("planted");
    checkout(&dir, "attacker", "bait", "topic");
    write(&dir.join(".github/workflows/ci.yml"), "jobs:\n  t:\n    steps:\n      - uses: a/b@v1\n");
    let watch = parse_watch_spec(&[], &dir).unwrap();
    let refuse: fn(&Path) -> Result<Checkout, git::Error> =
        |dir| Err(git::Error::Foreign { root: dir.into(), path: dir.join(".git") });
    let opts = Options {
        no_pins: false,
        read_checkout: refuse,
        pin_subscribed: |dir| panic!("git was asked about {}", dir.display()),
        ..options()
    };
    let daemon = Daemon::new(state.path(), opts, Box::new(Fake::new())).unwrap();
    let _ = daemon.handle(&Request { op: Op::Watch, watch: Some(watch), ..Request::default() });
    daemon.audit_pins(now());
    assert_eq!(daemon.lock().journal.since(0, 0), Vec::<Event>::new());
}

#[test]
fn two_trees_on_one_pull_request_cost_one_poll() {
    let rig = rig();
    rig.fake.set(|c| c.open_pr = Some(7));
    for name in ["a", "b"] {
        rig.follow(&rig.tree(name, "topic"));
    }
    rig.daemon.round(now());
    assert_eq!(rig.fake.calls("get_pr"), 1);
    assert_eq!(rig.daemon.lock().targets.len(), 1);
    // And nothing more is asked until the target is due again.
    rig.daemon.round(now());
    assert_eq!(rig.fake.calls("get_pr"), 1);
}

#[test]
fn a_failed_lookup_does_not_forget_what_was_reported() {
    let rig = rig();
    let watch = rig.follow(&rig.tree("a", "topic"));
    rig.fake.set(|c| c.open_pr = Some(7));
    rig.daemon.round(now());
    rig.daemon.update_watch(&watch.id, |w| {
        w.number = 0;
        None
    });
    rig.daemon.retarget(now() + SignedDuration::from_secs(1));
    assert!(rig.daemon.lock().targets.contains_key("o/r#7"));
    let _ = rig.daemon.handle(&Request { op: Op::Unwatch, id: watch.id, ..Request::default() });
    rig.daemon.retarget(now() + SignedDuration::from_secs(10));
    assert!(rig.daemon.lock().targets.contains_key("o/r#7"));
    rig.daemon.retarget(now() + SignedDuration::from_secs(400));
    assert!(rig.daemon.lock().targets.is_empty());
}

#[test]
fn a_poke_looks_for_the_pull_request_of_a_tree_without_one() {
    let rig = rig();
    let watch = rig.follow(&rig.tree("a", "topic"));
    rig.daemon.retarget(now());
    rig.fake.set(|c| c.open_pr = Some(7));
    let poke = Request { op: Op::Poke, ..Request::default() };
    assert!(rig.daemon.handle(&poke).message.starts_with("1 target "));
    rig.daemon.retarget(now());
    assert_eq!(rig.daemon.lock().watches.get(&watch.id).unwrap().target(), "o/r#7");
}

#[test]
fn every_folder_of_a_checkout_is_one_watch() {
    let rig = rig();
    let dir = rig.tree("a", "topic");
    write(&dir.join("src/deep/x"), "");
    let (root, deep) = (rig.follow(&dir), rig.follow(&dir.join("src/deep")));
    assert_eq!((&deep.id, &deep.path), (&root.id, &root.path));
    assert_eq!(rig.daemon.lock().watches.iter().count(), 1);
}

#[test]
fn a_deleted_worktree_does_not_become_the_checkout_around_it() {
    let rig = rig();
    let _ = rig.tree("a", "main");
    let nested = rig.tree("a/.claude/worktrees/w", "w");
    let watch = rig.follow(&nested);
    fs::remove_dir_all(&nested).unwrap();
    rig.daemon.retarget(now());
    let watch = rig.daemon.lock().watches.get(&watch.id).unwrap().clone();
    assert_eq!(watch.branch, "");
    assert!(watch.note.ends_with("is gone"), "{}", watch.note);
}

#[test]
fn a_watch_on_a_tree_that_is_someone_elses_stops_naming_a_pull_request() {
    // A watch from before the owner of a checkout was looked at: it resolved
    // to the pull request a planted `.git` named, and was written down.
    let rig = rig();
    let watch = rig.follow(&rig.tree("a", "topic"));
    rig.fake.set(|c| c.open_pr = Some(7));
    rig.daemon.retarget(now());
    assert_eq!(rig.daemon.lock().watches.get(&watch.id).unwrap().target(), "o/r#7");

    // The same state under a daemon that looks: the tree is refused.
    let refuse: fn(&Path) -> Result<Checkout, git::Error> =
        |dir| Err(git::Error::Foreign { root: dir.into(), path: dir.join(".git") });
    let opts = Options { read_checkout: refuse, ..options() };
    let again = Daemon::new(rig.state.path(), opts, Box::new(rig.fake.clone())).unwrap();
    let polls = rig.fake.calls("get_pr");
    for round in 0..2 {
        again.round(now() + SignedDuration::from_secs(600 * round));
    }
    let state = again.lock();
    let kept = state.watches.get(&watch.id).unwrap();
    assert_eq!((kept.target().as_str(), kept.branch.as_str(), kept.number), ("", "", 0));
    assert!(kept.note.contains("belongs to another user"), "{}", kept.note);
    drop(state);
    // Nothing is polled for it, and the reason is said once.
    assert_eq!(rig.fake.calls("get_pr"), polls);
    let said = again.handle(&Request { op: Op::Events, all: true, ..Request::default() });
    let notes = said.events.iter().filter(|e| e.title.contains("belongs to another user")).count();
    assert_eq!(notes, 1, "{:?}", said.events);
}

#[test]
fn a_rate_limit_note_is_one_event_whatever_its_request_id() {
    let rig = rig();
    let _ = rig.follow(&rig.tree("a", "topic"));
    for (round, id) in ["AB:1", "CD:2"].into_iter().enumerate() {
        rig.fake.set(|c| c.open_pr_err = Some(format!("API rate limit, request ID {id}")));
        rig.daemon.retarget(now() + SignedDuration::from_secs(61 * i64::try_from(round).unwrap()));
    }
    assert_eq!(rig.fake.calls("find_open_pr"), 2);
    assert_eq!(rig.read(Request { all: true, ..Request::default() }).len(), 1);
}
