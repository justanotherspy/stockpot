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
    write!(out, "{}", prompt(question))?;
    out.flush()?;
    let mut text = String::new();
    if input.read_line(&mut text)? == 0 {
        bail!("no answer, so nothing more was done");
    }
    Ok(text.trim().to_owned())
}

/// The question as it is written: it may name a device or a folder, and a
/// name must not steer the terminal.
fn prompt(question: &str) -> String {
    format!("{} ", devup::plain(question))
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
    fn a_name_in_a_question_cannot_steer_the_terminal() {
        let asked = prompt("Install firmware for Engine\x1b[2J\x1b]0;owned\x07? Type flash:");
        assert_eq!(asked, "Install firmware for Engine[2J]0;owned? Type flash: ");
    }
}
