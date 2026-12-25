//! Assigns a coarse, heuristic class to a failed CI step. The class is a
//! routing hint ("fix the code or re-run?"), never a verdict, so it errs
//! toward unknown rather than guessing wrong.

use std::sync::LazyLock;

use regex::Regex;

use crate::{
    golang::must_regex,
    model::{FailedStep, FailureClass},
};

// Operational signals win over tool and text signals: a test run that timed
// out should read as "re-run", not "fix the test".
static TIMEOUT: LazyLock<Regex> = LazyLock::new(|| {
    must_regex(
        r"(?i)\b(timed out|timeout|context deadline exceeded|deadline exceeded|has timed out|has exceeded the maximum execution time)\b",
    )
});
static OOM: LazyLock<Regex> = LazyLock::new(|| {
    must_regex(
        r"(?i)(out of memory|oomkilled|signal: killed|cannot allocate memory|runtime: out of memory|java\.lang\.OutOfMemoryError|killed process|fatal error: runtime: out of memory)",
    )
});
static INFRA: LazyLock<Regex> = LazyLock::new(|| {
    must_regex(
        r"(?i)(could not resolve host|connection refused|connection reset|i/o timeout|tls handshake timeout|econnreset|etimedout|503 service|429 too many requests|secondary rate limit|no space left on device|failed to download action|unable to resolve action|error: the runner has received a shutdown signal|received request to deprovision)",
    )
});

// The step command is the strongest, least ambiguous hint.
const LINT_CMD: &[&str] = &[
    "golangci-lint",
    "gofmt",
    "goimports",
    "go vet",
    "staticcheck",
    "eslint",
    "prettier",
    "ruff",
    "flake8",
    "pylint",
    "black ",
    "rubocop",
    "shellcheck",
    "actionlint",
    "clippy",
    "mypy",
    "stylelint",
    "biome",
];
const TEST_CMD: &[&str] = &[
    "go test",
    "gotestsum",
    "pytest",
    "jest",
    "vitest",
    "mocha",
    "cargo test",
    "rspec",
    "phpunit",
    "dotnet test",
    "ctest",
    "npm test",
    "npm run test",
    "yarn test",
    "pnpm test",
    "go-junit-report",
];
const BUILD_CMD: &[&str] = &[
    "go build",
    "go install",
    "cargo build",
    "tsc",
    "webpack",
    "rollup",
    "vite build",
    "npm run build",
    "yarn build",
    "make build",
    "cmake",
    "gradle build",
    "mvn package",
    "mvn compile",
    "dotnet build",
    "cc ",
    "gcc ",
    "clang ",
    "g++ ",
];

// Text signals, used only when the command was inconclusive. A generic
// "file:line:col:" is not a lint signal: compilers print it just as often.
static LINT_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    must_regex(r"(?i)(\blint\b|lint(er|ing)|gofmt|not formatted|would reformat|::error.*eslint)")
});
static TEST_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    must_regex(
        r"(?im)(--- FAIL|^FAIL\b|\bFAILED\b|assertionerror|tests? failed|\d+ (failed|failing)|expect\(.*\)\.to|test suite failed)",
    )
});
static BUILD_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    must_regex(
        r"(?i)(cannot find package|undefined:|undeclared name|syntax error|compilation (failed|error)|cannot compile|build failed|error: cannot find|ld: |linker command failed|no such module|unresolved import|type error ts\d+)",
    )
});

/// The heuristic class of a failed step. `job_conclusion` is the job's own
/// conclusion: a timed-out job is a timeout whatever its excerpt says.
#[must_use]
pub fn classify(step: &FailedStep, job_conclusion: &str) -> FailureClass {
    if job_conclusion == "timed_out" {
        return FailureClass::Timeout;
    }

    let hay = format!("{}\n{}", step.command, step.excerpt).to_lowercase();
    if TIMEOUT.is_match(&hay) {
        return FailureClass::Timeout;
    }
    if OOM.is_match(&hay) {
        return FailureClass::Oom;
    }
    if INFRA.is_match(&hay) {
        return FailureClass::Infra;
    }

    let cmd = step.command.to_lowercase();
    let runs = |names: &[&str]| names.iter().any(|name| cmd.contains(name));
    if runs(LINT_CMD) {
        return FailureClass::Lint;
    }
    if runs(TEST_CMD) {
        return FailureClass::Test;
    }
    if runs(BUILD_CMD) {
        return FailureClass::Build;
    }

    if LINT_TEXT.is_match(&step.excerpt) {
        FailureClass::Lint
    } else if TEST_TEXT.is_match(&step.excerpt) {
        FailureClass::Test
    } else if BUILD_TEXT.is_match(&step.excerpt) {
        FailureClass::Build
    } else {
        FailureClass::Unknown
    }
}
