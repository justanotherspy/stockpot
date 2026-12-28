//! The colours, durations and cadences of the output.

use std::borrow::Cow;

/// Bold.
pub(crate) const BOLD: &str = "\x1b[1m";
/// Green.
pub(crate) const GREEN: &str = "\x1b[32m";
/// Red.
pub(crate) const RED: &str = "\x1b[31m";
/// Yellow.
pub(crate) const YELLOW: &str = "\x1b[33m";
/// Dim.
pub(crate) const DIM: &str = "\x1b[2m";
/// Back to normal.
pub(crate) const RESET: &str = "\x1b[0m";

/// `text` without the colours above, for a file, a pipe or `NO_COLOR`.
pub(crate) fn uncoloured(text: &str) -> Cow<'_, str> {
    if !text.contains('\x1b') {
        return Cow::Borrowed(text);
    }
    let all = [BOLD, GREEN, RED, YELLOW, DIM, RESET];
    Cow::Owned(all.iter().fold(text.to_owned(), |text, colour| text.replace(colour, "")))
}

/// The section line above a module's output.
pub(crate) fn header(name: &str) -> String {
    format!("\n{BOLD}== {name} =={RESET}\n")
}

/// A cadence such as `12h`, `1d` or `2w` in seconds, or `None` when it is not
/// one.
pub(crate) fn cadence_seconds(cadence: &str) -> Option<i64> {
    let unit = match cadence.chars().next_back()? {
        'h' => 3600,
        'd' => 86_400,
        'w' => 604_800,
        _ => return None,
    };
    let number = cadence.strip_suffix(['h', 'd', 'w'])?;
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse::<i64>().ok()?.checked_mul(unit)
}

/// A duration: `42s` or `2m08s`.
pub(crate) fn duration(seconds: u64) -> String {
    if seconds >= 60 {
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    } else {
        format!("{seconds}s")
    }
}

/// An age in its largest whole unit: `45s`, `12m`, `3h` or `2d`.
pub(crate) fn human_age(seconds: i64) -> String {
    match seconds {
        86_400.. => format!("{}d", seconds / 86_400),
        3600.. => format!("{}h", seconds / 3600),
        60.. => format!("{}m", seconds / 60),
        _ => format!("{seconds}s"),
    }
}

/// `text` as one single-quoted shell word.
pub(crate) fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cadences() {
        assert_eq!(cadence_seconds("12h"), Some(43_200));
        assert_eq!(cadence_seconds("1d"), Some(86_400));
        assert_eq!(cadence_seconds("2w"), Some(1_209_600));
        for bad in ["", "d", "1", "1m", "-1d", "1.5d", "1dd", "d1", "99999999999999999999w", "1é"]
        {
            assert_eq!(cadence_seconds(bad), None, "{bad}");
        }
    }

    #[test]
    fn durations_and_ages() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(59), "59s");
        assert_eq!(duration(60), "1m00s");
        assert_eq!(duration(128), "2m08s");
        assert_eq!(human_age(45), "45s");
        assert_eq!(human_age(720), "12m");
        assert_eq!(human_age(3 * 3600 + 5), "3h");
        assert_eq!(human_age(2 * 86_400 + 5), "2d");
        assert_eq!(human_age(-5), "-5s");
    }

    #[test]
    fn colours_come_off() {
        assert_eq!(uncoloured(&header("go")), "\n== go ==\n");
        assert_eq!(uncoloured("plain"), "plain");
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("echo it's $HOME"), r"'echo it'\''s $HOME'");
    }
}
