//! Hooks: what a `hooks` object wires to which event, each one with a
//! short name of its own and the place in the file it sits at.

use std::{collections::HashMap, fmt::Write as _, path::Path};

use serde_json::Value;
use sha2::{Digest as _, Sha256};
use shuck_core::plain::one_line;

use crate::{
    edit::pointer,
    mask,
    model::{Hook, Source},
    read::clip,
};

/// The longest prompt shown for a hook that is a prompt.
const MAX_PROMPT: usize = 80;

/// Every hook in a `hooks` object, in the order the file has them. `base`
/// is where the object sits in its file: `/hooks`.
pub(crate) fn in_object(hooks: &Value, source: &Source, base: &str) -> Vec<Hook> {
    let Some(events) = hooks.as_object() else { return Vec::new() };
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut found = Vec::new();
    for (event, groups) in events {
        for (i, group) in groups.as_array().into_iter().flatten().enumerate() {
            let matcher = group.get("matcher").and_then(Value::as_str).filter(|m| !m.is_empty());
            let entries = group.get("hooks").and_then(Value::as_array);
            for (j, entry) in entries.into_iter().flatten().enumerate() {
                let kind = entry.get("type").and_then(Value::as_str).unwrap_or("command");
                let (raw, runs) = what_runs(kind, entry);
                let key = [event, matcher.unwrap_or_default(), kind, &raw].join("\0");
                let nth =
                    seen.entry(key.clone()).and_modify(|n| *n = n.saturating_add(1)).or_insert(0);
                found.push(Hook {
                    id: id(&source.file, &key, *nth),
                    event: one_line(event),
                    matcher: matcher.map(one_line),
                    kind: one_line(kind),
                    runs,
                    timeout: entry.get("timeout").and_then(Value::as_u64),
                    source: source.clone(),
                    pointer: format!(
                        "{base}{}",
                        pointer(&[event, &i.to_string(), "hooks", &j.to_string()])
                    ),
                    active: true,
                    off_because: None,
                });
            }
        }
    }
    found
}

/// What a hook runs: as it is written (for its name), and as it is shown.
fn what_runs(kind: &str, entry: &Value) -> (String, String) {
    let text = |key: &str| entry.get(key).and_then(Value::as_str).unwrap_or_default();
    match kind {
        "command" => (text("command").to_owned(), mask::command(&one_line(text("command")))),
        "http" => (text("url").to_owned(), mask::url(&one_line(text("url")))),
        "prompt" | "agent" => {
            (text("prompt").to_owned(), clip(&mask::command(&one_line(text("prompt"))), MAX_PROMPT))
        }
        "mcp_tool" => {
            let call = format!("{} {}", text("server"), text("tool"));
            (call.clone(), one_line(call.trim()))
        }
        _ => (String::new(), String::new()),
    }
}

/// A short name for one hook: the same as long as the hook and its file are.
/// Two hooks that are word for word the same get different ones.
fn id(file: &Path, key: &str, nth: usize) -> String {
    let mut hash = Sha256::new();
    hash.update(file.to_string_lossy().as_bytes());
    hash.update([0]);
    hash.update(key.as_bytes());
    hash.update([0]);
    hash.update(nth.to_string().as_bytes());
    hash.finalize().iter().take(4).fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn hooks() -> Value {
        json!({
            "SessionStart": [
                {"matcher": "startup|resume", "hooks": [
                    {"type": "command", "command": "bash \"${CLAUDE_PROJECT_DIR}/.claude/hooks/start.sh\"", "timeout": 10},
                    {"type": "command", "command": "bash \"${CLAUDE_PROJECT_DIR}/.claude/hooks/start.sh\"", "timeout": 10}
                ]}
            ],
            "Stop": [
                {"hooks": [{"command": "curl -H 'Authorization: Bearer abcdefgh123' https://x.example/a~b"}]},
                {"hooks": [{"type": "http", "url": "https://x.example/hook?key=abc"},
                           {"type": "prompt", "prompt": "Is the work done?"}]}
            ]
        })
    }

    #[test]
    fn every_hook_has_its_event_its_place_and_a_name_of_its_own() {
        let source = Source::user("/cfg/settings.json");
        let found = in_object(&hooks(), &source, "/hooks");
        assert_eq!(found.len(), 5);
        let pointers: Vec<&str> = found.iter().map(|hook| hook.pointer.as_str()).collect();
        assert_eq!(
            pointers,
            [
                "/hooks/SessionStart/0/hooks/0",
                "/hooks/SessionStart/0/hooks/1",
                "/hooks/Stop/0/hooks/0",
                "/hooks/Stop/1/hooks/0",
                "/hooks/Stop/1/hooks/1",
            ]
        );
        assert_eq!(found[0].matcher.as_deref(), Some("startup|resume"));
        assert_eq!(found[0].timeout, Some(10));
        assert_eq!(found[2].matcher, None);
        assert_eq!(found[2].kind, "command");
        let mut ids: Vec<&str> = found.iter().map(|hook| hook.id.as_str()).collect();
        assert!(ids.iter().all(|id| id.len() == 8));
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 5, "the two that are the same still differ");
        // The same file read again gives the same names.
        let again = in_object(&hooks(), &source, "/hooks");
        assert_eq!(again, found);
        // The same hook in another file is another hook.
        let other = in_object(&hooks(), &Source::user("/other/settings.json"), "/hooks");
        assert_ne!(other[0].id, found[0].id);
    }

    #[test]
    fn what_a_hook_runs_is_shown_without_its_secrets() {
        let found = in_object(&hooks(), &Source::user("/cfg/settings.json"), "/hooks");
        assert_eq!(
            found[2].runs,
            format!("curl -H 'Authorization: Bearer {}' https://x.example/a~b", mask::MASK)
        );
        assert_eq!(found[3].runs, format!("https://x.example/hook?key={}", mask::MASK));
        assert_eq!(found[4].runs, "Is the work done?");
        assert!(!format!("{found:?}").contains("abcdefgh123"));
    }

    #[test]
    fn a_hooks_object_of_another_shape_is_no_hooks() {
        let source = Source::user("/cfg/settings.json");
        assert_eq!(in_object(&json!([1, 2]), &source, "/hooks"), Vec::<Hook>::new());
        assert_eq!(
            in_object(&json!({"Stop": "nope", "Start": [{"hooks": 3}, 7]}), &source, "/hooks"),
            Vec::<Hook>::new()
        );
    }
}
