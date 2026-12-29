//! Reads repositories from GitHub and turns what came back into the model.
//!
//! This is skim's only reader, and it only reads: every call here is a
//! `GET`. Each source is asked for by itself, so a refusal costs that
//! source (it lands in `Repo::unread`, with its status) and never the
//! whole repository.
//!
//! Every call blocks. Run them on a thread of your own (a `Task` in the
//! screen); [`Session`] can be shared between threads.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use color_eyre::eyre::{Report, Result, WrapErr as _, eyre};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shuck_core::{
    distil,
    model::{FailedStep, Review, SecuritySeverity, SourceStatus},
};
use shuck_gh::{
    gh::{Client, api_message, api_status},
    pulls::{Checks, Pull},
    repos::{MergeSettings, RepoInfo, valid_name},
    reviews::{REST_NOTE, resolution_unknown},
    settings::BranchRules,
};

use crate::{
    diff::{self, FileDiff},
    hold::{self, Config, Hit},
    model::{Alerts, PullSummary, Renovate, Repo, Unread, Update},
    posture::{self, Facts, Files, Read},
    ready, renovate,
};

/// What to read about a repository. Each part costs calls: the checks of
/// the default branch 2, the pull requests 1 and 3 more for each one open,
/// the alerts 3, Renovate about 5, the posture about 12.
// Five independent parts of a read, each asked for by itself or not at all.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wants {
    /// The checks of the default branch's tip.
    pub ci: bool,
    /// The open pull requests, each with its checks and readiness.
    pub pulls: bool,
    /// The open security alerts.
    pub alerts: bool,
    /// The posture checks. They look at the alerts and at Renovate too, so
    /// ask for those with it.
    pub posture: bool,
    /// Renovate's config, its presets and its dashboard.
    pub renovate: bool,
}

impl Wants {
    /// Everything.
    pub const ALL: Self =
        Self { ci: true, pulls: true, alerts: true, posture: true, renovate: true };
    /// The open pull requests and nothing else.
    pub const PULLS: Self =
        Self { ci: false, pulls: true, alerts: false, posture: false, renovate: false };
    /// What the posture checks need.
    pub const SECURE: Self =
        Self { ci: false, pulls: false, alerts: true, posture: true, renovate: true };
    /// Renovate's setup and its open pull requests.
    pub const RENOVATE: Self =
        Self { ci: false, pulls: true, alerts: false, posture: false, renovate: true };
}

/// One check of a pull request's head, for showing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckLine {
    /// Its name.
    pub name: String,
    /// `passed`, `failed` or `pending`.
    pub state: String,
    /// GitHub's own word: `success`, `skipped`, `failure`, `in_progress`.
    pub detail: String,
    /// The app that ran it, or `status` for a commit status.
    pub app: String,
    /// Whether the base branch requires it.
    pub required: bool,
}

/// One pull request, with everything `skim pr` shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullDetail {
    /// The repository's owner.
    pub owner: String,
    /// The repository's name.
    pub repo: String,
    /// The pull request, with its readiness.
    pub summary: PullSummary,
    /// Its state: `open` or `closed`.
    pub state: String,
    /// Whether it was merged.
    pub merged: bool,
    /// Its description, as GitHub has it (not yet made safe to print).
    pub body: String,
    /// The id GraphQL knows it by: auto-merge is armed with it.
    pub node_id: String,
    /// The merge methods the repository and the base branch both allow,
    /// preferred first; empty when unknown.
    pub merge_methods: Vec<String>,
    /// The changed files, with their patches parsed.
    pub files: Vec<FileDiff>,
    /// The checks of its head.
    pub checks: Vec<CheckLine>,
    /// The reviews, with their threads.
    pub reviews: Vec<Review>,
    /// Set when the reviews came without thread resolution.
    pub reviews_note: String,
    /// What could not be read.
    pub unread: Vec<Unread>,
}

/// One failed job of a commit, with what its log says went wrong.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// The job, with its workflow: `CI / test`.
    pub job: String,
    /// The job's own name, which is the name of its check.
    pub check: String,
    /// The failing steps, each with its excerpt. Text from the log, not
    /// yet made safe to print.
    pub steps: Vec<FailedStep>,
    /// Why there are no steps, when the log was not read.
    pub note: String,
}

impl PullDetail {
    /// `owner/repo#12`.
    #[must_use]
    pub fn name(&self) -> String {
        format!("{}/{}#{}", self.owner, self.repo, self.summary.number)
    }
}

/// What an error from the client says, as something that was not read.
fn unread(what: &str, err: &Report) -> Unread {
    Unread {
        what: what.to_owned(),
        status: api_status(err).unwrap_or(0),
        why: api_message(err).map_or_else(|| err.root_cause().to_string(), str::to_owned),
    }
}

fn read<T>(what: &str, got: Result<T>) -> Read<T> {
    got.map_err(|e| unread(what, &e))
}

/// The merge methods a repository and its branch rules both allow, in the
/// order skim prefers them: squash, rebase, merge.
#[must_use]
pub fn merge_methods(repo: Option<&MergeSettings>, rules: Option<&BranchRules>) -> Vec<String> {
    let Some(repo) = repo else { return Vec::new() };
    let by_rule = rules.and_then(|r| r.pull_request.as_ref()).map(|p| p.merge_methods.as_slice());
    [(repo.squash, "squash"), (repo.rebase, "rebase"), (repo.merge_commit, "merge")]
        .into_iter()
        .filter(|(allowed, name)| {
            *allowed && by_rule.is_none_or(|only| only.is_empty() || only.iter().any(|m| m == name))
        })
        .map(|(_, name)| name.to_owned())
        .collect()
}

/// A client, skim's config, and how patient to be. Everything that reads
/// GitHub for skim goes through one of these.
#[derive(Debug)]
pub struct Session {
    /// The GitHub client.
    pub client: Client,
    /// Hold rules and the logins that count as Renovate.
    pub config: Config,
    /// How long to wait before asking again when GitHub has not worked out
    /// yet whether a pull request can merge.
    pub pause: Duration,
    /// How many repositories [`Session::many`] reads at once.
    pub workers: usize,
    /// Where pending reviews are kept, when there is such a place.
    pub state: Option<PathBuf>,
    /// Presets already fetched in this session, by name.
    presets: Mutex<HashMap<String, Option<Value>>>,
}

impl Session {
    /// A session over `client` with `config`.
    #[must_use]
    pub fn new(client: Client, config: Config) -> Self {
        Self {
            client,
            config,
            pause: Duration::from_millis(700),
            workers: 6,
            state: None,
            presets: Mutex::new(HashMap::new()),
        }
    }

    /// The same session, keeping pending reviews under `dir`.
    #[must_use]
    pub fn with_state(mut self, dir: Option<PathBuf>) -> Self {
        self.state = dir;
        self
    }

    /// A session for the person at the keyboard: the token from the
    /// environment or the `gh` CLI, the config from their config directory.
    ///
    /// # Errors
    /// When there is no token, or the config file is there and broken.
    pub fn open() -> Result<Self> {
        let token = shuck_gh::token::resolve("")?;
        let dir = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
        let path = hold::config_path(dir("XDG_CONFIG_HOME"), dir("HOME"));
        Ok(Self::new(Client::new(&token), Config::load(path.as_deref())?)
            .with_state(crate::keep::state_dir_env()))
    }

    /// The repositories of `owner` that are not archived, most recently
    /// pushed first.
    ///
    /// # Errors
    /// When neither the token's own list nor the search can be read.
    pub fn repos(&self, owner: &str) -> Result<Vec<RepoInfo>> {
        self.client.list_repos(owner)
    }

    /// One repository, as far as `wants` asks. A source that cannot be
    /// read is listed in [`Repo::unread`].
    ///
    /// # Errors
    /// Only when the repository itself cannot be read.
    pub fn repo(&self, owner: &str, name: &str, wants: Wants) -> Result<Repo> {
        let info = self.client.repo(owner, name)?;
        let c = &self.client;
        let branch = info.default_branch.clone();
        let mut out = Repo {
            owner: info.owner.clone(),
            name: info.name.clone(),
            private: info.private,
            fork: info.fork,
            admin: info.admin,
            default_branch: branch.clone(),
            pushed_at: info.pushed_at,
            ..Repo::default()
        };
        let mut missed: Vec<Unread> = Vec::new();
        let mut note = |r: &Unread| missed.push(r.clone());

        let rules: Option<Read<BranchRules>> = (wants.pulls || wants.posture)
            .then(|| read(&format!("the rules of {branch}"), c.branch_rules(owner, name, &branch)));
        if let Some(Err(e)) = &rules {
            note(e);
        }
        let known_rules = rules.as_ref().and_then(|r| r.as_ref().ok());
        out.merge_methods = merge_methods(info.merge.as_ref(), known_rules);

        if wants.ci {
            match read(&format!("the checks of {branch}"), c.checks(owner, name, &branch)) {
                Ok(checks) => out.ci = ready::ci(&checks),
                Err(e) => note(&e),
            }
        }

        let listed: Option<Vec<Pull>> = (wants.pulls || wants.renovate || wants.posture)
            .then(|| read("the open pull requests", c.open_pulls(owner, name)))
            .and_then(|got| got.map_err(|e| note(&e)).ok());
        if wants.pulls {
            for pull in listed.as_deref().unwrap_or_default() {
                let rules = known_rules.filter(|_| pull.base_ref == branch);
                let summary = self.summarize(&info, pull, rules);
                if summary.update.is_some() {
                    out.updates.push(summary);
                } else {
                    out.pulls.push(summary);
                }
            }
        }

        if wants.alerts {
            out.alerts = self.alerts(owner, name);
            for (what, source) in [
                ("the Dependabot alerts", &out.alerts.dependabot_source),
                ("the code scanning alerts", &out.alerts.code_scanning_source),
                ("the secret scanning alerts", &out.alerts.secret_scanning_source),
            ] {
                let status = match source.status {
                    SourceStatus::Forbidden => 403,
                    SourceStatus::Error => 0,
                    SourceStatus::Ok | SourceStatus::Disabled => continue,
                };
                note(&Unread { what: what.to_owned(), status, why: source.message.clone() });
            }
        }

        let files: Option<Read<Files>> =
            (wants.renovate || wants.posture).then(|| self.files(owner, name));
        if let Some(Err(e)) = &files {
            note(e);
        }
        if wants.renovate || wants.posture {
            let names = files.as_ref().and_then(|f| f.as_ref().ok());
            let (found, unread) = self.renovate(&info, names, listed.as_deref());
            out.renovate = found;
            unread.iter().for_each(&mut note);
        }

        if wants.posture {
            let rules = rules.unwrap_or_else(|| Err(Unread::default()));
            let files = files.unwrap_or_else(|| Err(Unread::default()));
            let facts = self.facts(info, rules, files, out.renovate.clone(), out.alerts.clone());
            out.posture = posture::checks(&facts);
        }
        out.unread = missed;
        Ok(out)
    }

    /// Many repositories at once, each as [`Session::repo`] would read it,
    /// in the order asked.
    #[must_use]
    pub fn many(&self, names: &[(String, String)], wants: Wants) -> Vec<Result<Repo>> {
        let next = AtomicUsize::new(0);
        let slots: Vec<Mutex<Option<Result<Repo>>>> =
            names.iter().map(|_| Mutex::new(None)).collect();
        std::thread::scope(|scope| {
            for _ in 0..self.workers.clamp(1, names.len().max(1)) {
                scope.spawn(|| {
                    loop {
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let (Some((owner, name)), Some(slot)) = (names.get(at), slots.get(at))
                        else {
                            break;
                        };
                        let got = self.repo(owner, name, wants);
                        if let Ok(mut slot) = slot.lock() {
                            *slot = Some(got);
                        }
                    }
                });
            }
        });
        slots
            .into_iter()
            .map(|slot| {
                slot.into_inner().ok().flatten().unwrap_or_else(|| Err(eyre!("it was not read")))
            })
            .collect()
    }

    /// The pull request by itself, asked again after a pause while GitHub
    /// has not worked out whether it can merge.
    fn settled(&self, owner: &str, name: &str, number: u64) -> Result<Pull> {
        let mut pull = self.client.pull(owner, name, number)?;
        for _ in 0..2 {
            if pull.state != "open" || pull.mergeable.is_some() {
                break;
            }
            std::thread::sleep(self.pause);
            pull = self.client.pull(owner, name, number)?;
        }
        Ok(pull)
    }

    /// What kind of update `pull` is, when it is one of Renovate's. Only
    /// the author decides: a branch named `renovate/x` by someone else is
    /// not an update.
    fn update(&self, pull: &Pull) -> Option<Update> {
        self.config.bots.iter().any(|bot| bot == &pull.author).then(|| {
            renovate::classify(&renovate::Subject {
                title: &pull.title,
                branch: &pull.head_ref,
                labels: &pull.labels,
                body: &pull.body,
            })
        })
    }

    /// The hold rule that holds `pull`, if one does. When a rule depends on
    /// the changed files they are read; when they cannot be read the pull
    /// request counts as held, because the rule could not be ruled out.
    fn hold(
        &self,
        owner: &str,
        name: &str,
        pull: &Pull,
        update: Option<&Update>,
    ) -> Option<(String, String)> {
        let slug = format!("{owner}/{name}");
        let subject = hold::Subject {
            repo: &slug,
            title: &pull.title,
            branch: &pull.head_ref,
            labels: &pull.labels,
            kind: update.map(|u| u.kind),
        };
        let held = |hit| match hit {
            Hit::Held { name, why } => Some((name, why)),
            Hit::Free | Hit::NeedsFiles => None,
        };
        match self.config.holds.check(&subject, None) {
            Hit::NeedsFiles => match self.client.pull_files(owner, name, pull.number) {
                Ok(files) => {
                    let paths: Vec<String> = files.into_iter().map(|f| f.path).collect();
                    held(self.config.holds.check(&subject, Some(&paths)))
                }
                Err(e) => Some((
                    "unread-files".to_owned(),
                    format!(
                        "A hold rule depends on the files it changes, and they could not be read ({}).",
                        unread("", &e).reason()
                    ),
                )),
            },
            hit => held(hit),
        }
    }

    /// One pull request and the readiness worked out for it, from a fresh
    /// read. `rules` are the base branch's, when known.
    fn judge(
        &self,
        owner: &str,
        name: &str,
        pull: &Pull,
        rules: Option<&BranchRules>,
    ) -> (PullSummary, Result<Checks>) {
        let checks = self.client.checks(owner, name, &pull.head_sha);
        let update = self.update(pull);
        let hold = self.hold(owner, name, pull, update.as_ref());
        let why = checks.as_ref().err().map(|e| unread("", e).reason());
        let facts = ready::Facts {
            pull,
            checks: match (&checks, &why) {
                (Ok(checks), _) => Ok(checks),
                (Err(_), why) => Err(why.as_deref().unwrap_or("no answer")),
            },
            rules,
            hold: hold.as_ref().map(|(name, why)| (name.as_str(), why.as_str())),
        };
        let readiness = ready::readiness(&facts);
        let passed = checks.as_ref().map_or(0, |c| ready::tally(c, rules).passed);
        let summary = PullSummary {
            number: pull.number,
            title: pull.title.clone(),
            author: pull.author.clone(),
            labels: pull.labels.clone(),
            draft: pull.draft,
            head_ref: pull.head_ref.clone(),
            head_sha: pull.head_sha.clone(),
            base_ref: pull.base_ref.clone(),
            auto_merge: pull.auto_merge.clone(),
            updated_at: pull.updated_at,
            url: pull.html_url.clone(),
            additions: pull.additions,
            deletions: pull.deletions,
            changed_files: pull.changed_files,
            checks_passed: passed,
            readiness,
            update,
        };
        (summary, checks)
    }

    /// The summary of a pull request from the list. The list does not say
    /// whether it can merge, so it is read again by itself.
    fn summarize(
        &self,
        info: &RepoInfo,
        listed: &Pull,
        rules: Option<&BranchRules>,
    ) -> PullSummary {
        match self.settled(&info.owner, &info.name, listed.number) {
            Ok(pull) => self.judge(&info.owner, &info.name, &pull, rules).0,
            Err(e) => {
                let mut summary = PullSummary {
                    number: listed.number,
                    title: listed.title.clone(),
                    author: listed.author.clone(),
                    labels: listed.labels.clone(),
                    draft: listed.draft,
                    head_ref: listed.head_ref.clone(),
                    head_sha: listed.head_sha.clone(),
                    base_ref: listed.base_ref.clone(),
                    auto_merge: listed.auto_merge.clone(),
                    updated_at: listed.updated_at,
                    url: listed.html_url.clone(),
                    update: self.update(listed),
                    ..PullSummary::default()
                };
                summary.readiness.why =
                    format!("It could not be read ({}).", unread("", &e).reason());
                summary
            }
        }
    }

    /// One pull request with the readiness of this moment: what the apply
    /// path reads again just before it writes.
    ///
    /// # Errors
    /// When the pull request cannot be read.
    pub fn pull_now(&self, owner: &str, name: &str, number: u64) -> Result<(Pull, PullSummary)> {
        let pull = self.settled(owner, name, number)?;
        let rules = self.client.branch_rules(owner, name, &pull.base_ref).ok();
        let summary = self.judge(owner, name, &pull, rules.as_ref()).0;
        Ok((pull, summary))
    }

    /// One pull request with its files, checks and reviews.
    ///
    /// # Errors
    /// When the pull request itself cannot be read.
    pub fn pull(&self, owner: &str, name: &str, number: u64) -> Result<PullDetail> {
        let c = &self.client;
        let pull = self.settled(owner, name, number)?;
        let mut missed = Vec::new();
        let rules = read(
            &format!("the rules of {}", pull.base_ref),
            c.branch_rules(owner, name, &pull.base_ref),
        )
        .map_err(|e| missed.push(e))
        .ok();
        let merge = read("the repository", c.repo(owner, name)).map_err(|e| missed.push(e)).ok();
        let (summary, checks) = self.judge(owner, name, &pull, rules.as_ref());
        let lines = match &checks {
            Ok(checks) => check_lines(checks, rules.as_ref()),
            Err(e) => {
                missed.push(unread("the checks", e));
                Vec::new()
            }
        };
        let files = read("the changed files", c.pull_files(owner, name, number))
            .map_err(|e| missed.push(e))
            .unwrap_or_default();
        let reviews = read("the reviews", c.pr_reviews(owner, name, number, 3))
            .map_err(|e| missed.push(e))
            .unwrap_or_default();
        let degraded =
            c.reviews_fingerprint(owner, name, number).is_ok_and(|f| resolution_unknown(&f));
        Ok(PullDetail {
            owner: owner.to_owned(),
            repo: name.to_owned(),
            summary,
            state: pull.state.clone(),
            merged: pull.merged,
            body: pull.body.clone(),
            node_id: pull.node_id,
            merge_methods: merge_methods(
                merge.as_ref().and_then(|m| m.merge.as_ref()),
                rules.as_ref(),
            ),
            files: files.iter().map(diff::file).collect(),
            checks: lines,
            reviews,
            reviews_note: if degraded { REST_NOTE.to_owned() } else { String::new() },
            unread: missed,
        })
    }

    /// The open alerts, counted. A source that refuses is marked as such in
    /// the answer and counts nothing.
    fn alerts(&self, owner: &str, name: &str) -> Alerts {
        let (dependabot, dependabot_source) =
            self.client.list_dependabot_alerts(owner, name, "open");
        let (code, code_scanning_source) =
            self.client.list_code_scanning_alerts(owner, name, "open");
        let (secrets, secret_scanning_source) =
            self.client.list_secret_scanning_alerts(owner, name, "open");
        let mut out = Alerts {
            asked: true,
            secrets: secrets.len(),
            dependabot: dependabot.len(),
            code_scanning: code.len(),
            dependabot_source,
            code_scanning_source,
            secret_scanning_source,
            ..Alerts::default()
        };
        let severities =
            dependabot.iter().map(|a| a.severity).chain(code.iter().map(|a| a.severity));
        for severity in severities {
            let count = match severity {
                SecuritySeverity::Critical => &mut out.critical,
                SecuritySeverity::High => &mut out.high,
                SecuritySeverity::Medium => &mut out.medium,
                _ => &mut out.low,
            };
            *count = count.saturating_add(1);
        }
        out
    }

    /// The file names the checks and the Renovate detection look for. Only
    /// directories that exist are listed.
    fn files(&self, owner: &str, name: &str) -> Read<Files> {
        let c = &self.client;
        let has = |names: &[String], dir: &str| names.iter().any(|n| n == dir);
        let list = |dir: &str| read(&format!("the files in {dir}"), c.dir_names(owner, name, dir));
        let root = read("the files in the root", c.dir_names(owner, name, ""))?;
        let github = if has(&root, ".github") { list(".github")? } else { Vec::new() };
        let workflows =
            if has(&github, "workflows") { list(".github/workflows")? } else { Vec::new() };
        let docs = if has(&root, "docs") { list("docs")? } else { Vec::new() };
        Ok(Files { root, github, docs, workflows })
    }

    /// A preset's file, parsed; `None` when it could not be read. Each is
    /// fetched once a session: every repository of an owner extends the
    /// same one.
    fn preset(&self, preset: &str) -> Option<Value> {
        if let Ok(known) = self.presets.lock()
            && let Some(found) = known.get(preset)
        {
            return found.clone();
        }
        let (owner, repo, file) = renovate::preset_file(preset)?;
        let got = (valid_name(&owner) && valid_name(&repo) && !file.contains(".."))
            .then(|| self.client.file_content(&owner, &repo, &file, "").ok())
            .flatten()
            .and_then(|bytes| renovate::parse_config(&String::from_utf8_lossy(&bytes)));
        if let Ok(mut known) = self.presets.lock() {
            known.insert(preset.to_owned(), got.clone());
        }
        got
    }

    /// Whether Renovate looks after the repository, from the file names,
    /// the config, its presets, and the open issues and pull requests.
    fn renovate(
        &self,
        info: &RepoInfo,
        files: Option<&Files>,
        pulls: Option<&[Pull]>,
    ) -> (Renovate, Vec<Unread>) {
        let c = &self.client;
        let mut missed = Vec::new();
        let config =
            files.and_then(|f| renovate::config_file(&f.root, &f.github)).unwrap_or_default();
        let parsed = (!config.is_empty())
            .then(|| read(&config, c.file_content(&info.owner, &info.name, &config, "")))
            .and_then(|got| got.map_err(|e| missed.push(e)).ok())
            .and_then(|bytes| renovate::parse_config(&String::from_utf8_lossy(&bytes)));
        let effect = parsed.as_ref().map(|config| {
            let presets: Vec<(String, Option<Value>)> = renovate::extends(config)
                .into_iter()
                .filter(|p| renovate::preset_file(p).is_some())
                .map(|p| {
                    let body = self.preset(&p);
                    (p, body)
                })
                .collect();
            renovate::effect(config, &presets)
        });
        let onboarding = pulls
            .unwrap_or_default()
            .iter()
            .find(|p| p.head_ref == "renovate/configure" || p.title == renovate::ONBOARDING_TITLE)
            .map_or(0, |p| p.number);
        let mut issues_read = true;
        let mut dashboard = 0;
        for bot in &self.config.bots {
            match read("Renovate's issues", c.open_issues_by(&info.owner, &info.name, bot)) {
                Ok(issues) => {
                    dashboard = issues
                        .iter()
                        .find(|(_, title)| title == renovate::DASHBOARD_TITLE)
                        .map_or(dashboard, |(number, _)| *number);
                }
                Err(e) => {
                    issues_read = false;
                    missed.push(e);
                }
            }
        }
        let seen = renovate::Seen {
            config: &config,
            parsed: parsed.is_some(),
            effect: effect.as_ref(),
            onboarding,
            dashboard,
            issues_read,
        };
        let findings = if files.is_none() {
            vec![
                "The files could not be listed, so whether there is a config is not known."
                    .to_owned(),
            ]
        } else {
            renovate::findings(&seen)
        };
        let extends = effect.map_or_default(|e| e.extends);
        (Renovate { config, extends, onboarding, dashboard, issues_read, findings }, missed)
    }

    /// Everything the posture checks look at, read now.
    fn facts(
        &self,
        repo: RepoInfo,
        rules: Read<BranchRules>,
        files: Read<Files>,
        renovate: Renovate,
        alerts: Alerts,
    ) -> Facts {
        let c = &self.client;
        let (owner, name, branch) =
            (repo.owner.clone(), repo.name.clone(), repo.default_branch.clone());
        let rulesets = match &rules {
            Ok(rules) => rules
                .ruleset_ids
                .iter()
                .map(|id| read(&format!("ruleset {id}"), c.ruleset(&owner, &name, *id)))
                .collect(),
            Err(e) => Err(e.clone()),
        };
        let protection = rules.as_ref().is_ok_and(|r| r.kinds.is_empty()).then(|| {
            read(
                &format!("the protection of {branch}"),
                c.branch_protection(&owner, &name, &branch),
            )
        });
        let codeowners_errors = files
            .as_ref()
            .is_ok_and(|f| f.find("CODEOWNERS").is_some())
            .then(|| read("the CODEOWNERS errors", c.codeowners_errors(&owner, &name)));
        Facts {
            rulesets,
            protection,
            vulnerability_alerts: read(
                "whether Dependabot alerts are on",
                c.vulnerability_alerts(&owner, &name),
            ),
            private_reporting: read(
                "private vulnerability reporting",
                c.private_vulnerability_reporting(&owner, &name),
            ),
            code_scanning_setup: read(
                "code scanning's default setup",
                c.code_scanning_default_setup(&owner, &name),
            ),
            immutable_releases: read("immutable releases", c.immutable_releases(&owner, &name)),
            actions: read("the Actions permissions", c.actions_permissions(&owner, &name)),
            workflow: read(
                "the workflow token's permissions",
                c.workflow_permissions(&owner, &name),
            ),
            codeowners_errors,
            repo,
            rules,
            files,
            renovate,
            alerts,
        }
    }

    /// Why the checks of a commit failed: every failed Actions job of
    /// `sha`, its log read and distilled by shuck's distiller into the
    /// failing steps and the lines around each error. A log costs a
    /// download each, so at most `limit` jobs are read; the rest come back
    /// by name with no steps.
    ///
    /// # Errors
    /// When the jobs of the commit cannot be listed.
    pub fn failures(
        &self,
        owner: &str,
        name: &str,
        sha: &str,
        limit: usize,
    ) -> Result<Vec<Failure>> {
        let jobs = self.client.list_jobs(owner, name, sha)?;
        Ok(jobs
            .failed
            .into_iter()
            .enumerate()
            .map(|(at, job)| {
                let label = if job.workflow_name.is_empty() {
                    job.name.clone()
                } else {
                    format!("{} / {}", job.workflow_name, job.name)
                };
                if at >= limit {
                    return Failure { job: label, check: job.name, ..Failure::default() };
                }
                match self.client.job_log(owner, name, job.id) {
                    Ok(raw_log) => Failure {
                        job: label,
                        steps: distil::ci_failure(&distil::Input {
                            job_name: job.name.clone(),
                            job_conclusion: job.conclusion.clone(),
                            steps: job.steps.clone(),
                            raw_log,
                            options: distil::Options::default(),
                        })
                        .failed_steps,
                        check: job.name,
                        note: String::new(),
                    },
                    Err(e) => Failure {
                        job: label,
                        check: job.name,
                        steps: Vec::new(),
                        note: format!("its log could not be read ({})", unread("the log", &e).why),
                    },
                }
            })
            .collect())
    }

    /// The posture checks of one repository, read now: what a fix is
    /// checked against just before it is sent.
    ///
    /// # Errors
    /// When the repository itself cannot be read.
    pub fn posture_now(&self, owner: &str, name: &str) -> Result<Repo> {
        self.repo(owner, name, Wants::SECURE).wrap_err("read the repository again")
    }
}

/// The checks of a head as lines to show, failed first, then pending.
fn check_lines(checks: &Checks, rules: Option<&BranchRules>) -> Vec<CheckLine> {
    let required = |name: &str, app: u64| {
        rules.is_some_and(|r| {
            r.required_checks
                .iter()
                .any(|c| c.context == name && (c.app_id == 0 || app == 0 || c.app_id == app))
        })
    };
    let runs = checks.runs.iter().map(|run| {
        let done = run.status == "completed" && !run.conclusion.is_empty();
        let state = match (done, run.conclusion.as_str()) {
            (false, _) => "pending",
            (true, "success" | "neutral" | "skipped") => "passed",
            (true, _) => "failed",
        };
        CheckLine {
            name: run.name.clone(),
            state: state.to_owned(),
            detail: if done { run.conclusion.clone() } else { run.status.clone() },
            app: run.app.clone(),
            required: required(&run.name, run.app_id),
        }
    });
    let statuses = checks.statuses.iter().map(|status| {
        let state = match status.state.as_str() {
            "success" => "passed",
            "pending" => "pending",
            _ => "failed",
        };
        CheckLine {
            name: status.context.clone(),
            state: state.to_owned(),
            detail: status.state.clone(),
            app: "status".to_owned(),
            required: required(&status.context, 0),
        }
    });
    let mut lines: Vec<CheckLine> = runs.chain(statuses).collect();
    let rank = |line: &CheckLine| match line.state.as_str() {
        "failed" => 0,
        "pending" => 1,
        _ => 2,
    };
    lines.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    lines
}

#[cfg(test)]
mod tests {
    use shuck_gh::settings::PullRule;

    use super::*;

    #[test]
    fn merge_methods_are_what_repository_and_rules_both_allow() {
        let all = MergeSettings {
            squash: true,
            merge_commit: true,
            rebase: true,
            ..MergeSettings::default()
        };
        assert_eq!(merge_methods(Some(&all), None), ["squash", "rebase", "merge"]);
        let squash_only = BranchRules {
            pull_request: Some(PullRule {
                merge_methods: vec!["squash".into()],
                ..PullRule::default()
            }),
            ..BranchRules::default()
        };
        assert_eq!(merge_methods(Some(&all), Some(&squash_only)), ["squash"]);
        let no_squash = MergeSettings { merge_commit: true, ..MergeSettings::default() };
        assert_eq!(merge_methods(Some(&no_squash), None), ["merge"]);
        assert_eq!(merge_methods(Some(&no_squash), Some(&squash_only)), Vec::<String>::new());
        assert_eq!(merge_methods(None, Some(&squash_only)), Vec::<String>::new());
    }
}
