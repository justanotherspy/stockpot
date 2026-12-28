//! The Go tests for the pin audit: scanning, collecting files, and judging.
// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

use std::{cell::RefCell, collections::BTreeMap, fs, path::Path};

use shuck_core::{
    Error, action,
    model::ActionTag,
    pins::{self, Finding, Resolver, Status, UseKind},
};

const SHA420: &str = "1111111111111111111111111111111111111111";
const SHA422: &str = "2222222222222222222222222222222222222222";
const SHA500: &str = "3333333333333333333333333333333333333333";
const MOVED: &str = "4444444444444444444444444444444444444444";

fn files(list: &[(&str, &str)]) -> BTreeMap<String, Vec<u8>> {
    list.iter().map(|(n, c)| ((*n).to_owned(), c.as_bytes().to_vec())).collect()
}

/// `line kind raw | comment` for every use.
fn scanned(yaml: &str) -> Vec<String> {
    pins::scan(&files(&[("w.yml", yaml)]))
        .iter()
        .map(|u| format!("{} {} {} | {}", u.line, u.kind.as_str(), u.raw, u.comment))
        .collect()
}

#[test]
fn scan_table() {
    let ci = "name: CI
on: [push]
jobs:
  build:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@11bd71901bbe5b1630ceea73d27597364c9af683 # v4.2.2
      - uses: actions/setup-go@v5
        with:
          go-version: \"1.26\"
      - name: Test
        run: make test
  codeql:
    runs-on: ubuntu-latest
    steps:
      - uses: github/codeql-action/init@v3
";
    let table: &[(&str, &[&str])] = &[
        (
            ci,
            &[
                "7 remote actions/checkout@11bd71901bbe5b1630ceea73d27597364c9af683 | v4.2.2",
                "8 remote actions/setup-go@v5 | ",
                "16 remote github/codeql-action/init@v3 | ",
            ],
        ),
        (
            "runs:\n  steps:\n    - uses: actions/cache@v4\n    - uses: ./nested\n",
            &["3 remote actions/cache@v4 | ", "4 local ./nested | "],
        ),
        (
            "jobs:\n  d:\n    uses: ./.github/workflows/d.yml\n  s:\n    uses: octo/org/.github/workflows/s.yml@main\n",
            &[
                "3 local ./.github/workflows/d.yml | ",
                "5 remote octo/org/.github/workflows/s.yml@main | ",
            ],
        ),
        (
            "steps:\n  - uses: docker://alpine:3.20\n  - uses: actions/checkout\n",
            &["2 docker docker://alpine:3.20 | ", "3 remote actions/checkout | "],
        ),
        ("steps:\n  - uses:\n      - a\n      - b\n  - uses:\n  - uses: {}\n", &[]),
        (
            "steps:\n  - run: uses\n  - name: uses\n    with:\n      script: \"uses: actions/checkout@v4\"\n",
            &[],
        ),
        (
            "steps:\n  - uses: actions/checkout@v4\n---\nsteps:\n  - uses: actions/cache@v3\n",
            &["2 remote actions/checkout@v4 | ", "5 remote actions/cache@v3 | "],
        ),
        (
            "steps:\n  - uses: a/b@v1 #    v1.2.3 pinned by shuck\n  - uses: a/c@v1 # not-a-version\n",
            &["2 remote a/b@v1 | v1.2.3 pinned by shuck", "3 remote a/c@v1 | not-a-version"],
        ),
        (
            "steps:\n  - uses: \"a/b@v1\" # quoted\n  - uses: 'a/c@v1'   # single\n  - {uses: a/d@v1} # flow\n  - uses: a/e#f@v1\n  - uses: # above\n      a/g@v1\n",
            &[
                "2 remote a/b@v1 | quoted",
                "3 remote a/c@v1 | single",
                "4 remote a/d@v1 | ",
                "5 remote a/e#f@v1 | ",
                "6 remote a/g@v1 | above",
            ],
        ),
        (
            // A closing bracket level with its key is common in workflows.
            "jobs:\n  t:\n    strategy:\n      matrix:\n        os: [\n          a, b,\n        ]\n    steps:\n      - uses: a/b@v1 # v1.0.0\n",
            &["9 remote a/b@v1 | v1.0.0"],
        ),
        ("a:\n  - name: \"one\n  two\"\n    uses: a/b@v1\n", &["4 remote a/b@v1 | "]),
        ("", &[]),
        ("# only a comment\n", &[]),
        ("a: &x\n  uses: a/b@v1\nb: *x\n", &["2 remote a/b@v1 | "]),
    ];
    for (yaml, want) in table {
        assert_eq!(&scanned(yaml), want, "{yaml}");
    }
}

#[test]
fn a_broken_document_keeps_the_earlier_ones() {
    let uses = pins::scan(&files(&[(
        "m.yml",
        "steps:\n  - uses: actions/checkout@v4\n---\n- [unclosed\n",
    )]));
    assert_eq!(uses.len(), 2);
    assert_eq!((uses[0].kind, uses[0].line), (UseKind::Invalid, 1));
    assert!(uses[0].err.starts_with("parse m.yml: yaml: line "), "{}", uses[0].err);
    assert_eq!((uses[1].slug.as_str(), uses[1].reference.as_str()), ("actions/checkout", "v4"));

    let uses = pins::scan(&files(&[("b.yml", "jobs:\n  build:\n   - [unclosed\n")]));
    assert_eq!(uses.iter().map(|u| u.kind).collect::<Vec<_>>(), [UseKind::Invalid]);
}

#[test]
fn is_sha_table() {
    for (r, want) in [
        ("a".repeat(40), true),
        ("0".repeat(64), true),
        ("A".repeat(40), false),
        ("a".repeat(39), false),
        ("g".repeat(40), false),
        ("v4.2.2".to_owned(), false),
        (String::new(), false),
    ] {
        assert_eq!(pins::is_sha(&r), want, "{r}");
    }
}

fn write(root: &Path, list: &[(&str, &str)]) {
    for (rel, content) in list {
        let full = root.join(rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, content).unwrap();
    }
}

#[test]
fn workflow_files_reads_only_what_github_reads() {
    let dir = tempfile::tempdir().unwrap();
    let big = "x".repeat((1 << 20) + 1);
    write(
        dir.path(),
        &[
            (".github/workflows/ci.yml", "a"),
            (".github/workflows/release.yaml", "b"),
            (".github/workflows/notes.md", "c"),
            (".github/workflows/big.yml", &big),
            (".github/workflows/nested/deep.yml", "d"),
            (".github/workflows/sub.yml/keep.txt", "x"),
            ("action.yml", "e"),
            (".github/actions/setup/action.yml", "f"),
            (".github/actions/other/action.yaml", "g"),
            (".github/actions/other/helper.yml", "h"),
            (".github/actions/deep/sub/action.yml", "i"),
        ],
    );
    let got = pins::workflow_files(dir.path()).unwrap();
    assert_eq!(
        got.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            ".github/actions/other/action.yaml",
            ".github/actions/setup/action.yml",
            ".github/workflows/ci.yml",
            ".github/workflows/release.yaml",
            "action.yml",
        ]
    );
    assert!(pins::workflow_files(dir.path().join("missing")).unwrap().is_empty());

    for path in [".github/workflows", ".github/actions"] {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &[(path, "not a directory")]);
        assert!(pins::workflow_files(dir.path()).is_err(), "{path}");
        assert!(pins::repository(dir.path(), None).is_err(), "{path}");
    }
}

/// Sparse files of the largest size cost no disk, so a checkout can hold any
/// number of them: the read stops at a total and says so, and never hands back
/// the files it got to as if they were all of them.
#[test]
fn workflow_files_are_held_up_to_a_total_and_never_in_part() {
    const LARGEST: u64 = 1 << 20;
    let sparse = |root: &Path, count: usize| {
        let dir = root.join(".github/workflows");
        fs::create_dir_all(&dir).unwrap();
        for i in 0..count {
            fs::File::create(dir.join(format!("w{i:03}.yml"))).unwrap().set_len(LARGEST).unwrap();
        }
    };

    let within = tempfile::tempdir().unwrap();
    sparse(within.path(), 3);
    assert_eq!(pins::workflow_files(within.path()).unwrap().len(), 3);

    let past = tempfile::tempdir().unwrap();
    sparse(past.path(), 40);
    // Only the count is kept of an answer, so that a failure here does not
    // print the megabytes that were read.
    let refused = pins::workflow_files(past.path()).map(|files| files.len());
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("more than 32 MiB together"), "{refused}");
    assert!(refused.contains(".github/workflows/w032.yml"), "{refused}");
    let report = pins::repository(past.path(), None).map(|report| report.findings.len());
    let report = report.unwrap_err().to_string();
    assert!(report.contains("more than 32 MiB together"), "{report}");
}

/// Answers from a fixed tag table and records every call.
#[derive(Default)]
struct Fake {
    fail: Option<&'static str>,
    calls: RefCell<Vec<String>>,
}

impl Resolver for Fake {
    fn resolve(&self, reference: &action::Ref) -> Result<action::Resolved, Error> {
        self.calls.borrow_mut().push(format!("{}@{}", reference.slug(), reference.constraint));
        if let Some(why) = self.fail {
            return Err(Error::new(why));
        }
        let tag = |name: &str, sha: &str| ActionTag { name: name.into(), sha: sha.into() };
        let tags = match reference.slug().as_str() {
            "actions/checkout" => {
                vec![tag("v4.2.0", SHA420), tag("v4.2.2", SHA422), tag("v5.0.0", SHA500)]
            }
            "actions/setup-go" => vec![tag("v5.0.0", SHA500)],
            _ => Vec::new(),
        };
        let tag = action::select(&tags, &reference.constraint)?;
        Ok(action::Resolved { reference: reference.clone(), tag: tag.name, sha: tag.sha })
    }
}

fn judge(uses: &str, resolver: Option<&dyn Resolver>) -> Finding {
    let yaml = format!("steps:\n  - uses: {uses}\n");
    let rep = pins::audit(&pins::scan(&files(&[(".github/workflows/ci.yml", &yaml)])), resolver);
    assert_eq!(rep.findings.len(), 1, "{uses}");
    rep.findings[0].clone()
}

#[test]
fn audit_table() {
    use Status::{Pinned, Skipped, Stale, Unpinned};
    let pin = |sha: &str, tag: &str| format!("actions/checkout@{sha} # {tag}");
    let table = [
        (
            "actions/checkout@v4".to_owned(),
            Unpinned,
            pin(SHA422, "v4.2.2"),
            "\"v4\" is a mutable tag — each release re-points it".to_owned(),
        ),
        (
            "actions/checkout@main".to_owned(),
            Unpinned,
            pin(SHA500, "v5.0.0"),
            "\"main\" is a branch or non-semver tag — it can be moved to any commit".to_owned(),
        ),
        (
            "actions/checkout".to_owned(),
            Unpinned,
            pin(SHA500, "v5.0.0"),
            "no version at all — the step runs whatever is on the action's default branch"
                .to_owned(),
        ),
        (
            format!("actions/setup-go@{SHA500} # v5.0.0"),
            Pinned,
            String::new(),
            String::new(),
        ),
        (
            format!("actions/checkout@{SHA420} # v4.2.0"),
            Stale,
            pin(SHA422, "v4.2.2"),
            "v4.2.0 → v4.2.2; a newer major v5.0.0 is available".to_owned(),
        ),
        (
            format!("actions/checkout@{SHA422} # v4.2.2"),
            Pinned,
            String::new(),
            "a newer major v5.0.0 is available".to_owned(),
        ),
        (
            format!("actions/setup-go@{MOVED} # v5.0.0"),
            Stale,
            format!("actions/setup-go@{SHA500} # v5.0.0"),
            format!("v5.0.0 was re-tagged — it now points at {SHA500}"),
        ),
        (
            format!("actions/setup-go@{MOVED} # v5.1.0-rc.1"),
            Pinned,
            String::new(),
            "ahead of the latest release v5.0.0".to_owned(),
        ),
        (
            format!("actions/checkout@{SHA422} # latest"),
            Pinned,
            String::new(),
            "no version comment — add `# <tag>` after the SHA so staleness can be checked"
                .to_owned(),
        ),
        (
            "./.github/actions/setup".to_owned(),
            Skipped,
            String::new(),
            "local action reference — it ships with this repository, nothing to pin".to_owned(),
        ),
        (
            "checkout@v4".to_owned(),
            Skipped,
            String::new(),
            "cannot read the action reference: invalid action \"checkout\" (expected owner/action[@version])"
                .to_owned(),
        ),
        (
            "actions/checkout@v9".to_owned(),
            Unpinned,
            String::new(),
            "\"v9\" is not a commit SHA; the pin to use could not be resolved: cannot resolve the latest release of actions/checkout@v9: no release matches \"v9\""
                .to_owned(),
        ),
    ];
    for (uses, status, pin_line, note) in table {
        let f = judge(&uses, Some(&Fake::default()));
        assert_eq!((f.status, &f.pin_line, &f.note), (status, &pin_line, &note), "{uses}");
    }
}

#[test]
fn a_failed_lookup_costs_the_fix_and_not_the_finding() {
    let limited = Fake { fail: Some("403 rate limited"), ..Fake::default() };
    let f = judge("actions/checkout@v4", Some(&limited));
    assert_eq!(f.status, Status::Unpinned);
    assert!(f.note.contains("403 rate limited"));
    let pinned = format!("actions/checkout@{SHA422} # v4.2.2");
    assert_eq!(judge(&pinned, Some(&limited)).status, Status::Skipped);
    let offline = judge("actions/checkout@v4", None);
    assert_eq!(offline.status, Status::Unpinned);
    assert!(offline.note.contains("no resolver configured"));
}

#[test]
fn a_reference_that_names_no_repository_is_never_looked_up() {
    // The owner and the action would be the path of the request for the tags.
    let fake = Fake::default();
    for uses in ["actions/..@v1", "actions/checkout?per_page=1@v4", "act ions/x@v1", "a/b#c@v1"] {
        let f = judge(uses, Some(&fake));
        assert_eq!(f.status, Status::Skipped, "{uses}");
        assert!(
            f.note.starts_with("cannot read the action reference: invalid action "),
            "{uses}: {}",
            f.note
        );
    }
    assert!(fake.calls.borrow().is_empty(), "{:?}", fake.calls.borrow());
}

#[test]
fn one_action_is_looked_up_once() {
    let fake = Fake::default();
    let yaml = "steps:\n  - uses: actions/checkout@v4\n  - uses: actions/checkout@v4\n";
    let other = "steps:\n  - uses: actions/checkout@v4\n  - uses: actions/checkout@v5\n";
    let rep = pins::audit(&pins::scan(&files(&[("a.yml", yaml), ("b.yml", other)])), Some(&fake));
    assert_eq!(rep.findings.len(), 4);
    assert_eq!(*fake.calls.borrow(), ["actions/checkout@v4", "actions/checkout@v5"]);
}

#[test]
fn report_text_and_json() {
    let yaml = format!(
        "steps:\n  - uses: ./x\n  - uses: actions/checkout@v4\n  - uses: actions/checkout@{SHA420} # v4.2.0\n  - uses: actions/setup-go@{SHA500} # v5.0.0\n"
    );
    let mut rep = pins::audit(&pins::scan(&files(&[("w.yml", &yaml)])), Some(&Fake::default()));
    rep.checked_at = "2024-05-01T10:30:00.5Z".parse().unwrap();
    let mut out = Vec::new();
    pins::render(&mut out, &rep).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        format!(
            ". — action pins

Summary: 4 references — 1 pinned, 1 stale, 1 unpinned, 1 skipped

– w.yml:2  ./x
    local action reference — it ships with this repository, nothing to pin

✗ w.yml:3  actions/checkout@v4
    \"v4\" is a mutable tag — each release re-points it
    uses: actions/checkout@{SHA422} # v4.2.2

⚠ w.yml:4  actions/checkout@{SHA420} # v4.2.0
    v4.2.0 → v4.2.2; a newer major v5.0.0 is available
    uses: actions/checkout@{SHA422} # v4.2.2

✗ 2 references need attention — 1 unpinned, 1 behind the latest release.
"
        )
    );
    let mut json = Vec::new();
    pins::encode_json(&mut json, &rep).unwrap();
    let json = String::from_utf8(json).unwrap();
    assert!(json.contains("\"checked_at\": \"2024-05-01T10:30:00.5Z\""), "{json}");
    assert!(
        json.contains(
            "\"ref\": \"./x\",\n      \"kind\": \"local\",\n      \"status\": \"skipped\""
        )
    );

    let mut empty = Vec::new();
    pins::render(&mut empty, &pins::audit(&[], None)).unwrap();
    assert!(String::from_utf8(empty).unwrap().ends_with("\nNo `uses:` references found.\n"));
}
