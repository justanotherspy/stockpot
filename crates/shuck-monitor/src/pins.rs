//! The per-tree workflow pin audit: what `shuck pins` finds, paced and reported
//! once per repository, and only on a branch that touches a workflow.

use std::{
    collections::BTreeSet,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use shuck_core::pins::{Finding, Status, audit, scan, workflow_files};

use crate::{
    child::answer,
    daemon::Daemon,
    event::{Event, Kind},
    sets::MAX_REMEMBERED,
    store::after,
    watch::{Watch, WatchKind},
};

/// How often one tree is audited.
const PIN_SCAN_INTERVAL: SignedDuration = SignedDuration::from_secs(10 * 60);

/// How long git may take to say whether a branch touches a workflow, all of
/// its commands together. Git waits for good on a pipe where it keeps a ref,
/// and an unpacked archive can hold one.
const GIT_LIMIT: Duration = Duration::from_secs(10);

/// The most of one answer from git that is read: the names of the files a
/// branch changed.
const GIT_ANSWER_LIMIT: u64 = 4 * 1024 * 1024;

/// Paces one working tree's audit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PinState {
    pub path: String,
    pub next_scan: Option<Timestamp>,
}

/// What was already said about one repository, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct RepoPinState {
    pub repo: String,
    pub reported: Vec<String>,
}

/// The repository a tree's findings are filed under, or its path while that is
/// not known.
pub(crate) fn pin_repo_key(w: &Watch) -> String {
    if w.owner.is_empty() || w.repo.is_empty() {
        w.path.clone()
    } else {
        format!("{}/{}", w.owner, w.repo)
    }
}

impl Daemon {
    /// Audits the watched trees that are due, reporting what is new.
    pub(crate) fn audit_pins(&self, now: Timestamp) {
        if self.opts.no_pins {
            return;
        }
        let trees: Vec<Watch> = {
            let mut state = self.lock();
            let due: Vec<Watch> = state
                .watches
                .iter()
                .filter(|w| w.kind == WatchKind::Tree)
                .filter(|w| {
                    let next = state.pins.get(&w.path).and_then(|p| p.next_scan);
                    next.is_none_or(|at| at <= now)
                })
                .cloned()
                .collect();
            // The deadline moves before anything can go wrong, so a tree with no
            // workflows costs one walk per interval like any other.
            for w in &due {
                let next_scan = Some(after(now, PIN_SCAN_INTERVAL));
                state.pins.insert(w.path.clone(), PinState { path: w.path.clone(), next_scan });
            }
            if !due.is_empty() {
                self.save_pins(&state);
            }
            drop(state);
            due
        };
        for watch in trees {
            if self.stopping() {
                return;
            }
            self.audit_tree(watch, now);
        }
    }

    // What is new is journalled and remembered under one lock.
    #[allow(clippy::significant_drop_tightening)]
    fn audit_tree(&self, mut watch: Watch, now: Timestamp) {
        let path = Path::new(&watch.path);
        // Whose tree it is comes first. The workflows of one that is someone
        // else's are not ours to read, and git is not sent into it either: its
        // `.git` is theirs, and not every git refuses one.
        let checkout = (self.opts.read_checkout)(path);
        if checkout.as_ref().is_err_and(crate::git::Error::is_foreign) {
            return;
        }
        if !(self.opts.pin_subscribed)(path) {
            return;
        }
        let Ok(files) = workflow_files(path) else { return };
        // The findings are addressed to the repository, so the watch has to claim
        // it before one exists, or a sibling worktree's claim would hide them.
        if (watch.owner.is_empty() || watch.repo.is_empty())
            && let Ok(checkout) = checkout
        {
            (watch.owner, watch.repo) = (checkout.owner, checkout.repo);
            self.update_watch(&watch.id, |cur| {
                (cur.owner, cur.repo) = (watch.owner.clone(), watch.repo.clone());
                None
            });
        }
        let repo = pin_repo_key(&watch);
        let resolver = self.opts.pin_resolver.as_ref().map(|make| make());
        let report = audit(&scan(&files), resolver.as_deref());

        let mut state = self.lock();
        let trees = state.watches.iter().filter(|w| pin_repo_key(w) == repo).count();
        let previous = state.pin_repos.get(&repo).map_or_default(|r| r.reported.clone());
        let mut seen: BTreeSet<String> = previous.iter().cloned().collect();
        let (mut current, mut events) = (Vec::new(), Vec::new());
        for f in &report.findings {
            if !matches!(f.status, Status::Unpinned | Status::Stale) {
                continue;
            }
            let key = format!("{repo}:{}:{}:{}", f.usage.file, f.usage.line, f.usage.raw);
            if seen.insert(key.clone()) {
                events.push(pin_event(&repo, f, now));
            }
            current.push(key);
        }
        let reported =
            remember_pins(&previous, &current, trees.max(1).saturating_mul(MAX_REMEMBERED));
        self.publish(&mut state, events);
        if reported != previous {
            state.pin_repos.insert(repo.clone(), RepoPinState { repo, reported });
            self.save_pin_repos(&state);
        }
    }
}

/// Reconciles a repository's reported set with the audit that just ran: what it
/// confirmed moves to the end and only the newest `budget` survive, so a live
/// finding is never the one evicted.
fn remember_pins(previous: &[String], current: &[String], budget: usize) -> Vec<String> {
    let confirmed: BTreeSet<&String> = current.iter().collect();
    let budget = budget.max(MAX_REMEMBERED).max(confirmed.len());
    let mut out: Vec<String> =
        previous.iter().filter(|k| !confirmed.contains(k)).cloned().collect();
    for key in current {
        if !out.contains(key) {
            out.push(key.clone());
        }
    }
    out.drain(..out.len().saturating_sub(budget));
    out
}

fn pin_event(repo: &str, f: &Finding, now: Timestamp) -> Event {
    let at = format!("{}:{}", f.usage.file, f.usage.line);
    let title = if f.status == Status::Stale {
        format!("{at} pins {}, but {} is newer", f.usage.comment, f.latest)
    } else {
        format!("{at} uses {}, which is not SHA-pinned", f.usage.raw)
    };
    let mut body = Vec::new();
    if !f.note.is_empty() {
        body.push(f.note.clone());
    }
    if !f.pin_line.is_empty() {
        body.push(format!("Replace the reference with:\n  uses: {}", f.pin_line));
    }
    Event { body: body.join("\n"), ..Event::new(now, Kind::PinsStale, repo, title) }
}

/// Whether a tree's branch changes a workflow or action file against the
/// default branch.
///
/// A pin is worth interrupting for only when the work at hand touches it, so
/// anything unclear is a no, and so is a tree git does not answer for within
/// `GIT_LIMIT`.
#[must_use]
pub fn branch_touches_workflows(dir: &Path) -> bool {
    touches_workflows(dir, GIT_LIMIT)
}

fn touches_workflows(dir: &Path, limit: Duration) -> bool {
    let start = Instant::now();
    let git = |args: &[&str]| -> Option<String> {
        // One limit for the whole question: a tree that keeps git waiting
        // costs the round that long once, not once a command.
        let left = limit.checked_sub(start.elapsed())?;
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(dir)
            // The checkout may be an archive somebody else packed: nothing
            // its configuration names is run, and nothing is fetched.
            .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"])
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_TERMINAL_PROMPT", "0");
        answer(&mut command, left, GIT_ANSWER_LIMIT)
    };
    let bases = ["origin/HEAD", "origin/main", "origin/master"];
    let Some(base) = bases.iter().find(|b| git(&["rev-parse", "--verify", "--quiet", b]).is_some())
    else {
        return false;
    };
    git(&["diff", "--no-ext-diff", "--no-textconv", "--name-only", &format!("{base}...HEAD")])
        .is_some_and(|files| files.lines().any(is_workflow_file))
}

fn is_workflow_file(file: &str) -> bool {
    let (dir, name) = file.rsplit_once('/').unwrap_or(("", file));
    let yaml = Path::new(name).extension().is_some_and(|e| e == "yml" || e == "yaml");
    yaml && (dir == ".github/workflows" || matches!(name, "action.yml" | "action.yaml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_workflow_and_action_files_subscribe_a_branch() {
        for yes in [".github/workflows/ci.yml", "action.yaml", ".github/actions/x/action.yml"] {
            assert!(is_workflow_file(yes), "{yes}");
        }
        for no in ["src/main.rs", ".github/dependabot.yml", ".github/workflows/README.md"] {
            assert!(!is_workflow_file(no), "{no}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_tree_that_keeps_git_waiting_is_given_up_on_at_the_limit() {
        // git opens HEAD whatever it is, and a pipe nobody writes to never
        // opens: without a limit this is where the round thread stayed.
        let tmp = tempfile::tempdir().unwrap();
        crate::testing::checkout(tmp.path(), "o", "r", "topic");
        let head = tmp.path().join(".git/HEAD");
        std::fs::remove_file(&head).unwrap();
        let made = Command::new("mkfifo").arg(&head).status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }
        let start = Instant::now();
        assert!(!touches_workflows(tmp.path(), Duration::from_millis(500)));
        assert!(start.elapsed() < Duration::from_secs(30), "{:?}", start.elapsed());
    }

    #[test]
    fn a_live_finding_is_never_the_one_forgotten() {
        let old: Vec<String> = (0..MAX_REMEMBERED).map(|i| format!("k{i}")).collect();
        let kept = remember_pins(&old, &["k0".into(), "new".into()], 1);
        assert_eq!(kept.len(), MAX_REMEMBERED);
        assert_eq!(kept[kept.len() - 2..], ["k0", "new"]);
        assert!(!kept.contains(&"k1".to_owned()));
    }
}
