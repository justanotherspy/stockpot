//! The Claude Code hook entry points.
//!
//! A hook may never cost a session anything: every path returns normally and
//! writes nothing that changes what the session does. No hook reads the
//! journal and no hook gates a finish; the stream is the only voice.

use std::{
    io::{Read, Write},
    path::PathBuf,
    time::Duration,
};

use serde::Deserialize;
use serde_json::Value;
use shuck_core::plain::one_line;

use crate::{
    client::Client,
    protocol::Status,
    stream::{stream_origin, stream_serves},
    watch::{Watch, parse_watch_spec},
};

/// The most a hook reads of its payload.
const MAX_PAYLOAD: u64 = 1 << 20;
/// How long a hook may hold a session up.
const TIMEOUT: Duration = Duration::from_secs(3);

/// What Claude Code sends, as far as the monitor cares.
// The fields are the payload's own keys.
#[allow(clippy::struct_field_names)]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Input {
    session_id: Value,
    cwd: Value,
    source: Value,
    tool_name: Value,
    tool_input: Value,
}

/// A string field, tolerating whatever else a payload puts there.
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// Runs one hook event with the payload on `stdin`. Never fails.
pub fn run_hook(event: &str, stdin: impl Read, stdout: &mut dyn Write) {
    if std::env::var_os("SHUCK_MONITOR_DISABLE").is_some_and(|v| !v.is_empty()) {
        return;
    }
    if let Ok(client) = Client::new() {
        run_hook_with(client, event, stdin, stdout);
    }
}

/// [`run_hook`] against a given client.
pub(crate) fn run_hook_with(
    mut client: Client,
    event: &str,
    stdin: impl Read,
    stdout: &mut dyn Write,
) {
    let mut raw = Vec::new();
    let _ = stdin.take(MAX_PAYLOAD).read_to_end(&mut raw);
    let input: Input = serde_json::from_slice(&raw).unwrap_or_default();
    client.timeout = Some(TIMEOUT);
    match event {
        "session-start" => session_start(&client, &input, stdout),
        // The same without the words, for a caller that has its own: asking
        // for the status costs a round trip to GitHub.
        "follow" => {
            follow(&client, &input);
        }
        "user-prompt-submit" => {
            client.auto_start = false;
            let _ = register(&client, &input);
        }
        "post-tool-use" => {
            client.auto_start = false;
            post_tool_use(&client, &input);
        }
        "session-end" => {
            client.auto_start = false;
            let _ = client.seek(text(&input.session_id));
        }
        // "stop" gated a finish once; an older installed manifest may still call
        // it, and it says nothing now. Neither does an event unknown here.
        _ => {}
    }
}

/// The working tree a payload is about.
fn hook_tree(input: &Input) -> Option<PathBuf> {
    let named = Some(text(&input.cwd).to_owned()).filter(|d| !d.is_empty());
    named
        .or_else(|| std::env::var("CLAUDE_PROJECT_DIR").ok().filter(|d| !d.is_empty()))
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
}

/// Registers the directory a payload came from as this session's. This is what
/// lets the monitor follow a session that moves: the stream was spawned once, in
/// the directory the session opened in, and cannot see a later `cd`.
fn register(client: &Client, input: &Input) -> Option<(Option<Watch>, PathBuf)> {
    let dir = hook_tree(input)?;
    let mut spec = parse_watch_spec(&[], &dir).ok()?;
    spec.add_session_scope(text(&input.session_id));
    let watch = client.watch(spec).ok()?;
    Some((watch, dir))
}

fn post_tool_use(client: &Client, input: &Input) {
    let Some((_, dir)) = register(client, input) else { return };
    if !text(&input.tool_name).eq_ignore_ascii_case("bash") {
        return;
    }
    // The session's own cursor starts where the stream's did, not wherever its
    // first command happened to fall.
    let session = text(&input.session_id);
    if !session.is_empty() {
        let _ = stream_origin(client.state_dir(), &dir)
            .map_or_else(|| client.seek_new(session), |at| client.seek_new_at(session, at));
    }
    if starts_ci(input.tool_input.get("command").map_or("", text)) {
        let _ = client.poke("");
    }
}

/// Whether a shell command is one that starts a CI run.
fn starts_ci(command: &str) -> bool {
    const STARTERS: [&[&str]; 5] = [
        &["git", "push"],
        &["gh", "pr", "create"],
        &["gh", "pr", "ready"],
        &["gh", "workflow", "run"],
        &["gh", "run", "rerun"],
    ];
    let words: Vec<&str> = command.split_whitespace().collect();
    // Only the ends can be stuck to something else: `(git push)`, `git push;`.
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let ends =
        |have: &str, want: &str| have.strip_suffix(want).is_some_and(|rest| !rest.ends_with(word));
    let starts = |have: &str, want: &str| {
        have.strip_prefix(want).is_some_and(|rest| !rest.starts_with(word))
    };
    STARTERS.iter().any(|starter| {
        words.windows(starter.len()).any(|run| {
            let last = starter.len().saturating_sub(1);
            run.iter().zip(starter.iter()).enumerate().all(|(i, (have, want))| match i {
                0 => ends(have, want),
                i if i == last => starts(have, want),
                _ => have == want,
            })
        })
    })
}

/// Registers the session's tree and starts its reading at the present.
fn follow(client: &Client, input: &Input) -> Option<(Option<Watch>, PathBuf)> {
    let found = register(client, input)?;
    let session = text(&input.session_id);
    // A resumed session picks up where it left off; a new one starts now.
    if !session.is_empty() && !matches!(text(&input.source), "resume" | "compact") {
        let _ = client.seek(session);
    }
    Some(found)
}

/// Not installed by the plugin any more, but an older manifest may call it.
fn session_start(client: &Client, input: &Input, stdout: &mut dyn Write) {
    let Some((watch, dir)) = follow(client, input) else { return };
    let streaming = stream_serves(client.state_dir(), &dir);
    let context = session_context(watch.as_ref(), streaming, client.status("").ok().as_ref());
    let reply = serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": context,
        }
    });
    let _ = writeln!(stdout, "{reply}");
}

fn session_context(watch: Option<&Watch>, streaming: bool, status: Option<&Status>) -> String {
    let following = match watch {
        None => "It is starting up.".to_owned(),
        Some(w) if w.number > 0 => {
            format!("It is following {} (branch {}).", one_line(&w.target()), one_line(&w.branch))
        }
        Some(w) if !w.note.is_empty() => {
            format!("It is following this working tree; {}.", one_line(&w.note))
        }
        Some(_) => "It is following this working tree.".to_owned(),
    };
    let delivery = if streaming {
        "will reach you automatically, as monitor notifications — you do not need to poll for \
         them, or to wait for them in a shell."
    } else {
        "are being collected for you. They are delivered by the shuck plugin monitor; if it is \
         not running in this session, read them with `shuck monitor events` rather than waiting \
         in a shell."
    };
    let mut out = format!(
        "The shuck background monitor is running. {following}\nIt tracks whichever pull request \
         the current branch belongs to and retargets itself when you switch branches or \
         worktrees. New CI failures, review comments, and stale GitHub Action pins {delivery} To \
         ask it something directly, run `shuck monitor status`."
    );
    if let Some(status) = status.filter(|s| s.targets.len() > 1) {
        let mine = watch.map_or_default(Watch::target);
        let others: Vec<&str> =
            status.targets.iter().map(|t| t.target.as_str()).filter(|t| *t != mine).collect();
        out = format!("{out}\nIt is also watching: {}.", one_line(&others.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_push_is_recognised_in_the_shapes_people_type_it() {
        for yes in [
            "git push",
            "cd x && git push -u origin HEAD",
            "(git push)",
            "git  push; echo done",
            "gh pr create --fill",
            "gh run rerun 12 --failed",
            "FOO=1 gh workflow run ci.yml",
        ] {
            assert!(starts_ci(yes), "{yes}");
        }
        for no in ["git pull", "git pushy", "legit push", "gh pr view", "gh run list", ""] {
            assert!(!starts_ci(no), "{no}");
        }
    }

    #[test]
    fn every_hook_is_silent_without_a_daemon_or_with_a_broken_payload() {
        let state = tempfile::tempdir().unwrap();
        let events = ["user-prompt-submit", "post-tool-use", "stop", "session-end", "nonsense"];
        for event in events {
            for payload in ["", "{", "[]", r#"{"cwd":7,"tool_name":null}"#, r#"{"cwd":"/tmp"}"#] {
                let client = Client::new_in(state.path()).unwrap();
                let mut out = Vec::new();
                run_hook_with(client, event, payload.as_bytes(), &mut out);
                assert!(out.is_empty(), "{event} {payload}");
            }
        }
    }
}
