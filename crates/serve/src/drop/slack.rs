//! The Slack side: the Block Kit message and `chat.postMessage`.

use std::fmt;

use serde_json::{Value, json};

use super::{
    sanitize::{escape_slack_mrkdwn, js_len},
    schema::Payload,
};
use crate::http::agent_for;

/// Slack's Web API, unless `SLACK_API_URL` says otherwise.
pub const DEFAULT_API_URL: &str = "https://slack.com/api";
/// Longest `Retry-After` honoured, in seconds (Cloudflare Queues' own cap).
pub const MAX_RETRY_AFTER: u64 = 12 * 3600;
/// Longest text of one section block; Slack refuses the whole message past it.
const MAX_SECTION_CHARS: usize = 3000;
/// Largest answer read.
const MAX_ANSWER_BYTES: u64 = 256 * 1024;

/// A formatted message: the notification text and its blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Formatted {
    /// Fallback text, header and body.
    pub text: String,
    /// Block Kit sections: the header, then the quoted message, in as many
    /// sections as it needs.
    pub blocks: Value,
}

/// The header names the sender (escaped) or says anonymous; the message is
/// escaped and quoted line by line so all of it stays a quote. The name is kept
/// on one line, or it could write a header of its own.
#[must_use]
pub fn format_message(payload: &Payload) -> Formatted {
    let who = if payload.anonymous {
        "_anonymous_".to_owned()
    } else {
        let alias = payload.alias.as_deref().unwrap_or("unknown");
        let alias = alias.split_whitespace().collect::<Vec<_>>().join(" ");
        format!("*{}*", escape_slack_mrkdwn(&alias))
    };
    let header = format!(":envelope_with_arrow: *new dead drop* · {} · {who}", payload.ts);
    let body = quoted(&escape_slack_mrkdwn(&payload.message));
    Formatted {
        text: format!("{header}\n{}", body.join("\n")),
        blocks: std::iter::once(&header)
            .chain(&body)
            .map(|text| json!({ "type": "section", "text": { "type": "mrkdwn", "text": text } }))
            .collect(),
    }
}

/// `escaped` as a quote, in pieces of at most [`MAX_SECTION_CHARS`]. Escaping
/// and quoting can make the longest message five times longer. Pieces end at a
/// line's end, or inside a line too long for one, but never inside `&amp;`.
fn quoted(escaped: &str) -> Vec<String> {
    let (mut pieces, mut piece, mut length) = (Vec::new(), String::new(), 0_usize);
    for line in escaped.split('\n') {
        let mut line = line;
        loop {
            let room = MAX_SECTION_CHARS - 2;
            let (head, tail) = if js_len(line) > room { cut(line, room) } else { (line, "") };
            let size = js_len(head).saturating_add(2);
            if length > 0 && length.saturating_add(1).saturating_add(size) > MAX_SECTION_CHARS {
                pieces.push(std::mem::take(&mut piece));
                length = 0;
            }
            if length > 0 {
                piece.push('\n');
                length = length.saturating_add(1);
            }
            piece.push_str("> ");
            piece.push_str(head);
            length = length.saturating_add(size);
            if tail.is_empty() {
                break;
            }
            line = tail;
        }
    }
    pieces.push(piece);
    pieces
}

/// Split escaped `line` so that the head is at most `room` UTF-16 units long
/// and no entity is cut in two.
fn cut(line: &str, room: usize) -> (&str, &str) {
    let (mut at, mut used) = (0_usize, 0_usize);
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        let bytes = if first == '&' {
            rest.find(';').map_or(1, |end| end.saturating_add(1))
        } else {
            first.len_utf8()
        };
        let Some((token, tail)) = rest.split_at_checked(bytes) else { break };
        used = used.saturating_add(js_len(token));
        if used > room {
            break;
        }
        at = at.saturating_add(bytes);
        rest = tail;
    }
    line.split_at_checked(at).unwrap_or((line, ""))
}

/// A delivery that did not happen. Says nothing about the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostError {
    /// What went wrong, for the log.
    pub reason: String,
    /// Slack's `Retry-After`, in seconds.
    pub retry_after: Option<u64>,
}

impl PostError {
    /// An error without a `Retry-After`.
    #[must_use]
    pub fn new(reason: impl Into<String>) -> Self {
        Self { reason: reason.into(), retry_after: None }
    }
}

impl fmt::Display for PostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

/// Where and as whom to post.
#[derive(Clone)]
pub struct Slack {
    agent: ureq::Agent,
    url: String,
    token: String,
    channel: String,
}

impl fmt::Debug for Slack {
    // The token never reaches a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slack").field("url", &self.url).finish_non_exhaustive()
    }
}

impl Slack {
    /// A client for the Web API at `base` with a bot `token`, posting to
    /// `channel`.
    #[must_use]
    pub fn new(base: &str, token: &str, channel: &str) -> Self {
        let url = format!("{}/chat.postMessage", base.trim_end_matches('/'));
        Self { agent: agent_for(&url), url, token: token.to_owned(), channel: channel.to_owned() }
    }

    /// Post `payload` to the channel. Blocking.
    ///
    /// # Errors
    /// When Slack could not be reached or did not take the message.
    pub fn post(&self, payload: &Payload) -> Result<(), PostError> {
        let Formatted { text, blocks } = format_message(payload);
        let mut answer = self
            .agent
            .post(&self.url)
            .header("Authorization", format!("Bearer {}", self.token))
            .content_type("application/json; charset=utf-8")
            .send_json(json!({
                "channel": self.channel,
                "text": text,
                "blocks": blocks,
                "unfurl_links": false,
                "unfurl_media": false,
            }))
            .map_err(|e| PostError::new(format!("slack could not be reached: {e}")))?;
        let status = answer.status().as_u16();
        let retry_after = answer
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|seconds| *seconds > 0)
            .map(|seconds| seconds.min(MAX_RETRY_AFTER));
        let body = answer.body_mut().with_config().limit(MAX_ANSWER_BYTES).read_json::<Value>();
        judge(status, retry_after, body.ok().as_ref())
    }
}

/// Slack answers 200 to most refusals and says `"ok": false`.
fn judge(status: u16, retry_after: Option<u64>, body: Option<&Value>) -> Result<(), PostError> {
    let ok = body.and_then(|b| b.get("ok")).and_then(Value::as_bool);
    if (200..300).contains(&status) && ok == Some(true) {
        return Ok(());
    }
    let error = body
        .and_then(|b| b.get("error"))
        .and_then(Value::as_str)
        .map(|e| e.chars().filter(char::is_ascii_graphic).take(80).collect::<String>())
        .filter(|e| !e.is_empty());
    let reason = error.map_or_else(
        || format!("slack answered {status}"),
        |error| format!("slack answered {status}: {error}"),
    );
    Err(PostError { reason, retry_after })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Payload {
        Payload {
            id: "id-1".to_owned(),
            ts: "2026-05-25T14:02:00.000Z".to_owned(),
            message: "hello there".to_owned(),
            anonymous: true,
            alias: None,
        }
    }

    #[test]
    fn labels_anonymous_submissions() {
        let Formatted { text, blocks } = format_message(&base());
        assert_eq!(
            text,
            ":envelope_with_arrow: *new dead drop* · 2026-05-25T14:02:00.000Z · _anonymous_\n\
             > hello there"
        );
        assert_eq!(blocks.as_array().unwrap().len(), 2);
        assert_eq!(blocks[0]["text"]["type"], "mrkdwn");
        assert_eq!(blocks[1]["text"]["text"], "> hello there");
    }

    #[test]
    fn shows_the_escaped_alias() {
        let payload = Payload { anonymous: false, alias: Some("Agent <X>".to_owned()), ..base() };
        let text = format_message(&payload).text;
        assert!(text.contains("*Agent &lt;X&gt;*") && !text.contains("_anonymous_"));
        let unnamed = Payload { anonymous: false, ..base() };
        assert!(format_message(&unnamed).text.contains("*unknown*"));
    }

    #[test]
    fn escapes_control_characters_in_the_body() {
        let payload = Payload { message: "a & b <c> @here".to_owned(), ..base() };
        assert!(format_message(&payload).text.contains("> a &amp; b &lt;c&gt; @here"));
    }

    #[test]
    fn quotes_every_line() {
        let payload = Payload { message: "line1\nline2".to_owned(), ..base() };
        assert!(format_message(&payload).text.contains("> line1\n> line2"));
    }

    /// The body's sections, each within Slack's limit, and their text without
    /// the quote marks and line ends.
    fn sections(message: &str) -> (usize, String) {
        let payload = Payload { message: message.to_owned(), ..base() };
        let Formatted { blocks, .. } = format_message(&payload);
        let texts: Vec<&str> = blocks
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["text"]["text"].as_str().unwrap())
            .collect();
        assert!(texts.iter().all(|t| js_len(t) <= MAX_SECTION_CHARS), "a section is too long");
        let body = &texts[1..];
        let lines = body.iter().flat_map(|t| t.split('\n'));
        (body.len(), lines.map(|l| l.strip_prefix("> ").expect("a quoted line")).collect())
    }

    #[test]
    fn a_message_that_grows_past_a_section_is_split() {
        assert_eq!(sections("short").0, 1);
        assert_eq!(sections(&"a\n".repeat(1000)), (2, "a".repeat(1000)));
        let (count, text) = sections(&"&".repeat(2000));
        assert_eq!((count, text), (4, "&amp;".repeat(2000)));
        let (count, text) = sections(&"\u{1F600}<".repeat(666));
        assert_eq!((count, text), (2, "\u{1F600}&lt;".repeat(666)));
    }

    #[test]
    fn an_alias_cannot_write_a_header_of_its_own() {
        let alias = "Bob*\n:envelope_with_arrow: *new dead drop* \u{2028}\r _anonymous_";
        let payload = Payload { anonymous: false, alias: Some(alias.to_owned()), ..base() };
        let Formatted { blocks, .. } = format_message(&payload);
        let header = blocks[0]["text"]["text"].as_str().unwrap();
        assert!(!header.contains(['\n', '\r', '\u{2028}']), "{header:?}");
    }

    #[test]
    fn a_200_without_ok_is_a_failure() {
        assert_eq!(judge(200, None, Some(&json!({"ok": true}))), Ok(()));
        let refused = judge(200, None, Some(&json!({"ok": false, "error": "channel_not_found"})));
        assert_eq!(refused.unwrap_err().reason, "slack answered 200: channel_not_found");
        assert!(judge(200, None, None).is_err());
        let limited = judge(429, Some(42), None).unwrap_err();
        assert_eq!(
            (limited.reason.as_str(), limited.retry_after),
            ("slack answered 429", Some(42))
        );
    }

    #[test]
    fn debug_hides_the_token() {
        let slack = Slack::new(DEFAULT_API_URL, "xoxb-secret", "C1");
        assert!(!format!("{slack:?}").contains("xoxb"));
    }
}
