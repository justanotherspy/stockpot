//! The Go table tests for logs, classify, semver, action, distil and render.
// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

use std::cmp::Ordering;

use shuck_core::{
    action, classify::classify, distil, golang, jsonout, logs, model::*, render, security, semver,
};

#[test]
fn classify_table() {
    use FailureClass::{Build, Infra, Lint, Oom, Test, Timeout, Unknown};
    let table = [
        ("go test ./...", "--- FAIL: TestThing", "timed_out", Timeout),
        ("go test ./...", "panic: test timed out after 10m0s", "", Timeout),
        ("./run-integration.sh", "Error: context deadline exceeded", "", Timeout),
        ("go test -race ./...", "signal: killed\nmake: *** [test] Error 1", "", Oom),
        ("./gradlew test", "java.lang.OutOfMemoryError: Java heap space", "", Oom),
        (
            "actions/checkout@v4",
            "fatal: unable to access: Could not resolve host: github.com",
            "",
            Infra,
        ),
        ("docker pull ghcr.io/x/y", "Error response: 429 Too Many Requests", "", Infra),
        ("golangci-lint run", "main.go:10:2: ineffassign", "", Lint),
        ("npx eslint .", "error  Unexpected console statement", "", Lint),
        ("go test ./...", "--- FAIL: TestFoo (0.00s)\nFAIL", "", Test),
        ("pytest -q", "1 failed, 3 passed", "", Test),
        ("go build ./...", "main.go:3:8: undefined: foo", "", Build),
        ("tsc --noEmit", "src/x.ts(1,1): error TS2322", "", Build),
        ("make check", "gofmt found unformatted files; would reformat main.go", "", Lint),
        ("make verify", "--- FAIL: TestParse\nFAIL\texample.com/pkg\t0.1s", "", Test),
        ("make verify", "ok\texample.com/other\t0.2s\nFAIL\texample.com/pkg\t0.1s", "", Test),
        ("make all", "./x.go:9:2: cannot find package \"y\"", "", Build),
        ("echo hi", "something inexplicable happened", "", Unknown),
        ("", "", "", Unknown),
    ];
    for (command, excerpt, conclusion, want) in table {
        let step = FailedStep {
            command: command.into(),
            excerpt: excerpt.into(),
            ..FailedStep::default()
        };
        assert_eq!(classify(&step, conclusion), want, "{command} / {excerpt}");
    }
}

#[test]
fn semver_parse_table() {
    for (name, want) in [
        ("v4.2.2", Some((4, 2, 2, ""))),
        ("4.2.2", Some((4, 2, 2, ""))),
        ("v3", Some((3, 0, 0, ""))),
        ("3.1", Some((3, 1, 0, ""))),
        ("v5.0.0-rc.1", Some((5, 0, 0, "rc.1"))),
        ("v4.2.2+build.7", Some((4, 2, 2, ""))),
        ("latest", None),
        ("nightly", None),
        ("v1.2.3.4", None),
        ("", None),
        ("v99999999999999999999", None),
    ] {
        let got = semver::parse(name);
        let got = got.as_ref().map(|v| (v.major, v.minor, v.patch, v.pre.as_str()));
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn semver_compare_table() {
    use Ordering::{Equal, Greater, Less};
    for (a, b, want) in [
        ("v4.2.2", "v4.2.1", Greater),
        ("v4.2.2", "v4.3.0", Less),
        ("v5.0.0", "v5.0.0-rc.1", Greater),
        ("v5.0.0-rc.2", "v5.0.0-rc.1", Greater),
        ("v10.0.0", "v9.9.9", Greater),
        ("v1.2.3", "v1.2.3", Equal),
        ("v5.0.0-alpha", "v5.0.0-beta", Less),
        ("v5.0.0-rc.1", "V5.0.0-rc.1", Greater),
        ("v1.0.0-rc.10", "v1.0.0-rc.2", Greater),
        ("v1.0.0-rc.9", "v1.0.0-rc.10", Less),
        ("v1.0.0-alpha.1", "v1.0.0-alpha", Greater),
        ("v1.0.0-alpha.1", "v1.0.0-alpha.beta", Less),
        ("v1.0.0-alpha.beta", "v1.0.0-alpha.1", Greater),
    ] {
        let (x, y) = (semver::parse(a).unwrap(), semver::parse(b).unwrap());
        assert_eq!(semver::compare(&x, &y), want, "{a} {b}");
    }
}

#[test]
fn semver_constraint_table() {
    for (constraint, version, want) in [
        ("", "v4.2.2", true),
        ("v4", "v4.2.2", true),
        ("v4", "v3.2.2", false),
        ("4.2", "v4.2.9", true),
        ("4.2", "v4.3.0", false),
        ("4.2.2", "v4.2.2", true),
        ("4.2.2", "v4.2.3", false),
    ] {
        let c = semver::parse_constraint(constraint).unwrap();
        assert_eq!(c.matches(&semver::parse(version).unwrap()), want, "{constraint} {version}");
    }
    for bad in ["1.2.3.4", "abc", "v-1", "1.x", "v"] {
        assert_eq!(semver::parse_constraint(bad), None, "{bad}");
    }
    assert_eq!(semver::parse_constraint("   ").unwrap().specificity, 0);
    assert_eq!(semver::parse_constraint("v3.1+build.4").unwrap().specificity, 2);
    assert_eq!(semver::parse_constraint("3.1.0-rc.1").unwrap().specificity, 3);
}

#[test]
fn action_parse_ref_table() {
    for (s, want) in [
        ("actions/checkout", Some(("actions", "checkout", "", ""))),
        ("actions/checkout@v3", Some(("actions", "checkout", "", "v3"))),
        (" actions/setup-node@3.1 ", Some(("actions", "setup-node", "", "3.1"))),
        ("github/codeql-action/init@v2", Some(("github", "codeql-action", "init", "v2"))),
        ("github/codeql-action/tools/x", Some(("github", "codeql-action", "tools/x", ""))),
        ("not-a-slug", None),
        ("owner/", None),
        ("/repo", None),
        ("owner/repo@", None),
        ("", None),
        ("my_org/my.repo-1@v1", Some(("my_org", "my.repo-1", "", "v1"))),
        // A name that could choose another path of the API is no name.
        ("../..@v1", None),
        ("actions/..", None),
        ("./checkout@v4", None),
        ("actions/checkout?per_page=1@v4", None),
        ("actions/checkout#x@v4", None),
        ("act ions/checkout", None),
        ("actions/check%2Fout", None),
        ("actions/check\u{202e}out", None),
    ] {
        let got = action::parse_ref(s).ok();
        let got = got.as_ref().map(|r| {
            (r.owner.as_str(), r.repo.as_str(), r.subpath.as_str(), r.constraint.as_str())
        });
        assert_eq!(got, want, "{s}");
    }
    assert_eq!(
        action::parse_ref("nope").unwrap_err().to_string(),
        "invalid action \"nope\" (expected owner/action[@version])"
    );
    assert_eq!(
        action::parse_ref("../..@v1").unwrap_err().to_string(),
        "invalid action \"../..@v1\" (an owner and an action are letters, digits, '.', '_' and '-')"
    );
}

fn tags(names: &[&str]) -> Vec<ActionTag> {
    names.iter().map(|n| ActionTag { name: (*n).into(), sha: format!("sha-{n}") }).collect()
}

#[test]
fn action_select_table() {
    let all = tags(&[
        "v1",
        "v2",
        "v2.1.0",
        "v2.2.0",
        "v2.2.1",
        "v3.0.0",
        "v3.0.0-rc.1",
        "latest",
        "v10.0.0",
    ]);
    for (constraint, want) in [
        ("", Ok("v10.0.0")),
        ("v2", Ok("v2.2.1")),
        ("2", Ok("v2.2.1")),
        ("v2.2", Ok("v2.2.1")),
        ("2.1", Ok("v2.1.0")),
        ("v2.2.0", Ok("v2.2.0")),
        ("v3", Ok("v3.0.0")),
        ("v9", Err("no release matches \"v9\"")),
        ("v3.x", Err("invalid version \"v3.x\"")),
    ] {
        let got = action::select(&all, constraint).map(|t| t.name).map_err(|e| e.to_string());
        assert_eq!(got, want.map(str::to_owned).map_err(str::to_owned), "{constraint}");
    }
    let pre = tags(&["v5.0.0-rc.1", "v5.0.0-rc.2"]);
    assert_eq!(action::select(&pre, "v5").unwrap().name, "v5.0.0-rc.2");
    let none = action::select(&tags(&["nightly", "latest"]), "").unwrap_err();
    assert_eq!(none.to_string(), "no semver-tagged releases found");
}

#[test]
fn action_output() {
    let r = action::Resolved {
        reference: action::parse_ref("github/codeql-action/init@v3").unwrap(),
        tag: "v3.1.0".into(),
        sha: "cafe".into(),
    };
    let mut text = Vec::new();
    action::render(&mut text, &r).unwrap();
    assert_eq!(
        String::from_utf8(text).unwrap(),
        "github/codeql-action/init\n  tag: v3.1.0\n  sha: cafe\n  pin: github/codeql-action/init@cafe # v3.1.0\n"
    );
    let mut json = Vec::new();
    action::encode_json(&mut json, &r).unwrap();
    assert_eq!(
        String::from_utf8(json).unwrap(),
        r#"{
  "schema_version": 1,
  "action": "github/codeql-action/init",
  "owner": "github",
  "repo": "codeql-action",
  "subpath": "init",
  "requested": "v3",
  "tag": "v3.1.0",
  "sha": "cafe",
  "ref": "github/codeql-action/init@cafe",
  "pin": "github/codeql-action/init@cafe # v3.1.0"
}
"#
    );
}

#[test]
fn strip_timestamps_table() {
    for (raw, want) in [
        ("", ""),
        ("2024-05-01T10:00:03.5000000Z --- FAIL: TestThing", "--- FAIL: TestThing"),
        ("2024-05-01T10:00:03Z --- FAIL: TestThing", "--- FAIL: TestThing"),
        ("  --- FAIL: TestThing\t(0.00s)  ", "  --- FAIL: TestThing\t(0.00s)  "),
        ("2024-05-01T10:00:03.6000000Z     thing.go:42: x", "    thing.go:42: x"),
        ("at 2024-05-01T10:00:03.5000000Z it failed", "at 2024-05-01T10:00:03.5000000Z it failed"),
        ("2024-05-01T10:00:03.5000000Zboom", "2024-05-01T10:00:03.5000000Zboom"),
        ("2024-05-01T10:00:03.5000000Z\tgo test", "2024-05-01T10:00:03.5000000Z\tgo test"),
        ("  2024-05-01T10:00:03.5000000Z in", "  2024-05-01T10:00:03.5000000Z in"),
        ("1-2-3T4:5:6Z boom", "1-2-3T4:5:6Z boom"),
        ("20245-05-01T10:00:03Z boom", "20245-05-01T10:00:03Z boom"),
        ("2024-05-01T10:00:03.Z boom", "2024-05-01T10:00:03.Z boom"),
        ("٢٠٢٤-٠٥-٠١T١٠:٠٠:٠٣Z boom", "٢٠٢٤-٠٥-٠١T١٠:٠٠:٠٣Z boom"),
        ("2024-05-01T10:00:03.5000000Z ✗ échec 你好 🙂", "✗ échec 你好 🙂"),
        ("2024-05-01T10:00:03.5000000Z ", ""),
        (
            "2024-05-01T10:00:03.5000000Z 2024-05-01T10:00:03.6000000Z hi",
            "2024-05-01T10:00:03.6000000Z hi",
        ),
        ("2024-05-01T10:00:03.5Z a\r\n\n2024-05-01T10:00:04Z b\r\n", "a\r\n\nb\r\n"),
        ("\n", "\n"),
    ] {
        assert_eq!(logs::strip_timestamps(raw), want, "{raw}");
    }
}

#[test]
fn full_command_recovers_the_script() {
    let raw = "2024-05-01T10:00:00.0000000Z ##[group]Run echo \"first\"
2024-05-01T10:00:00.0000001Z echo \"first\"
2024-05-01T10:00:00.0000002Z echo \"second\" >&2
2024-05-01T10:00:00.0000003Z exit 1
2024-05-01T10:00:00.0000004Z shell: /usr/bin/bash -e {0}
2024-05-01T10:00:00.0000005Z env:
2024-05-01T10:00:00.0000006Z   FOO: bar
2024-05-01T10:00:00.0000007Z ##[endgroup]
2024-05-01T10:00:01.0000000Z boom
2024-05-01T10:00:02.0000000Z ##[group]Run actions/checkout@v4
2024-05-01T10:00:02.0000001Z with:
2024-05-01T10:00:02.0000002Z   repository: owner/repo
2024-05-01T10:00:02.0000005Z ##[endgroup]
2024-05-01T10:00:03.0000000Z ##[group]Run actions/upload-artifact@v4
2024-05-01T10:00:03.0000001Z ##[endgroup]
";
    let s = logs::parse(raw);
    assert_eq!(s.len(), 3);
    assert_eq!(s[0].command(), "echo \"first\"");
    assert_eq!(s[0].full_command(), "echo \"first\"\necho \"second\" >&2\nexit 1");
    assert_eq!(s[1].full_command(), "actions/checkout@v4\nwith:\n  repository: owner/repo");
    assert_eq!(s[1].kind(), StepKind::Action);
    assert_eq!(s[2].full_command(), "actions/upload-artifact@v4");
}

#[test]
fn clamp_command_table() {
    let five = "a\nb\nc\nd\ne";
    for (cmd, max, want) in [
        (five, 0, five),
        (five, 8, five),
        (five, 5, five),
        (five, 3, "a\nb\nc\n… (2 more lines) …"),
        ("", 3, ""),
    ] {
        assert_eq!(logs::clamp_command(cmd, max), want);
    }
}

fn long(n: usize, marks: &[(usize, &str)]) -> Vec<String> {
    let mut lines: Vec<String> = (0..n).map(|i| format!("clean line {i}")).collect();
    for (i, text) in marks {
        (*text).clone_into(&mut lines[*i]);
    }
    lines
}

const fn knobs(short_threshold: usize, context: usize, tail: usize) -> logs::Options {
    logs::Options { short_threshold, context, tail, pattern: None, noise: None }
}

#[test]
fn extract_windows() {
    let defaults = logs::default_options();
    assert_eq!(logs::extract::<&str>(&[], &defaults), "");
    assert_eq!(logs::extract(&["", "  ", "\t"], &defaults), "");
    assert_eq!(logs::extract(&["", "  ", "keep me", "and me", ""], &defaults), "keep me\nand me");
    assert_eq!(logs::extract(&["0"], &knobs(0, 0, 0)), "… (1 lines omitted) …");

    let tail = logs::extract(&long(300, &[]), &knobs(100, 10, 2));
    assert_eq!(tail, "… (298 lines omitted) …\nclean line 298\nclean line 299");
    let whole = logs::extract(&long(150, &[]), &knobs(100, 5, 1000));
    assert_eq!(whole, long(150, &[]).join("\n"));

    let one = logs::extract(&long(200, &[(150, "fatal: x")]), &knobs(100, 1, 50));
    assert_eq!(
        one,
        "… (149 lines omitted) …\nclean line 149\nfatal: x\nclean line 151\n… (48 lines omitted) …"
    );
    let merged =
        logs::extract(&long(200, &[(100, "error one"), (103, "error two")]), &knobs(50, 3, 50));
    assert_eq!(merged.matches("lines omitted").count(), 2);
    assert!(merged.contains("clean line 101\nclean line 102\nerror two"));
    let top = logs::extract(&long(200, &[(0, "error top")]), &knobs(50, 2, 50));
    assert!(top.starts_with("error top\n"));
    let end = logs::extract(&long(200, &[(199, "error end")]), &knobs(50, 2, 50));
    assert!(end.starts_with("… (197 lines omitted) …") && end.ends_with("error end"));
}

#[test]
fn extract_collapses_noise_only_beside_a_failure() {
    let defaults = logs::default_options();
    let lines = [
        "ok  \texample.com/a\t0.01s",
        "?   \texample.com/b\t[no test files]",
        "--- FAIL: TestX (0.00s)",
        "ok  \texample.com/failing-names\t0.01s",
        "✓ renders",
        "FAIL",
    ];
    assert_eq!(
        logs::extract(&lines, &defaults),
        "… (2 passing/progress lines omitted) …\n--- FAIL: TestX (0.00s)\nok  \texample.com/failing-names\t0.01s\n… (1 passing/progress line omitted) …\nFAIL"
    );
    let quiet = ["ok  \texample.com/a\t0.01s", "all done"];
    assert_eq!(logs::extract(&quiet, &defaults), quiet.join("\n"));
}

#[test]
fn cap_summary_keeps_whole_lines_and_whole_characters() {
    let s = "header\n- one\n- two";
    assert_eq!(distil::cap_summary(s, 0, "note"), (s.to_owned(), false));
    assert_eq!(distil::cap_summary(s, 100, "note"), (s.to_owned(), false));
    assert_eq!(distil::cap_summary(s, 17, "cut"), ("header\n- one\ncut".to_owned(), true));
    assert_eq!(distil::cap_summary(s, 3, "a long note"), ("a l".to_owned(), true));
    assert_eq!(distil::cap_summary("ééééé", 5, ""), ("éé".to_owned(), true));
    for limit in 1..40 {
        let (got, _) = distil::cap_summary("ünïcödé\nline twö\nthrée and môre text", limit, "…cut");
        assert!(got.len() <= limit, "{limit}: {got}");
    }
}

#[test]
fn a_cancelled_job_reports_only_the_interrupted_step() {
    let step = |number, name: &str, conclusion: &str| StepOverview {
        number,
        name: name.into(),
        conclusion: conclusion.into(),
        ..StepOverview::default()
    };
    let got = distil::ci_failure(&distil::Input {
        job_conclusion: "cancelled".into(),
        steps: vec![step(2, "Test", "cancelled"), step(3, "Upload", "cancelled")],
        raw_log: "##[group]Run sleep 9\n##[endgroup]\n##[error]The operation was canceled.\n"
            .into(),
        ..distil::Input::default()
    });
    assert_eq!(got.failed_steps.len(), 1);
    assert_eq!(got.failed_steps[0].name, "Test");
    assert!(got.summary.starts_with("job: cancelled — 1 failed step(s)\n- Test (step 2)"));
}

#[test]
fn render_run_report_with_everything_else() {
    let report = Report {
        run: Some(RunInfo {
            owner: "octo".into(),
            repo: "hello".into(),
            run_id: 9,
            attempt: 2,
            workflow_name: "CI".into(),
            head_sha: "0123456789".into(),
            ..RunInfo::default()
        }),
        running_jobs: vec![RunningJob {
            name: "e2e \"x\"".into(),
            status: "queued".into(),
            ..RunningJob::default()
        }],
        cancelled_jobs: vec![JobResult { name: "lint".into(), ..JobResult::default() }],
        other_checks: vec![OtherCheck {
            name: "ext".into(),
            conclusion: "failure".into(),
            url: "https://x".into(),
        }],
        artifacts: vec![Artifact {
            name: "dist".into(),
            size_bytes: 1536,
            expires_at: "2026-01-02T00:00:00Z".parse().ok(),
            ..Artifact::default()
        }],
        reviews: vec![Review {
            author: "coderabbit".into(),
            author_type: AuthorType::Ai,
            state: "changes_requested".into(),
            body: "one\r\n\ntwo".into(),
            threads: vec![ReviewThread {
                path: "a.rs".into(),
                line: 3,
                total_comments: 2,
                hidden_comments: 1,
                comments: vec![ReviewComment {
                    author: "bot".into(),
                    author_type: AuthorType::Bot,
                    body: "x\ny".into(),
                }],
                ..ReviewThread::default()
            }],
            ..Review::default()
        }],
        ..Report::default()
    };
    assert_eq!(
        render::report_text(&report),
        "octo/hello run 9 (attempt 2) — CI   (commit 0123456)

Summary: 1 cancelled, 1 other failed, 1 running
⚠ 1 still running — failures shown may be incomplete

Other checks (no logs available):
  ✗ ext (failure) — https://x

Cancelled (no logs available):
  ⊘ lint

Still running:
  ⏳ Job \"e2e \\\"x\\\"\" (queued)

Artifacts:
  📦 dist (1.5 KiB, expires 2026-01-02)

Reviews:
  ✗ changes requested — coderabbit [AI]
      one
      two
      ▸ a.rs:3  (2 comments)
          bot [bot]: x
            y
          … 1 more comment
"
    );
    let doc = golang::marshal_json(&jsonout::new_document(&report)).unwrap();
    assert!(
        doc.contains("\"run\":{\"owner\":\"octo\",\"repo\":\"hello\",\"run_id\":9,\"attempt\":2,")
    );
    assert!(doc.contains("\"failed_jobs\":[]"));
    assert!(doc.contains("\"submitted_at\":\"0001-01-01T00:00:00Z\""));
}

#[test]
fn security_sorts_and_degrades() {
    let ok = || SecuritySource { status: SourceStatus::Ok, message: String::new() };
    let alert = |number, severity| CodeScanningAlert {
        number,
        severity,
        rule_id: "r".into(),
        ..CodeScanningAlert::default()
    };
    let mut r = SecurityReport {
        owner: "o".into(),
        repo: "r".into(),
        state: "open".into(),
        code_scanning: ok(),
        secret_scanning: ok(),
        dependabot: SecuritySource { status: SourceStatus::Forbidden, message: String::new() },
        code_scanning_alerts: vec![
            alert(3, SecuritySeverity::Note),
            alert(2, SecuritySeverity::High),
            alert(1, SecuritySeverity::High),
        ],
        ..SecurityReport::default()
    };
    security::sort(&mut r);
    let order: Vec<u64> = r.code_scanning_alerts.iter().map(|a| a.number).collect();
    assert_eq!(order, [1, 2, 3]);
    assert_eq!(
        security::render_text(&r),
        "o/r — security alerts (open)\n\nSummary: 3 alerts — 2 high, 1 note\n\nDependabot: token lacks access — skipped.\n\nCode scanning (3):\n  ● high  r\n  ● high  r\n  ● note  r\n"
    );
    r.code_scanning_alerts.clear();
    r.dependabot = ok();
    assert!(security::render_text(&r).ends_with("\n✓ No open security alerts.\n"));
}
