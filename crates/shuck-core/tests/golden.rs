//! The Go corpus, byte for byte: the distilled JSON, the rendered report and
//! the review summaries.
// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

use std::{fs, path::PathBuf};

use serde_json::Value;
use shuck_core::{
    distil::{
        Input, ReviewCommentInput, ReviewInput, ThreadComment, ci_failure, review, review_comment,
    },
    golang::encode_json,
    logs,
    model::{JobResult, Pr, Report, StepOverview, is_cancelled_conclusion},
    render,
};

fn testdata(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/testdata").join(rel)
}

fn read(rel: &str) -> String {
    fs::read_to_string(testdata(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn json(value: &impl serde::Serialize) -> String {
    let mut buf = Vec::new();
    encode_json(&mut buf, value).unwrap();
    String::from_utf8(buf).unwrap()
}

/// The directories under `rel` that hold `file`.
fn cases(rel: &str, file: &str) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(testdata(rel))
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path().join(file).exists())
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[derive(serde::Deserialize)]
struct Job {
    name: String,
    conclusion: String,
    steps: Vec<StepOverview>,
}

fn load(case: &str) -> (Job, String) {
    let job = serde_json::from_str(&read(&format!("distil/{case}/job.json"))).unwrap();
    (job, read(&format!("distil/{case}/log.txt")))
}

#[test]
fn ci_failure_matches_the_goldens() {
    let cases = cases("distil", "log.txt");
    assert_eq!(cases.len(), 5);
    for case in cases {
        let (job, raw_log) = load(&case);
        let got = ci_failure(&Input {
            job_name: job.name,
            job_conclusion: job.conclusion,
            steps: job.steps,
            raw_log,
            ..Input::default()
        });
        assert_eq!(json(&got), read(&format!("distil/{case}/result.golden.json")), "{case}");
    }
}

#[test]
fn rendered_reports_match_the_goldens() {
    for case in cases("distil", "log.txt") {
        let (job, raw_log) = load(&case);
        let result = JobResult {
            id: 7001,
            run_id: 9001,
            name: job.name.clone(),
            status: "completed".into(),
            conclusion: job.conclusion.clone(),
            run_attempt: 1,
            workflow_name: "CI".into(),
            workflow_path: ".github/workflows/ci.yml".into(),
            steps: job.steps.clone(),
            inspected: true,
            failed_steps: ci_failure(&Input {
                job_name: job.name,
                job_conclusion: job.conclusion.clone(),
                steps: job.steps,
                raw_log,
                ..Input::default()
            })
            .failed_steps,
            ..JobResult::default()
        };
        let mut report = Report {
            pr: Pr {
                owner: "octo".into(),
                repo: "hello".into(),
                number: 42,
                title: "Add feature".into(),
                head_sha: "0123456789abcdef0123456789abcdef01234567".into(),
                ..Pr::default()
            },
            ..Report::default()
        };
        if is_cancelled_conclusion(&job.conclusion) {
            report.cancelled_jobs.push(result);
        } else {
            report.failed_jobs.push(result);
        }
        let mut got = Vec::new();
        render::report(&mut got, &report).unwrap();
        let want = read(&format!("report/{case}.report.golden.txt"));
        assert_eq!(String::from_utf8(got).unwrap(), want, "{case}");
    }
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

fn comment(v: &Value) -> ReviewCommentInput {
    ReviewCommentInput {
        reviewer: text(v, "Reviewer"),
        path: text(v, "Path"),
        line: v["Line"].as_u64().unwrap_or_default(),
        start_line: v["StartLine"].as_u64().unwrap_or_default(),
        side: text(v, "Side"),
        body: text(v, "Body"),
        diff_hunk: text(v, "DiffHunk"),
        thread: v["Thread"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| ThreadComment { author: text(t, "Author"), body: text(t, "Body") })
            .collect(),
        file_content: text(v, "FileContent"),
        context_lines: v["ContextLines"].as_u64().unwrap_or_default().try_into().unwrap(),
    }
}

#[test]
fn review_summaries_match_the_goldens() {
    let cases = cases("distil/review", "input.json");
    assert_eq!(cases.len(), 8);
    for case in cases {
        let input: Value =
            serde_json::from_str(&read(&format!("distil/review/{case}/input.json"))).unwrap();
        let got = if input["comment"].is_object() {
            json(&review_comment(&comment(&input["comment"])))
        } else {
            let r = &input["review"];
            json(&review(&ReviewInput {
                reviewer: text(r, "Reviewer"),
                state: text(r, "State"),
                body: text(r, "Body"),
                comments: r["Comments"].as_array().into_iter().flatten().map(comment).collect(),
            }))
        };
        assert_eq!(got, read(&format!("distil/review/{case}/result.golden.json")), "{case}");
    }
}

#[test]
fn a_real_log_parses_into_its_sections() {
    let sections = logs::parse(&read("job_failure.log"));
    let errors = logs::error_sections(&sections);
    assert_ne!(errors, []);
    assert!(sections.iter().flat_map(|s| &s.body).all(|l| !l.starts_with("20")));
}
