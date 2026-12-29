//! What the tests of the Repos pages share: a screen to draw on, and a
//! pull request, a failure and a posture check built in code.

use ratatui::{Terminal, backend::TestBackend};
use shuck_core::model::{FailedStep, Review, ReviewComment, ReviewThread};
use shuck_gh::write::{Feature, Request};
use skim::{
    diff::{FileDiff, parse},
    load::{CheckLine, Failure, PullDetail},
    model::{Check, Fix, PullSummary, Readiness, Ready, Verdict},
};

use super::store::tests::sha;
use crate::ui::view::{Cx, View};

/// Draws `view` on a screen of `width` by `height` and gives its rows back.
pub(super) fn screen<V: View + ?Sized>(
    view: &mut V,
    cx: &Cx<'_>,
    width: u16,
    height: u16,
) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| view.draw(f, f.area(), cx)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    (0..height)
        .map(|y| {
            (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>().trim_end().to_owned()
        })
        .collect()
}

/// The lines of a question as they were before `common::asked` folded them
/// to the question's width: a row that is set in goes on from the row before.
pub(super) fn whole(rows: &[String]) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for row in rows {
        match lines.last_mut() {
            Some(last) if row.starts_with(' ') => {
                last.push(' ');
                last.push_str(row.trim_start());
            }
            _ => lines.push(row.clone()),
        }
    }
    lines
}

/// A posture check, with a one-request fix when `with_fix`.
pub(super) fn check(id: &str, title: &str, verdict: Verdict, with_fix: bool) -> Check {
    Check {
        id: id.to_owned(),
        title: title.to_owned(),
        verdict,
        read: "As it was read.".to_owned(),
        why: "Because it matters.".to_owned(),
        fix: with_fix.then(|| Fix {
            title: format!("turn on {id}"),
            request: Request::feature("o", "busy", Feature::VulnerabilityAlerts, true).unwrap(),
            risk: "Dependabot starts opening alerts.".to_owned(),
            reversible: true,
            undo: "Turn it off again in the repository's settings.".to_owned(),
        }),
    }
}

/// The patch of `src/main.rs`: two hunks, a tab, a long line, and a line
/// with an escape code in it.
pub(super) const PATCH: &str = "@@ -1,4 +1,5 @@ fn main() {\n fn main() {\n-    let width = 1;\n+    let width = 4;\n+    let\ttabs = \u{1b}[31mtrue;\n     run(width);\n }\n@@ -40,3 +41,3 @@ fn run(width: usize) {\n     // The widest line of the file goes on and on so that it has to be wrapped or scrolled sideways to be read to its end.\n-    old();\n+    new();\n     done();\n\\ No newline at end of file";

/// `o/r#12`: two files, a failed and a passed check, one review with a
/// thread on a line, at head `aaaa...`. Its checks failed, so it is not
/// ready to merge.
pub(super) fn detail() -> PullDetail {
    PullDetail {
        owner: "o".to_owned(),
        repo: "r".to_owned(),
        summary: PullSummary {
            number: 12,
            title: "Teach the parser about \u{1b}[1mtabs".to_owned(),
            author: "someone".to_owned(),
            head_ref: "parser-tabs".to_owned(),
            head_sha: sha('a'),
            base_ref: "main".to_owned(),
            additions: 3,
            deletions: 1,
            changed_files: 2,
            readiness: Ready {
                state: Readiness::ChecksFailed,
                why: "A check failed: test.".to_owned(),
                failing: vec!["test".to_owned()],
                ..Ready::default()
            },
            ..PullSummary::default()
        },
        state: "open".to_owned(),
        body: "Tabs were read as one space.\n\nNow they are four wide.".to_owned(),
        merge_methods: vec!["squash".to_owned()],
        files: vec![
            FileDiff {
                path: "src/main.rs".to_owned(),
                status: "modified".to_owned(),
                additions: 2,
                deletions: 1,
                hunks: parse(PATCH),
                ..FileDiff::default()
            },
            FileDiff {
                path: "docs/old.md".to_owned(),
                previous_path: "docs/older.md".to_owned(),
                status: "renamed".to_owned(),
                additions: 1,
                deletions: 0,
                hunks: parse("@@ -1 +1,2 @@\n # Old\n+See the new page."),
                ..FileDiff::default()
            },
        ],
        checks: vec![
            CheckLine {
                name: "test".to_owned(),
                state: "failed".to_owned(),
                detail: "failure".to_owned(),
                app: "github-actions".to_owned(),
                required: true,
            },
            CheckLine {
                name: "lint".to_owned(),
                state: "passed".to_owned(),
                detail: "success".to_owned(),
                app: "github-actions".to_owned(),
                required: false,
            },
        ],
        reviews: vec![Review {
            author: "reviewer".to_owned(),
            state: "changes_requested".to_owned(),
            body: "Please handle a tab in the middle too.".to_owned(),
            threads: vec![ReviewThread {
                path: "src/main.rs".to_owned(),
                line: 2,
                total_comments: 1,
                comments: vec![ReviewComment {
                    author: "reviewer".to_owned(),
                    body: "Is four right \u{1b}[2Jfor every editor?".to_owned(),
                    ..ReviewComment::default()
                }],
                ..ReviewThread::default()
            }],
            ..Review::default()
        }],
        ..PullDetail::default()
    }
}

/// Why the fixture's `test` check failed, as shuck's distiller would say it.
pub(super) fn failure() -> Failure {
    Failure {
        job: "CI / test".to_owned(),
        check: "test".to_owned(),
        steps: vec![FailedStep {
            number: 4,
            name: "Run cargo test".to_owned(),
            command: "\u{1b}[36;1mcargo test --workspace\u{1b}[0m".to_owned(),
            excerpt: "thread 'tabs' panicked at src/main.rs:3:5:\nassertion `left == right` failed\n  left: 1\n right: 4".to_owned(),
            ..FailedStep::default()
        }],
        note: String::new(),
    }
}
