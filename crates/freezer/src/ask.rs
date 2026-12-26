//! Questions in the terminal.

use std::io::{BufRead, IsTerminal as _, Write as _};

use color_eyre::eyre::{Result, bail};

use crate::home::say;

/// Whether someone is there to answer.
pub(crate) fn someone() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// Asks for one line. The end of the input is a no to everything.
pub(crate) fn line(question: &str) -> Result<String> {
    read(&mut std::io::stdin().lock(), question)
}

fn read(input: &mut impl BufRead, question: &str) -> Result<String> {
    let mut out = std::io::stdout();
    write!(out, "{question} ")?;
    out.flush()?;
    let mut text = String::new();
    if input.read_line(&mut text)? == 0 {
        bail!("no answer, so nothing more was done");
    }
    Ok(text.trim().to_owned())
}

/// Asks for a yes. Enter alone means `usual`.
pub(crate) fn yes(question: &str, usual: bool) -> Result<bool> {
    confirm(&mut std::io::stdin().lock(), question, usual)
}

fn confirm(input: &mut impl BufRead, question: &str, usual: bool) -> Result<bool> {
    let hint = if usual { "[Y/n]" } else { "[y/N]" };
    loop {
        match read(input, &format!("{question} {hint}"))?.to_lowercase().as_str() {
            "" => return Ok(usual),
            "y" | "yes" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => say("Please answer y or n."),
        }
    }
}

/// Lets someone switch `rows` on and off by number until they press Enter.
pub(crate) fn pick(rows: &[String], on: &mut [bool]) -> Result<()> {
    choose(&mut std::io::stdin().lock(), rows, on)
}

fn choose(input: &mut impl BufRead, rows: &[String], on: &mut [bool]) -> Result<()> {
    loop {
        for (n, (row, on)) in rows.iter().zip(on.iter()).enumerate() {
            say(format_args!("  {:>2} [{}] {row}", n + 1, if *on { 'x' } else { ' ' }));
        }
        let answer = read(input, "Numbers to switch on or off, Enter to go on:")?;
        if answer.is_empty() {
            return Ok(());
        }
        for word in answer.split([' ', ',']).filter(|word| !word.is_empty()) {
            let place = word.parse::<usize>().ok().and_then(|n| on.get_mut(n.checked_sub(1)?));
            match place {
                Some(on) => *on = !*on,
                None => say(format_args!("There is no {word}.")),
            }
        }
    }
}

/// The passphrase: one line of stdin, or typed without showing it.
pub(crate) fn passphrase(from_stdin: bool, question: &str) -> Result<String> {
    let text = if from_stdin {
        let mut text = String::new();
        std::io::stdin().lock().read_line(&mut text)?;
        text.trim_end_matches(['\n', '\r']).to_owned()
    } else if std::io::stdin().is_terminal() {
        rpassword::prompt_password(format!("{question}: "))?
    } else {
        bail!("no terminal to ask for the passphrase in (use --passphrase-stdin)");
    };
    if text.is_empty() {
        bail!("the passphrase is empty");
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_takes_the_usual_answer_and_the_end_of_input_is_no_answer() {
        assert!(confirm(&mut &b"\n"[..], "?", true).unwrap());
        assert!(!confirm(&mut &b"\n"[..], "?", false).unwrap());
        assert!(confirm(&mut &b"what\nYES\n"[..], "?", false).unwrap());
        assert!(confirm(&mut &b""[..], "?", true).is_err());
    }

    #[test]
    fn numbers_switch_rows() {
        let mut on = [true, false, false];
        let rows = ["a", "b", "c"].map(String::from);
        choose(&mut &b"1, 3 9 0 x\n2\n\n"[..], &rows, &mut on).unwrap();
        assert_eq!(on, [false, true, true]);
    }
}
