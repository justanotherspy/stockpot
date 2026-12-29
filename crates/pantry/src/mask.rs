//! Secrets stay in the files they were written in.
//!
//! What the pantry shows of a command, a URL, a header or an `env` block has
//! every secret part replaced by the same four dots, on the way in, so that
//! neither a list, nor JSON, nor a plan can print one.
//!
//! It errs on the side of hiding: a long random-looking piece of a URL is
//! masked whether or not it is a token. A reference to a variable
//! (`${LINEAR_API_KEY}`) is not a secret and stays readable.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

/// What stands in for a secret.
pub const MASK: &str = "••••";

fn pattern(text: &str) -> Option<Regex> {
    Regex::new(text).ok()
}

/// A name that holds a secret: a variable, a flag, a header, a key.
static SECRET_NAME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"(?i)(token|secret|passw|api[-_]?key|apikey|auth|bearer|credential|cookie|session|signature|private|access[-_]?key|(^|[-_.])key$)",
    )
});

/// `${VAR}` and `${VAR:-default}`.
static REFERENCE: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"\$\{([A-Za-z_][A-Za-z0-9_]*)(:-[^}]*)?\}"));

/// A header that carries a credential, with its value.
static HEADER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r#"(?i)\b(authorization|proxy-authorization|x-api-key|api-key|x-auth-token|x-access-token|cookie)(\s*[:=]\s*)((?:bearer|basic|token)\s+)?([^\s"'\\]+)"#,
    )
});

/// `Bearer <token>` on its own.
static BEARER: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)\b(bearer\s+)([A-Za-z0-9._~+/=-]{8,})"));

/// `NAME=value`, bare or quoted.
static ASSIGN: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r#"\b([A-Za-z_][A-Za-z0-9_]*)=("[^"]*"|'[^']*'|[^\s"']+)"#));

/// `--flag value` and `--flag=value`.
static FLAG: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(r#"(--?[A-Za-z][A-Za-z0-9_-]*)(=|\s+)("[^"]*"|'[^']*'|[^\s"'-][^\s"']*)"#)
});

/// `-u user:password`, as curl and its like take it. `-u` alone means too
/// many other things, so only a value with a colon in it counts.
static USER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r#"(^|\s)(-u|--user|--proxy-user)(=|\s+)("[^"]*:[^"]*"|'[^']*:[^']*'|[^\s"':]+:[^\s"']+)"#,
    )
});

/// A URL inside other text.
static URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r#"[A-Za-z][A-Za-z0-9+.-]*://[^\s"'<>]+"#));

/// Tokens that say what they are by how they begin.
static TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(
        r"\b(sk-[A-Za-z0-9_-]{8,}|gh[pousr]_[A-Za-z0-9]{8,}|github_pat_[A-Za-z0-9_]{8,}|xox[abeprs]-[A-Za-z0-9-]{8,}|glpat-[A-Za-z0-9_-]{8,}|AKIA[0-9A-Z]{12,}|eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_.-]+)",
    )
});

/// Whether a variable, flag, header or key of this name holds a secret.
#[must_use]
pub fn secret_name(name: &str) -> bool {
    SECRET_NAME.as_ref().is_some_and(|re| re.is_match(name))
}

/// Whether a value only points at a variable: `$TOKEN`, `"${TOKEN}"`.
fn points_at_a_variable(value: &str) -> bool {
    value.trim_start_matches(['"', '\'']).starts_with('$')
}

/// The value of an `env` entry or a header: masked whatever its name is.
/// What stays is a leading `Bearer` and any `${VAR}`, with its default hidden.
#[must_use]
pub fn value(text: &str) -> String {
    let (scheme, rest) = ["Bearer ", "Basic ", "token ", "bearer ", "basic "]
        .iter()
        .find_map(|scheme| text.strip_prefix(scheme).map(|rest| (*scheme, rest)))
        .unwrap_or(("", text));
    let Some(reference) = REFERENCE.as_ref() else { return hidden(text) };
    let mut out = String::from(scheme);
    let mut at = 0;
    for found in reference.captures_iter(rest) {
        let Some(whole) = found.get(0) else { continue };
        if whole.start() > at {
            out.push_str(MASK);
        }
        out.push_str(&variable(&found));
        at = whole.end();
    }
    if at < rest.len() {
        out.push_str(MASK);
    }
    out
}

/// `${VAR}` as it is, `${VAR:-default}` without the default.
fn variable(found: &Captures<'_>) -> String {
    let name = found.get(1).map_or("", |name| name.as_str());
    if found.get(2).is_some() { format!("${{{name}:-{MASK}}}") } else { format!("${{{name}}}") }
}

/// The mask, or nothing for nothing.
fn hidden(text: &str) -> String {
    if text.is_empty() { String::new() } else { MASK.to_owned() }
}

/// A URL without what could be a credential: the user and password, every
/// value in the query, the fragment, and any piece of the path that looks
/// like a key.
#[must_use]
pub fn url(text: &str) -> String {
    let Some((scheme, rest)) = text.split_once("://") else { return command(text) };
    let (rest, fragment) = rest.split_once('#').map_or((rest, None), |(a, b)| (a, Some(b)));
    let (rest, query) = rest.split_once('?').map_or((rest, None), |(a, b)| (a, Some(b)));
    let (host, path) = rest.split_once('/').map_or((rest, None), |(a, b)| (a, Some(b)));
    let mut out = format!("{scheme}://");
    match host.rsplit_once('@') {
        Some((_, host)) => {
            out.push_str(MASK);
            out.push('@');
            out.push_str(host);
        }
        None => out.push_str(host),
    }
    if let Some(path) = path {
        for piece in path.split('/') {
            out.push('/');
            out.push_str(&if looks_like_a_key(piece) { MASK.to_owned() } else { piece.to_owned() });
        }
    }
    if let Some(query) = query {
        let pairs: Vec<String> = query
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((name, value)) if is_reference(value) => format!("{name}={value}"),
                Some((name, value)) => format!("{name}={}", hidden(value)),
                None => hidden(pair),
            })
            .collect();
        out.push('?');
        out.push_str(&pairs.join("&"));
    }
    if fragment.is_some() {
        out.push('#');
        out.push_str(MASK);
    }
    out
}

/// Whether the whole text is one `${VAR}`.
fn is_reference(text: &str) -> bool {
    REFERENCE.as_ref().and_then(|re| re.find(text)).is_some_and(|found| {
        found.start() == 0 && found.end() == text.len() && !text.contains(":-")
    })
}

/// Whether a piece of a path is more likely a key than a name: a UUID, or
/// twenty or more characters that mix digits with both cases or are all hex.
fn looks_like_a_key(piece: &str) -> bool {
    if is_reference(piece) || !piece.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
    {
        return false;
    }
    let hex = piece.chars().filter(char::is_ascii_hexdigit).count();
    let dashes = piece.chars().filter(|c| *c == '-').count();
    if piece.len() == 36 && dashes == 4 && hex == 32 {
        return true;
    }
    let digits = piece.chars().filter(char::is_ascii_digit).count();
    let mixed = piece.chars().any(|c| c.is_ascii_uppercase())
        && piece.chars().any(|c| c.is_ascii_lowercase());
    piece.len() >= 20 && digits >= 3 && (mixed || hex == piece.len())
}

/// A command line as text (a hook, a status line, one argument) without
/// the secrets written into it.
///
/// Those are credentials in headers, `TOKEN=...`, `--api-key ...`, URLs with
/// passwords or keys, and tokens that are recognised by their shape.
#[must_use]
pub fn command(text: &str) -> String {
    let mut text = text.to_owned();
    if let Some(re) = HEADER.as_ref() {
        text = re
            .replace_all(&text, |found: &Captures<'_>| {
                let part = |i| found.get(i).map_or("", |part| part.as_str());
                if points_at_a_variable(part(4)) {
                    part(0).to_owned()
                } else {
                    format!("{}{}{}{MASK}", part(1), part(2), part(3))
                }
            })
            .into_owned();
    }
    if let Some(re) = BEARER.as_ref() {
        text = re
            .replace_all(&text, |found: &Captures<'_>| {
                format!("{}{MASK}", found.get(1).map_or("", |part| part.as_str()))
            })
            .into_owned();
    }
    for re in [ASSIGN.as_ref(), FLAG.as_ref()].into_iter().flatten() {
        text = re
            .replace_all(&text, |found: &Captures<'_>| {
                let part = |i| found.get(i).map_or("", |part| part.as_str());
                let last = found.len().saturating_sub(1);
                let name = part(1).trim_start_matches('-');
                if secret_name(name) && !points_at_a_variable(part(last)) {
                    let between = if last == 3 { part(2) } else { "=" };
                    format!("{}{between}{MASK}", part(1))
                } else {
                    part(0).to_owned()
                }
            })
            .into_owned();
    }
    if let Some(re) = USER.as_ref() {
        text = re
            .replace_all(&text, |found: &Captures<'_>| {
                let part = |i| found.get(i).map_or("", |part| part.as_str());
                if points_at_a_variable(part(4)) {
                    part(0).to_owned()
                } else {
                    format!("{}{}{}{MASK}", part(1), part(2), part(3))
                }
            })
            .into_owned();
    }
    if let Some(re) = URL.as_ref() {
        text = re
            .replace_all(&text, |found: &Captures<'_>| {
                found.get(0).map_or_else(String::new, |whole| url(whole.as_str()))
            })
            .into_owned();
    }
    if let Some(re) = TOKEN.as_ref() {
        text = re.replace_all(&text, MASK).into_owned();
    }
    text
}

/// A program and its arguments as one line, with the secrets masked: the
/// argument after a flag that names a secret, and anything [`command`]
/// would hide inside one argument.
#[must_use]
pub fn command_line(program: &str, args: &[String]) -> String {
    std::iter::once(quoted(&command(program)))
        .chain(arguments(args.iter().map(String::as_str)).map(|arg| quoted(&arg)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Arguments one by one with the secrets masked: what [`command`] would
/// hide inside one, and the whole argument that follows a flag naming a
/// secret (`--api-key`, or `-u` before `user:password`).
fn arguments<'a>(args: impl Iterator<Item = &'a str>) -> impl Iterator<Item = String> {
    let mut before: Option<&str> = None;
    args.map(move |arg| {
        let hide = before.is_some_and(|flag| follows_a_secret_flag(flag, arg));
        before = Some(arg);
        if hide { MASK.to_owned() } else { command(arg) }
    })
}

/// Whether `arg`, coming right after `flag`, is that flag's secret.
fn follows_a_secret_flag(flag: &str, arg: &str) -> bool {
    if !flag.starts_with('-') || flag.contains('=') || points_at_a_variable(arg) {
        return false;
    }
    let user = matches!(flag, "-u" | "--user" | "--proxy-user") && arg.contains(':');
    user || (secret_name(flag.trim_start_matches('-')) && !arg.starts_with('-'))
}

/// A word, in quotes when it has a space in it.
fn quoted(word: &str) -> String {
    if word.is_empty() || word.contains(char::is_whitespace) {
        format!("\"{word}\"")
    } else {
        word.to_owned()
    }
}

/// A piece of a config file as it may be shown in a plan: every value under
/// `env` or `headers` masked, every value whose key names a secret masked,
/// and every other string passed through [`command`].
#[must_use]
pub fn json(value: &Value) -> Value {
    shown(value, false)
}

/// The hook events whose names only sound like a secret. What is under
/// them is a list of hooks, and a plan has to be able to show it.
fn is_event(key: &str) -> bool {
    matches!(key, "SessionStart" | "SessionEnd")
}

fn shown(value: &Value, secret: bool) -> Value {
    match value {
        Value::String(text) if secret => Value::String(self::value(text)),
        Value::String(text) => Value::String(command(text)),
        // A list of words may be a command's arguments: what follows a
        // flag that names a secret is hidden as a whole.
        Value::Array(items) if !secret && items.iter().all(Value::is_string) => Value::Array(
            arguments(items.iter().filter_map(Value::as_str)).map(Value::String).collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(|item| shown(item, secret)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, inner)| {
                    let inside = secret
                        || matches!(key.as_str(), "env" | "headers")
                        || (secret_name(key) && !is_event(key) && !inner.is_object());
                    let key = if looks_like_a_key(key) { MASK.to_owned() } else { key.clone() };
                    (key, shown(inner, inside))
                })
                .collect(),
        ),
        // A number or a flag under a secret key is hidden too.
        other if secret && !other.is_null() => Value::String(MASK.to_owned()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_env_value_is_never_shown_but_a_variable_is() {
        assert_eq!(value("hunter2"), MASK);
        assert_eq!(value(""), "");
        assert_eq!(value("${LINEAR_API_KEY}"), "${LINEAR_API_KEY}");
        assert_eq!(value("Bearer ${TOKEN}"), "Bearer ${TOKEN}");
        assert_eq!(value("Bearer abc.def"), format!("Bearer {MASK}"));
        assert_eq!(value("${HOST:-secret.example}"), format!("${{HOST:-{MASK}}}"));
        assert_eq!(value("pre${A}mid${B}post"), format!("{MASK}${{A}}{MASK}${{B}}{MASK}"));
    }

    #[test]
    fn a_url_loses_its_password_its_query_and_its_keys() {
        assert_eq!(url("https://mcp.linear.app/mcp"), "https://mcp.linear.app/mcp");
        assert_eq!(
            url("https://cook:hunter2@example.com/x"),
            format!("https://{MASK}@example.com/x")
        );
        assert_eq!(
            url("https://example.com/mcp?api_key=abc123&team=${TEAM}#frag"),
            format!("https://example.com/mcp?api_key={MASK}&team=${{TEAM}}#{MASK}")
        );
        assert_eq!(
            url("https://mcp.example.com/s/0f8fad5b-d9cb-469f-a165-70867728950e/mcp"),
            format!("https://mcp.example.com/s/{MASK}/mcp")
        );
        assert_eq!(
            url("https://hooks.example.com/T01ABCDEF/B0123456789abcdefABCDEF99"),
            format!("https://hooks.example.com/T01ABCDEF/{MASK}")
        );
        // A long name is a name.
        let repo = "https://github.com/justanotherspy/claude-plugins-for-everyone";
        assert_eq!(url(repo), repo);
    }

    #[test]
    fn a_command_keeps_its_shape_and_loses_its_secrets() {
        let cases = [
            ("garnish render", "garnish render".to_owned()),
            (
                r#"curl -H "Authorization: Bearer abc123def" https://x.example/hook"#,
                format!(r#"curl -H "Authorization: Bearer {MASK}" https://x.example/hook"#),
            ),
            (
                r#"curl -H "Authorization: Bearer $TOKEN" https://x.example"#,
                r#"curl -H "Authorization: Bearer $TOKEN" https://x.example"#.to_owned(),
            ),
            ("API_TOKEN=abc123 notify --quiet", format!("API_TOKEN={MASK} notify --quiet")),
            ("GITHUB_TOKEN=\"$GH\" shuck", "GITHUB_TOKEN=\"$GH\" shuck".to_owned()),
            (
                "tool --api-key s3cr3tvalue --name soup",
                format!("tool --api-key {MASK} --name soup"),
            ),
            ("tool --password=hunter2", format!("tool --password={MASK}")),
            ("push ghp_abcdefghijklmnop1234", format!("push {MASK}")),
            (
                "wget https://user:pw@example.com/a?sig=zzz",
                format!("wget https://{MASK}@example.com/a?sig={MASK}"),
            ),
            ("LANG=C sort", "LANG=C sort".to_owned()),
        ];
        for (before, after) in cases {
            assert_eq!(command(before), after, "{before}");
        }
    }

    #[test]
    fn the_argument_after_a_secret_flag_is_hidden() {
        let args: Vec<String> =
            ["--token", "abc", "--port", "8080", "--api-key=xyz", "path with space"]
                .iter()
                .map(ToString::to_string)
                .collect();
        assert_eq!(
            command_line("npx", &args),
            format!("npx --token {MASK} --port 8080 --api-key={MASK} \"path with space\"")
        );
        let by_name: Vec<String> = ["--token", "$TOKEN"].iter().map(ToString::to_string).collect();
        assert_eq!(command_line("srv", &by_name), "srv --token $TOKEN");
    }

    #[test]
    fn a_piece_of_a_config_file_is_safe_to_print() {
        let server = json!({
            "type": "http",
            "url": "https://example.com/mcp?key=abc",
            "headers": { "Authorization": "Bearer abc", "X-Team": "soup" },
            "env": { "DEBUG": "1", "TOKEN": "${TOKEN}" },
            "apiKey": "abc",
            "retries": 3,
            "nested": { "password": 1234 }
        });
        let shown = json(&server);
        let text = shown.to_string();
        assert!(
            !text.contains("abc") && !text.contains("soup") && !text.contains("1234"),
            "{text}"
        );
        assert_eq!(shown["headers"]["Authorization"], format!("Bearer {MASK}"));
        assert_eq!(shown["env"]["DEBUG"], MASK);
        assert_eq!(shown["env"]["TOKEN"], "${TOKEN}");
        assert_eq!(shown["retries"], 3);
        assert_eq!(shown["type"], "http");
        assert_eq!(shown["url"], format!("https://example.com/mcp?key={MASK}"));
    }

    #[test]
    fn the_word_after_a_secret_flag_is_hidden_in_a_list_of_arguments_too() {
        let server = json!({
            "command": "npx",
            "args": ["-y", "thing", "--api-key", "SUPERSECRET", "-u", "cook:hunter2", "--name", "soup"]
        });
        let shown = json(&server).to_string();
        assert!(!shown.contains("SUPERSECRET") && !shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("thing") && shown.contains("soup"), "{shown}");
    }

    #[test]
    fn a_user_and_password_after_dash_u_are_hidden() {
        let line = command("curl -u cook:hunter2 https://x.example/hook");
        assert_eq!(line, format!("curl -u {MASK} https://x.example/hook"));
        assert_eq!(command("curl --user='cook:hunter2' x"), format!("curl --user={MASK} x"));
        assert_eq!(
            command_line("curl", &["-u".to_owned(), "cook:hunter2".to_owned()]),
            format!("curl -u {MASK}")
        );
        // `-u` means other things too, and those stay readable.
        assert_eq!(command("python -u script.py"), "python -u script.py");
        assert_eq!(command("git push -u origin main"), "git push -u origin main");
        assert_eq!(command("curl -u $CREDS x"), "curl -u $CREDS x");
    }

    #[test]
    fn a_hook_event_is_not_a_secret_because_of_its_name() {
        let hooks = json!({
            "SessionStart": [{"matcher": "startup", "hooks": [{"type": "command", "command": "stockpot hook session-start"}]}],
            "SessionEnd": [{"hooks": [{"command": "x", "env": {"A": "s3cret"}}]}],
            "session": "s3cret"
        });
        let shown = json(&hooks);
        assert_eq!(shown["SessionStart"], hooks["SessionStart"]);
        assert_eq!(
            shown["SessionEnd"][0]["hooks"][0]["env"]["A"], MASK,
            "what is secret under it stays masked"
        );
        assert_eq!(shown["session"], MASK);
    }
}
