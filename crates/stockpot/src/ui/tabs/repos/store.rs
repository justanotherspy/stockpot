//! What the Repos tab knows about the owner's repositories, shared by its
//! pages. It is read in the background, a repository at a time, and each
//! one is taken in as it arrives; what was read the last time is kept in a
//! file and shown first.
//!
//! The kit's `Task` hands over one value when the work is done. This reads
//! many and shows each as it comes, so it has a channel of its own.

use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use shuck_gh::{repos::valid_name, target};
use skim::{
    load::{Session, Wants},
    model::{CiState, Repo},
};

use super::common::{Trouble, open};
use crate::ui::{
    kit::text::{ago, plain},
    view::Tone,
};

/// The store, as the pages of the tab hold it.
pub(super) type Shared = Rc<RefCell<Store>>;

/// How long a reading stands before coming back to the tab reads again.
const FRESH: Duration = Duration::from_secs(600);
/// How old the kept reading may be before the screen reads by itself when it
/// starts. A whole reading is some twenty requests a repository, so a screen
/// that is opened often does not spend them every time: the tab's mark comes
/// from the kept reading until the tab is opened.
const AT_START: Duration = Duration::from_secs(3600);
/// How many repositories are read at once.
const WORKERS: usize = 4;
/// The file the last reading is kept in.
const KEPT: &str = "repos.json";
/// The file that says whose repositories to list, when someone said.
const WHOSE: &str = "repos-whose";

/// The last reading, as it is kept.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// When it was read, in seconds since 1970.
    at: i64,
    repos: Vec<Repo>,
}

/// What the reader says as it goes.
enum News {
    /// The repositories it will read, as `owner/name`.
    Names(Vec<String>),
    /// One of them, read.
    Repo(Box<Repo>),
    /// One of them, and why it could not be read.
    Failed(String, String),
    /// Why nothing can be read.
    Trouble(Trouble),
    /// That was all.
    Done,
}

/// The repositories, and where the reading stands.
#[derive(Default)]
pub(super) struct Store {
    dir: Option<PathBuf>,
    /// The repositories known, the ones that need their owner first.
    pub repos: Vec<Repo>,
    /// The ones that could not be read, and why.
    pub failed: Vec<(String, String)>,
    /// Why nothing was read, when nothing was.
    pub trouble: Option<Trouble>,
    /// Whose repositories to list, when someone said: an owner, or
    /// repositories as `OWNER/NAME`.
    pub whose: String,
    /// The ones read since the screen started.
    fresh: BTreeSet<String>,
    /// The ones still being read.
    waiting: BTreeSet<String>,
    /// How old the kept reading was when the screen started.
    kept_age: Option<Duration>,
    started: Option<Instant>,
    coming: Option<Receiver<News>>,
    read: Option<Instant>,
    /// Whether it reads GitHub at all. A store that was handed its
    /// repositories does not, whatever asks it to.
    reads: bool,
    /// Goes up with every change, so that a page knows to lay its rows out again.
    pub version: u64,
}

fn now_seconds() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl Store {
    /// A store that keeps its reading under `dir`, with what is kept there.
    pub(super) fn new(dir: Option<PathBuf>) -> Self {
        let mut store = Self { started: Some(Instant::now()), reads: true, ..Self::default() };
        if let Some(dir) = &dir {
            let kept: Option<Kept> = fs::read_to_string(dir.join(KEPT))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok());
            if let Some(kept) = kept {
                let age = now_seconds().saturating_sub(kept.at);
                store.kept_age = Some(Duration::from_secs(u64::try_from(age).unwrap_or(0)));
                store.repos = kept.repos;
            }
            store.whose =
                fs::read_to_string(dir.join(WHOSE)).map_or_default(|text| plain(text.trim()));
        }
        store.dir = dir;
        store.sort();
        store
    }

    /// A store that holds `repos` and reads nothing: for a page that is
    /// handed what it shows.
    #[cfg(test)]
    pub(super) fn with(repos: Vec<Repo>) -> Self {
        let fresh = repos.iter().map(Repo::slug).collect();
        let mut store = Self { repos, fresh, read: Some(Instant::now()), ..Self::default() };
        store.sort();
        store
    }

    /// The store behind a handle the pages can share.
    pub(super) fn shared(self) -> Shared {
        Rc::new(RefCell::new(self))
    }

    fn sort(&mut self) {
        self.repos.sort_by(|a, b| b.need().cmp(&a.need()).then_with(|| a.slug().cmp(&b.slug())));
    }

    /// Whether a reading is under way.
    pub(super) const fn loading(&self) -> bool {
        self.coming.is_some()
    }

    /// How many repositories are still to be read.
    // `BTreeSet::len` is a const fn on nightly only, and the code builds on stable.
    #[allow(clippy::missing_const_for_fn)]
    pub(super) fn left(&self) -> usize {
        self.waiting.len()
    }

    /// The names still being read that nothing is known about yet.
    pub(super) fn unknown(&self) -> Vec<&str> {
        self.waiting
            .iter()
            .filter(|slug| !self.repos.iter().any(|r| &r.slug() == *slug))
            .map(String::as_str)
            .collect()
    }

    /// Whether `repo` was read since the screen started. One that was not
    /// comes from the kept reading.
    pub(super) fn is_fresh(&self, repo: &Repo) -> bool {
        self.fresh.contains(&repo.slug())
    }

    /// How old the kept reading is, while anything shown still comes from it.
    pub(super) fn kept_age(&self) -> Option<Duration> {
        let stale = self.repos.iter().any(|repo| !self.is_fresh(repo));
        let since = self.started.map_or(Duration::ZERO, |at| at.elapsed());
        self.kept_age.filter(|_| stale).map(|age| age.saturating_add(since))
    }

    /// How old what is shown is: since the last reading, or since the kept
    /// one was written when nothing was read yet.
    fn age(&self) -> Option<Duration> {
        let since = self.started.map_or(Duration::ZERO, |at| at.elapsed());
        match (self.read, self.kept_age) {
            (Some(at), _) => Some(at.elapsed()),
            (None, Some(kept)) => Some(kept.saturating_add(since)),
            (None, None) => None,
        }
    }

    /// Where the reading stands, in a few words for the top of a page.
    pub(super) fn status(&self, offline: bool) -> String {
        let mut said = Vec::new();
        if self.loading() {
            said.push(match self.left() {
                0 => "reading".to_owned(),
                left => format!("reading, {left} to go"),
            });
        }
        if let Some(age) = self.kept_age() {
            said.push(format!("kept from {} ago", ago(age.as_secs())));
        }
        if offline {
            said.push("offline".to_owned());
        }
        if !self.failed.is_empty() {
            said.push(format!("{} could not be read", self.failed.len()));
        }
        said.join(", ")
    }

    /// The repository named `slug`.
    pub(super) fn repo(&self, slug: &str) -> Option<&Repo> {
        self.repos.iter().find(|repo| repo.slug() == slug)
    }

    /// The tab's mark: updates that are ready plus default branches whose
    /// checks fail.
    pub(super) fn badge(&self) -> Option<(String, Tone)> {
        let ready: usize = self.repos.iter().map(Repo::ready_updates).sum();
        let failing = self.repos.iter().filter(|r| r.ci.state == CiState::Failing).count();
        let tone = if failing > 0 { Tone::Bad } else { Tone::Warn };
        let both = ready.saturating_add(failing);
        (both > 0).then(|| (both.to_string(), tone))
    }

    /// Says whose repositories to list from now on, and keeps it.
    pub(super) fn set_whose(&mut self, text: &str) {
        self.whose = plain(text.trim());
        if let Some(dir) = &self.dir {
            // A choice that cannot be kept still holds until the screen closes.
            let _ = skim::keep::write(&dir.join(WHOSE), &format!("{}\n", self.whose));
        }
        // A reading under way was for somebody else's list: it is let go, so
        // that the next look starts one for this list. Its reader stops when
        // it finds nobody listening.
        self.coming = None;
        self.waiting.clear();
        self.failed.clear();
        self.trouble = None;
        self.read = None;
        self.version = self.version.saturating_add(1);
    }

    /// Starts a reading, unless one is under way, the last one is recent
    /// enough (and `force` does not insist), or the network is off limits.
    /// `dir` is where the screen was started: its checkout says whose
    /// repositories to list when nobody did.
    pub(super) fn look(&mut self, dir: &Path, offline: bool, force: bool) {
        if offline {
            if self.repos.is_empty() {
                self.trouble = Some(Trouble::Offline);
            }
            return;
        }
        let recent = self.age().is_some_and(|age| age < FRESH);
        if !self.reads || self.loading() || (recent && !force) {
            return;
        }
        let (tell, coming) = mpsc::channel();
        let (dir, whose) = (dir.to_owned(), self.whose.clone());
        std::thread::spawn(move || read(&dir, &whose, &tell));
        self.coming = Some(coming);
        self.failed.clear();
        self.version = self.version.saturating_add(1);
    }

    /// The look the screen takes when it starts, before the tab was opened:
    /// only when nothing is kept, or what is kept is older than an hour.
    pub(super) fn look_at_start(&mut self, dir: &Path, offline: bool) {
        if self.age().is_none_or(|age| age >= AT_START) {
            self.look(dir, offline, false);
        }
    }

    /// Takes in what the reader has sent so far. Whether anything changed.
    pub(super) fn poll(&mut self) -> bool {
        let mut changed = false;
        loop {
            let news = match self.coming.as_ref().map(Receiver::try_recv) {
                Some(Ok(news)) => news,
                // The reader is gone: it said all it had to say.
                Some(Err(TryRecvError::Disconnected)) => News::Done,
                Some(Err(TryRecvError::Empty)) | None => break,
            };
            changed = true;
            match news {
                News::Names(names) => {
                    self.trouble = None;
                    // What is no longer listed is gone: archived, moved, deleted.
                    self.repos.retain(|repo| names.contains(&repo.slug()));
                    self.waiting = names.into_iter().collect();
                }
                News::Repo(repo) => {
                    let slug = repo.slug();
                    self.waiting.remove(&slug);
                    self.fresh.insert(slug.clone());
                    self.repos.retain(|known| known.slug() != slug);
                    self.repos.push(*repo);
                    self.sort();
                }
                News::Failed(slug, why) => {
                    self.waiting.remove(&slug);
                    self.failed.push((slug, why));
                }
                News::Trouble(trouble) => self.trouble = Some(trouble),
                News::Done => {
                    self.coming = None;
                    self.waiting.clear();
                    self.read = Some(Instant::now());
                    if self.trouble.is_none() {
                        self.keep();
                    }
                }
            }
        }
        if changed {
            self.version = self.version.saturating_add(1);
        }
        changed
    }

    /// Writes the reading down for the next time the screen starts.
    fn keep(&self) {
        let Some(dir) = &self.dir else { return };
        let kept = Kept { at: now_seconds(), repos: self.repos.clone() };
        if let Ok(text) = serde_json::to_string(&kept) {
            // Not being able to keep it costs the next start a blank list, no more.
            let _ = skim::keep::write(&dir.join(KEPT), &text);
        }
    }
}

/// The repositories `whose` names: `OWNER/NAME` for one, a bare word for
/// every repository of that owner. With nothing said, the owner of the
/// checkout in `dir`.
fn names(session: &Session, dir: &Path, whose: &str) -> Result<Vec<(String, String)>, Trouble> {
    let words: Vec<&str> =
        whose.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    let owners: Vec<String> = if words.is_empty() {
        let (owner, _, _) = target::local_repo(dir).map_err(|_| Trouble::NoOwner)?;
        vec![owner]
    } else {
        words.iter().filter(|w| !w.contains('/')).map(|w| (*w).to_owned()).collect()
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for word in words.iter().filter(|w| w.contains('/')) {
        match word.split_once('/') {
            Some((owner, name)) if valid_name(owner) && valid_name(name) => {
                out.push((owner.to_owned(), name.to_owned()));
            }
            _ => return Err(Trouble::Other(format!("{} is not OWNER/NAME", plain(word)))),
        }
    }
    for owner in owners {
        if !valid_name(&owner) {
            return Err(Trouble::Other(format!("{} is not an owner's name", plain(&owner))));
        }
        let listed = session.repos(&owner).map_err(|e| Trouble::of(&e))?;
        out.extend(listed.into_iter().map(|repo| (repo.owner, repo.name)));
    }
    out.dedup();
    Ok(out)
}

/// The reader: every repository, a few at a time, each sent as it is read.
fn read(dir: &Path, whose: &str, tell: &Sender<News>) {
    // Nobody listening any more is no failure: the screen was closed.
    let say = |news: News| drop(tell.send(news));
    let listed = open().and_then(|session| names(&session, dir, whose).map(|n| (session, n)));
    let (session, names) = match listed {
        Ok(found) => found,
        Err(trouble) => {
            say(News::Trouble(trouble));
            say(News::Done);
            return;
        }
    };
    say(News::Names(names.iter().map(|(owner, name)| format!("{owner}/{name}")).collect()));
    let next = AtomicUsize::new(0);
    // Set once nobody listens: the list was changed, or the screen closed.
    let alone = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..WORKERS.min(names.len()) {
            scope.spawn(|| {
                while !alone.load(Ordering::Relaxed)
                    && let Some((owner, name)) = names.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let news = match session.repo(owner, name, Wants::ALL) {
                        Ok(repo) => News::Repo(Box::new(repo)),
                        Err(e) => News::Failed(format!("{owner}/{name}"), Trouble::of(&e).line()),
                    };
                    if tell.send(news).is_err() {
                        alone.store(true, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    say(News::Done);
}

#[cfg(test)]
pub(super) mod tests {
    use skim::model::{Ci, Kind, PullSummary, Readiness, Ready, Update};

    use super::*;

    /// A commit id made of one character.
    pub(crate) fn sha(c: char) -> String {
        c.to_string().repeat(40)
    }

    /// One of Renovate's pull requests.
    pub(crate) fn update(number: u64, title: &str, state: Readiness, why: &str) -> PullSummary {
        PullSummary {
            number,
            title: title.to_owned(),
            author: "renovate[bot]".to_owned(),
            head_ref: format!("renovate/{number}"),
            head_sha: sha('a'),
            base_ref: "main".to_owned(),
            additions: 3,
            deletions: 1,
            changed_files: 1,
            readiness: Ready { state, why: why.to_owned(), ..Ready::default() },
            update: Some(Update { kind: Kind::Patch, major: false, change: "1.0 to 1.1".into() }),
            ..PullSummary::default()
        }
    }

    /// A repository with checks in `ci` and these updates.
    pub(crate) fn repo(name: &str, ci: CiState, updates: Vec<PullSummary>) -> Repo {
        Repo {
            owner: "o".to_owned(),
            name: name.to_owned(),
            default_branch: "main".to_owned(),
            admin: true,
            merge_methods: vec!["squash".to_owned()],
            ci: Ci { state: ci, ..Ci::default() },
            updates,
            ..Repo::default()
        }
    }

    #[test]
    fn the_repositories_that_need_their_owner_come_first() {
        let store = Store::with(vec![
            repo("quiet", CiState::Passing, vec![]),
            repo("ready", CiState::Passing, vec![update(1, "u", Readiness::Ready, "ok")]),
            repo("broken", CiState::Failing, vec![]),
        ]);
        let order: Vec<&str> = store.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(order, ["broken", "ready", "quiet"]);
        // One ready update and one failing default branch.
        assert_eq!(store.badge(), Some(("2".to_owned(), Tone::Bad)));
        let calm = Store::with(vec![repo("quiet", CiState::Passing, vec![])]);
        assert_eq!(calm.badge(), None);
        let waiting = Store::with(vec![repo(
            "r",
            CiState::Passing,
            vec![update(1, "u", Readiness::Ready, "ok"), update(2, "v", Readiness::Held, "held")],
        )]);
        assert_eq!(waiting.badge(), Some(("1".to_owned(), Tone::Warn)));
    }

    #[test]
    fn offline_never_starts_a_reading() {
        let mut store = Store::new(None);
        store.look(Path::new("/nowhere"), true, true);
        assert!(!store.loading());
        assert_eq!(store.trouble, Some(Trouble::Offline));
        // With something kept there is something to show, and no trouble.
        let mut kept = Store::with(vec![repo("r", CiState::Passing, vec![])]);
        kept.look(Path::new("/nowhere"), true, true);
        assert!(!kept.loading() && kept.trouble.is_none());
    }

    #[test]
    fn news_is_taken_in_a_repository_at_a_time_and_kept_for_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::new(Some(dir.path().to_owned()));
        assert!(store.repos.is_empty() && store.kept_age().is_none());
        let (tell, coming) = mpsc::channel();
        store.coming = Some(coming);
        tell.send(News::Names(vec!["o/a".into(), "o/b".into(), "o/c".into()])).unwrap();
        tell.send(News::Repo(Box::new(repo("b", CiState::Failing, vec![])))).unwrap();
        assert!(store.poll());
        assert!(store.loading());
        assert_eq!(store.left(), 2);
        assert_eq!(store.unknown(), ["o/a", "o/c"]);
        assert_eq!(store.repos.len(), 1);
        assert!(!store.poll(), "nothing new, nothing changed");
        tell.send(News::Failed("o/c".into(), "403: no".into())).unwrap();
        tell.send(News::Repo(Box::new(repo("a", CiState::Passing, vec![])))).unwrap();
        tell.send(News::Done).unwrap();
        assert!(store.poll());
        assert!(!store.loading());
        assert_eq!(store.failed, [("o/c".to_owned(), "403: no".to_owned())]);

        // The next start shows what was read, marked as kept.
        let mut again = Store::new(Some(dir.path().to_owned()));
        let names: Vec<&str> = again.repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["b", "a"]);
        assert!(again.kept_age().is_some());
        assert!(!again.is_fresh(&again.repos[0]));
        // A repository that is no longer listed goes when the new list is in.
        let (tell, coming) = mpsc::channel();
        again.coming = Some(coming);
        tell.send(News::Names(vec!["o/a".into()])).unwrap();
        drop(tell);
        assert!(again.poll());
        assert_eq!(again.repos.len(), 1);
        assert!(!again.loading(), "a reader that went away is done");
    }

    #[test]
    fn whose_repositories_is_kept_and_a_kept_file_that_is_broken_is_no_reading() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(KEPT), "{ not json").unwrap();
        let mut store = Store::new(Some(dir.path().to_owned()));
        assert_eq!(store.repos, Vec::<Repo>::new());
        store.set_whose("  someone o/r \u{1b}[2J ");
        assert_eq!(Store::new(Some(dir.path().to_owned())).whose, "someone o/r [2J");
    }

    #[test]
    fn a_new_list_lets_go_of_the_reading_that_was_under_way() {
        let mut store = Store::with(vec![repo("a", CiState::Passing, Vec::new())]);
        let (tell, coming) = mpsc::channel();
        store.coming = Some(coming);
        tell.send(News::Names(vec!["o/a".into(), "o/b".into()])).unwrap();
        store.poll();
        store.failed.push(("o/c".into(), "404".into()));
        assert!(store.loading() && store.left() == 2);

        store.set_whose("o/a");
        // Nothing of the old reading is waited for, so the next look can
        // start one for the new list, and its reader finds nobody listening.
        assert!(!store.loading() && store.left() == 0 && store.failed.is_empty());
        assert!(store.age().is_none(), "what is shown is not the new list's reading");
        assert!(tell.send(News::Done).is_err());
    }
}
