//! The command line: `stockpot skim ...`. Every command reads and prints;
//! the ones that can change something print a plan, and send it only with
//! `--apply`.

use std::{
    io::{self, Write},
    path::Path,
};

use clap::{Args, Subcommand, ValueEnum};
use color_eyre::eyre::{Result, WrapErr as _, bail, eyre};
use serde::Serialize;
use shuck_gh::{
    gh::{api_message, api_status},
    repos::valid_name,
    target,
    write::MergeMethod,
};

use crate::{
    apply::{self, StepReport},
    load::{PullDetail, Session, Wants},
    model::Repo,
    pending::{Pending, Verdict},
    plan::{self, Acts, Ground, MergeOptions, Plan, Reviewing},
    show,
};

/// What `stockpot skim` takes.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Cli {
    /// With no command: the same as `repos`.
    #[command(flatten)]
    pub repos: ReposArgs,
    /// What to do (default: repos)
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Skim's commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Your repositories, the ones that need you first
    Repos(ReposArgs),
    /// Renovate's open pull requests, and which can be merged now
    Updates(UpdatesArgs),
    /// Every open pull request, and whether it can merge
    Prs(ListArgs),
    /// One pull request: summary, files, checks, reviews
    Pr(PrArgs),
    /// The security settings of a repository, check by check
    Secure(SecureArgs),
    /// Whether Renovate is set up, what its config extends, and what looks off
    Renovate(ListArgs),
}

/// Which repositories `skim repos` lists.
#[derive(Debug, Clone, Default, Args)]
pub struct ReposArgs {
    /// Every repository of this owner (default: the owner of the repository you are in)
    #[arg(long, value_name = "OWNER")]
    pub owner: Option<String>,
    /// Only this repository, as OWNER/NAME (repeat for more)
    #[arg(long, value_name = "OWNER/NAME")]
    pub repo: Vec<String>,
    /// Print one JSON object
    #[arg(long)]
    pub json: bool,
}

/// Which repository a command is about.
#[derive(Debug, Clone, Default, Args)]
pub struct Scope {
    /// The repository, as OWNER/NAME or a GitHub URL (default: the one you are in)
    #[arg(value_name = "REPO")]
    pub repo: Option<String>,
    /// Every repository of this owner instead
    #[arg(long, value_name = "OWNER", conflicts_with = "repo")]
    pub owner: Option<String>,
}

/// Whether to show the plan or run it.
#[derive(Debug, Clone, Default, Args)]
pub struct Change {
    /// Show what would be done and change nothing (the default)
    #[arg(long)]
    pub plan: bool,
    /// Do it: send the plan's requests to GitHub
    #[arg(long, conflicts_with = "plan")]
    pub apply: bool,
    /// With --apply: only if the plan still has this digest
    #[arg(long, value_name = "DIGEST", requires = "apply")]
    pub expect: Option<String>,
}

/// How to merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum How {
    /// The first method the repository allows.
    #[value(hide = true)]
    Preferred,
    /// One commit with every change
    Squash,
    /// A merge commit
    Merge,
    /// The commits replayed on the base
    Rebase,
}

impl How {
    const fn method(self) -> Option<MergeMethod> {
        match self {
            Self::Preferred => None,
            Self::Squash => Some(MergeMethod::Squash),
            Self::Merge => Some(MergeMethod::Merge),
            Self::Rebase => Some(MergeMethod::Rebase),
        }
    }

    const fn word(self) -> &'static str {
        match self {
            Self::Preferred => "preferred",
            Self::Squash => "squash",
            Self::Merge => "merge",
            Self::Rebase => "rebase",
        }
    }
}

/// What `skim updates` takes.
#[derive(Debug, Clone, Default, Args)]
pub struct UpdatesArgs {
    /// Which repository.
    #[command(flatten)]
    pub scope: Scope,
    /// Plan to merge every update that is ready
    #[arg(long)]
    pub merge_ready: bool,
    /// With --merge-ready: major updates too
    #[arg(long, requires = "merge_ready")]
    pub include_major: bool,
    /// With --merge-ready: how to merge (default: the first method the repository allows)
    #[arg(long, value_name = "METHOD", value_enum, requires = "merge_ready")]
    pub method: Option<How>,
    /// Plan or apply.
    #[command(flatten)]
    pub change: Change,
    /// Print one JSON object
    #[arg(long)]
    pub json: bool,
}

/// What `skim prs` and `skim renovate` take.
#[derive(Debug, Clone, Default, Args)]
pub struct ListArgs {
    /// Which repository.
    #[command(flatten)]
    pub scope: Scope,
    /// Print one JSON object
    #[arg(long)]
    pub json: bool,
}

/// What `skim pr` takes.
#[derive(Debug, Clone, Default, Args)]
pub struct PrArgs {
    /// Its number, OWNER/NAME#NUMBER, or its URL
    #[arg(value_name = "N|URL")]
    pub target: Option<String>,
    /// Show the patches too: of every file, or of FILE
    #[arg(long, value_name = "FILE", num_args = 0..=1, default_missing_value = "")]
    pub diff: Option<String>,
    /// Plan to approve it
    #[arg(long, conflicts_with = "review")]
    pub approve: bool,
    /// Plan to submit a review, with the comments on lines you kept in the screen
    #[arg(long, value_name = "VERDICT", value_enum)]
    pub review: Option<Verdict>,
    /// With --review: the review's own text (default: the one kept with the comments)
    #[arg(long, value_name = "TEXT", requires = "review")]
    pub summary: Option<String>,
    /// Plan to merge it: --merge, or --merge=squash, --merge=merge, --merge=rebase
    #[arg(
        long,
        value_name = "METHOD",
        value_enum,
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "preferred"
    )]
    pub merge: Option<How>,
    /// Plan to comment on it with TEXT
    #[arg(long, value_name = "TEXT")]
    pub comment: Option<String>,
    /// Only if its head is still this commit
    #[arg(long, value_name = "SHA")]
    pub head: Option<String>,
    /// Plan or apply.
    #[command(flatten)]
    pub change: Change,
    /// Print one JSON object
    #[arg(long)]
    pub json: bool,
}

/// What `skim secure` takes.
#[derive(Debug, Clone, Default, Args)]
pub struct SecureArgs {
    /// Which repository.
    #[command(flatten)]
    pub scope: Scope,
    /// Plan the fixes: of every check that has one, or of the checks named
    #[arg(long, value_name = "ID", num_args = 0.., value_delimiter = ',')]
    pub fix: Option<Vec<String>>,
    /// Plan or apply.
    #[command(flatten)]
    pub change: Change,
    /// Print one JSON object
    #[arg(long)]
    pub json: bool,
}

/// A repository that could not be read at all.
#[derive(Debug, Serialize)]
struct Failed {
    repo: String,
    why: String,
}

/// What `--json` prints: the parts a command has, under one schema number.
#[derive(Debug, Default, Serialize)]
struct Answer<'a> {
    schema: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    repos: Option<&'a [Repo]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    failed: Vec<Failed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pull: Option<&'a PullDetail>,
    /// A review of that pull request that was written and not sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pending: Option<&'a Pending>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan: Option<&'a Plan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<&'a [StepReport]>,
}

/// What was read, and what was not.
struct Loaded {
    repos: Vec<Repo>,
    failed: Vec<(String, String)>,
}

impl Loaded {
    fn answer(&self) -> Answer<'_> {
        Answer {
            schema: show::SCHEMA,
            repos: Some(&self.repos),
            failed: self
                .failed
                .iter()
                .map(|(repo, why)| Failed { repo: repo.clone(), why: why.clone() })
                .collect(),
            ..Answer::default()
        }
    }

    /// Prints what was read: as JSON, or as the text `words` writes.
    fn print<W: Write>(
        &self,
        out: &mut W,
        json: bool,
        words: impl FnOnce(&mut W, &[Repo], &[(String, String)]) -> io::Result<()>,
    ) -> Result<()> {
        if json {
            show::json(out, &self.answer())?;
        } else {
            words(out, &self.repos, &self.failed)?;
        }
        Ok(())
    }
}

/// The repositories a command is about, and the words that name them
/// again on a command line.
struct Chosen {
    names: Vec<(String, String)>,
    words: Vec<String>,
}

/// Why a repository could not be read, without its address, so that one
/// refusal reads the same for every repository it hit.
fn why_not(err: &color_eyre::Report) -> String {
    match (api_status(err), api_message(err)) {
        (Some(status), Some(said)) => format!("could not be read ({status}: {said})"),
        _ => format!("could not be read ({err:#})"),
    }
}

fn load(session: &Session, names: &[(String, String)], wants: Wants) -> Result<Loaded> {
    let mut loaded = Loaded { repos: Vec::new(), failed: Vec::new() };
    let one = names.len() == 1;
    for ((owner, name), got) in names.iter().zip(session.many(names, wants)) {
        match got {
            Ok(repo) => loaded.repos.push(repo),
            Err(e) if one => return Err(e),
            Err(e) => loaded.failed.push((format!("{owner}/{name}"), why_not(&e))),
        }
    }
    Ok(loaded)
}

fn of_owner(session: &Session, owner: &str) -> Result<Chosen> {
    let names = session.repos(owner)?.into_iter().map(|r| (r.owner, r.name)).collect();
    Ok(Chosen { names, words: vec!["--owner".to_owned(), owner.to_owned()] })
}

fn local(dir: &Path) -> Result<(String, String)> {
    target::local_repo(dir).map(|(owner, repo, _)| (owner, repo)).wrap_err(
        "This is not a checkout of a GitHub repository. Say which: OWNER/NAME, or --owner OWNER",
    )
}

fn named(dir: &Path, text: &str) -> Result<(String, String)> {
    let (owner, repo) = target::resolve_repo_in(dir, &[text.to_owned()])?;
    if !valid_name(&owner) || !valid_name(&repo) {
        bail!("{text:?} is not a repository (expected OWNER/NAME or a github.com URL)");
    }
    Ok((owner, repo))
}

fn scoped(session: &Session, dir: &Path, scope: &Scope) -> Result<Chosen> {
    if let Some(owner) = &scope.owner {
        return of_owner(session, owner);
    }
    let (owner, repo) = match &scope.repo {
        Some(text) => named(dir, text)?,
        None => local(dir)?,
    };
    let slug = format!("{owner}/{repo}");
    Ok(Chosen { names: vec![(owner, repo)], words: vec![slug] })
}

/// A pull request named as `12`, `owner/repo#12` or a URL.
fn pull_target(dir: &Path, text: &str) -> Result<(String, String, u64)> {
    let args = match text.rsplit_once('#') {
        Some((slug, number)) if !slug.contains("://") => vec![slug.to_owned(), number.to_owned()],
        _ => vec![text.to_owned()],
    };
    let found = target::resolve_in(dir, &args)
        .wrap_err("expected a pull request: its number, OWNER/NAME#NUMBER, or its URL")?;
    if found.number == 0
        || found.run_id != 0
        || !valid_name(&found.owner)
        || !valid_name(&found.repo)
    {
        bail!(
            "{text:?} names no pull request (expected its number, OWNER/NAME#NUMBER, or its URL)"
        );
    }
    Ok((found.owner, found.repo, found.number))
}

/// The pull request `skim pr` is about, and what its `--diff` asks for.
/// `--diff` written before the pull request takes it as its FILE, and
/// without a pull request there is nothing to show, so `skim pr --diff 12`
/// is read as the patches of 12.
fn target_and_diff(args: &PrArgs) -> Result<(&str, Option<&str>)> {
    match (args.target.as_deref(), args.diff.as_deref()) {
        (Some(target), diff) => Ok((target, diff)),
        (None, Some(taken)) if !taken.is_empty() => Ok((taken, Some(""))),
        (None, _) => bail!("Say which pull request: its number, OWNER/NAME#NUMBER, or its URL"),
    }
}

/// The repository `skim secure` is about, and the checks `--fix` names.
/// `--fix` written before the repository takes it as an ID. No check has a
/// slash in its name, so that value is the repository.
fn scope_and_fixes(args: &SecureArgs) -> (Scope, Option<Vec<String>>) {
    let slashed = |id: &String| id.contains('/');
    match &args.fix {
        Some(ids)
            if args.scope.repo.is_none()
                && args.scope.owner.is_none()
                && ids.iter().filter(|id| slashed(id)).count() == 1 =>
        {
            let repo = ids.iter().find(|id| slashed(id)).cloned();
            let rest = ids.iter().filter(|id| !slashed(id)).cloned().collect();
            (Scope { repo, owner: None }, Some(rest))
        }
        fix => (args.scope.clone(), fix.clone()),
    }
}

fn skim(command: &str) -> Vec<String> {
    vec!["skim".to_owned(), command.to_owned()]
}

/// Prints a plan, or with `--apply` runs it and prints how it went.
///
/// # Errors
/// When the plan is not the one `--expect` names (nothing is sent then),
/// when a step did not succeed, or when something asked for by name was
/// not planned.
fn carry_out(
    session: &Session,
    made: &Plan,
    change: &Change,
    answer: Answer<'_>,
    json: bool,
    out: &mut impl Write,
) -> Result<()> {
    let stale = change.expect.as_ref().filter(|expect| *expect != &made.digest);
    if !change.apply || stale.is_some() {
        if json {
            show::json(out, &Answer { plan: Some(made), ..answer })?;
        } else {
            show::plan(out, made)?;
        }
        return stale.map_or(Ok(()), |expect| {
            Err(eyre!(
                "The plan is not the one you were shown: its digest is {} now, not {expect}. Nothing was changed. Read the plan again, then run it.",
                made.digest
            ))
        });
    }
    let report = apply::apply(session, made);
    // A review that went in takes its pending comments with it: they are
    // on GitHub now, and sending them again would say everything twice.
    for (step, _) in made
        .steps
        .iter()
        .zip(&report)
        .filter(|(step, sent)| step.act == plan::Act::Review && sent.outcome.is_done())
    {
        if let (Some(dir), Ground::Pull { number, .. }) = (&session.state, &step.ground)
            && let Err(e) = Pending::forget(dir, &step.owner, &step.repo, *number)
        {
            writeln!(out, "The review was sent, but its pending copy is still here: {e:#}")?;
        }
    }
    if json {
        show::json(out, &Answer { plan: Some(made), report: Some(&report), ..answer })?;
    } else {
        show::report(out, made, &report)?;
    }
    let done = report.iter().filter(|s| s.outcome.is_done()).count();
    if let Some(at) = report.iter().position(|s| !s.outcome.is_done()) {
        bail!(
            "{done} of {} step(s) done. It stopped at step {}.",
            report.len(),
            at.saturating_add(1)
        );
    }
    if made.short {
        bail!("Not everything you asked for was planned: see \"Not planned\" above.");
    }
    Ok(())
}

fn repos(session: &Session, dir: &Path, args: &ReposArgs, out: &mut impl Write) -> Result<()> {
    let chosen = if args.repo.is_empty() {
        let owner = match &args.owner {
            Some(owner) => owner.clone(),
            None => local(dir)?.0,
        };
        of_owner(session, &owner)?
    } else {
        let names = args
            .repo
            .iter()
            .map(|text| match (&args.owner, text.contains('/')) {
                (Some(owner), false) => named(dir, &format!("{owner}/{text}")),
                _ => named(dir, text),
            })
            .collect::<Result<Vec<_>>>()?;
        Chosen { names, words: Vec::new() }
    };
    let loaded = load(session, &chosen.names, Wants::ALL)?;
    loaded.print(out, args.json, show::repos)?;
    if args.json {
        return Ok(());
    }
    // Where to go next: one plan for the owner, or one for each repository
    // that was named and has something ready.
    let plan_of = |scope: &[String]| {
        let mut words = skim("updates");
        words.extend(scope.iter().cloned());
        words.push("--merge-ready".to_owned());
        show::command_line(&words)
    };
    let waiting: Vec<(String, usize)> = loaded
        .repos
        .iter()
        .map(|repo| (repo.slug(), repo.ready_updates()))
        .filter(|(_, ready)| *ready > 0)
        .collect();
    let ready: usize = waiting.iter().map(|(_, ready)| ready).sum();
    if ready > 0 {
        writeln!(out)?;
    }
    if ready > 0 && !chosen.words.is_empty() {
        writeln!(
            out,
            "{ready} update(s) can be merged now. See the plan: {}",
            plan_of(&chosen.words)
        )?;
    } else {
        for (slug, ready) in waiting {
            writeln!(
                out,
                "{ready} update(s) of {slug} can be merged now. See the plan: {}",
                plan_of(std::slice::from_ref(&slug))
            )?;
        }
    }
    Ok(())
}

fn updates(session: &Session, dir: &Path, args: &UpdatesArgs, out: &mut impl Write) -> Result<()> {
    let chosen = scoped(session, dir, &args.scope)?;
    let loaded = load(session, &chosen.names, Wants::PULLS)?;
    if !args.merge_ready {
        if args.change.apply {
            bail!("--apply needs --merge-ready");
        }
        return loaded.print(out, args.json, show::updates);
    }
    let mut typed = skim("updates");
    typed.extend(chosen.words);
    typed.push("--merge-ready".to_owned());
    if args.include_major {
        typed.push("--include-major".to_owned());
    }
    if let Some(how) = args.method.filter(|how| *how != How::Preferred) {
        typed.extend(["--method".to_owned(), how.word().to_owned()]);
    }
    let options = MergeOptions {
        include_major: args.include_major,
        method: args.method.and_then(How::method),
    };
    let made = plan::merge_ready(&loaded.repos, options, &typed);
    let done = carry_out(session, &made, &args.change, loaded.answer(), args.json, out);
    if !args.json {
        show::missing(out, &loaded.repos, &loaded.failed)?;
    }
    done
}

fn pull(session: &Session, dir: &Path, args: &PrArgs, out: &mut impl Write) -> Result<()> {
    let (target, diff) = target_and_diff(args)?;
    let (owner, repo, number) = pull_target(dir, target)?;
    let detail = session.pull(&owner, &repo, number)?;
    // What was kept in the screen for this pull request. A file that does
    // not parse stops a review here, and only tells when just looking.
    let kept = session
        .state
        .as_ref()
        .map_or_else(|| Ok(None), |dir| Pending::load(dir, &owner, &repo, number));
    let (review, waiting) = match args.review {
        Some(verdict) => {
            let pending = kept?
                .unwrap_or_else(|| Pending::new(&owner, &repo, number, &detail.summary.head_sha));
            let summary = args.summary.clone().unwrap_or_else(|| pending.summary.clone());
            (Some(Reviewing { verdict, summary, pending }), None)
        }
        None => (None, kept.ok().flatten()),
    };
    let acts = Acts {
        approve: args.approve,
        merge: args.merge.map(How::method),
        comment: args.comment.clone(),
        review,
        head: args.head.clone(),
    };
    let answer = Answer {
        schema: show::SCHEMA,
        pull: Some(&detail),
        pending: waiting.as_ref(),
        ..Answer::default()
    };
    if !acts.any() {
        if args.change.apply {
            bail!(
                "--apply needs something to do: --approve, --review VERDICT, --merge or --comment TEXT"
            );
        }
        if args.json {
            show::json(out, &answer)?;
        } else {
            show::pull(out, &detail, diff)?;
            if let Some(pending) = &waiting {
                show::pending(out, &detail, pending)?;
            }
        }
        return Ok(());
    }
    let mut typed = skim("pr");
    typed.push(detail.name());
    if let Some(text) = &args.comment {
        typed.extend(["--comment".to_owned(), text.clone()]);
    }
    if let Some(asked) = &acts.review {
        typed.extend(["--review".to_owned(), asked.verdict.word().to_owned()]);
        if !asked.summary.trim().is_empty() {
            typed.extend(["--summary".to_owned(), asked.summary.trim().to_owned()]);
        }
    }
    if args.approve {
        typed.push("--approve".to_owned());
    }
    match args.merge {
        Some(How::Preferred) => typed.push("--merge".to_owned()),
        Some(how) => typed.push(format!("--merge={}", how.word())),
        None => {}
    }
    typed.extend(["--head".to_owned(), detail.summary.head_sha.clone()]);
    let made = plan::pull_actions(&detail, &acts, &typed);
    carry_out(session, &made, &args.change, answer, args.json, out)
}

fn secure(session: &Session, dir: &Path, args: &SecureArgs, out: &mut impl Write) -> Result<()> {
    let (scope, fix) = scope_and_fixes(args);
    let chosen = scoped(session, dir, &scope)?;
    let Some(ids) = &fix else {
        if args.change.apply {
            bail!("--apply needs --fix");
        }
        return load(session, &chosen.names, Wants::SECURE)?.print(out, args.json, show::secure);
    };
    let [(owner, name)] = chosen.names.as_slice() else {
        bail!("--fix works on one repository at a time: name it, without --owner");
    };
    let repo = session.repo(owner, name, Wants::SECURE)?;
    let mut typed = skim("secure");
    typed.extend(chosen.words);
    typed.push("--fix".to_owned());
    typed.extend(ids.iter().cloned());
    let made = plan::fixes(&repo, ids, &typed).map_err(|why| eyre!(why))?;
    let loaded = Loaded { repos: vec![repo], failed: Vec::new() };
    carry_out(session, &made, &args.change, loaded.answer(), args.json, out)
}

/// Runs `stockpot skim` for the person at the keyboard: their token, their
/// config, the directory they are in.
///
/// # Errors
/// When there is no token, GitHub cannot be read, a plan that was applied
/// did not go through, or the answer cannot be written.
pub fn run(cli: &Cli, out: &mut impl Write) -> Result<()> {
    let session = Session::open()?;
    let dir = std::env::current_dir().wrap_err("find the current directory")?;
    run_in(cli, &session, &dir, out)
}

/// [`run`] over a session and a directory of the caller's choosing.
///
/// # Errors
/// As [`run`].
pub fn run_in(cli: &Cli, session: &Session, dir: &Path, out: &mut impl Write) -> Result<()> {
    match &cli.command {
        None => repos(session, dir, &cli.repos, out),
        Some(Command::Repos(args)) => repos(session, dir, args, out),
        Some(Command::Updates(args)) => updates(session, dir, args, out),
        Some(Command::Prs(args)) => {
            let chosen = scoped(session, dir, &args.scope)?;
            load(session, &chosen.names, Wants::PULLS)?.print(out, args.json, show::pulls)
        }
        Some(Command::Pr(args)) => pull(session, dir, args, out),
        Some(Command::Secure(args)) => secure(session, dir, args, out),
        Some(Command::Renovate(args)) => {
            let chosen = scoped(session, dir, &args.scope)?;
            load(session, &chosen.names, Wants::RENOVATE)?.print(out, args.json, show::renovate)
        }
    }
}
