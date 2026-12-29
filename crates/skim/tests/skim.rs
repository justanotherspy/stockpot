//! skim against a GitHub that runs on a local port: what it reads, what a
//! plan says, and above all what is sent and what is not. No test here
//! reaches the network or the real GitHub.

// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use clap::Parser;
use serde_json::{Value, json};
use shuck_gh::{
    gh::Client,
    stub::{Reply, Seen, Stub, serve},
};
use skim::{
    apply::{self, Outcome},
    hold::Config,
    load::{Session, Wants},
    model::{Kind, Readiness, Verdict},
    pending::{Pending, Verdict as PendingVerdict},
    plan::{self, MergeOptions},
};

const BOT: &str = "renovate[bot]";

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

/// What the pretend GitHub holds. A test fills it, and its writes change it.
struct World {
    repo: Value,
    rules: Reply,
    pulls: BTreeMap<u64, Value>,
    files: BTreeMap<u64, Value>,
    /// The checks of a commit or a branch: `success`, `failure` or `pending`.
    checks: BTreeMap<String, &'static str>,
    /// Other `GET`s by path, without the query. Anything else is a 404.
    gets: BTreeMap<String, Reply>,
    /// What a merge is answered with, when it is not to succeed.
    merge_says: Option<Reply>,
    /// Whether a `PATCH` of the repository is accepted and then not done.
    patch_is_lost: bool,
}

fn a_pull(number: u64, title: &str, author: &str, branch: &str, head: char) -> Value {
    json!({
        "number": number, "node_id": format!("PR_{number}"), "title": title, "body": "",
        "state": "open", "merged": false, "draft": false,
        "user": {"login": author, "type": if author.ends_with("[bot]") { "Bot" } else { "User" }},
        "labels": [], "head": {"ref": branch, "sha": sha(head)}, "base": {"ref": "main"},
        "auto_merge": null, "updated_at": "2026-12-20T10:00:00Z",
        "html_url": format!("https://github.com/o/r/pull/{number}"),
        "mergeable": true, "mergeable_state": "clean",
        "additions": 3, "deletions": 1, "changed_files": 1, "comments": 0, "review_comments": 0,
    })
}

impl World {
    /// A repository in good order: admin token, squash only, rulesets on
    /// main, every setting readable, no pull requests.
    fn new() -> Self {
        let on = json!({"status": "enabled"});
        let repo = json!({
            "name": "r", "owner": {"login": "o", "type": "User"}, "private": false,
            "default_branch": "main", "pushed_at": "2026-12-01T00:00:00Z",
            "permissions": {"admin": true, "push": true},
            "allow_squash_merge": true, "allow_merge_commit": false, "allow_rebase_merge": false,
            "allow_auto_merge": true, "delete_branch_on_merge": true, "allow_update_branch": true,
            "security_and_analysis": {
                "secret_scanning": on, "secret_scanning_push_protection": on,
                "secret_scanning_non_provider_patterns": on,
                "dependabot_security_updates": {"status": "disabled"},
            },
        });
        let rules = json!([
            {"type": "deletion", "ruleset_id": 7},
            {"type": "non_fast_forward", "ruleset_id": 7},
            {"type": "required_signatures", "ruleset_id": 7},
            {"type": "required_linear_history", "ruleset_id": 7},
            {"type": "pull_request", "ruleset_id": 7, "parameters": {
                "required_approving_review_count": 0, "dismiss_stale_reviews_on_push": true,
                "required_review_thread_resolution": true, "allowed_merge_methods": ["squash"]}},
            {"type": "required_status_checks", "ruleset_id": 7, "parameters": {
                "strict_required_status_checks_policy": false,
                "required_status_checks": [{"context": "ci", "integration_id": 15368}]}},
        ]);
        let names = |names: &[&str]| {
            Reply::json(
                &Value::from(names.iter().map(|n| json!({"name": n})).collect::<Vec<_>>())
                    .to_string(),
            )
        };
        let raw = |text: &str| Reply {
            status: 200,
            headers: vec![("Content-Type".into(), "text/plain".into())],
            body: text.into(),
        };
        let mut gets = BTreeMap::new();
        let mut get = |path: &str, reply: Reply| gets.insert(format!("/repos/o/r/{path}"), reply);
        get("contents", names(&["renovate.json", "SECURITY.md", ".github", "src"]));
        get("contents/.github", names(&["CODEOWNERS", "workflows"]));
        get("contents/.github/workflows", names(&["ci.yml"]));
        get(
            "contents/renovate.json",
            raw(
                r#"{"extends": ["config:recommended"], "schedule": ["* 0-5 * * 1"], "packageRules": [{"matchUpdateTypes": ["patch"], "automerge": true}]}"#,
            ),
        );
        get("issues", Reply::json(r#"[{"number": 3, "title": "Dependency Dashboard"}]"#));
        get("dependabot/alerts", Reply::json("[]"));
        get("code-scanning/alerts", Reply::json("[]"));
        get("secret-scanning/alerts", Reply::json("[]"));
        get("rulesets/7", Reply::json(&json!({"id": 7, "name": "main", "target": "branch", "enforcement": "active", "bypass_actors": []}).to_string()));
        get(
            "vulnerability-alerts",
            Reply { status: 204, headers: Vec::new(), body: String::new() },
        );
        get("private-vulnerability-reporting", Reply::json(r#"{"enabled": true}"#));
        get("code-scanning/default-setup", Reply::json(r#"{"state": "configured"}"#));
        get("immutable-releases", Reply::json(r#"{"enabled": true}"#));
        get(
            "actions/permissions",
            Reply::json(
                r#"{"enabled": true, "allowed_actions": "all", "sha_pinning_required": true}"#,
            ),
        );
        get(
            "actions/permissions/workflow",
            Reply::json(
                r#"{"default_workflow_permissions": "read", "can_approve_pull_request_reviews": false}"#,
            ),
        );
        get("codeowners/errors", Reply::json(r#"{"errors": []}"#));
        Self {
            repo,
            rules: Reply::json(&rules.to_string()),
            pulls: BTreeMap::new(),
            files: BTreeMap::new(),
            checks: BTreeMap::from([("main".to_owned(), "success")]),
            gets,
            merge_says: None,
            patch_is_lost: false,
        }
    }

    /// One of Renovate's pull requests, mergeable, its checks passed.
    fn update(&mut self, number: u64, title: &str, branch: &str, head: char) -> &mut Value {
        self.checks.insert(sha(head), "success");
        self.files.insert(number, json!([{"filename": "Cargo.lock", "status": "modified", "additions": 3, "deletions": 1, "patch": "@@ -1,2 +1,2 @@\n a\n-b\n+c"}]));
        self.pulls.entry(number).or_insert_with(|| a_pull(number, title, BOT, branch, head))
    }

    // One arm for each request the pretend GitHub answers.
    #[allow(clippy::too_many_lines)]
    fn answer(&mut self, seen: &Seen) -> Reply {
        let path = seen.path.split('?').next().unwrap_or_default().to_owned();
        let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
        let number = |text: &str| text.parse::<u64>().unwrap_or(0);
        match (seen.method.as_str(), parts.as_slice()) {
            ("POST", ["graphql"]) => {
                Reply::status(403, r#"{"message":"GraphQL is not let through here"}"#)
            }
            ("GET", ["repos", "o", "r"]) => Reply::json(&self.repo.to_string()),
            ("PATCH", ["repos", "o", "r"]) => {
                let body: Value = serde_json::from_str(&seen.body).unwrap();
                if !self.patch_is_lost {
                    for (key, value) in body.as_object().unwrap() {
                        if key == "security_and_analysis" {
                            for (switch, to) in value.as_object().unwrap() {
                                self.repo["security_and_analysis"][switch] = to.clone();
                            }
                        } else {
                            self.repo[key] = value.clone();
                        }
                    }
                }
                Reply::json(&self.repo.to_string())
            }
            ("PUT", ["repos", "o", "r", "actions", "permissions", "workflow"]) => {
                let body: Value = serde_json::from_str(&seen.body).unwrap();
                let held = self.gets.get(&path).map_or_default(|r| r.body.clone());
                let mut now: Value = serde_json::from_str(&held).unwrap();
                for (key, value) in body.as_object().unwrap() {
                    now[key] = value.clone();
                }
                self.gets.insert(path, Reply::json(&now.to_string()));
                Reply { status: 204, headers: Vec::new(), body: String::new() }
            }
            ("GET", ["repos", "o", "r", "rules", "branches", "main"]) => self.rules.clone(),
            ("GET", ["repos", "o", "r", "pulls"]) => {
                let open: Vec<Value> = self
                    .pulls
                    .values()
                    .filter(|p| p["state"] == "open")
                    .map(|p| {
                        // A listing does not say whether a pull request can merge.
                        let mut listed = p.clone();
                        listed.as_object_mut().unwrap().retain(|k, _| !k.starts_with("mergeable"));
                        listed
                    })
                    .collect();
                Reply::json(&Value::from(open).to_string())
            }
            ("GET", ["repos", "o", "r", "pulls", n]) => self
                .pulls
                .get(&number(n))
                .map_or_else(Reply::not_found, |p| Reply::json(&p.to_string())),
            ("GET", ["repos", "o", "r", "pulls", n, "files"]) => Reply::json(
                &self.files.get(&number(n)).cloned().unwrap_or_else(|| json!([])).to_string(),
            ),
            ("GET", ["repos", "o", "r", "pulls", _, "reviews" | "comments"]) => Reply::json("[]"),
            ("PUT", ["repos", "o", "r", "pulls", n, "merge"]) => {
                if let Some(no) = &self.merge_says {
                    return no.clone();
                }
                let body: Value = serde_json::from_str(&seen.body).unwrap();
                let Some(pull) = self.pulls.get_mut(&number(n)) else { return Reply::not_found() };
                if body["sha"] != pull["head"]["sha"] {
                    return Reply::status(
                        409,
                        r#"{"message":"Head branch was modified. Review and try the merge again."}"#,
                    );
                }
                pull["merged"] = json!(true);
                pull["state"] = json!("closed");
                Reply::json(&json!({"merged": true, "sha": sha('f'), "message": "Pull Request successfully merged"}).to_string())
            }
            ("POST", ["repos", "o", "r", "pulls", n, "reviews"]) => {
                let body: Value = serde_json::from_str(&seen.body).unwrap();
                let state = match body["event"].as_str() {
                    Some("REQUEST_CHANGES") => "CHANGES_REQUESTED",
                    Some("COMMENT") => "COMMENTED",
                    _ => "APPROVED",
                };
                if let Some(pull) = self.pulls.get_mut(&number(n))
                    && state == "APPROVED"
                {
                    pull["mergeable_state"] = json!("clean");
                }
                Reply::json(
                    &json!({"id": 1, "state": state, "html_url": format!("https://github.com/o/r/pull/{n}#pullrequestreview-1")})
                        .to_string(),
                )
            }
            ("POST", ["repos", "o", "r", "issues", n, "comments"]) => {
                if let Some(pull) = self.pulls.get_mut(&number(n)) {
                    pull["comments"] =
                        json!(pull["comments"].as_u64().unwrap_or(0).saturating_add(1));
                }
                Reply::status(
                    201,
                    r#"{"html_url": "https://github.com/o/r/pull/1#issuecomment-9"}"#,
                )
            }
            ("GET", ["repos", "o", "r", "commits", at, "check-runs"]) => {
                let runs = match self.checks.get(*at).copied() {
                    None => json!([]),
                    Some("pending") => {
                        json!([{"name": "ci", "status": "in_progress", "conclusion": null, "app": {"id": 15368, "slug": "github-actions"}}])
                    }
                    Some(how) => {
                        json!([{"name": "ci", "status": "completed", "conclusion": how, "app": {"id": 15368, "slug": "github-actions"}}])
                    }
                };
                Reply::json(
                    &json!({"total_count": runs.as_array().unwrap().len(), "check_runs": runs})
                        .to_string(),
                )
            }
            ("GET", ["repos", "o", "r", "commits", at, "status"]) => Reply::json(
                &json!({"sha": at, "state": "pending", "total_count": 0, "statuses": []})
                    .to_string(),
            ),
            ("GET", _) => self.gets.get(&path).cloned().unwrap_or_else(Reply::not_found),
            _ => Reply::status(405, r#"{"message":"this pretend GitHub does not take that"}"#),
        }
    }
}

/// The pretend GitHub, running, and the handle that changes it mid-test.
struct Fake {
    stub: Stub,
    world: Arc<Mutex<World>>,
}

impl Fake {
    fn start(world: World) -> Self {
        let world = Arc::new(Mutex::new(world));
        let held = Arc::clone(&world);
        let stub = serve(move |seen, _| held.lock().unwrap().answer(seen)).unwrap();
        Self { stub, world }
    }

    fn change(&self, how: impl FnOnce(&mut World)) {
        how(&mut self.world.lock().unwrap());
    }

    fn session(&self) -> Session {
        let mut session =
            Session::new(Client::with_base("t", &self.stub.base), Config::built_in().unwrap());
        session.pause = Duration::ZERO;
        session
    }

    /// The writes that reached it, as request lines.
    fn writes(&self) -> Vec<String> {
        self.stub.writes().iter().map(Seen::line).collect()
    }

    /// Runs `stockpot skim <words>` against it, in a directory that is no
    /// checkout.
    fn skim(&self, words: &[&str]) -> (Result<(), String>, String) {
        let dir = tempfile::tempdir().unwrap();
        self.skim_in(dir.path(), words)
    }

    fn skim_in(&self, dir: &Path, words: &[&str]) -> (Result<(), String>, String) {
        run(&self.session(), dir, words)
    }

    /// [`Self::skim`] with pending reviews kept under `state`.
    fn skim_kept(&self, state: &Path, words: &[&str]) -> (Result<(), String>, String) {
        let dir = tempfile::tempdir().unwrap();
        run(&self.session().with_state(Some(state.to_owned())), dir.path(), words)
    }
}

/// Runs `stockpot skim <words>` in `dir` with `session`, and gives what it
/// answered and what it printed.
fn run(session: &Session, dir: &Path, words: &[&str]) -> (Result<(), String>, String) {
    let cli =
        Top::try_parse_from(std::iter::once("skim").chain(words.iter().copied())).unwrap().cli;
    let mut out = Vec::new();
    let done = skim::run_in(&cli, session, dir, &mut out).map_err(|e| format!("{e:#}"));
    (done, String::from_utf8(out).unwrap())
}

#[derive(Parser)]
struct Top {
    #[command(flatten)]
    cli: skim::Cli,
}

/// The digest a printed plan names.
fn digest_in(text: &str) -> String {
    let (_, digest) = text.rsplit_once("--expect ").expect("the plan says how to run it");
    digest.trim().to_owned()
}

// ── Reading ──────────────────────────────────────────────────────────────

#[test]
fn a_repository_in_good_order_reads_as_one() {
    let mut world = World::new();
    world.update(
        1,
        "chore(deps): update rust crate serde to v1.0.230",
        "renovate/serde-1.x",
        'a',
    )["body"] = json!("| Package | Change |\n|---|---|\n| serde | `1.0.229` → `1.0.230` |");
    let fake = Fake::start(world);
    let repo = fake.session().repo("o", "r", Wants::ALL).unwrap();
    assert_eq!(repo.unread, []);
    assert_eq!(repo.ci.state.as_str(), "passing");
    assert_eq!(repo.merge_methods, ["squash"]);
    assert_eq!(repo.renovate.config, "renovate.json");
    assert_eq!(repo.renovate.dashboard, 3);
    assert_eq!(repo.renovate.findings, Vec::<String>::new());
    let update = &repo.updates[0];
    assert_eq!(update.update.as_ref().unwrap().kind, Kind::Patch);
    assert_eq!(update.readiness.state, Readiness::Ready, "{}", update.readiness.why);
    let not_passing: Vec<_> = repo
        .posture
        .iter()
        .filter(|c| c.verdict != Verdict::Pass)
        .map(|c| (&c.id, &c.read))
        .collect();
    assert_eq!(not_passing.len(), 0, "{not_passing:?}");
    assert_eq!(repo.posture.len(), 25);
    assert_eq!(fake.writes(), Vec::<String>::new());
    // Reading sends the token as a header and nothing else writes it down.
    assert!(
        fake.stub.seen().iter().all(|s| s.method == "GET" && s.auth.as_deref() == Some("Bearer t"))
    );
}

#[test]
fn a_source_that_refuses_is_unread_and_never_clean() {
    let mut world = World::new();
    let no = Reply::status(403, r#"{"message":"Resource not accessible by integration"}"#);
    world.rules = no.clone();
    world.gets.insert("/repos/o/r/code-scanning/alerts".into(), no.clone());
    world.gets.insert("/repos/o/r/actions/permissions".into(), no);
    world.gets.insert("/repos/o/r/dependabot/alerts".into(), Reply::json(r#"[{"number":1,"state":"open","security_advisory":{"severity":"high"},"security_vulnerability":{"severity":"high","package":{"name":"x"}}}]"#));
    let fake = Fake::start(world);
    let repo = fake.session().repo("o", "r", Wants::ALL).unwrap();
    let unread: Vec<String> = repo.unread.iter().map(skim::model::Unread::line).collect();
    assert!(
        unread.iter().any(
            |u| u.starts_with("could not read the rules of main (403: Resource not accessible")
        ),
        "{unread:?}"
    );
    assert!(
        unread.iter().any(|u| u.starts_with("could not read the code scanning alerts (403")),
        "{unread:?}"
    );
    let check = |id: &str| repo.posture.iter().find(|c| c.id == id).unwrap();
    // What could not be read is unknown, with the status: never a pass.
    for id in ["branch-rules", "pr-required", "status-checks", "sha-pinning", "open-alerts"] {
        assert_ne!(check(id).verdict, Verdict::Pass, "{id}");
    }
    assert_eq!(check("sha-pinning").verdict, Verdict::Unknown);
    assert!(check("sha-pinning").read.contains("403"));
    assert!(check("sha-pinning").fix.is_none(), "no fix is planned on a value that was not read");
    assert_eq!((repo.alerts.dependabot, repo.alerts.high), (1, 1));

    let (done, text) = fake.skim(&["repos", "--repo", "o/r"]);
    done.unwrap();
    assert!(text.contains("1 open, 1 urgent, 1 unread"), "{text}");
    assert!(
        text.contains("Not everything could be read. What is missing is not known to be fine:")
    );
    assert!(text.contains("o/r: could not read the code scanning alerts (403: "));
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn a_repository_that_cannot_be_read_is_an_error_alone_and_a_line_among_others() {
    let fake = Fake::start(World::new());
    let (done, _) = fake.skim(&["prs", "o/nope"]);
    assert!(
        done.unwrap_err().contains("404"),
        "one repository asked for and not there is an error"
    );
    let (done, text) = fake.skim(&["repos", "--repo", "o/r", "--repo", "o/nope"]);
    done.unwrap();
    assert!(text.contains("  o/nope: could not be read (404: Not Found)\n"), "{text}");
    assert!(text.starts_with("o: 1 repository\n"), "{text}");
}

#[test]
fn text_from_github_is_made_safe_before_it_is_printed() {
    let mut world = World::new();
    world.update(
        1,
        "bump \u{1b}]0;owned\u{7} the lock file \u{202e}",
        "renovate/lock-file-maintenance",
        'a',
    );
    world.files.insert(1, json!([{"filename": "a\u{1b}[2J.txt", "status": "modified", "patch": "@@ -1 +1 @@\n-x\u{1b}[31m\n+y"}]));
    let fake = Fake::start(world);
    for words in [
        vec!["updates", "o/r"],
        vec!["prs", "o/r"],
        vec!["pr", "o/r#1", "--diff"],
        vec!["updates", "o/r", "--merge-ready"],
        vec!["pr", "o/r#1", "--json"],
    ] {
        let (done, text) = fake.skim(&words);
        done.unwrap();
        assert!(!text.contains(['\u{1b}', '\u{7}', '\u{202e}']), "{words:?}: {text:?}");
        assert!(text.contains("owned"), "{words:?}");
    }
}

// ── Updates and their plan ───────────────────────────────────────────────

/// Two updates that are ready, one major, one held by the seeded rule, one
/// with failed checks, a draft, and a person's branch named like Renovate's.
fn busy() -> World {
    let mut world = World::new();
    world.update(
        1,
        "chore(deps): update rust crate serde to v1.0.230",
        "renovate/serde-1.x",
        'a',
    )["body"] = json!("| Package | Change |\n|---|---|\n| serde | `1.0.229` → `1.0.230` |");
    world.update(2, "chore(deps): lock file maintenance", "renovate/lock-file-maintenance", 'b');
    world.update(
        3,
        "chore(deps): update actions/checkout action to v7",
        "renovate/actions-checkout-7.x",
        'c',
    )["body"] = json!(
        "| Package | Type | Update | Change |\n|---|---|---|---|\n| actions/checkout | action | major | `v6.0.1` → `v7.0.0` |"
    );
    world.update(
        4,
        "chore(deps): update dependency mcp to v1.30.0 [security]",
        "renovate/pypi-mcp-vulnerability",
        'd',
    )["labels"] = json!([{"name": "security"}]);
    world
        .files
        .insert(4, json!([{"filename": ".github/requirements/semgrep.txt", "status": "modified"}]));
    world.update(5, "chore(deps): update rust crate regex to v1.12.4", "renovate/regex-1.x", 'e')
        ["body"] = json!("| Package | Change |\n|---|---|\n| regex | `1.12.3` → `1.12.4` |");
    world.checks.insert(sha('e'), "failure");
    world.update(6, "chore(deps): update rust crate jiff to v0.2.30", "renovate/jiff-0.x", '6')["draft"] =
        json!(true);
    world.pulls.insert(7, a_pull(7, "Tidy the readme", "dev", "renovate/not-really", '7'));
    world.checks.insert(sha('7'), "success");
    world
}

#[test]
fn updates_are_sorted_into_ready_and_held_with_the_reason() {
    let fake = Fake::start(busy());
    let (done, text) = fake.skim(&["updates", "o/r"]);
    done.unwrap();
    assert!(text.starts_with("o/r: 6 updates, 3 ready\n"), "{text}");
    assert!(text.contains("#1  ready"));
    assert!(
        text.contains(
            "patch: 1.0.229 to 1.0.230. GitHub says it can merge and all 1 checks passed."
        ),
        "{text}"
    );
    assert!(text.contains("#4  held"));
    assert!(text.contains("security. The rule semgrep-pins holds it: Renovate's security updates of mcp and opentelemetry-api"), "{text}");
    assert!(text.contains("#5  checks_failed"));
    assert!(text.contains("#6  draft"));
    assert!(
        !text.contains("Tidy the readme"),
        "a person's pull request is not an update, whatever its branch is called"
    );
    let (_, prs) = fake.skim(&["prs", "o/r"]);
    assert!(
        prs.starts_with("o/r: 7 open pull requests\n") && prs.contains("Tidy the readme"),
        "{prs}"
    );
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn a_plan_only_reads_and_ends_with_how_to_run_it() {
    let fake = Fake::start(busy());
    let (done, text) = fake.skim(&["updates", "o/r", "--merge-ready"]);
    done.unwrap();
    assert!(text.starts_with("Plan: merge the updates that are ready (2 steps, digest "), "{text}");
    assert!(
        text.contains(" 1. merge o/r#1 (squash): chore(deps): update rust crate serde to v1.0.230")
    );
    assert!(text.contains("      sends  PUT /repos/o/r/pulls/1/merge\n"));
    assert!(text.contains(&format!(r#"{{"merge_method":"squash","sha":"{}"}}"#, sha('a'))));
    assert!(text.contains(&format!(
        "      alone  stockpot skim pr o/r#2 --merge=squash --head {} --apply",
        sha('b')
    )));
    assert!(
        text.contains("o/r#3  A major update is not merged unless asked for: add --include-major.")
    );
    assert!(text.contains("o/r#4  held: The rule semgrep-pins holds it"));
    assert!(text.contains("o/r#5  checks_failed: "));
    assert!(text.contains("o/r#6  draft: It is a draft."));
    let last = text.trim_end().lines().last().unwrap();
    assert_eq!(
        last,
        format!(
            "Nothing was changed. To run this plan: stockpot skim updates o/r --merge-ready --apply --expect {}",
            digest_in(&text)
        )
    );
    // --plan is the name of the default.
    let (_, named) = fake.skim(&["updates", "o/r", "--merge-ready", "--plan"]);
    assert_eq!(named, text);
    assert!(fake.writes().is_empty(), "a plan sends nothing: {:?}", fake.writes());
    assert!(fake.stub.seen().iter().all(|s| s.method == "GET"));
}

#[test]
fn apply_merges_what_was_planned_with_the_head_it_was_planned_for() {
    let fake = Fake::start(busy());
    let (_, shown) = fake.skim(&["updates", "o/r", "--merge-ready"]);
    let digest = digest_in(&shown);
    let (done, text) =
        fake.skim(&["updates", "o/r", "--merge-ready", "--apply", "--expect", &digest]);
    done.unwrap();
    assert_eq!(fake.writes(), ["PUT /repos/o/r/pulls/1/merge", "PUT /repos/o/r/pulls/2/merge"]);
    let sent: Vec<Value> =
        fake.stub.writes().iter().map(|w| serde_json::from_str(&w.body).unwrap()).collect();
    assert_eq!(sent[0], json!({"sha": sha('a'), "merge_method": "squash"}));
    assert_eq!(sent[1], json!({"sha": sha('b'), "merge_method": "squash"}));
    assert!(text.contains("      done   (200) o/r#1 is merged into main as fffffff."), "{text}");
    assert!(text.ends_with("2 of 2 steps done.\n"), "{text}");
    // The held ones were never sent, and still are not when asked again.
    let (done, again) = fake.skim(&["updates", "o/r", "--merge-ready", "--apply"]);
    done.unwrap();
    assert!(again.contains("0 of 0 steps done."), "{again}");
    assert_eq!(fake.writes().len(), 2);
}

#[test]
fn a_major_is_merged_only_when_asked_for_and_a_held_one_never() {
    let fake = Fake::start(busy());
    let (done, text) =
        fake.skim(&["updates", "o/r", "--merge-ready", "--include-major", "--apply"]);
    done.unwrap();
    assert_eq!(
        fake.writes(),
        [
            "PUT /repos/o/r/pulls/1/merge",
            "PUT /repos/o/r/pulls/2/merge",
            "PUT /repos/o/r/pulls/3/merge"
        ]
    );
    assert!(text.contains("o/r#4  held: The rule semgrep-pins holds it"), "{text}");
    // Named outright, the held one is still not merged, and the command fails.
    let (done, text) = fake.skim(&["pr", "o/r#4", "--merge", "--apply"]);
    assert!(done.unwrap_err().contains("Not everything you asked for was planned"));
    assert!(text.contains("merge o/r#4  held: The rule semgrep-pins holds it"), "{text}");
    assert_eq!(fake.writes().len(), 3);
}

#[test]
fn a_plan_that_is_not_the_one_shown_is_not_run() {
    let fake = Fake::start(busy());
    let (_, shown) = fake.skim(&["updates", "o/r", "--merge-ready"]);
    let digest = digest_in(&shown);
    // The lock file update gets a new commit after the plan was read.
    fake.change(|w| {
        w.pulls.get_mut(&2).unwrap()["head"]["sha"] = json!(sha('9'));
        w.checks.insert(sha('9'), "success");
    });
    let (done, text) =
        fake.skim(&["updates", "o/r", "--merge-ready", "--apply", "--expect", &digest]);
    let why = done.unwrap_err();
    assert!(why.starts_with("The plan is not the one you were shown: its digest is "), "{why}");
    assert!(why.contains(&format!("not {digest}. Nothing was changed.")));
    assert!(text.starts_with("Plan: "), "the plan as it is now is printed: {text}");
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn a_step_whose_ground_moved_is_refused_and_the_rest_is_not_tried() {
    let fake = Fake::start(busy());
    let session = fake.session();
    let repo = session.repo("o", "r", Wants::PULLS).unwrap();
    let made = plan::merge_ready(&[repo], MergeOptions::default(), &[]);
    assert_eq!(made.steps.len(), 2);
    // Between the plan and the yes, a check on the first one goes red.
    fake.change(|w| {
        w.checks.insert(sha('a'), "failure");
    });
    let report = apply::apply(&session, &made);
    let Outcome::Refused { why } = &report[0].outcome else { panic!("{:?}", report[0]) };
    assert!(why.starts_with("It is no longer ready (checks_failed): "), "{why}");
    assert_eq!(report[1].outcome, Outcome::Skipped);
    assert_eq!(fake.writes(), Vec::<String>::new());

    // A head that moved is refused before anything is sent, too.
    fake.change(|w| {
        w.checks.insert(sha('a'), "success");
        w.pulls.get_mut(&1).unwrap()["head"]["sha"] = json!(sha('9'));
        w.checks.insert(sha('9'), "success");
    });
    let report = apply::apply(&session, &made);
    assert_eq!(
        report[0].outcome,
        Outcome::Refused {
            why: "Its head moved from aaaaaaa to 9999999 since the plan was made.".into()
        }
    );
    // And so is one that someone merged or closed in the meantime.
    fake.change(|w| w.pulls.get_mut(&1).unwrap()["state"] = json!("closed"));
    let report = apply::apply(&session, &made);
    assert_eq!(report[0].outcome, Outcome::Refused { why: "It is no longer open.".into() });
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn apply_stops_at_the_first_failure_and_never_sends_a_write_twice() {
    let mut world = busy();
    world.merge_says = Some(Reply::status(405, r#"{"message":"Pull Request is not mergeable"}"#));
    let fake = Fake::start(world);
    let (done, text) = fake.skim(&["updates", "o/r", "--merge-ready", "--apply"]);
    assert_eq!(done.unwrap_err(), "0 of 2 step(s) done. It stopped at step 1.");
    assert!(
        text.contains("      failed (405) GitHub answered 405: Pull Request is not mergeable"),
        "{text}"
    );
    assert!(text.contains("      skipped  An earlier step did not succeed."));
    assert!(text.contains("      sent   nothing"));
    assert_eq!(
        fake.writes(),
        ["PUT /repos/o/r/pulls/1/merge"],
        "one try, and the second step not at all"
    );

    // A 5xx is not tried again either.
    let mut world = busy();
    world.merge_says = Some(Reply::status(502, r#"{"message":"Server Error"}"#));
    let fake = Fake::start(world);
    let (done, _) = fake.skim(&["updates", "o/r", "--merge-ready", "--apply"]);
    assert!(done.is_err());
    assert_eq!(fake.writes().len(), 1);
}

#[test]
fn flags_that_change_nothing_alone_say_what_they_need() {
    let fake = Fake::start(busy());
    assert_eq!(
        fake.skim(&["updates", "o/r", "--apply"]).0.unwrap_err(),
        "--apply needs --merge-ready"
    );
    assert_eq!(fake.skim(&["secure", "o/r", "--apply"]).0.unwrap_err(), "--apply needs --fix");
    assert!(
        fake.skim(&["pr", "o/r#1", "--apply"])
            .0
            .unwrap_err()
            .starts_with("--apply needs something to do")
    );
    assert_eq!(fake.writes(), Vec::<String>::new());
    // clap refuses the combinations that make no sense before anything is read.
    for words in [
        vec!["updates", "o/r", "--merge-ready", "--plan", "--apply"],
        vec!["updates", "o/r", "--merge-ready", "--expect", "abc"],
        vec!["updates", "o/r", "--include-major"],
        vec!["updates", "o/r", "--owner", "o"],
        vec!["--json", "prs"],
    ] {
        assert!(
            Top::try_parse_from(std::iter::once("skim").chain(words.iter().copied())).is_err(),
            "{words:?}"
        );
    }
}

// ── One pull request ─────────────────────────────────────────────────────

#[test]
fn a_pull_request_is_shown_with_its_files_checks_and_reviews() {
    let fake = Fake::start(busy());
    let (done, text) = fake.skim(&["pr", "o/r#1"]);
    done.unwrap();
    assert!(
        text.starts_with("o/r#1  chore(deps): update rust crate serde to v1.0.230\n"),
        "{text}"
    );
    assert!(text.contains(
        "  open, by renovate[bot], renovate/serde-1.x into main, head aaaaaaa, updated 2026-12-20"
    ));
    assert!(text.contains("  update: patch, 1.0.229 to 1.0.230"));
    assert!(text.contains("  ready: GitHub says it can merge"));
    assert!(text.contains("Files (1), +3 -1\n  M  Cargo.lock  +3 -1"));
    assert!(text.contains("Checks (1): 0 failed, 0 pending, 1 passed\n  passed  ci (required)  success  github-actions"));
    assert!(text.contains("Reviews (0)\n  none"));
    assert!(!text.contains("@@"), "the patches are shown when asked for");
    let (_, with_diff) =
        fake.skim(&["pr", "https://github.com/o/r/pull/1", "--diff", "Cargo.lock"]);
    assert!(with_diff.contains("--- Cargo.lock (modified, +3 -1)\n@@ -1,2 +1,2 @@\n    1     1  a\n    2       -b\n          2 +c\n"), "{with_diff}");
    let (_, json) = fake.skim(&["pr", "o/r#1", "--json"]);
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["schema"], 1);
    assert_eq!(v["pull"]["summary"]["readiness"]["state"], "ready");
    assert_eq!(
        v["pull"]["files"][0]["hunks"][0]["lines"][1],
        json!({"kind": "removed", "old": 2, "new": null, "text": "b"})
    );
    assert_eq!(fake.writes(), Vec::<String>::new());
    assert!(fake.skim(&["pr", "o/r"]).0.is_err(), "a repository is not a pull request");
}

#[test]
fn a_bare_number_means_the_checkout_you_are_in() {
    let fake = Fake::start(busy());
    let dir = tempfile::tempdir().unwrap();
    let git = dir.path().join(".git");
    std::fs::create_dir_all(&git).unwrap();
    std::fs::write(git.join("HEAD"), format!("{}\n", sha('a'))).unwrap();
    std::fs::write(git.join("config"), "[remote \"origin\"]\n\turl = https://github.com/o/r.git\n")
        .unwrap();
    let (done, text) = fake.skim_in(dir.path(), &["pr", "7"]);
    done.unwrap();
    assert!(text.starts_with("o/r#7  Tidy the readme\n"), "{text}");
    let (done, text) = fake.skim_in(dir.path(), &["updates"]);
    done.unwrap();
    assert!(text.starts_with("o/r: 6 updates"), "{text}");
    // Outside a checkout there is nothing to go by, and it says what to do.
    let nowhere = tempfile::tempdir().unwrap();
    let why = fake.skim_in(nowhere.path(), &["updates"]).0.unwrap_err();
    assert!(
        why.starts_with(
            "This is not a checkout of a GitHub repository. Say which: OWNER/NAME, or --owner OWNER"
        ),
        "{why}"
    );
}

#[test]
fn approving_and_merging_one_pull_request_is_a_plan_then_two_requests_in_order() {
    let fake = Fake::start(busy());
    let (done, text) =
        fake.skim(&["pr", "o/r#7", "--comment", "looks right", "--approve", "--merge"]);
    done.unwrap();
    assert!(text.starts_with("Plan: o/r#7: Tidy the readme (3 steps, digest "), "{text}");
    let last = text.trim_end().lines().last().unwrap();
    assert_eq!(
        last,
        format!(
            "Nothing was changed. To run this plan: stockpot skim pr o/r#7 --comment 'looks right' --approve --merge --head {} --apply --expect {}",
            sha('7'),
            digest_in(&text)
        )
    );
    assert_eq!(fake.writes(), Vec::<String>::new());

    let digest = digest_in(&text);
    let head = sha('7');
    let (done, text) = fake.skim(&[
        "pr",
        "o/r#7",
        "--comment",
        "looks right",
        "--approve",
        "--merge",
        "--head",
        &head,
        "--apply",
        "--expect",
        &digest,
    ]);
    done.unwrap();
    assert_eq!(
        fake.writes(),
        [
            "POST /repos/o/r/issues/7/comments",
            "POST /repos/o/r/pulls/7/reviews",
            "PUT /repos/o/r/pulls/7/merge"
        ]
    );
    let sent = fake.stub.writes();
    assert_eq!(
        serde_json::from_str::<Value>(&sent[0].body).unwrap(),
        json!({"body": "looks right"})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&sent[1].body).unwrap(),
        json!({"commit_id": head, "event": "APPROVE"})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&sent[2].body).unwrap(),
        json!({"sha": head, "merge_method": "squash"})
    );
    assert!(
        text.contains(
            "o/r#7 now has 1 comment(s). Yours: https://github.com/o/r/pull/1#issuecomment-9"
        ),
        "{text}"
    );
    assert!(text.contains("o/r#7 is approved. It now reads ready: "), "{text}");
    assert!(text.contains("o/r#7 is merged into main as fffffff."), "{text}");
}

#[test]
fn a_head_that_is_not_the_one_named_changes_nothing() {
    let fake = Fake::start(busy());
    let other = sha('0');
    let (done, text) = fake.skim(&["pr", "o/r#7", "--approve", "--head", &other, "--apply"]);
    assert!(done.is_err());
    assert!(text.contains("Its head is now 7777777, not 0000000"), "{text}");
    assert_eq!(fake.writes(), Vec::<String>::new());
    // A method the repository does not allow is not planned either.
    let (done, text) = fake.skim(&["pr", "o/r#7", "--merge=rebase", "--apply"]);
    assert!(done.is_err());
    assert!(text.contains("A rebase merge is not allowed here (allowed: squash)."), "{text}");
    assert_eq!(fake.writes(), Vec::<String>::new());
}

// ── A review with comments on lines ──────────────────────────────────────

/// A review of pull request 1 kept under `state`: a comment on the added
/// line and one on the removed line of `Cargo.lock`.
fn kept_review(state: &Path, head: char) -> Pending {
    let mut kept = Pending::new("o", "r", 1, &sha(head));
    kept.put("Cargo.lock", 2, "RIGHT", "why c?");
    kept.put("Cargo.lock", 2, "LEFT", "b was fine");
    "two questions".clone_into(&mut kept.summary);
    kept.verdict = Some(PendingVerdict::RequestChanges);
    kept.save(state).unwrap();
    kept
}

#[test]
fn a_kept_review_is_shown_with_the_pull_request_and_nothing_is_sent() {
    let fake = Fake::start(busy());
    let state = tempfile::tempdir().unwrap();
    kept_review(state.path(), 'a');
    let (done, text) = fake.skim_kept(state.path(), &["pr", "o/r#1"]);
    done.unwrap();
    assert!(
        text.contains(
            "Your review, not sent (2 comments)\n  Cargo.lock:2  why c?\n  Cargo.lock:2 (old)  b was fine\n  verdict: request changes\n  summary: two questions\n  See the plan that sends it: stockpot skim pr o/r#1 --review request-changes"
        ),
        "{text}"
    );
    let (_, json) = fake.skim_kept(state.path(), &["pr", "o/r#1", "--json"]);
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["pending"]["notes"][1]["side"], "LEFT");
    // Without a place to keep reviews there is nothing to show.
    assert!(!fake.skim(&["pr", "o/r#1"]).1.contains("Your review"));
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn a_review_is_a_plan_then_one_request_and_then_it_is_no_longer_pending() {
    let fake = Fake::start(busy());
    let state = tempfile::tempdir().unwrap();
    kept_review(state.path(), 'a');
    let (done, text) =
        fake.skim_kept(state.path(), &["pr", "o/r#1", "--review", "request-changes"]);
    done.unwrap();
    assert!(text.contains(" 1. submit a review on o/r#1: request changes, 2 comments"), "{text}");
    assert!(text.contains("      sends  POST /repos/o/r/pulls/1/reviews"), "{text}");
    let head = sha('a');
    assert!(
        text.trim_end().ends_with(&format!(
            "Nothing was changed. To run this plan: stockpot skim pr o/r#1 --review request-changes --summary 'two questions' --head {head} --apply --expect {}",
            digest_in(&text)
        )),
        "{text}"
    );
    assert_eq!(fake.writes(), Vec::<String>::new());
    let kept = Pending::path(state.path(), "o", "r", 1).unwrap();
    assert!(kept.exists(), "a plan sends nothing and drops nothing");

    let digest = digest_in(&text);
    let (done, text) = fake.skim_kept(
        state.path(),
        &[
            "pr",
            "o/r#1",
            "--review",
            "request-changes",
            "--head",
            &head,
            "--apply",
            "--expect",
            &digest,
        ],
    );
    done.unwrap();
    assert_eq!(fake.writes(), ["POST /repos/o/r/pulls/1/reviews"]);
    assert_eq!(
        serde_json::from_str::<Value>(&fake.stub.writes()[0].body).unwrap(),
        json!({
            "commit_id": head, "event": "REQUEST_CHANGES", "body": "two questions",
            "comments": [
                {"path": "Cargo.lock", "line": 2, "side": "RIGHT", "body": "why c?"},
                {"path": "Cargo.lock", "line": 2, "side": "LEFT", "body": "b was fine"},
            ],
        })
    );
    assert!(
        text.contains(
            "Your review of o/r#1 is in (changes requested). https://github.com/o/r/pull/1#pullrequestreview-1"
        ),
        "{text}"
    );
    assert!(!kept.exists(), "what was sent is not pending any more");
    // Asked again, there are no comments left to send twice.
    let (done, text) =
        fake.skim_kept(state.path(), &["pr", "o/r#1", "--review", "comment", "--apply"]);
    assert!(done.is_err());
    assert!(text.contains("A review that only comments needs a summary"), "{text}");
    assert_eq!(fake.writes().len(), 1);
}

#[test]
fn a_review_whose_comments_moved_or_changed_is_not_sent() {
    let fake = Fake::start(busy());
    let state = tempfile::tempdir().unwrap();
    let mut kept = kept_review(state.path(), 'a');
    let (_, text) = fake.skim_kept(state.path(), &["pr", "o/r#1", "--review", "comment"]);
    let digest = digest_in(&text);
    // One more word after the plan was shown: the digest no longer fits.
    kept.put("Cargo.lock", 2, "RIGHT", "why c, really?");
    kept.save(state.path()).unwrap();
    let (done, text) = fake.skim_kept(
        state.path(),
        &["pr", "o/r#1", "--review", "comment", "--apply", "--expect", &digest],
    );
    assert!(done.unwrap_err().contains("The plan is not the one you were shown"), "{text}");
    // The pull request moved under the comments.
    fake.change(|w| {
        w.pulls.get_mut(&1).unwrap()["head"]["sha"] = json!(sha('9'));
        w.checks.insert(sha('9'), "success");
    });
    let (done, text) =
        fake.skim_kept(state.path(), &["pr", "o/r#1", "--review", "comment", "--apply"]);
    assert!(done.is_err());
    assert!(
        text.contains("Your 2 comment(s) were written at aaaaaaa and its head is now 9999999."),
        "{text}"
    );
    // A kept file that does not parse stops a review, and is left alone.
    let path = Pending::path(state.path(), "o", "r", 1).unwrap();
    std::fs::write(&path, "{").unwrap();
    let (done, _) =
        fake.skim_kept(state.path(), &["pr", "o/r#1", "--review", "approve", "--apply"]);
    assert!(done.unwrap_err().contains("is not a pending review"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    assert!(fake.skim_kept(state.path(), &["pr", "o/r#1"]).0.is_ok(), "looking still works");
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn an_approving_review_and_a_merge_are_two_requests_in_order() {
    let fake = Fake::start(busy());
    let state = tempfile::tempdir().unwrap();
    let (done, text) = fake.skim_kept(
        state.path(),
        &["pr", "o/r#1", "--review", "approve", "--summary", "thanks", "--merge", "--apply"],
    );
    done.unwrap();
    assert_eq!(fake.writes(), ["POST /repos/o/r/pulls/1/reviews", "PUT /repos/o/r/pulls/1/merge"]);
    assert_eq!(
        serde_json::from_str::<Value>(&fake.stub.writes()[0].body).unwrap(),
        json!({"commit_id": sha('a'), "event": "APPROVE", "body": "thanks"})
    );
    assert!(text.contains("Your review of o/r#1 is in (approved)."), "{text}");
    // --approve and --review are two ways to say one thing.
    assert!(
        Top::try_parse_from(["skim", "pr", "o/r#1", "--approve", "--review", "approve"]).is_err()
    );
    assert!(Top::try_parse_from(["skim", "pr", "o/r#1", "--summary", "x"]).is_err());
}

// ── Posture and its fixes ────────────────────────────────────────────────

/// A repository with secret scanning off, every merge method on, and a
/// workflow token that can write and approve.
fn lax() -> World {
    let mut world = World::new();
    world.repo["security_and_analysis"]["secret_scanning"] = json!({"status": "disabled"});
    world.repo["allow_merge_commit"] = json!(true);
    world.gets.insert(
        "/repos/o/r/actions/permissions/workflow".into(),
        Reply::json(r#"{"default_workflow_permissions": "write", "can_approve_pull_request_reviews": true}"#),
    );
    world
}

#[test]
fn the_posture_is_shown_check_by_check_with_the_fix_it_would_plan() {
    let fake = Fake::start(lax());
    let (done, text) = fake.skim(&["secure", "o/r"]);
    done.unwrap();
    assert!(text.starts_with("o/r: 21 pass, 1 warn, 3 fail, 0 unknown, 0 n/a\n"), "{text}");
    assert!(
        text.contains(
            "  fail     secret-scanning  Secret scanning is on\n           read: disabled\n"
        ),
        "{text}"
    );
    assert!(text.contains("(see the plan: stockpot skim secure o/r --fix secret-scanning)"));
    assert!(text.contains("  pass     push-protection"));
    assert!(text.contains(
        "  Alerts: none. Dependabot: 0 open. code scanning: 0 open. secret scanning: 0 open."
    ));
    let (_, json) = fake.skim(&["secure", "o/r", "--json"]);
    let v: Value = serde_json::from_str(&json).unwrap();
    let check = v["repos"][0]["posture"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "secret-scanning")
        .unwrap();
    assert_eq!(check["verdict"], "fail");
    assert_eq!(check["fix"]["request"]["method"], "PATCH");
    assert_eq!(fake.writes(), Vec::<String>::new());
}

// These four are one story told in parts: every run reads the whole
// posture, and a test that does it six times is slow on a busy machine.

#[test]
fn a_fix_plan_names_each_request_and_what_it_left_out() {
    let fake = Fake::start(lax());
    let (done, text) = fake.skim(&[
        "secure",
        "o/r",
        "--fix",
        "secret-scanning",
        "merge-methods",
        "push-protection",
    ]);
    done.unwrap();
    assert!(text.starts_with("Plan: fix the posture of o/r (2 steps, digest "), "{text}");
    assert!(text.contains("      sends  PATCH /repos/o/r\n             {\"security_and_analysis\":{\"secret_scanning\":{\"status\":\"enabled\"}}}"), "{text}");
    assert!(text.contains("      alone  stockpot skim secure o/r --fix secret-scanning --apply"));
    assert!(text.contains("Not planned:\n  push-protection  It already passes."));
    assert!(text.trim_end().ends_with(&format!("stockpot skim secure o/r --fix secret-scanning merge-methods push-protection --apply --expect {}", digest_in(&text))));
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn fixes_are_one_request_each_and_the_setting_is_read_again() {
    let fake = Fake::start(lax());
    let (done, text) =
        fake.skim(&["secure", "o/r", "--fix", "secret-scanning", "merge-methods", "--apply"]);
    done.unwrap();
    assert_eq!(fake.writes(), ["PATCH /repos/o/r", "PATCH /repos/o/r"]);
    assert!(
        text.contains("      done   (200) secret-scanning now reads \"enabled\" (pass)."),
        "{text}"
    );
    assert!(text.contains("      done   (200) merge-methods now reads "), "{text}");
    assert!(text.ends_with("2 of 2 steps done.\n"), "{text}");
}

#[test]
fn fix_with_no_id_is_every_check_that_has_a_fix_left() {
    let mut world = World::new();
    world.gets.insert(
        "/repos/o/r/actions/permissions/workflow".into(),
        Reply::json(r#"{"default_workflow_permissions": "write", "can_approve_pull_request_reviews": true}"#),
    );
    let fake = Fake::start(world);
    let (done, text) = fake.skim(&["secure", "o/r", "--fix", "--apply"]);
    assert!(done.is_ok(), "{text}");
    assert!(text.contains("      done   (204) token-default now reads \"read\" (pass)."), "{text}");
    assert!(text.ends_with("2 of 2 steps done.\n"), "{text}");
    let put = "PUT /repos/o/r/actions/permissions/workflow";
    assert_eq!(fake.writes(), [put, put]);
}

#[test]
fn with_nothing_left_to_fix_nothing_is_sent_and_a_fix_needs_a_real_check_and_one_repository() {
    let fake = Fake::start(World::new());
    let (done, text) = fake.skim(&["secure", "o/r", "--fix", "--apply"]);
    assert!(done.is_ok(), "{text}");
    assert!(text.contains("0 of 0 steps done."), "{text}");
    assert!(
        fake.skim(&["secure", "o/r", "--fix", "no-such-check"])
            .0
            .unwrap_err()
            .contains("There is no check named \"no-such-check\"")
    );
    assert!(
        fake.skim(&["secure", "--owner", "o", "--fix"]).0.is_err(),
        "the owner's listing is not there, and a fix is for one repository"
    );
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn two_fixes_of_one_setting_block_each_send_only_their_own_key() {
    let fake = Fake::start(lax());
    let session = fake.session();
    let repo = session.repo("o", "r", Wants::SECURE).unwrap();
    let made = plan::fixes(&repo, &["token-default".to_owned(), "actions-approve".to_owned()], &[])
        .unwrap();
    let bodies: Vec<String> =
        made.steps.iter().map(|s| plan::canonical(s.request.body.as_ref().unwrap())).collect();
    assert_eq!(
        bodies,
        [
            r#"{"default_workflow_permissions":"read"}"#,
            r#"{"can_approve_pull_request_reviews":false}"#
        ]
    );
    assert!(
        made.steps
            .iter()
            .all(|s| s.request.line() == "PUT /repos/o/r/actions/permissions/workflow")
    );
}

#[test]
fn a_fix_is_refused_when_the_setting_is_no_longer_what_the_plan_read() {
    let fake = Fake::start(lax());
    let session = fake.session();
    let repo = session.repo("o", "r", Wants::SECURE).unwrap();
    let made = plan::fixes(&repo, &["secret-scanning".to_owned()], &[]).unwrap();
    // Someone turns it on by hand before the plan is applied.
    fake.change(|w| {
        w.repo["security_and_analysis"]["secret_scanning"] = json!({"status": "enabled"});
    });
    let report = apply::apply(&session, &made);
    let Outcome::Refused { why } = &report[0].outcome else { panic!("{:?}", report[0]) };
    assert_eq!(
        why,
        "secret-scanning read \"disabled\" when the plan was made and now reads \"enabled\" (pass)."
    );
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn a_fix_github_accepted_and_did_not_do_is_a_failure() {
    let mut world = lax();
    world.patch_is_lost = true;
    let fake = Fake::start(world);
    let (done, text) =
        fake.skim(&["secure", "o/r", "--fix", "secret-scanning", "merge-methods", "--apply"]);
    assert_eq!(done.unwrap_err(), "0 of 2 step(s) done. It stopped at step 1.");
    assert!(text.contains("      failed (200) GitHub accepted it, but secret-scanning still reads \"disabled\" (fail)."), "{text}");
    assert_eq!(fake.writes(), ["PATCH /repos/o/r"], "the second fix is not tried");
}

#[test]
fn a_flag_written_first_does_not_take_the_target_for_its_value() {
    // The screen's command page writes the flags before the words.
    let mut world = lax();
    world.pulls.insert(7, a_pull(7, "Tidy the readme", "dev", "tidy", '7'));
    world.checks.insert(sha('7'), "success");
    world.files.insert(
        7,
        json!([{"filename": "README.md", "status": "modified", "patch": "@@ -1 +1 @@\n-a\n+b"}]),
    );
    let fake = Fake::start(world);
    let (done, text) = fake.skim(&["pr", "--diff", "o/r#7"]);
    assert!(done.is_ok(), "{text}");
    assert!(text.starts_with("o/r#7  Tidy the readme\n"), "{text}");
    assert!(text.contains("--- README.md"), "{text}");
    let why = fake.skim(&["pr", "--diff"]).0.unwrap_err();
    assert!(why.starts_with("Say which pull request"), "{why}");

    let (done, all) = fake.skim(&["secure", "--fix", "o/r"]);
    assert!(done.is_ok(), "{all}");
    assert!(all.starts_with("Plan: fix the posture of o/r (4 steps"), "{all}");
    let (done, two) = fake.skim(&["secure", "--fix", "--fix=secret-scanning,merge-methods", "o/r"]);
    assert!(done.is_ok(), "{two}");
    assert!(two.starts_with("Plan: fix the posture of o/r (2 steps"), "{two}");
    let (_, same) = fake.skim(&["secure", "o/r", "--fix", "secret-scanning", "merge-methods"]);
    assert_eq!(digest_in(&two), digest_in(&same));
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn one_refusal_on_many_repositories_is_said_once_with_their_names() {
    let unread = |what: &str| skim::model::Unread {
        what: what.to_owned(),
        status: 403,
        why: "token lacks access".to_owned(),
    };
    let repo = |name: &str, unread: Vec<skim::model::Unread>| skim::model::Repo {
        owner: "o".to_owned(),
        name: name.to_owned(),
        unread,
        ..skim::model::Repo::default()
    };
    let repos = [
        repo("a", vec![unread("the code scanning alerts")]),
        repo("b", vec![unread("the code scanning alerts"), unread("the rules of main")]),
        repo("c", vec![]),
    ];
    let failed = [("o/gone".to_owned(), "could not be read (404: Not Found)".to_owned())];
    let mut out = Vec::new();
    skim::show::missing(&mut out, &repos, &failed).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\nNot everything could be read. What is missing is not known to be fine:\n  \
         o/gone: could not be read (404: Not Found)\n  \
         could not read the code scanning alerts (403: token lacks access)\n    \
         in 2 repositories: o/a, o/b\n  \
         o/b: could not read the rules of main (403: token lacks access)\n"
    );
    let mut out = Vec::new();
    skim::show::missing(&mut out, &repos[2..], &[]).unwrap();
    assert!(out.is_empty(), "nothing is said when everything was read");
}

// ── Renovate, the owner's list, JSON ─────────────────────────────────────

#[test]
fn renovate_says_whether_it_is_set_up_and_what_looks_off() {
    let fake = Fake::start(busy());
    let (done, text) = fake.skim(&["renovate", "o/r"]);
    done.unwrap();
    assert_eq!(
        text,
        "o/r: Renovate is set up (renovate.json)\n  extends: config:recommended\n  dashboard: issue #3 is open\n  open updates: 6 (3 ready)\n  Nothing looks off.\n"
    );
    let mut bare = World::new();
    bare.gets.insert("/repos/o/r/contents".into(), Reply::json(r#"[{"name": "src"}]"#));
    bare.gets.insert("/repos/o/r/issues".into(), Reply::json("[]"));
    let fake = Fake::start(bare);
    let (done, text) = fake.skim(&["renovate", "o/r"]);
    done.unwrap();
    assert!(text.starts_with("o/r: Renovate is not set up\n  dashboard: no open dependency dashboard issue\n  open updates: 0 (0 ready)\n  Looks off:\n"), "{text}");
    assert_eq!(fake.writes(), Vec::<String>::new());
}

/// The busy repository, and an owner whose listing has it alone.
fn listed() -> World {
    let mut world = busy();
    let listing = json!({"total_count": 1, "items": [{"name": "r", "owner": {"login": "o", "type": "User"}, "default_branch": "main"}]});
    world.gets.insert("/search/repositories".into(), Reply::json(&listing.to_string()));
    world
}

#[test]
fn with_no_owner_the_owner_of_the_checkout_is_listed_and_the_next_step_is_named() {
    let fake = Fake::start(listed());
    let dir = tempfile::tempdir().unwrap();
    let git = dir.path().join(".git");
    std::fs::create_dir_all(&git).unwrap();
    std::fs::write(git.join("HEAD"), format!("{}\n", sha('a'))).unwrap();
    std::fs::write(git.join("config"), "[remote \"origin\"]\n\turl = git@github.com:o/r.git\n")
        .unwrap();
    let (done, text) = fake.skim_in(dir.path(), &[]);
    done.unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "o: 1 repository");
    assert!(lines[2].starts_with("REPOSITORY  CI       UPDATES"), "{text}");
    assert!(
        lines[3].starts_with("r           passing  3 ready of 6  1    none    25/25"),
        "{text}"
    );
    assert_eq!(
        lines.last().unwrap(),
        &"3 update(s) can be merged now. See the plan: stockpot skim updates --owner o --merge-ready"
    );
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn an_owner_as_json_has_the_schema_and_every_update_with_its_readiness() {
    let fake = Fake::start(listed());
    let (done, json) = fake.skim(&["repos", "--owner", "o", "--json"]);
    done.unwrap();
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!((v["schema"].as_u64(), v["repos"][0]["name"].as_str()), (Some(1), Some("r")));
    assert_eq!(v["repos"][0]["updates"][3]["readiness"]["state"], "held");
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn a_repository_named_one_by_one_gets_its_own_plan_line() {
    let fake = Fake::start(busy());
    let (_, named) = fake.skim(&["repos", "--repo", "o/r"]);
    let hint = "3 update(s) of o/r can be merged now. See the plan: stockpot skim updates o/r --merge-ready\n";
    assert!(named.ends_with(hint), "{named}");
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn a_plan_as_json_carries_every_step_and_its_command() {
    let fake = Fake::start(busy());
    let (done, json) = fake.skim(&["updates", "o/r", "--merge-ready", "--json"]);
    done.unwrap();
    let v: Value = serde_json::from_str(&json).unwrap();
    let step = &v["plan"]["steps"][0];
    assert_eq!(
        step["request"],
        json!({"method": "PUT", "path": "/repos/o/r/pulls/1/merge", "body": {"sha": sha('a'), "merge_method": "squash"}})
    );
    assert_eq!(
        step["ground"],
        json!({"pull": {"number": 1, "head_sha": sha('a'), "must": "ready"}})
    );
    assert_eq!(step["command"][0], "skim");
    assert_eq!(v["plan"]["command"].as_array().unwrap().last().unwrap(), &v["plan"]["digest"]);
    assert!(v.get("report").is_none());
    assert_eq!(fake.writes(), Vec::<String>::new());
    let (done, json) = fake.skim(&["updates", "o/r", "--merge-ready", "--json", "--apply"]);
    done.unwrap();
    let v: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["report"][0]["outcome"], "done");
    assert_eq!(v["report"][0]["request"], "PUT /repos/o/r/pulls/1/merge");
}
