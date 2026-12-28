//! The on-disk cache, in a directory of its own. One test, because the
//! directory is chosen by an environment variable of the whole process: it is
//! set by running this same test again in a child.

// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    fs,
    process::Command,
    time::{Duration, SystemTime},
};

use shuck_core::model::{ActionTag, Pr, Report};
use shuck_gh::cache;

const DIR: &str = "STOCKPOT_CACHE_DIR";

#[test]
fn entries_round_trip_age_out_and_stay_inside() {
    let Ok(base) = std::env::var(DIR) else {
        let tmp = tempfile::tempdir().unwrap();
        let ok = Command::new(std::env::current_exe().unwrap())
            .env(DIR, tmp.path().join("cache"))
            .status()
            .unwrap();
        assert!(ok.success());
        return;
    };
    assert_eq!(cache::base().unwrap().to_str(), Some(base.as_str()));

    let mut r = Report {
        pr: Pr { owner: "o".into(), repo: "r".into(), number: 3, ..Pr::default() },
        ..Report::default()
    };
    assert_eq!(cache::load("o", "r", 3).unwrap(), None);
    r.pr.head_sha = "abc".into();
    cache::save(&r).unwrap();
    assert_eq!(cache::load("o", "r", 3).unwrap(), Some(r));
    let entry = cache::dir("o", "r", 3).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&entry), mode(&entry.join("cache.json"))), (0o700, 0o600));
    }
    fs::write(entry.join("cache.json"), "{broken").unwrap();
    assert_eq!(cache::load("o", "r", 3).unwrap(), None, "a corrupt entry is a miss");

    assert_eq!(cache::load_job_log("o", "r", 3, 7, 1).unwrap(), None);
    cache::save_job_log("o", "r", 3, 7, 1, "log\n").unwrap();
    assert_eq!(cache::load_job_log("o", "r", 3, 7, 1).unwrap().as_deref(), Some("log\n"));
    assert!(cache::job_log_path("o", "r", 3, 7, 1).unwrap().ends_with("cache/o/r/3/logs/7-1.log"));

    // A log is replaced, never rewritten in place: whoever holds the old one
    // (a reader in the middle of it, here a second name for it) keeps it
    // whole, and nothing but the log is left in the directory.
    let log = cache::job_log_path("o", "r", 3, 7, 1).unwrap();
    let held = std::path::Path::new(&base).join("held.log");
    fs::hard_link(&log, &held).unwrap();
    cache::save_job_log("o", "r", 3, 7, 1, "a longer log\n").unwrap();
    assert_eq!(fs::read_to_string(&held).unwrap(), "log\n");
    assert_eq!(cache::load_job_log("o", "r", 3, 7, 1).unwrap().as_deref(), Some("a longer log\n"));
    cache::save_job_log("o", "r", 3, 7, 1, "log\n").unwrap();
    let left: Vec<_> = fs::read_dir(log.parent().unwrap()).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "{left:?}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(fs::metadata(&log).unwrap().permissions().mode() & 0o777, 0o600);
    }
    fs::remove_file(&held).unwrap();

    let tags = [ActionTag { name: "v1".into(), sha: "s".into() }];
    cache::save_action_tags("a", "b", "head", &tags).unwrap();
    let hit = cache::load_action_tags("a", "b").unwrap().unwrap();
    assert_eq!((hit.tags.as_slice(), hit.default_sha.as_str()), (&tags[..], "head"));

    cache::save_security_report("o", "r", "open", &"report", "head").unwrap();
    assert!(cache::load_security_report::<String>("o", "r", "open").unwrap().is_some());
    assert!(cache::load_security_report::<String>("o", "r", "all").unwrap().is_none());

    for bad in ["..", "a/b", "", "a\\b", "a\0", "x..y"] {
        assert!(cache::dir(bad, "r", 1).is_err(), "{bad:?}");
        assert!(cache::action_dir("o", bad).is_err(), "{bad:?}");
    }

    // An entry is as old as its newest file, logs included.
    let age = |p: std::path::PathBuf, hours: u64| {
        let old = SystemTime::now() - Duration::from_secs(hours * 3600);
        fs::File::options().write(true).open(p).unwrap().set_modified(old).unwrap();
    };
    age(entry.join("cache.json"), 25);
    cache::purge(Duration::from_secs(3600), "").unwrap();
    assert!(entry.exists(), "a fresh log keeps the entry");
    age(entry.join("logs/7-1.log"), 2);
    cache::purge(Duration::from_secs(3600), "").unwrap();
    assert!(entry.exists(), "an event can name a log for a day");
    age(entry.join("logs/7-1.log"), 25);
    cache::purge(Duration::from_secs(3600), &entry).unwrap();
    assert!(entry.exists(), "the current target is kept");
    age(cache::action_dir("a", "b").unwrap().join("tags.json"), 2);
    cache::purge(Duration::from_secs(3600), "").unwrap();
    assert!(!entry.exists());
    assert!(!cache::action_dir("a", "b").unwrap().exists());
    assert!(cache::security_dir("o", "r").unwrap().exists(), "a fresh entry stays");
}
