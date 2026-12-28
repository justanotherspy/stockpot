//! The command lines: `stockpot serve` and `stockpot drop`.

use std::{
    ffi::{OsStr, OsString},
    io::{IsTerminal, Read, Write},
    net::SocketAddr,
    path::PathBuf,
};

use axum::http::{HeaderName, HeaderValue};
use clap::Parser;
use color_eyre::eyre::{Result, WrapErr, bail, eyre};
use jiff::tz::TimeZone;
use serde_json::{Map, Value};

use crate::{
    dropbox::{
        DEFAULT_ALLOWED_ORIGIN,
        queue::Queue,
        ratelimit::DEFAULT_GLOBAL_CEILING,
        schema::{MAX_ALIAS_CHARS, MAX_MESSAGE_CHARS},
        slack::{DEFAULT_API_URL, Slack},
    },
    http::agent_for,
    paths::default_data_dir,
    server::{Config, DropConfig, GarlicConfig, serve},
    state::auth::Tokens,
};

/// Where `stockpot drop` sends when nothing says otherwise.
pub const DEFAULT_DROP_URL: &str = "http://127.0.0.1:8787/drop";
/// Largest answer to a drop that is read.
const MAX_ANSWER_BYTES: u64 = 64 * 1024;

/// Run the dead-drop ingest API and garlic's shared state backend
///
/// POST /drop (and POST /) takes drops, queues them on disk and posts them to
/// Slack; /v1/... is garlic's shared state. Plain HTTP: put a proxy that ends
/// TLS in front of it, and name the header it writes with --trust-proxy.
///
/// Environment: SLACK_BOT_TOKEN and SLACK_CHANNEL_ID (without them drops only
/// queue), ALLOWED_ORIGIN (default https://justanotherspy.com),
/// GLOBAL_HOURLY_CEILING (default 20, 0 for none), GARLIC_AUTH_TOKENS (comma
/// separated), GARLIC_TZ (a time zone such as Europe/London).
///
/// garlic's day, which is when the timer resets and which hour is bedtime,
/// follows the clock of the machine that sends the time. Machines in
/// different time zones (a laptop, cloud sessions in UTC) would then end one
/// another's day early: set GARLIC_TZ to hold them all to one zone. A garlic
/// too old to say what its clock reads goes by this server's own time zone
/// (TZ).
// This doc is the `--help` text, printed as written: markup would show in it.
#[allow(clippy::doc_markdown)]
#[derive(Debug, Parser)]
#[command(name = "stockpot serve", bin_name = "stockpot serve", version, verbatim_doc_comment)]
struct ServeArgs {
    /// Address to listen on; port 0 picks a free one
    #[arg(long, value_name = "ADDR", default_value = "127.0.0.1:8787")]
    listen: SocketAddr,
    /// Where the queue and the state are kept [default: the user data
    /// directory, then stockpot/serve]
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    /// Read the client's address from this header (such as cf-connecting-ip)
    /// instead of the connection; only safe behind a proxy that always sets it
    #[arg(long, value_name = "HEADER")]
    trust_proxy: Option<HeaderName>,
    /// Do not serve dead-drop
    #[arg(long)]
    no_drop: bool,
    /// Do not serve garlic's shared state
    #[arg(long)]
    no_garlic: bool,
}

/// Send one dead drop, or look after the queue
///
/// `stockpot drop queue` lists what waits and what was given up on, and
/// `stockpot drop retry` queues the latter again (both take --data-dir). To
/// send one of those words, write it after `--`.
#[derive(Debug, Parser)]
#[command(name = "stockpot drop", bin_name = "stockpot drop", version, verbatim_doc_comment)]
struct DropArgs {
    /// Sign the drop with this name instead of leaving it anonymous
    #[arg(long, value_name = "NAME")]
    alias: Option<String>,
    /// Where to send it [default: http://127.0.0.1:8787/drop]
    // This doc is the `--help` text, printed as written: markup would show in it.
    #[allow(clippy::doc_markdown)]
    #[arg(long, value_name = "URL", env = "STOCKPOT_DROP_URL")]
    endpoint: Option<String>,
    /// The message; read from stdin when left out
    #[arg(value_name = "MESSAGE")]
    message: Vec<String>,
}

/// `stockpot drop queue` and `stockpot drop retry`.
#[derive(Debug, Parser)]
#[command(name = "stockpot drop", bin_name = "stockpot drop", version)]
struct QueueArgs {
    /// queue: list the drops; retry: queue the dead ones again
    #[arg(value_name = "queue|retry")]
    action: String,
    /// The server's data directory
    #[arg(long, value_name = "DIR")]
    data_dir: Option<PathBuf>,
}

/// `stockpot serve`; see [`crate::run`].
pub(crate) fn serve_main(args: Vec<OsString>) -> i32 {
    let args = match ServeArgs::try_parse_from(args) {
        Ok(args) => args,
        Err(e) => return usage(&e),
    };
    let config = match serve_config(args) {
        Ok(config) => config,
        Err(e) => return fail("serve", &e, 2),
    };
    let served = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .wrap_err("cannot start the runtime")
        .and_then(|runtime| runtime.block_on(serve(config)));
    match served {
        Ok(()) => 0,
        Err(e) => fail("serve", &e, 1),
    }
}

/// `stockpot drop`; see [`crate::drop_cli`].
pub(crate) fn drop_main(args: Vec<OsString>) -> i32 {
    let word = args.get(1).map(OsString::as_os_str);
    let next_is_option =
        args.get(2).is_none_or(|a| a.as_encoded_bytes().starts_with(b"-") && a != "--");
    if (word == Some(OsStr::new("queue")) || word == Some(OsStr::new("retry"))) && next_is_option {
        return match QueueArgs::try_parse_from(args) {
            Ok(args) => queue_main(&args),
            Err(e) => usage(&e),
        };
    }
    let args = match DropArgs::try_parse_from(args) {
        Ok(args) => args,
        Err(e) => return usage(&e),
    };
    let message = match message(&args.message) {
        Ok(message) => message,
        Err(e) => return fail("drop", &e, 2),
    };
    let endpoint = args.endpoint.filter(|url| !url.trim().is_empty());
    let endpoint = endpoint.as_deref().unwrap_or(DEFAULT_DROP_URL);
    let alias = args.alias.filter(|alias| !alias.trim().is_empty());
    match send(endpoint, message, alias) {
        Ok(()) => say("dropped"),
        Err(e) => fail("drop", &e, 1),
    }
}

/// Clap's own message, with its exit code (0 for `--help`).
fn usage(error: &clap::Error) -> i32 {
    let _ = error.print();
    error.exit_code()
}

/// One line on stderr, causes included.
fn fail(command: &str, error: &color_eyre::Report, code: i32) -> i32 {
    let _ = writeln!(std::io::stderr(), "stockpot {command}: {error:#}");
    code
}

/// One line on stdout.
fn say(line: &str) -> i32 {
    let _ = writeln!(std::io::stdout(), "{line}");
    0
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn data_dir(given: Option<PathBuf>) -> Result<PathBuf> {
    given
        .or_else(default_data_dir)
        .ok_or_else(|| eyre!("no home directory is known: pass --data-dir"))
}

fn serve_config(args: ServeArgs) -> Result<Config> {
    let tokens = Tokens::parse(&env("GARLIC_AUTH_TOKENS").unwrap_or_default());
    if args.no_drop && (args.no_garlic || tokens.is_empty()) {
        bail!("nothing to serve: dead-drop is off, and garlic is off or has no GARLIC_AUTH_TOKENS");
    }
    let dead_drop = if args.no_drop { None } else { Some(drop_config(args.trust_proxy)?) };
    let garlic = if args.no_garlic {
        None
    } else {
        Some(GarlicConfig { tokens, zone: garlic_zone(env("GARLIC_TZ").as_deref())? })
    };
    Ok(Config { listen: args.listen, data_dir: data_dir(args.data_dir)?, dead_drop, garlic })
}

/// The zone `GARLIC_TZ` names, if it names one. The value is not repeated in
/// the refusal: it is whatever the environment held.
fn garlic_zone(name: Option<&str>) -> Result<Option<TimeZone>> {
    name.map(|name| {
        TimeZone::get(name).map_err(|_| {
            eyre!(
                "GARLIC_TZ is not a time zone this machine knows: use a name such as \
                 Europe/London or America/New_York"
            )
        })
    })
    .transpose()
}

fn drop_config(trust_proxy: Option<HeaderName>) -> Result<DropConfig> {
    let api = env("SLACK_API_URL").unwrap_or_else(|| DEFAULT_API_URL.to_owned());
    let origin = env("ALLOWED_ORIGIN").unwrap_or_else(|| DEFAULT_ALLOWED_ORIGIN.to_owned());
    Ok(DropConfig {
        slack: env("SLACK_BOT_TOKEN")
            .zip(env("SLACK_CHANNEL_ID"))
            .map(|(token, channel)| Slack::new(&api, &token, &channel)),
        ceiling: match env("GLOBAL_HOURLY_CEILING") {
            None => DEFAULT_GLOBAL_CEILING,
            Some(value) => value
                .parse()
                .wrap_err("GLOBAL_HOURLY_CEILING is not a whole number (0 for no ceiling)")?,
        },
        allowed_origin: HeaderValue::from_str(&origin)
            .wrap_err("ALLOWED_ORIGIN is not a header value")?,
        trust_proxy,
    })
}

/// The message from the arguments, or stdin when there are none.
fn message(words: &[String]) -> Result<String> {
    let message = if words.is_empty() {
        if std::io::stdin().is_terminal() {
            bail!("no message: pass it as an argument or on stdin (see --help)");
        }
        let mut text = String::new();
        // Far past the cap: the server refuses the rest, not this.
        let limit = 1024 * 1024;
        std::io::stdin()
            .lock()
            .take(limit)
            .read_to_string(&mut text)
            .wrap_err("cannot read stdin")?;
        text
    } else {
        words.join(" ")
    };
    if message.trim().is_empty() {
        bail!("the message is empty");
    }
    Ok(message)
}

/// Send one drop and explain a refusal.
fn send(endpoint: &str, message: String, alias: Option<String>) -> Result<()> {
    let mut body = Map::new();
    body.insert("message".to_owned(), Value::String(message));
    body.insert("anonymous".to_owned(), Value::Bool(alias.is_none()));
    if let Some(alias) = alias {
        body.insert("alias".to_owned(), Value::String(alias));
    }
    let mut answer = agent_for(endpoint)
        .post(endpoint)
        .send_json(Value::Object(body))
        .wrap_err_with(|| format!("{endpoint} could not be reached"))?;
    let retry_after = answer
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let status = answer.status().as_u16();
    // Any web page answers 200, so that alone is not a drop taken.
    let taken = status == 202
        || (status == 200
            && answer
                .body_mut()
                .with_config()
                .limit(MAX_ANSWER_BYTES)
                .read_json::<Value>()
                .is_ok_and(|body| body.get("ok") == Some(&Value::Bool(true))));
    if !taken {
        bail!("{}", explain(status, retry_after));
    }
    Ok(())
}

/// One line for a refused drop.
fn explain(status: u16, retry_after: Option<u64>) -> String {
    match (status, retry_after) {
        (429, Some(seconds)) => format!("too many drops: try again in {}", wait(seconds)),
        (429, None) => "too many drops: try again later".to_owned(),
        (413, _) => format!("the message is too long: {MAX_MESSAGE_CHARS} characters at most"),
        (400, _) => format!(
            "the drop was not accepted: a message needs some text, an alias is {MAX_ALIAS_CHARS} characters at most"
        ),
        (408, _) => "the server gave up waiting for the drop: try again".to_owned(),
        (200..=299, _) => {
            format!("the server answered {status} but took no drop: check the endpoint")
        }
        (300..=399, _) => {
            format!("the server answered {status}, a redirect: use the address it leads to")
        }
        (404 | 405, _) => format!("no dead drop there ({status}): check the endpoint"),
        _ => format!("the server answered {status}"),
    }
}

fn wait(seconds: u64) -> String {
    if seconds <= 90 { format!("{seconds} s") } else { format!("{} min", seconds.div_ceil(60)) }
}

fn queue_main(args: &QueueArgs) -> i32 {
    // A mistyped one would look like an empty queue.
    if let Some(dir) = args.data_dir.as_deref().filter(|dir| !dir.is_dir()) {
        return fail("drop", &eyre!("there is no directory {}", dir.display()), 2);
    }
    let queue = match data_dir(args.data_dir.clone()) {
        Ok(dir) => Queue::at(&dir),
        Err(e) => return fail("drop", &e, 2),
    };
    if args.action == "retry" {
        let (moved, failed) = queue.revive();
        say(&format!("{moved} back in the queue"));
        if failed > 0 {
            return fail("drop", &eyre!("{failed} could not be read or moved"), 1);
        }
        return 0;
    }
    let (queued, dead) = queue.ids();
    say(&format!("{} queued, {} dead", queued.len(), dead.len()));
    for (state, ids) in [("queued", queued), ("dead", dead)] {
        for id in ids {
            say(&format!("{state}  {id}"));
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_are_one_line() {
        assert_eq!(explain(429, Some(60)), "too many drops: try again in 60 s");
        assert_eq!(explain(429, Some(3541)), "too many drops: try again in 60 min");
        assert!(explain(413, None).contains("2000"));
        for status in [200, 301, 400, 404, 408, 413, 429, 500] {
            assert!(!explain(status, None).contains('\n'));
        }
    }

    #[test]
    fn garlic_tz_names_a_zone_or_is_refused() {
        assert!(garlic_zone(None).unwrap().is_none());
        assert_eq!(garlic_zone(Some("UTC")).unwrap(), Some(TimeZone::UTC));
        // Whatever the environment held is not repeated.
        let odd = "Mars/Olympus\u{1b}]0;x\u{7}";
        for name in [odd, "", "PST8PDT,M3.2.0,M11.1.0", "../../etc/passwd"] {
            let refusal = format!("{:#}", garlic_zone(Some(name)).unwrap_err());
            assert!(refusal.starts_with("GARLIC_TZ is not a time zone"), "{refusal}");
            assert!(!refusal.contains("Mars") && !refusal.contains('\u{1b}'), "{refusal}");
            assert!(!refusal.contains("passwd") && !refusal.contains('\n'), "{refusal}");
        }
    }

    #[test]
    fn the_command_lines_are_well_formed() {
        use clap::CommandFactory;
        ServeArgs::command().debug_assert();
        DropArgs::command().debug_assert();
        QueueArgs::command().debug_assert();
    }
}
