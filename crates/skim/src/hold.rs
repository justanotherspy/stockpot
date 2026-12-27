//! Pull requests skim will not plan a merge for, by rule. The rules are
//! data: a few are built in (`holds.json`, next to this file) and the
//! person adds their own in skim's config file. A rule holds a pull request
//! when every condition it has matches.

use std::path::{Path, PathBuf};

use color_eyre::eyre::{Result, WrapErr as _, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::model::Kind;

/// The rules skim ships with.
const SEEDED: &str = include_str!("holds.json");

/// The login Renovate's hosted app opens pull requests as.
pub const RENOVATE_BOT: &str = "renovate[bot]";

/// One hold rule, as written in the config file. Every condition that is
/// set must match; a rule with none is refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HoldRule {
    /// A short name, shown with the hold. A rule of the person's with the
    /// name of a built-in one replaces it.
    pub name: String,
    /// Why such a pull request must wait, in one sentence.
    pub why: String,
    /// Turns the rule off: the way to drop a built-in one.
    pub off: bool,
    /// The kinds of update it is about; any kind when empty. A pull request
    /// that is not one of Renovate's has no kind and never matches a rule
    /// that names kinds.
    pub kinds: Vec<Kind>,
    /// A regular expression the title must match.
    pub title: String,
    /// A regular expression the head branch must match.
    pub branch: String,
    /// Labels, any one of which must be on the pull request (case does not
    /// matter).
    pub labels: Vec<String>,
    /// A regular expression at least one changed file's path must match.
    pub files: String,
    /// A regular expression `owner/name` must match.
    pub repos: String,
}

/// A rule with its expressions compiled.
#[derive(Debug, Clone)]
struct Compiled {
    rule: HoldRule,
    title: Option<Regex>,
    branch: Option<Regex>,
    files: Option<Regex>,
    repos: Option<Regex>,
}

/// What a hold rule looks at.
#[derive(Debug, Clone, Copy)]
pub struct Subject<'a> {
    /// `owner/name`.
    pub repo: &'a str,
    /// The pull request's title.
    pub title: &'a str,
    /// Its head branch.
    pub branch: &'a str,
    /// Its labels.
    pub labels: &'a [String],
    /// The kind of update, when it is one of Renovate's.
    pub kind: Option<Kind>,
}

/// What the rules say about one pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    /// No rule holds it.
    Free,
    /// This rule holds it: its name and its reason.
    Held {
        /// The rule's name.
        name: String,
        /// The rule's reason.
        why: String,
    },
    /// A rule would hold it if one of its files matched, and the files were
    /// not given. Ask again with them.
    NeedsFiles,
}

/// The hold rules in force.
#[derive(Debug, Clone, Default)]
pub struct Holds {
    rules: Vec<Compiled>,
}

fn compile(name: &str, field: &str, pattern: &str) -> Result<Option<Regex>> {
    if pattern.is_empty() {
        return Ok(None);
    }
    Regex::new(pattern)
        .map(Some)
        .wrap_err_with(|| format!("hold rule {name:?}: {field} is not a regular expression"))
}

impl Holds {
    /// The built-in rules, then `own`. A rule of `own` replaces the
    /// built-in one of the same name; a rule that is `off` is dropped.
    ///
    /// # Errors
    /// When a rule has no name, no reason, no condition, or an expression
    /// that does not compile. A rule that cannot be understood is never
    /// skipped: it may be the one that keeps a merge from happening.
    pub fn with(own: &[HoldRule]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Seed {
            hold: Vec<HoldRule>,
        }
        let seed: Seed = serde_json::from_str(SEEDED).wrap_err("read the built-in hold rules")?;
        let mut rules: Vec<HoldRule> = seed
            .hold
            .into_iter()
            .filter(|built_in| !own.iter().any(|r| r.name == built_in.name))
            .collect();
        rules.extend(own.iter().cloned());
        let compiled = rules.into_iter().filter(|r| !r.off).map(|rule| {
            if rule.name.is_empty() || rule.why.is_empty() {
                bail!("a hold rule needs a name and a why: {}", serde_json::to_string(&rule)?);
            }
            let unconditional = rule.kinds.is_empty()
                && rule.labels.is_empty()
                && [&rule.title, &rule.branch, &rule.files, &rule.repos]
                    .iter()
                    .all(|p| p.is_empty());
            if unconditional {
                bail!("hold rule {:?} has no condition, so it would hold everything", rule.name);
            }
            Ok(Compiled {
                title: compile(&rule.name, "title", &rule.title)?,
                branch: compile(&rule.name, "branch", &rule.branch)?,
                files: compile(&rule.name, "files", &rule.files)?,
                repos: compile(&rule.name, "repos", &rule.repos)?,
                rule,
            })
        });
        Ok(Self { rules: compiled.collect::<Result<_>>()? })
    }

    /// The rules in force, as written.
    pub fn rules(&self) -> impl Iterator<Item = &HoldRule> {
        self.rules.iter().map(|c| &c.rule)
    }

    /// What the rules say about `subject`. `files` are the paths the pull
    /// request changes, when they are known.
    #[must_use]
    pub fn check(&self, subject: &Subject<'_>, files: Option<&[String]>) -> Hit {
        let mut needs_files = false;
        for c in &self.rules {
            let rule = &c.rule;
            let kind =
                rule.kinds.is_empty() || subject.kind.is_some_and(|k| rule.kinds.contains(&k));
            let label = rule.labels.is_empty()
                || rule
                    .labels
                    .iter()
                    .any(|want| subject.labels.iter().any(|has| has.eq_ignore_ascii_case(want)));
            let matches =
                |re: &Option<Regex>, text: &str| re.as_ref().is_none_or(|r| r.is_match(text));
            if !(kind
                && label
                && matches(&c.title, subject.title)
                && matches(&c.branch, subject.branch)
                && matches(&c.repos, subject.repo))
            {
                continue;
            }
            match (&c.files, files) {
                (Some(_), None) => needs_files = true,
                (Some(re), Some(paths)) if !paths.iter().any(|p| re.is_match(p)) => {}
                _ => return Hit::Held { name: rule.name.clone(), why: rule.why.clone() },
            }
        }
        if needs_files { Hit::NeedsFiles } else { Hit::Free }
    }
}

/// Skim's own config file, as written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct File {
    /// Hold rules, added to the built-in ones.
    hold: Vec<HoldRule>,
    /// The logins whose pull requests count as Renovate's.
    bots: Vec<String>,
}

/// What skim is set up with.
#[derive(Debug, Clone)]
pub struct Config {
    /// The hold rules in force.
    pub holds: Holds,
    /// The logins whose pull requests count as Renovate's.
    pub bots: Vec<String>,
}

impl Config {
    /// The built-in rules and Renovate's hosted app, with nothing of the
    /// person's.
    ///
    /// # Errors
    /// When the built-in rules do not hold together, which a test rules out.
    pub fn built_in() -> Result<Self> {
        Ok(Self { holds: Holds::with(&[])?, bots: vec![RENOVATE_BOT.to_owned()] })
    }

    /// The config in `path`; the built-in one when there is no such file.
    ///
    /// # Errors
    /// When the file is there and cannot be read or understood. It is never
    /// passed over: a hold rule in it may be what keeps a merge from
    /// happening.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path.filter(|p| p.exists()) else { return Self::built_in() };
        let text =
            std::fs::read_to_string(path).wrap_err_with(|| format!("read {}", path.display()))?;
        let file: File = serde_json::from_str(&text)
            .wrap_err_with(|| format!("{} is not a skim config", path.display()))?;
        let bots = if file.bots.is_empty() { vec![RENOVATE_BOT.to_owned()] } else { file.bots };
        Ok(Self { holds: Holds::with(&file.hold)?, bots })
    }
}

/// Where the config file lives: `$XDG_CONFIG_HOME/stockpot/skim.json`, or
/// `~/.config/stockpot/skim.json`. The two directories are passed in so a
/// test never reads the real ones.
#[must_use]
pub fn config_path(config_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    config_home
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|h| h.join(".config")))
        .map(|dir| dir.join("stockpot").join("skim.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subject<'a>(title: &'a str, labels: &'a [String], kind: Option<Kind>) -> Subject<'a> {
        Subject { repo: "o/r", title, branch: "renovate/pypi-mcp-vulnerability", labels, kind }
    }

    const MCP: &str = "chore(deps): update dependency mcp to v1.30.0 [security]";

    #[test]
    fn the_semgrep_case_is_held_and_it_is_data() {
        let holds = Holds::with(&[]).unwrap();
        let s = subject(MCP, &[], Some(Kind::Security));
        // Without the files it cannot be ruled out, and it is not "free".
        assert_eq!(holds.check(&s, None), Hit::NeedsFiles);
        let semgrep = [".github/requirements/semgrep.txt".to_owned()];
        let Hit::Held { name, why } = holds.check(&s, Some(&semgrep)) else { panic!("not held") };
        assert_eq!(name, "semgrep-pins");
        assert!(why.contains("downgrading semgrep"), "{why}");
        // The same update in another file is a normal security update.
        let other = ["requirements.txt".to_owned()];
        assert_eq!(holds.check(&s, Some(&other)), Hit::Free);
        // And so is another package in the semgrep file.
        let ruff = "chore(deps): update dependency ruff to v1 [security]";
        assert_eq!(holds.check(&subject(ruff, &[], Some(Kind::Security)), None), Hit::Free);
        // A package whose name only contains "mcp" is not mcp.
        let near = "chore(deps): update dependency fastmcp-lib to v2 [security]";
        assert_eq!(holds.check(&subject(near, &[], Some(Kind::Security)), None), Hit::Free);
        // It is one of the rules in the data file, not a line of code.
        assert!(SEEDED.contains("semgrep-pins"));
        let otel = "fix(deps): update dependency opentelemetry-api to v1.40.0 [SECURITY]";
        assert_eq!(holds.check(&subject(otel, &[], Some(Kind::Security)), None), Hit::NeedsFiles);
        // A minor update of mcp is not what the rule is about.
        assert_eq!(holds.check(&subject(MCP, &[], Some(Kind::Minor)), None), Hit::Free);
    }

    #[test]
    fn a_label_or_a_title_holds_any_pull_request() {
        let holds = Holds::with(&[]).unwrap();
        let labels = ["Do-Not-Merge".to_owned()];
        assert!(matches!(holds.check(&subject("x", &labels, None), None), Hit::Held { .. }));
        assert!(matches!(holds.check(&subject("WIP: x", &[], None), None), Hit::Held { .. }));
        assert_eq!(holds.check(&subject("swipe left", &[], None), None), Hit::Free);
    }

    #[test]
    fn a_rule_of_ones_own_adds_replaces_or_drops() {
        let own = [
            HoldRule {
                name: "no-docker".into(),
                why: "Images are updated by hand.".into(),
                title: "(?i)docker".into(),
                repos: "^o/".into(),
                ..HoldRule::default()
            },
            HoldRule { name: "wip-title".into(), off: true, ..HoldRule::default() },
        ];
        let holds = Holds::with(&own).unwrap();
        let names: Vec<_> = holds.rules().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["semgrep-pins", "do-not-merge", "no-docker"]);
        let hit = holds.check(&subject("Update docker tag", &[], Some(Kind::Major)), None);
        assert_eq!(
            hit,
            Hit::Held { name: "no-docker".into(), why: "Images are updated by hand.".into() }
        );
        assert_eq!(holds.check(&subject("WIP: x", &[], None), None), Hit::Free);
    }

    #[test]
    fn a_rule_that_cannot_be_understood_is_refused_not_skipped() {
        let rule = |r: HoldRule| Holds::with(&[r]).unwrap_err().to_string();
        let bad = HoldRule {
            name: "a".into(),
            why: "b".into(),
            title: "(".into(),
            ..HoldRule::default()
        };
        assert!(rule(bad).contains("title is not a regular expression"));
        let empty = HoldRule { name: "a".into(), why: "b".into(), ..HoldRule::default() };
        assert!(rule(empty).contains("would hold everything"));
        let nameless = HoldRule { title: "x".into(), ..HoldRule::default() };
        assert!(rule(nameless).contains("needs a name and a why"));
    }

    #[test]
    fn the_config_file_is_read_or_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("skim.json");
        // No file: the built-in rules.
        let config = Config::load(Some(&path)).unwrap();
        assert_eq!(config.bots, [RENOVATE_BOT]);
        assert_eq!(config.holds.rules().count(), 3);

        std::fs::write(
            &path,
            r#"{"bots":["renovate-bot"],"hold":[{"name":"n","why":"w","labels":["later"]}]}"#,
        )
        .unwrap();
        let config = Config::load(Some(&path)).unwrap();
        assert_eq!(config.bots, ["renovate-bot"]);
        assert_eq!(config.holds.rules().count(), 4);

        // A misspelt key would make a rule wider than meant: refuse it.
        std::fs::write(&path, r#"{"hold":[{"name":"n","why":"w","tittle":"x","labels":["l"]}]}"#)
            .unwrap();
        assert!(Config::load(Some(&path)).unwrap_err().to_string().contains("not a skim config"));
        std::fs::write(&path, "not json").unwrap();
        assert!(Config::load(Some(&path)).is_err());
    }

    #[test]
    fn the_config_lives_under_the_config_home() {
        let at = |c: Option<&str>, h: Option<&str>| {
            config_path(c.map(PathBuf::from), h.map(PathBuf::from))
                .map(|p| p.to_string_lossy().into_owned())
        };
        assert_eq!(at(Some("/c"), Some("/h")).as_deref(), Some("/c/stockpot/skim.json"));
        assert_eq!(at(None, Some("/h")).as_deref(), Some("/h/.config/stockpot/skim.json"));
        assert_eq!(
            at(Some("relative"), Some("/h")).as_deref(),
            Some("/h/.config/stockpot/skim.json")
        );
        assert_eq!(at(None, None), None);
    }
}
