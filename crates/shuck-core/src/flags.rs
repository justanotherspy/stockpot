//! Go's `flag` package, as far as shuck uses it.
//!
//! `-x` and `--x` are the same flag, a value follows after `=` or a space, and
//! flags may come after the target. Every shuck command line reads its flags
//! here, the monitor's included, so one spelling means one thing everywhere.

use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    time::Duration,
};

/// What a flag takes, with its default.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// On or off; off by default.
    Bool,
    /// A whole number.
    Int(i64),
    /// Any text.
    Text(&'static str),
    /// A Go duration such as `1m30s`.
    Time(Duration),
}

/// One flag: name, kind, help.
pub type Spec = (&'static str, Kind, &'static str);

/// Why parsing stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// `-h` or `--help`.
    Help,
    /// A flag that does not exist or a value that does not fit.
    Bad(String),
}

/// The parsed flags and the arguments left over.
#[derive(Debug, Clone, Default)]
pub struct Parsed {
    values: HashMap<&'static str, String>,
    ints: HashMap<&'static str, i64>,
    times: HashMap<&'static str, Duration>,
    given: HashSet<&'static str>,
    /// Everything that is not a flag.
    pub rest: Vec<String>,
}

impl Parsed {
    /// Whether a switch is on.
    #[must_use]
    pub fn on(&self, name: &str) -> bool {
        self.values.get(name).is_some_and(|v| v == "true")
    }

    /// A text flag's value.
    #[must_use]
    pub fn text(&self, name: &str) -> String {
        self.values.get(name).cloned().unwrap_or_default()
    }

    /// A number flag's value.
    #[must_use]
    pub fn int(&self, name: &str) -> i64 {
        self.ints.get(name).copied().unwrap_or_default()
    }

    /// A duration flag's value.
    #[must_use]
    pub fn time(&self, name: &str) -> Duration {
        self.times.get(name).copied().unwrap_or_default()
    }

    /// Whether the flag was on the command line, whatever its value: what
    /// tells a default from the same value asked for.
    #[must_use]
    pub fn given(&self, name: &str) -> bool {
        self.given.contains(name)
    }
}

/// Rewrites a leading run of Unicode dashes, as smart punctuation leaves them,
/// into the hyphens that were meant.
fn canonical_dashes(arg: &str) -> String {
    let mut out = String::new();
    for (i, c) in arg.char_indices() {
        match c {
            '-' | '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2212}' => out.push('-'),
            '\u{2013}' | '\u{2014}' | '\u{2015}' => out.push_str("--"),
            _ => {
                out.push_str(arg.get(i..).unwrap_or_default());
                break;
            }
        }
    }
    out
}

/// Parses `args` against `specs`.
///
/// # Errors
/// [`Stop`] for help, an unknown flag or a bad value.
pub fn parse(specs: &[Spec], args: &[String]) -> Result<Parsed, Stop> {
    let mut out = Parsed::default();
    for (name, kind, _) in specs {
        match kind {
            Kind::Bool => {}
            Kind::Int(n) => _ = out.ints.insert(name, *n),
            Kind::Text(t) => _ = out.values.insert(name, (*t).to_owned()),
            Kind::Time(t) => _ = out.times.insert(name, *t),
        }
    }
    let mut it = args.iter();
    while let Some(raw) = it.next() {
        let arg = canonical_dashes(raw);
        if arg == "--" {
            out.rest.extend(it.cloned());
            break;
        }
        if arg.len() < 2 || !arg.starts_with('-') {
            out.rest.push(raw.clone());
            continue;
        }
        let body = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-')).unwrap_or(&arg);
        let (name, inline) = body.split_once('=').map_or((body, None), |(n, v)| (n, Some(v)));
        if name.is_empty() || name.starts_with('-') {
            return Err(Stop::Bad(format!("bad flag syntax: {arg}")));
        }
        let Some((name, kind, _)) = specs.iter().find(|(n, ..)| *n == name) else {
            if matches!(name, "h" | "help") {
                return Err(Stop::Help);
            }
            return Err(Stop::Bad(format!("flag provided but not defined: -{name}")));
        };
        let value = match (kind, inline) {
            (_, Some(v)) => v.to_owned(),
            (Kind::Bool, None) => "true".to_owned(),
            (_, None) => it
                .next()
                .cloned()
                .ok_or_else(|| Stop::Bad(format!("flag needs an argument: -{name}")))?,
        };
        let bad = || Stop::Bad(format!("invalid value {value:?} for flag -{name}: parse error"));
        out.given.insert(name);
        match kind {
            Kind::Bool => {
                let on = match value.as_str() {
                    "1" | "t" | "T" | "true" | "TRUE" | "True" => true,
                    "0" | "f" | "F" | "false" | "FALSE" | "False" => false,
                    _ => {
                        return Err(Stop::Bad(format!(
                            "invalid boolean value {value:?} for -{name}: parse error"
                        )));
                    }
                };
                out.values.insert(name, on.to_string());
            }
            Kind::Int(_) => _ = out.ints.insert(name, value.parse().map_err(|_| bad())?),
            Kind::Time(_) => _ = out.times.insert(name, parse_duration(&value).ok_or_else(bad)?),
            Kind::Text(_) => _ = out.values.insert(name, value),
        }
    }
    Ok(out)
}

/// The flag list `PrintDefaults` writes under a help text.
#[must_use]
pub fn defaults(specs: &[Spec]) -> String {
    let mut sorted: Vec<&Spec> = specs.iter().collect();
    sorted.sort_by_key(|(name, ..)| *name);
    let mut out = String::new();
    for (name, kind, help) in sorted {
        let (ty, default) = match kind {
            Kind::Bool => ("", String::new()),
            Kind::Int(0) => (" int", String::new()),
            Kind::Int(n) => (" int", format!(" (default {n})")),
            Kind::Text("") => (" string", String::new()),
            Kind::Text(t) => (" string", format!(" (default {t:?})")),
            Kind::Time(t) if t.is_zero() => (" duration", String::new()),
            Kind::Time(t) => (" duration", format!(" (default {})", go_duration(*t))),
        };
        let _ = writeln!(out, "  -{name}{ty}\n    \t{help}{default}");
    }
    out
}

/// Reads a Go duration: numbers with units, such as `1h`, `1m30s`, `500ms`.
#[must_use]
pub fn parse_duration(s: &str) -> Option<Duration> {
    if s == "0" {
        return Some(Duration::ZERO);
    }
    let mut rest = s.strip_prefix('+').unwrap_or(s);
    let mut total = Duration::ZERO;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let n: f64 = rest.get(..digits)?.parse().ok()?;
        rest = rest.get(digits..)?;
        let end = rest.find(|c: char| c.is_ascii_digit() || c == '.').unwrap_or(rest.len());
        let unit = match rest.get(..end)? {
            "ns" => 1e-9,
            "us" | "\u{b5}s" | "\u{3bc}s" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        total = total.checked_add(Duration::try_from_secs_f64(n * unit).ok()?)?;
        rest = rest.get(end..)?;
    }
    Some(total)
}

/// Writes a duration as Go does: `15s`, `1m0s`, `1h0m0s`.
#[must_use]
pub fn go_duration(d: Duration) -> String {
    let (secs, ms) = (d.as_secs(), d.subsec_millis());
    if secs == 0 && ms > 0 {
        return format!("{ms}ms");
    }
    let (h, m) = (secs / 3600, secs / 60 % 60);
    let s = if ms == 0 {
        format!("{}s", secs % 60)
    } else {
        format!("{}.{}s", secs % 60, format!("{ms:03}").trim_end_matches('0'))
    };
    match (h, m) {
        (0, 0) => s,
        (0, _) => format!("{m}m{s}"),
        _ => format!("{h}h{m}m{s}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPECS: [Spec; 4] = [
        ("json", Kind::Bool, "as JSON"),
        ("context", Kind::Int(10), "lines"),
        ("state", Kind::Text("open"), "state"),
        ("interval", Kind::Time(Duration::from_secs(15)), "wait"),
    ];

    fn go(args: &[&str]) -> Result<Parsed, Stop> {
        parse(&SPECS, &args.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn flags_may_follow_the_target_and_use_one_dash() {
        let p = go(&["o/r", "42", "-json", "--context", "3", "--state=all"]).unwrap();
        assert_eq!(p.rest, ["o/r", "42"]);
        assert!(p.on("json"));
        assert_eq!((p.int("context"), p.text("state").as_str()), (3, "all"));
        let p = go(&["--", "--json"]).unwrap();
        assert_eq!((p.on("json"), p.rest.len(), p.int("context")), (false, 1, 10));
        assert!(!go(&["--json=false"]).unwrap().on("json"));
    }

    #[test]
    fn a_flag_that_was_given_is_told_from_its_default() {
        let p = go(&["--interval", "15s", "--json=false"]).unwrap();
        assert!(p.given("interval") && p.given("json"));
        assert!(!p.given("context") && !p.given("nope"));
        assert_eq!(p.time("interval"), Duration::from_secs(15));
    }

    #[test]
    fn smart_dashes_are_dashes() {
        assert!(go(&["\u{2014}json"]).unwrap().on("json"));
        assert!(go(&["\u{2013}json"]).unwrap().on("json"));
        assert!(go(&["\u{2212}json"]).unwrap().on("json"));
        assert_eq!(canonical_dashes("o/r"), "o/r");
    }

    #[test]
    fn mistakes_say_what_go_says() {
        let bad = |args: &[&str]| match go(args) {
            Err(Stop::Bad(m)) => m,
            other => format!("{other:?}"),
        };
        assert_eq!(bad(&["--nope"]), "flag provided but not defined: -nope");
        assert_eq!(bad(&["--context", "x"]), "invalid value \"x\" for flag -context: parse error");
        assert_eq!(bad(&["--context"]), "flag needs an argument: -context");
        assert_eq!(bad(&["--json=x"]), "invalid boolean value \"x\" for -json: parse error");
        assert_eq!(go(&["-h"]).unwrap_err(), Stop::Help);
    }

    #[test]
    fn durations_read_and_print_as_go_does() {
        for (s, secs) in [
            ("15s", 15.0),
            ("1m30s", 90.0),
            ("1h", 3600.0),
            ("500ms", 0.5),
            ("1.5s", 1.5),
            ("0", 0.0),
        ] {
            assert_eq!(parse_duration(s), Some(Duration::from_secs_f64(secs)), "{s}");
        }
        for bad in ["", "15", "s", "1x", "-1s"] {
            assert_eq!(parse_duration(bad), None, "{bad}");
        }
        let print = |ms| go_duration(Duration::from_millis(ms));
        assert_eq!(
            [print(15_000), print(60_000), print(3_600_000), print(1_500), print(500), print(0)],
            ["15s", "1m0s", "1h0m0s", "1.5s", "500ms", "0s"]
        );
    }

    #[test]
    fn the_flag_list_reads_as_print_defaults() {
        let want = "  -context int\n    \tlines (default 10)\n  -interval duration\n    \twait (default 15s)\n  -json\n    \tas JSON\n  -state string\n    \tstate (default \"open\")\n";
        assert_eq!(defaults(&SPECS), want);
    }
}
