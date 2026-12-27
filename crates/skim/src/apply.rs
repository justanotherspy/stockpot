//! Runs a plan: the only place in skim that sends a write. Each step's
//! ground is read again just before its write, a step whose ground moved
//! is refused, every write is sent once, and the first step that does not
//! succeed stops the rest. After a write the thing is read again, and the
//! report says what is true now.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use shuck_gh::{
    gh::{api_message, api_status},
    write::{Permit, Request},
};

use crate::{
    load::Session,
    model::{Repo, Verdict},
    plan::{Act, Ground, Must, Plan, Step},
};

/// Leave to send one step's request. Only [`apply`] makes one, for the
/// step it is running, so nothing that reads can send a write.
#[derive(Debug)]
pub struct Go {
    request: Request,
}

impl Go {
    fn of(step: &Step) -> Self {
        Self { request: step.request.clone() }
    }
}

impl Permit for Go {
    fn covers(&self, request: &Request) -> bool {
        &self.request == request
    }
}

/// How one step came out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum Outcome {
    /// GitHub accepted it. `now` is what a fresh read says afterwards.
    Done {
        /// The HTTP status of the answer.
        status: u16,
        /// What is true now. May carry text from GitHub.
        now: String,
    },
    /// What it was planned on is no longer so. Nothing was sent.
    Refused {
        /// What moved. May carry text from GitHub.
        why: String,
    },
    /// It was sent, and did not succeed.
    Failed {
        /// The HTTP status, or 0 when no answer came back.
        status: u16,
        /// What GitHub said, or what went wrong.
        why: String,
    },
    /// An earlier step did not succeed, so this one was not tried.
    Skipped,
}

impl Outcome {
    /// Whether the step did what it was for.
    #[must_use]
    pub const fn is_done(&self) -> bool {
        matches!(self, Self::Done { .. })
    }
}

/// One step and how it came out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepReport {
    /// What the step does, as the plan said it.
    pub title: String,
    /// The request, as the plan printed it: `PUT /repos/o/r/pulls/1/merge`.
    pub request: String,
    /// How it came out.
    #[serde(flatten)]
    pub outcome: Outcome,
}

fn short_sha(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn reason(err: &color_eyre::Report) -> String {
    let said = api_message(err).map_or_else(|| err.root_cause().to_string(), str::to_owned);
    api_status(err).map_or_else(|| said.clone(), |status| format!("{status}: {said}"))
}

/// The posture of the repositories read so far, newest reading only. A
/// reading made right after one fix is the ground for the next.
#[derive(Default)]
struct Fresh {
    repos: Vec<Repo>,
}

impl Fresh {
    fn get(&mut self, session: &Session, owner: &str, repo: &str) -> Result<&Repo, String> {
        let at = self.repos.iter().position(|r| r.owner == owner && r.name == repo);
        let at = match at {
            Some(at) => at,
            None => {
                let read = session.posture_now(owner, repo).map_err(|e| reason(&e))?;
                self.repos.push(Repo { owner: owner.to_owned(), name: repo.to_owned(), ..read });
                self.repos.len().saturating_sub(1)
            }
        };
        self.repos.get(at).ok_or_else(|| "it was not read".to_owned())
    }

    fn forget(&mut self, owner: &str, repo: &str) {
        self.repos.retain(|r| !(r.owner == owner && r.name == repo));
    }
}

/// Why `step` may not be sent now; `None` when its ground still stands.
fn moved(session: &Session, fresh: &mut Fresh, step: &Step) -> Option<String> {
    match &step.ground {
        Ground::Pull { number, head_sha, must } => {
            let (pull, summary) = match session.pull_now(&step.owner, &step.repo, *number) {
                Ok(read) => read,
                Err(e) => return Some(format!("It could not be read again ({}).", reason(&e))),
            };
            if pull.merged {
                return Some("It is already merged.".to_owned());
            }
            if pull.state != "open" {
                return Some("It is no longer open.".to_owned());
            }
            if &pull.head_sha != head_sha {
                return Some(format!(
                    "Its head moved from {} to {} since the plan was made.",
                    short_sha(head_sha),
                    short_sha(&pull.head_sha)
                ));
            }
            (*must == Must::Ready && !summary.readiness.is_ready()).then(|| {
                format!(
                    "It is no longer ready ({}): {}",
                    summary.readiness.state.as_str(),
                    summary.readiness.why
                )
            })
        }
        Ground::Check { id, read } => {
            let repo = match fresh.get(session, &step.owner, &step.repo) {
                Ok(repo) => repo,
                Err(why) => {
                    return Some(format!("The repository could not be read again ({why})."));
                }
            };
            let Some(check) = repo.posture.iter().find(|c| &c.id == id) else {
                return Some(format!("The check {id} is no longer there."));
            };
            if &check.read != read {
                return Some(format!(
                    "{id} read \"{read}\" when the plan was made and now reads \"{}\" ({}).",
                    check.read,
                    check.verdict.as_str()
                ));
            }
            (check.fix.as_ref().map(|f| &f.request) != Some(&step.request))
                .then(|| format!("{id} no longer calls for this change."))
        }
    }
}

/// What a fresh read says after `step` was accepted. `Err` when the read
/// shows the change did not take.
fn after(
    session: &Session,
    fresh: &mut Fresh,
    step: &Step,
    answer: &Value,
) -> Result<String, String> {
    match (&step.ground, step.act) {
        (Ground::Check { id, read }, _) => {
            fresh.forget(&step.owner, &step.repo);
            let repo = fresh.get(session, &step.owner, &step.repo).map_err(|why| {
                format!("GitHub accepted it, but the repository could not be read again ({why}).")
            })?;
            let Some(check) = repo.posture.iter().find(|c| &c.id == id) else {
                return Ok(format!("GitHub accepted it. The check {id} is no longer listed."));
            };
            if &check.read == read && check.verdict != Verdict::Pass {
                return Err(format!(
                    "GitHub accepted it, but {id} still reads \"{}\" ({}).",
                    check.read,
                    check.verdict.as_str()
                ));
            }
            Ok(format!("{id} now reads \"{}\" ({}).", check.read, check.verdict.as_str()))
        }
        (Ground::Pull { number, .. }, act) => {
            let name = format!("{}/{}#{number}", step.owner, step.repo);
            let said =
                |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
            let read = session.client.pull(&step.owner, &step.repo, *number);
            Ok(match (act, read) {
                (Act::Merge, Ok(pull)) if pull.merged => {
                    format!(
                        "{name} is merged into {} as {}.",
                        pull.base_ref,
                        short_sha(&said("sha"))
                    )
                }
                (Act::Merge, Ok(pull)) => format!(
                    "GitHub said it merged {name} as {}. Read again, it still shows as {}.",
                    short_sha(&said("sha")),
                    pull.state
                ),
                (Act::Merge, Err(e)) => format!(
                    "GitHub said it merged {name} as {}. It could not be read again ({}).",
                    short_sha(&said("sha")),
                    reason(&e)
                ),
                (Act::Comment, Ok(pull)) => {
                    format!(
                        "{name} now has {} comment(s). Yours: {}",
                        pull.comments,
                        said("html_url")
                    )
                }
                (Act::Comment, Err(_)) => format!("The comment is at {}", said("html_url")),
                (Act::Review, read) => {
                    let state = said("state").to_lowercase().replace('_', " ");
                    let state = if state.is_empty() { "sent".to_owned() } else { state };
                    match read {
                        Ok(pull) if pull.merged => format!(
                            "Your review of {name} is in ({state}), and it is merged. {}",
                            said("html_url")
                        ),
                        _ => format!("Your review of {name} is in ({state}). {}", said("html_url")),
                    }
                }
                (_, Ok(_)) => match session.pull_now(&step.owner, &step.repo, *number) {
                    Ok((pull, _)) if pull.merged => {
                        format!("{name} is approved, and it is merged.")
                    }
                    Ok((_, summary)) => format!(
                        "{name} is approved. It now reads {}: {}",
                        summary.readiness.state.as_str(),
                        summary.readiness.why
                    ),
                    Err(e) => {
                        format!("{name} is approved. It could not be read again ({}).", reason(&e))
                    }
                },
                (_, Err(e)) => {
                    format!("GitHub accepted it. {name} could not be read again ({}).", reason(&e))
                }
            })
        }
    }
}

/// Runs one step: reads its ground again, sends its request once, reads
/// what is true afterwards.
fn run(session: &Session, fresh: &mut Fresh, step: &Step) -> Outcome {
    if let Some(why) = moved(session, fresh, step) {
        return Outcome::Refused { why };
    }
    let answer = match session.client.send(&Go::of(step), &step.request) {
        Ok(answer) => answer,
        Err(e) => {
            return Outcome::Failed {
                status: 0,
                why: format!(
                    "No answer came back ({}). That does not mean nothing happened: look before running it again.",
                    e.root_cause()
                ),
            };
        }
    };
    if let Some(why) = step.request.refused(&answer) {
        return Outcome::Failed { status: answer.status, why };
    }
    match after(session, fresh, step, &answer.body) {
        Ok(now) => Outcome::Done { status: answer.status, now },
        Err(why) => Outcome::Failed { status: answer.status, why },
    }
}

/// Runs `plan`, a step at a time, and stops at the first that does not
/// succeed. This is the one function in skim that changes anything on
/// GitHub; call it only after a person said yes to this plan (`--apply`).
#[must_use]
pub fn apply(session: &Session, plan: &Plan) -> Vec<StepReport> {
    let mut fresh = Fresh::default();
    let mut stopped = false;
    plan.steps
        .iter()
        .map(|step| {
            let outcome = if stopped { Outcome::Skipped } else { run(session, &mut fresh, step) };
            stopped = stopped || !outcome.is_done();
            StepReport { title: step.title.clone(), request: step.request.line(), outcome }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use shuck_gh::write::MergeMethod;

    use super::*;

    #[test]
    fn leave_is_for_one_request_and_no_other() {
        let merge = |n| Request::merge("o", "r", n, &"a".repeat(40), MergeMethod::Squash).unwrap();
        let go = Go { request: merge(1) };
        assert!(go.covers(&merge(1)));
        assert!(!go.covers(&merge(2)));
        let other_head = Request::merge("o", "r", 1, &"b".repeat(40), MergeMethod::Squash).unwrap();
        assert!(!go.covers(&other_head));
        let other_method =
            Request::merge("o", "r", 1, &"a".repeat(40), MergeMethod::Rebase).unwrap();
        assert!(!go.covers(&other_method));
    }

    #[test]
    fn an_outcome_says_its_name_in_json() {
        let report = StepReport {
            title: "merge o/r#1".into(),
            request: "PUT /repos/o/r/pulls/1/merge".into(),
            outcome: Outcome::Refused { why: "moved".into() },
        };
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(
            (json["outcome"].as_str(), json["why"].as_str()),
            (Some("refused"), Some("moved"))
        );
        assert_eq!(serde_json::to_value(Outcome::Skipped).unwrap()["outcome"], "skipped");
    }
}
