//! The calls skim is built on, against a local server: repositories, pull
//! requests, rules and settings as reads, and the one door for writes.

// A test panics to fail; the panic lints are for the shipped code.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use serde_json::json;
use shuck_gh::{
    gh::{Client, api_message, api_status},
    stub::{Reply, Seen, serve},
    write::{Feature, MergeMethod, Permit, Request},
};

const SHA: &str = "235d9522c01597bcaa801f705f80c92de32ad3f8";

/// Leave for one request, as an applied plan would give it.
struct Only(Request);

impl Permit for Only {
    fn covers(&self, request: &Request) -> bool {
        *request == self.0
    }
}

#[test]
fn repositories_come_from_the_search_when_the_listing_is_refused() {
    let stub = serve(|seen, _| match seen.path.as_str() {
        p if p.starts_with("/user/repos") => Reply::status(403, r#"{"message":"not here"}"#),
        p if p.starts_with("/search/repositories") => Reply::json(
            &json!({"total_count": 2, "items": [
                {"name": "old", "owner": {"login": "o", "type": "User"},
                 "pushed_at": "2026-01-01T00:00:00Z", "default_branch": "main",
                 "permissions": {"admin": true, "push": true}},
                {"name": "new", "owner": {"login": "o", "type": "User"}, "private": true,
                 "pushed_at": "2026-12-01T00:00:00Z", "default_branch": "trunk",
                 "allow_squash_merge": null, "security_and_analysis": null},
            ]})
            .to_string(),
        ),
        _ => Reply::not_found(),
    })
    .unwrap();
    let repos = Client::with_base("t", &stub.base).list_repos("o").unwrap();
    assert_eq!(
        repos.iter().map(shuck_gh::repos::RepoInfo::slug).collect::<Vec<_>>(),
        ["o/new", "o/old"]
    );
    assert!(repos[0].private && !repos[0].admin && repos[1].admin);
    // A listing does not carry the settings, and null is not "all off".
    assert_eq!((repos[0].merge.clone(), repos[0].security), (None, None));
    let lines = stub.lines();
    assert!(lines[1].contains("q=user%3Ao%20archived%3Afalse%20fork%3Atrue"), "{lines:?}");
    assert!(Client::with_base("t", &stub.base).list_repos("o/../x").is_err());
    assert_eq!(stub.lines().len(), 2, "a bad owner name is refused before any request");
}

#[test]
fn the_tokens_own_listing_is_used_when_it_knows_the_owner() {
    let stub = serve(|seen, _| match seen.path.as_str() {
        p if p.starts_with("/user/repos") => Reply::json(
            &json!([
                {"name": "a", "owner": {"login": "O"}, "archived": true},
                {"name": "b", "owner": {"login": "O"}},
                {"name": "c", "owner": {"login": "someone-else"}},
            ])
            .to_string(),
        ),
        _ => Reply::not_found(),
    })
    .unwrap();
    let repos = Client::with_base("t", &stub.base).list_repos("o").unwrap();
    assert_eq!(repos.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["b"]);
    assert_eq!(stub.lines().len(), 1);
}

#[test]
fn a_repository_says_how_it_merges_and_what_is_switched_on() {
    use shuck_gh::repos::Switch::{Off, On, Unknown};
    let stub = serve(|_, _| {
        Reply::json(
            &json!({"name": "r", "owner": {"login": "o", "type": "Organization"},
                "allow_squash_merge": true, "allow_merge_commit": false,
                "allow_rebase_merge": false, "allow_auto_merge": true,
                "delete_branch_on_merge": true,
                "security_and_analysis": {
                    "secret_scanning": {"status": "enabled"},
                    "secret_scanning_push_protection": {"status": "disabled"},
                    "dependabot_security_updates": {"status": "paused"}}})
            .to_string(),
        )
    })
    .unwrap();
    let repo = Client::with_base("t", &stub.base).repo("o", "r").unwrap();
    let merge = repo.merge.unwrap();
    assert!(merge.squash && !merge.merge_commit && merge.auto_merge && !merge.update_branch);
    let s = repo.security.unwrap();
    assert_eq!((s.secret_scanning, s.push_protection), (On, Off));
    // A word GitHub did not document, and a key that is missing, are unknown.
    assert_eq!((s.dependabot_security_updates, s.non_provider_patterns), (Unknown, Unknown));
}

#[test]
fn a_pull_request_carries_what_a_merge_decision_needs() {
    let stub = serve(|seen, _| match seen.path.as_str() {
        "/repos/o/r/pulls?state=open&per_page=100" => Reply::json(
            &json!([{"number": 7, "title": "t", "draft": true, "state": "open",
                "user": {"login": "renovate[bot]", "type": "Bot"},
                "labels": [{"name": "dependencies"}, {"name": "security"}],
                "head": {"ref": "renovate/x", "sha": SHA}, "base": {"ref": "main"},
                "auto_merge": {"merge_method": "squash"}}])
            .to_string(),
        ),
        "/repos/o/r/pulls/7" => Reply::json(
            &json!({"number": 7, "node_id": "PR_1", "state": "open", "mergeable": null,
                "mergeable_state": "unknown", "additions": 3, "deletions": 1,
                "changed_files": 2, "merged_at": null})
            .to_string(),
        ),
        "/repos/o/r/pulls/7/files?per_page=100" => Reply::json(
            &json!([
                {"filename": "b.txt", "previous_filename": "a.txt", "status": "renamed",
                 "additions": 1, "deletions": 1, "patch": "@@ -1 +1 @@\n-a\n+b"},
                {"filename": "logo.png", "status": "added"}])
            .to_string(),
        ),
        _ => Reply::not_found(),
    })
    .unwrap();
    let c = Client::with_base("t", &stub.base);
    let listed = c.open_pulls("o", "r").unwrap();
    let pr = &listed[0];
    assert_eq!((pr.author.as_str(), pr.author_type.as_str()), ("renovate[bot]", "Bot"));
    assert_eq!(pr.labels, ["dependencies", "security"]);
    assert_eq!((pr.head_ref.as_str(), pr.base_ref.as_str()), ("renovate/x", "main"));
    assert!(pr.draft && pr.auto_merge == "squash" && pr.mergeable.is_none());
    let one = c.pull("o", "r", 7).unwrap();
    // Null is "GitHub does not know yet", which is neither yes nor no.
    assert_eq!((one.mergeable, one.mergeable_state.as_str(), one.merged), (None, "unknown", false));
    assert_eq!((one.additions, one.changed_files, one.node_id.as_str()), (3, 2, "PR_1"));
    let files = c.pull_files("o", "r", 7).unwrap();
    assert_eq!(files[0].previous_path, "a.txt");
    assert!(files[0].patch.starts_with("@@") && files[1].patch.is_empty());
}

#[test]
fn a_commit_with_no_statuses_is_not_a_pending_one() {
    let stub = serve(|seen, _| {
        if seen.path.contains("/check-runs") {
            Reply::json(
                &json!({"total_count": 2, "check_runs": [
                    {"name": "Test", "status": "completed", "conclusion": "success",
                     "app": {"id": 15368, "slug": "github-actions"}},
                    {"name": "semgrep", "status": "in_progress", "conclusion": null,
                     "app": {"id": 15368, "slug": "github-actions"}}]})
                .to_string(),
            )
        } else {
            Reply::json(r#"{"state":"pending","total_count":0,"statuses":[],"sha":"abc"}"#)
        }
    })
    .unwrap();
    let checks = Client::with_base("t", &stub.base).checks("o", "r", "feat/x y").unwrap();
    assert_eq!(checks.runs.len(), 2);
    assert_eq!(
        (checks.runs[1].status.as_str(), checks.runs[1].conclusion.as_str()),
        ("in_progress", "")
    );
    assert_eq!(checks.statuses, []);
    assert_eq!(checks.sha, "abc");
    assert!(stub.lines()[0].contains("/commits/feat/x%20y/check-runs"), "{:?}", stub.lines());
}

#[test]
fn rules_rulesets_and_who_may_go_around_them() {
    let stub = serve(|seen, _| match seen.path.as_str() {
        "/repos/o/r/rules/branches/main?per_page=100" => Reply::json(
            &json!([
                {"type": "non_fast_forward", "ruleset_id": 9},
                {"type": "required_status_checks", "ruleset_id": 9, "parameters": {
                    "required_status_checks": [{"context": "Test", "integration_id": 15368}]}}])
            .to_string(),
        ),
        "/repos/o/r/rulesets?includes_parents=true&per_page=100" => Reply::json(
            r#"[{"id":9,"name":"main","target":"branch","enforcement":"active","source_type":"Repository"}]"#,
        ),
        "/repos/o/r/rulesets/9" => Reply::json(
            &json!({"id": 9, "name": "main", "target": "branch", "enforcement": "active",
                "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
                "rules": [{"type": "non_fast_forward"}],
                "bypass_actors": [{"actor_id": 5, "actor_type": "RepositoryRole",
                                   "bypass_mode": "pull_request"}]})
            .to_string(),
        ),
        _ => Reply::not_found(),
    })
    .unwrap();
    let c = Client::with_base("t", &stub.base);
    let rules = c.branch_rules("o", "r", "main").unwrap();
    assert!(rules.has("non_fast_forward") && !rules.has("deletion"));
    assert_eq!(rules.required_checks[0].app_id, 15368);
    let listed = c.rulesets("o", "r").unwrap();
    assert_eq!((listed[0].id, listed[0].bypass.clone()), (9, None));
    let full = c.ruleset("o", "r", 9).unwrap();
    assert_eq!(full.includes, ["~DEFAULT_BRANCH"]);
    assert_eq!(full.bypass.unwrap()[0].mode, "pull_request");
}

#[test]
fn a_refusal_keeps_its_status_and_githubs_words() {
    let stub = serve(|seen, _| match seen.path.as_str() {
        "/repos/o/open/branches/main/protection" => {
            Reply::status(404, r#"{"message":"Branch not protected"}"#)
        }
        "/repos/o/free/branches/main/protection" => Reply::status(
            403,
            r#"{"message":"Upgrade to GitHub Pro or make this repository public to enable this feature."}"#,
        ),
        "/repos/o/on/vulnerability-alerts" => Reply::status(204, ""),
        "/repos/o/off/vulnerability-alerts" => {
            Reply::status(404, r#"{"message":"Vulnerability alerts are disabled."}"#)
        }
        "/repos/o/r/contents/.github/workflows" => {
            Reply::json(r#"[{"name":"ci.yml","type":"file"},{"name":"codeql.yml","type":"file"}]"#)
        }
        "/repos/o/r/contents" => Reply::json(r#"[{"name":"renovate.json","type":"file"}]"#),
        "/repos/o/r/private-vulnerability-reporting" => Reply::json(r#"{"enabled":true}"#),
        // Anything else is a plain 404, the hidden repository's alerts among it.
        _ => Reply::not_found(),
    })
    .unwrap();
    let c = Client::with_base("t", &stub.base);
    let open = c.branch_protection("o", "open", "main").unwrap_err();
    assert_eq!((api_status(&open), api_message(&open)), (Some(404), Some("Branch not protected")));
    let free = c.branch_protection("o", "free", "main").unwrap_err();
    assert_eq!(api_status(&free), Some(403));
    assert!(api_message(&free).unwrap().starts_with("Upgrade to GitHub Pro"));

    assert!(c.vulnerability_alerts("o", "on").unwrap());
    assert!(!c.vulnerability_alerts("o", "off").unwrap());
    // A 404 that does not say "disabled" is "could not read", never "off".
    let hidden = c.vulnerability_alerts("o", "hidden").unwrap_err();
    assert_eq!((api_status(&hidden), api_message(&hidden)), (Some(404), Some("Not Found")));

    assert_eq!(c.dir_names("o", "r", ".github/workflows").unwrap(), ["ci.yml", "codeql.yml"]);
    assert_eq!(c.dir_names("o", "r", "nowhere").unwrap(), Vec::<String>::new());
    // The root has no slash after `contents`.
    assert_eq!(c.dir_names("o", "r", "").unwrap(), ["renovate.json"]);
    assert!(c.private_vulnerability_reporting("o", "r").unwrap());
    assert_eq!(api_status(&c.immutable_releases("o", "r").unwrap_err()), Some(404));
    assert!(stub.writes().is_empty(), "reading sent a write: {:?}", stub.lines());
}

#[test]
fn a_write_is_sent_once_with_its_body_and_only_with_leave() {
    let stub = serve(|seen, base| match seen.line().as_str() {
        "PUT /repos/o/r/pulls/12/merge" => Reply::json(
            r#"{"sha":"abc","merged":true,"message":"Pull Request successfully merged"}"#,
        ),
        "PUT /repos/o/r/immutable-releases" => Reply::status(204, ""),
        "PATCH /repos/o/moved/pulls/1" => {
            Reply::status(307, "").header("Location", &format!("{base}/repos/o/r/pulls/1"))
        }
        _ => Reply::status(500, r#"{"message":"boom"}"#),
    })
    .unwrap();
    let c = Client::with_base("secret-token", &stub.base);
    let merge = Request::merge("o", "r", 12, SHA, MergeMethod::Squash).unwrap();

    // Leave for another request is no leave: nothing reaches the server.
    let other = Only(Request::close("o", "r", 12).unwrap());
    let err = c.send(&other, &merge).unwrap_err();
    assert!(format!("{err:#}").contains("not in the plan"), "{err:#}");
    assert_eq!(stub.seen(), []);

    let answer = c.send(&Only(merge.clone()), &merge).unwrap();
    assert!(answer.ok() && merge.refused(&answer).is_none());
    assert_eq!(answer.body["merged"], true);
    let seen: Vec<Seen> = stub.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].auth.as_deref(), Some("Bearer secret-token"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&seen[0].body).unwrap(),
        json!({"sha": SHA, "merge_method": "squash"})
    );

    // No body, no length trouble: a bare PUT, answered 204.
    let on = Request::feature("o", "r", Feature::ImmutableReleases, true).unwrap();
    assert_eq!(c.send(&Only(on.clone()), &on).unwrap().status, 204);

    // A failure is an answer, and it is not tried again.
    let comment = Request::comment("o", "r", 12, "hello").unwrap();
    let answer = c.send(&Only(comment.clone()), &comment).unwrap();
    assert_eq!(comment.refused(&answer).unwrap(), "GitHub answered 500: boom");
    assert_eq!(stub.lines().iter().filter(|l| l.starts_with("POST")).count(), 1);

    // A redirect is not followed: the write would be sent a second time.
    let close = Request::close("o", "moved", 1).unwrap();
    let answer = c.send(&Only(close.clone()), &close).unwrap();
    assert_eq!(answer.status, 307);
    assert!(close.refused(&answer).is_some());
    assert!(!stub.lines().iter().any(|l| l.ends_with("/repos/o/r/pulls/1")), "{:?}", stub.lines());
    assert_eq!(stub.writes().len(), 4);
}
