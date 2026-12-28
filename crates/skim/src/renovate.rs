//! What skim can tell about Renovate without running it: which config
//! file a repository has and what it extends, what kind of update each of
//! its pull requests is, and what looks off.
//!
//! Everything here is a pure function of text that was already read.

use regex::Regex;
use serde_json::Value;
use shuck_core::semver;

use crate::model::{Kind, Update};

/// The config file names Renovate looks for in the root, first one wins.
const ROOT_FILES: [&str; 7] = [
    "renovate.json",
    "renovate.jsonc",
    "renovate.json5",
    ".renovaterc",
    ".renovaterc.json",
    ".renovaterc.jsonc",
    ".renovaterc.json5",
];

/// The ones it looks for in `.github`, after the root's `renovate.*`.
const GITHUB_FILES: [&str; 3] = ["renovate.json", "renovate.jsonc", "renovate.json5"];

/// The title of the pull request Renovate opens to set itself up.
pub const ONBOARDING_TITLE: &str = "Configure Renovate";

/// The title of Renovate's dashboard issue.
pub const DASHBOARD_TITLE: &str = "Dependency Dashboard";

/// The path of the config file Renovate would use, from the names in the
/// root and in `.github`, in Renovate's own order.
#[must_use]
pub fn config_file(root: &[String], github: &[String]) -> Option<String> {
    let has = |names: &[String], name: &str| names.iter().any(|n| n == name);
    let (first, later) = ROOT_FILES.split_at(3);
    first
        .iter()
        .find(|n| has(root, n))
        .map(|n| (*n).to_owned())
        .or_else(|| GITHUB_FILES.iter().find(|n| has(github, n)).map(|n| format!(".github/{n}")))
        .or_else(|| later.iter().find(|n| has(root, n)).map(|n| (*n).to_owned()))
}

/// `text` without `//` and `/* */` comments and without commas before a
/// closing bracket: enough of JSON5 for most Renovate configs.
fn relaxed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut last = ' ';
                for skipped in chars.by_ref() {
                    if last == '*' && skipped == '/' {
                        break;
                    }
                    last = skipped;
                }
            }
            (',', _) => {
                let next = chars.clone().find(|c| !c.is_whitespace());
                if !matches!(next, Some('}' | ']')) {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// A Renovate config as JSON; `None` when it is not JSON even with
/// comments and trailing commas taken out.
#[must_use]
pub fn parse_config(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok().or_else(|| serde_json::from_str(&relaxed(text)).ok())
}

/// Yes, no, or it could not be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tri {
    /// It is so.
    Yes,
    /// It is not.
    No,
    /// A preset that could decide it was not read.
    Unknown,
}

/// What a config and the presets it extends add up to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effect {
    /// Every preset named, the config's own first, then the presets'.
    pub extends: Vec<String>,
    /// Whether patch updates are merged without a person.
    pub automerge_patches: Tri,
    /// Whether updates wait for a schedule.
    pub schedule: Tri,
    /// The presets that could not be read, as `owner/repo`.
    pub unread: Vec<String>,
}

/// The presets one config names.
#[must_use]
pub fn extends(config: &Value) -> Vec<String> {
    config
        .get("extends")
        .and_then(Value::as_array)
        .map_or_default(|names| names.iter().filter_map(Value::as_str).map(str::to_owned).collect())
}

/// Where a `local>owner/repo` or `github>owner/repo` preset lives: the
/// owner, the repository and the file. `None` for a preset built into
/// Renovate.
#[must_use]
pub fn preset_file(preset: &str) -> Option<(String, String, String)> {
    let rest = preset.strip_prefix("local>").or_else(|| preset.strip_prefix("github>"))?;
    let rest = rest.split_once('#').map_or(rest, |(before, _)| before);
    let (slug, file) = match rest.split_once("//") {
        Some((slug, path)) => (slug, format!("{path}.json")),
        None => match rest.split_once(':') {
            Some((slug, name)) => (slug, format!("{name}.json")),
            None => (rest, "default.json".to_owned()),
        },
    };
    let (owner, repo) = slug.split_once('/')?;
    (!owner.is_empty() && !repo.is_empty() && !repo.contains('/'))
        .then(|| (owner.to_owned(), repo.to_owned(), file))
}

/// Whether one config (not what it extends) merges patch updates itself.
fn automerges_patches(config: &Value) -> bool {
    let on = |v: Option<&Value>| v.and_then(Value::as_bool) == Some(true);
    let rule = |rule: &Value| {
        let types = rule.get("matchUpdateTypes").and_then(Value::as_array);
        on(rule.get("automerge"))
            && types.is_none_or(|t| t.iter().any(|v| v.as_str() == Some("patch")))
            && rule.get("matchPackageNames").is_none()
            && rule.get("matchDepNames").is_none()
    };
    on(config.get("automerge"))
        || on(config.pointer("/patch/automerge"))
        || config.get("packageRules").and_then(Value::as_array).is_some_and(|r| r.iter().any(rule))
}

/// Whether one config (not what it extends) sets a schedule.
fn has_schedule(config: &Value) -> bool {
    match config.get("schedule") {
        Some(Value::Array(when)) => {
            when.iter().filter_map(Value::as_str).any(|s| s != "at any time")
        }
        Some(Value::String(when)) => when != "at any time",
        _ => false,
    }
}

/// What `config` and its presets add up to. `presets` holds the presets
/// that were fetched, by name: `Some` with the parsed file, `None` when it
/// could not be read. Presets built into Renovate are judged by name.
#[must_use]
pub fn effect(config: &Value, presets: &[(String, Option<Value>)]) -> Effect {
    let mut all = extends(config);
    let mut automerge = automerges_patches(config);
    let mut schedule = has_schedule(config);
    let mut unread = Vec::new();
    for (name, body) in presets {
        match body {
            Some(body) => {
                automerge |= automerges_patches(body);
                schedule |= has_schedule(body);
                // Gathered before `all` grows: the filter reads it.
                let new: Vec<String> =
                    extends(body).into_iter().filter(|e| !all.contains(e)).collect();
                all.extend(new);
            }
            None => unread.push(name.clone()),
        }
    }
    for name in &all {
        let lower = name.to_ascii_lowercase();
        automerge |= [":automergepatch", ":automergeminor", ":automergeall", ":automergebranch"]
            .iter()
            .any(|p| lower.starts_with(p));
        schedule |= lower.starts_with("schedule:") && lower != "schedule:automergedaily";
    }
    let tri = |yes: bool| match (yes, unread.is_empty()) {
        (true, _) => Tri::Yes,
        (false, true) => Tri::No,
        (false, false) => Tri::Unknown,
    };
    Effect { extends: all, automerge_patches: tri(automerge), schedule: tri(schedule), unread }
}

/// What a finding needs to know.
#[derive(Debug, Clone)]
pub struct Seen<'a> {
    /// The config file found, or empty.
    pub config: &'a str,
    /// Whether the config file could be read as JSON.
    pub parsed: bool,
    /// What it adds up to, when it parsed.
    pub effect: Option<&'a Effect>,
    /// The open onboarding pull request, or 0.
    pub onboarding: u64,
    /// The open dashboard issue, or 0.
    pub dashboard: u64,
    /// Whether the search for those two could be made.
    pub issues_read: bool,
}

/// What looks off about a repository's Renovate setup, one sentence each.
#[must_use]
pub fn findings(seen: &Seen<'_>) -> Vec<String> {
    let mut out = Vec::new();
    if seen.config.is_empty() {
        out.push(if seen.onboarding > 0 {
            format!(
                "No config file yet: Renovate is installed and waits for #{} ({ONBOARDING_TITLE}) to be merged.",
                seen.onboarding
            )
        } else {
            "No Renovate config file: nothing here is kept up to date by Renovate.".to_owned()
        });
        return out;
    }
    if !seen.parsed {
        out.push(format!("{} could not be read as JSON, so its rules are not known.", seen.config));
    }
    if let Some(effect) = seen.effect {
        for preset in &effect.unread {
            out.push(format!(
                "The preset {preset} could not be read, so what it sets is not known."
            ));
        }
        match effect.automerge_patches {
            Tri::No => out.push(
                "No rule merges patch updates by itself: every one waits for a person.".to_owned(),
            ),
            Tri::Unknown => {
                out.push("Whether patch updates are merged by themselves is not known.".to_owned());
            }
            Tri::Yes => {}
        }
        match effect.schedule {
            Tri::No => {
                out.push("No schedule: updates are opened at any time of the week.".to_owned());
            }
            Tri::Unknown => out.push("Whether there is a schedule is not known.".to_owned()),
            Tri::Yes => {}
        }
    }
    if !seen.issues_read {
        out.push("The dependency dashboard could not be looked for.".to_owned());
    } else if seen.dashboard == 0 {
        out.push(
            "No open Dependency Dashboard issue: Renovate may not have run here, or the dashboard is turned off."
                .to_owned(),
        );
    }
    out
}

/// What classifying a pull request reads.
#[derive(Debug, Clone, Copy)]
pub struct Subject<'a> {
    /// Its title.
    pub title: &'a str,
    /// Its head branch.
    pub branch: &'a str,
    /// Its labels.
    pub labels: &'a [String],
    /// Its description, where Renovate puts the table of changes.
    pub body: &'a str,
}

/// How far apart two versions are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Bump {
    Digest,
    Patch,
    Minor,
    Major,
}

/// The version in a cell, without the range operator in front of it:
/// `^1.2.3`, `v4`, `==2.0`. A digest is not a version.
fn version(text: &str) -> Option<semver::Version> {
    let text = text.trim().trim_start_matches(['^', '~', '=', '<', '>', '!', ' ']);
    let end = text.find(|c: char| c.is_whitespace() || c == ',').unwrap_or(text.len());
    semver::parse(text.get(..end)?)
}

fn bump(from: &str, to: &str) -> Bump {
    match (version(from), version(to)) {
        (Some(a), Some(b)) if a.major != b.major => Bump::Major,
        (Some(a), Some(b)) if a.minor != b.minor => Bump::Minor,
        (Some(_), Some(_)) => Bump::Patch,
        _ => Bump::Digest,
    }
}

/// The `from` and `to` of each row of the table Renovate writes in a pull
/// request's description, read from its `Change` column.
#[must_use]
pub fn changes(body: &str) -> Vec<(String, String)> {
    let Ok(quoted) = Regex::new("`([^`]+)`") else { return Vec::new() };
    let cells = |line: &str| -> Vec<String> {
        line.trim().trim_matches('|').split('|').map(|c| c.trim().to_owned()).collect()
    };
    let mut column = None;
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            column = None;
            continue;
        }
        let row = cells(line);
        match column {
            None => column = row.iter().position(|c| c.eq_ignore_ascii_case("change")),
            Some(at) => {
                let Some(cell) = row.get(at) else { continue };
                let mut found = quoted.captures_iter(cell).filter_map(|c| c.get(1));
                if let (Some(from), Some(to)) = (found.next(), found.next()) {
                    out.push((from.as_str().to_owned(), to.as_str().to_owned()));
                }
            }
        }
    }
    out
}

/// The title without a conventional-commit prefix such as `chore(deps):`.
fn bare_title(title: &str) -> &str {
    match title.split_once(": ") {
        Some((prefix, rest)) if !prefix.contains(' ') => rest,
        _ => title,
    }
}

/// What kind of update one of Renovate's pull requests is. The caller has
/// already decided it is Renovate's, by its author.
#[must_use]
pub fn classify(subject: &Subject<'_>) -> Update {
    let title = bare_title(subject.title).to_ascii_lowercase();
    let branch = subject.branch.to_ascii_lowercase();
    let label = |name: &str| subject.labels.iter().any(|l| l.eq_ignore_ascii_case(name));
    let rows = changes(subject.body);
    let biggest = rows.iter().map(|(from, to)| bump(from, to)).max();
    let major = biggest == Some(Bump::Major)
        || label("major-update")
        || branch.starts_with("renovate/major-");
    let change = match rows.as_slice() {
        [] => String::new(),
        [(from, to)] => format!("{from} to {to}"),
        many => format!("{} packages", many.len()),
    };
    let done = |kind| Update { kind, major, change: change.clone() };

    if branch == "renovate/configure" || title == ONBOARDING_TITLE.to_ascii_lowercase() {
        return Update { kind: Kind::Other, major: false, change: "onboarding".to_owned() };
    }
    if branch.ends_with("-vulnerability") || title.ends_with("[security]") || label("security") {
        return done(Kind::Security);
    }
    if branch.ends_with("lock-file-maintenance") || title.contains("lock file maintenance") {
        return done(Kind::Lockfile);
    }
    if branch.ends_with("-replacement") || branch.ends_with("-rollback") {
        return done(Kind::Other);
    }
    if major {
        return done(Kind::Major);
    }
    if branch == "renovate/pin-dependencies" || title.starts_with("pin ") {
        return done(Kind::Pin);
    }
    let digest_named = branch.ends_with("-digest")
        || branch.ends_with("digest-updates")
        || title.contains(" digest to ");
    match biggest {
        Some(Bump::Minor) => done(Kind::Minor),
        Some(Bump::Patch) => done(Kind::Patch),
        Some(Bump::Digest) => done(Kind::Digest),
        Some(Bump::Major) => done(Kind::Major),
        None if digest_named => done(Kind::Digest),
        // No table to read the versions from: it is an update, of a size
        // skim cannot tell, so it is not called a patch.
        None => done(Kind::Other),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_config_file_is_found_in_renovates_order() {
        let root = names(&["README.md", ".renovaterc", "renovate.json5"]);
        assert_eq!(config_file(&root, &[]).as_deref(), Some("renovate.json5"));
        let github = names(&["renovate.json"]);
        assert_eq!(
            config_file(&names(&[".renovaterc"]), &github).as_deref(),
            Some(".github/renovate.json")
        );
        assert_eq!(
            config_file(&names(&[".renovaterc.json"]), &[]).as_deref(),
            Some(".renovaterc.json")
        );
        assert_eq!(config_file(&names(&["package.json"]), &[]), None);
    }

    #[test]
    fn a_config_with_comments_and_trailing_commas_still_reads() {
        let text = r#"{
            // why we extend
            "extends": ["config:recommended", /* ours */ "local>o/renovate",],
            "labels": ["a // not a comment", "b, ]"],
        }"#;
        let config = parse_config(text).unwrap();
        assert_eq!(extends(&config), ["config:recommended", "local>o/renovate"]);
        assert_eq!(config["labels"][0], "a // not a comment");
        assert_eq!(config["labels"][1], "b, ]");
        assert!(parse_config("{ nope").is_none());
    }

    #[test]
    fn a_preset_name_says_which_file_to_fetch() {
        let at = |p: &str| preset_file(p).map(|(o, r, f)| format!("{o}/{r}/{f}"));
        assert_eq!(at("local>o/renovate").as_deref(), Some("o/renovate/default.json"));
        assert_eq!(at("github>o/presets:rust").as_deref(), Some("o/presets/rust.json"));
        assert_eq!(at("local>o/presets//sub/js#v2").as_deref(), Some("o/presets/sub/js.json"));
        assert_eq!(at("config:recommended"), None);
        assert_eq!(at("local>nothing"), None);
    }

    #[test]
    fn automerge_and_schedule_come_from_the_config_or_its_presets() {
        let own = json!({"extends": ["local>o/renovate"]});
        let preset = json!({
            "extends": ["config:best-practices"],
            "schedule": ["* 0-5 * * 1"],
            "packageRules": [
                {"matchUpdateTypes": ["major"], "automerge": false},
                {"matchUpdateTypes": ["minor", "patch"], "automerge": true}
            ]
        });
        let all = effect(&own, &[("local>o/renovate".to_owned(), Some(preset))]);
        assert_eq!((all.automerge_patches, all.schedule), (Tri::Yes, Tri::Yes));
        assert_eq!(all.extends, ["local>o/renovate", "config:best-practices"]);

        // The preset could not be read: not "no", but "not known".
        let blind = effect(&own, &[("local>o/renovate".to_owned(), None)]);
        assert_eq!((blind.automerge_patches, blind.schedule), (Tri::Unknown, Tri::Unknown));
        assert_eq!(blind.unread, ["local>o/renovate"]);

        // Nothing extended and nothing set: a plain no.
        let bare = effect(&json!({"extends": ["config:recommended"]}), &[]);
        assert_eq!((bare.automerge_patches, bare.schedule), (Tri::No, Tri::No));
        // Built-in presets are judged by name.
        let named = effect(&json!({"extends": [":automergePatch", "schedule:weekly"]}), &[]);
        assert_eq!((named.automerge_patches, named.schedule), (Tri::Yes, Tri::Yes));
        // A rule for one package is not a rule for patches.
        let one = json!({"packageRules": [{"matchPackageNames": ["serde"], "automerge": true}]});
        assert_eq!(effect(&one, &[]).automerge_patches, Tri::No);
        assert_eq!(effect(&json!({"schedule": ["at any time"]}), &[]).schedule, Tri::No);
    }

    #[test]
    fn what_looks_off_is_said_in_sentences() {
        let none = Seen {
            config: "",
            parsed: false,
            effect: None,
            onboarding: 0,
            dashboard: 0,
            issues_read: true,
        };
        assert_eq!(findings(&none).len(), 1);
        assert!(findings(&none)[0].starts_with("No Renovate config file"));
        let waiting = Seen { onboarding: 1, ..none.clone() };
        assert!(findings(&waiting)[0].contains("waits for #1"));

        let bare = effect(&json!({}), &[]);
        let set_up = Seen {
            config: "renovate.json",
            parsed: true,
            effect: Some(&bare),
            onboarding: 0,
            dashboard: 0,
            issues_read: true,
        };
        let found = findings(&set_up);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[0].contains("patch updates"));
        assert!(found[1].contains("No schedule"));
        assert!(found[2].contains("Dependency Dashboard"));

        let good = effect(&json!({"automerge": true, "schedule": ["before 5am"]}), &[]);
        let fine = Seen { effect: Some(&good), dashboard: 81, ..set_up.clone() };
        assert_eq!(findings(&fine), Vec::<String>::new());
        let unsearched = Seen { effect: Some(&good), issues_read: false, ..set_up };
        assert_eq!(findings(&unsearched), ["The dependency dashboard could not be looked for."]);
    }

    fn kind(title: &str, branch: &str, labels: &[&str], body: &str) -> (Kind, bool, String) {
        let labels = names(labels);
        let u = classify(&Subject { title, branch, labels: &labels, body });
        (u.kind, u.major, u.change)
    }

    const TABLE: &str =
        "This PR contains:\n\n| Package | Change | Age | Confidence |\n|---|---|---|---|\n";

    #[test]
    fn each_kind_of_update_is_told_apart() {
        let body = |rows: &str| format!("{TABLE}{rows}\n\n---\n");
        // Live shapes from the owner's repositories.
        assert_eq!(
            kind(
                "chore(deps): update dependency mcp to v1.30.0 [security]",
                "renovate/pypi-mcp-vulnerability",
                &["dependencies", "security"],
                &body("| [mcp](https://x) | `1.26.0` → `1.30.0` | a | b |"),
            ),
            (Kind::Security, false, "1.26.0 to 1.30.0".to_owned())
        );
        assert_eq!(
            kind(
                "chore(deps): update release-drafter/release-drafter action to v8",
                "renovate/major-github-actions-major-updates",
                &["dependencies", "major-update"],
                "| Package | Type | Update | Change |\n|---|---|---|---|\n| x | action | major | `v7.11.0` → `v8.0.0` |",
            ),
            (Kind::Major, true, "v7.11.0 to v8.0.0".to_owned())
        );
        assert_eq!(
            kind("chore(deps): lock file maintenance", "renovate/lock-file-maintenance", &[], ""),
            (Kind::Lockfile, false, String::new())
        );
        assert_eq!(
            kind(
                "chore(deps): update all non-major dependencies",
                "renovate/all-non-major-dependencies",
                &[],
                &body("| a | `1.2.3` -> `1.2.4` |\n| b | [`^2.1.0` -> `^2.3.0`](https://d) |"),
            ),
            (Kind::Minor, false, "2 packages".to_owned())
        );
        assert_eq!(
            kind(
                "Update dependency serde to v1.0.229",
                "renovate/serde-1.x",
                &[],
                &body("| serde | `1.0.228` → `1.0.229` |")
            )
            .0,
            Kind::Patch
        );
        assert_eq!(
            kind(
                "chore(deps): update actions/checkout digest to 63f0732",
                "renovate/actions-checkout-digest",
                &[],
                &body("| x | `abc1234` → `63f0732` |")
            )
            .0,
            Kind::Digest
        );
        assert_eq!(kind("Pin dependencies", "renovate/pin-dependencies", &[], "").0, Kind::Pin);
        assert_eq!(
            kind("Configure Renovate", "renovate/configure", &[], ""),
            (Kind::Other, false, "onboarding".to_owned())
        );
    }

    #[test]
    fn a_major_is_never_mistaken_for_something_smaller() {
        let body = format!("{TABLE}| a | `1.9.0` → `1.9.1` |\n| b | `3.2.0` → `4.0.0` |");
        // One major row in a group makes the group a major.
        assert_eq!(
            kind("Update all", "renovate/all", &[], &body),
            (Kind::Major, true, "2 packages".to_owned())
        );
        // A security fix that crosses a major stays a security fix, and says so.
        let fix = format!("{TABLE}| b | `3.2.0` → `4.0.0` |");
        let (k, major, _) =
            kind("Update b to v4 [SECURITY]", "renovate/npm-b-vulnerability", &[], &fix);
        assert_eq!((k, major), (Kind::Security, true));
        // No table: the size is not known, and it is not called a patch.
        assert_eq!(kind("Update dependency x to v3.7.0", "renovate/x-3.x", &[], "").0, Kind::Other);
    }
}
