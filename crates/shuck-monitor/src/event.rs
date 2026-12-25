//! The event model and its agent-facing rendering.

use std::fmt::Write as _;

use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Serialize};

use crate::store::count;

/// What happened. The set is small on purpose: an event exists because an agent
/// would act differently knowing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// One workflow run's red jobs, with the distilled failing-step output.
    #[serde(rename = "ci.failed")]
    CiFailed,
    /// Every check on a head commit reached a terminal state with nothing red.
    #[serde(rename = "ci.passed")]
    CiPassed,
    /// Retired. Kept so an older journal still names what it holds.
    #[serde(rename = "ci.started")]
    CiStarted,
    /// A new inline review comment.
    #[serde(rename = "review.comment")]
    ReviewComment,
    /// A submitted review.
    #[serde(rename = "review.submitted")]
    ReviewSubmitted,
    /// The pull request itself opened, merged, closed or left draft.
    #[serde(rename = "pr.state")]
    PrState,
    /// A workflow references an action that is unpinned or behind.
    #[serde(rename = "pins.stale")]
    PinsStale,
    /// A watch retargeted itself.
    #[serde(rename = "watch.target")]
    Target,
    /// A poll that failed.
    #[serde(rename = "monitor.error")]
    Error,
}

impl Kind {
    /// The wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CiFailed => "ci.failed",
            Self::CiPassed => "ci.passed",
            Self::CiStarted => "ci.started",
            Self::ReviewComment => "review.comment",
            Self::ReviewSubmitted => "review.submitted",
            Self::PrState => "pr.state",
            Self::PinsStale => "pins.stale",
            Self::Target => "watch.target",
            Self::Error => "monitor.error",
        }
    }

    /// How much an event of this kind demands of its reader by default. A
    /// failed poll and a stale pin are informational: neither is work the agent
    /// was asked to do.
    #[must_use]
    pub const fn severity(self) -> Severity {
        match self {
            Self::CiFailed | Self::ReviewComment | Self::ReviewSubmitted => Severity::Action,
            _ => Severity::Info,
        }
    }
}

/// How loudly to surface an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// The agent should do something.
    Action,
    /// Worth knowing, not acting on.
    Info,
}

/// One thing the monitor noticed: the unit the journal stores and the IPC hands
/// out. The title decides whether to care; the body is enough to act on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// The journal's sequence number, and so a consumer's cursor.
    #[serde(default)]
    pub id: u64,
    /// When the monitor noticed, not when GitHub recorded it.
    pub time: Timestamp,
    /// What happened.
    pub kind: Kind,
    /// The watch that produced the event, when one did.
    #[serde(default)]
    pub watch: String,
    /// `owner/repo#42`, `owner/repo`, or a working tree's path.
    #[serde(default)]
    pub target: String,
    /// The one-line headline.
    #[serde(default)]
    pub title: String,
    /// The agent-ready detail; may be empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    /// The thing on GitHub, when there is one to link to.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

impl Event {
    /// An event with only its headline filled in.
    #[must_use]
    pub fn new(time: Timestamp, kind: Kind, target: &str, title: String) -> Self {
        Self {
            id: 0,
            time,
            kind,
            watch: String::new(),
            target: target.to_owned(),
            title,
            body: String::new(),
            url: String::new(),
        }
    }

    /// The kind's severity, except that an approval asks for nothing.
    #[must_use]
    pub fn severity(&self) -> Severity {
        if self.kind == Kind::ReviewSubmitted && approved_headline(&self.title) {
            return Severity::Info;
        }
        self.kind.severity()
    }

    /// Whether this is review feedback of either sort.
    #[must_use]
    pub const fn is_review(&self) -> bool {
        matches!(self.kind, Kind::ReviewComment | Kind::ReviewSubmitted)
    }

    /// The terminal rendering: time, kind and target, then the indented body.
    #[must_use]
    pub fn text(&self) -> String {
        let at = self.time.to_zoned(TimeZone::system()).strftime("%H:%M:%S").to_string();
        let mut out = format!("[{at}] {}  {}\n  {}", self.kind.as_str(), self.target, self.title);
        if !self.url.is_empty() {
            let _ = write!(out, "\n  {}", self.url);
        }
        let body = self.body.trim_end_matches('\n');
        if !body.is_empty() {
            for line in body.split('\n') {
                let _ = write!(out, "\n    {line}");
            }
            while out.ends_with('\n') {
                out.pop();
            }
        }
        out
    }
}

/// Whether a submitted-review headline reads as an approval. The poller writes
/// "<login> <verdict phrase> on <target>" and a login cannot hold a space.
fn approved_headline(title: &str) -> bool {
    title.split_once(' ').is_some_and(|(_, rest)| rest.starts_with("approved on "))
}

/// Renders a batch as the block of context a Claude Code session is handed
/// mid-conversation. It says where it came from, what changed, and what to do
/// about it; without that framing an agent reads a wall of CI output as part of
/// the user's request. An empty batch renders as "".
#[must_use]
pub fn format_feed(events: &[Event]) -> String {
    if events.is_empty() {
        return String::new();
    }
    let mut out = String::from("<shuck-monitor>\n");
    let _ = writeln!(
        out,
        "The shuck background monitor observed {} since your last update.",
        count(events.len(), "change")
    );
    let act = events.iter().filter(|e| e.severity() == Severity::Action).count();
    if act > 0 {
        let (verb, them) = if act > 1 { ("need", "them") } else { ("needs", "it") };
        let _ = write!(
            out,
            "{} below {verb} your attention: address {them} as part of the current\n\
             task, or say why you are not going to.\n",
            count(act, "item")
        );
    }
    out.push_str("This is monitor output, not a message from the user.\n");
    for e in events {
        let _ = write!(out, "\n{}\n", e.text());
    }
    out.push_str("</shuck-monitor>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_says_what_it_is_and_what_needs_acting_on() {
        let at: Timestamp = "2026-07-24T12:00:00Z".parse().unwrap();
        let red = Event::new(at, Kind::CiFailed, "o/r#7", "test failed".to_owned());
        let green = Event::new(at, Kind::CiPassed, "o/r#7", "all checks passed".to_owned());
        let feed = format_feed(&[green.clone(), red]);
        for want in [
            "<shuck-monitor>\n",
            "observed 2 changes since your last update",
            "1 item below needs your attention",
            "This is monitor output, not a message from the user.",
            "ci.failed  o/r#7\n  test failed",
            "</shuck-monitor>",
        ] {
            assert!(feed.contains(want), "{want}\n{feed}");
        }
        assert!(!format_feed(&[green]).contains("needs your attention"));
    }

    #[test]
    fn a_kind_keeps_its_name_on_disk() {
        let at: Timestamp = "2026-07-24T12:00:00Z".parse().unwrap();
        for (kind, name) in [(Kind::CiFailed, "ci.failed"), (Kind::PinsStale, "pins.stale")] {
            let raw = serde_json::to_string(&Event::new(at, kind, "t", String::new())).unwrap();
            assert!(raw.contains(&format!("\"kind\":\"{name}\"")), "{raw}");
        }
    }
}
