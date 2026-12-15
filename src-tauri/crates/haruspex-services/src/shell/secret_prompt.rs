//! Spotting a command that stopped to ask for a secret: `sudo`'s password,
//! `su`, `doas`, an ssh key passphrase. While one waits, `run_command` stops
//! its time limit and the Shell tab asks the user to type it in the terminal.
//! The agent never answers these: the password goes from the keyboard to the
//! program, and is not echoed, so it never reaches the model.
//!
//! Only the last line counts, and only when the program printed nothing after
//! it: a log line that mentions "password:" mid-output isn't a prompt. The
//! window's `shell/secretPrompt.ts` reads lines the same way.

use std::time::{Duration, Instant};

/// How a run's step says its command waits at a prompt; the prompt follows.
/// The Shell tab shows "Type your password in the terminal" while it does
/// (`shell/terminalCommand.ts` reads the same words).
pub const SECRET_WAIT_PREFIX: &str = "Waiting for your password: ";

/// The longest `run_command` waits for the user to type one.
pub const SECRET_WAIT_MAX: Duration = Duration::from_secs(10 * 60);

/// How many polls the output must stay still before it's read for a prompt.
const QUIET_POLLS: u8 = 3;

/// What changed at a poll.
#[derive(Debug, PartialEq, Eq)]
pub enum SecretChange {
    None,
    /// The command waits at this prompt.
    Waiting(String),
    /// It printed again: the prompt was answered.
    Resumed,
}

/// Watches a command's output for a password prompt, read once the output
/// goes still. Any new output ends the wait.
pub struct SecretWatch {
    from: u64,
    seen: u64,
    still: u8,
    checked: Option<u64>,
    since: Option<Instant>,
}

impl SecretWatch {
    /// For a command whose output starts at `from`.
    pub fn new(from: u64) -> Self {
        Self {
            from,
            seen: from,
            still: 0,
            checked: None,
            since: None,
        }
    }

    /// Each poll: where the output ends now, and how to read it from `from`.
    pub fn poll(&mut self, total: u64, read: impl FnOnce() -> String) -> SecretChange {
        if total != self.seen {
            self.seen = total;
            self.still = 0;
            return match self.since.take() {
                Some(_) => SecretChange::Resumed,
                None => SecretChange::None,
            };
        }
        if self.since.is_some() || total == self.from || self.checked == Some(total) {
            return SecretChange::None;
        }
        self.still = self.still.saturating_add(1);
        if self.still < QUIET_POLLS {
            return SecretChange::None;
        }
        self.checked = Some(total);
        match secret_prompt(&read()) {
            Some(prompt) => {
                self.since = Some(Instant::now());
                SecretChange::Waiting(prompt)
            }
            None => SecretChange::None,
        }
    }

    /// How long the command has waited at its prompt, while it does.
    pub fn waiting_for(&self) -> Option<Duration> {
        self.since.map(|at| at.elapsed())
    }
}

/// The prompt line when `output` ends at one, else None.
pub fn secret_prompt(output: &str) -> Option<String> {
    let text = output.replace('\r', "");
    let mut lines: Vec<&str> = text.split('\n').collect();
    let mut last = lines.pop().unwrap_or("");
    // A prompt usually sits on a line of its own with no newline after it,
    // but some programs print one and then read: allow a single trailing break.
    if last.trim().is_empty() {
        if let Some(prev) = lines.pop() {
            last = prev;
        }
    }
    let line = last.trim();
    if line.is_empty() || line.chars().count() > 200 {
        return None;
    }
    is_prompt(&line.to_lowercase()).then(|| line.to_string())
}

fn is_prompt(line: &str) -> bool {
    let Some(body) = line.strip_suffix(':') else {
        return false;
    };
    let body = body.trim_end();
    // sudo: "[sudo] password for tim:", and sudo -p's own prompts that keep the word.
    if body.contains("[sudo]") {
        return true;
    }
    // ssh-add, ssh, gpg's terminal pinentry.
    if has_word(body, "enter pin") || has_word(body, "enter passphrase") {
        return true;
    }
    // su, passwd, ssh to a host with password auth, doas, mysql -p, pkexec,
    // ssh key passphrases: the word ends the line, or names what it is for.
    ["password", "passphrase"].iter().any(|word| {
        word_ends(body, word).any(|rest| {
            rest.is_empty()
                || rest
                    .strip_prefix(" for ")
                    .is_some_and(|what| !what.is_empty())
                || (*word == "password"
                    && rest
                        .strip_prefix(" (")
                        .and_then(|r| r.strip_suffix(')'))
                        .is_some_and(|inner| !inner.contains(')')))
        })
    })
}

/// What follows each place `word` starts a word in `body`.
fn word_ends<'a>(body: &'a str, word: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    body.match_indices(word)
        .filter(move |(at, _)| starts_word(body, *at))
        .map(move |(at, _)| &body[at + word.len()..])
}

fn has_word(body: &str, phrase: &str) -> bool {
    word_ends(body, phrase).any(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
}

fn starts_word(body: &str, at: usize) -> bool {
    !body[..at]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sees_a_prompt() {
        for out in [
            "[sudo] password for tim: ",
            "Reading package lists...\n[sudo] password for tim:",
            "Password: ",
            "tim@server.lan's password: ",
            "doas (tim@box) password: ",
            "Enter passphrase for key '/home/tim/.ssh/id_ed25519': ",
            "Enter PIN for authenticator: ",
            "Enter password (for the vault): ",
            "Password:\n",
            "[sudo] password for tim: \r\n",
        ] {
            assert!(secret_prompt(out).is_some(), "{out:?}");
        }
    }

    #[test]
    fn sees_no_prompt() {
        for out in [
            "",
            "Reading package lists... Done",
            "password: hunter2 was rejected\nDone.",
            "Set the password: in the config file\nok\n",
            "Do you want to continue? [Y/n] ",
            "Checking passwords:",
            "Old password reused: yes\n",
        ] {
            assert_eq!(secret_prompt(out), None, "{out:?}");
        }
    }

    #[test]
    fn a_still_prompt_is_a_wait_until_more_output_comes() {
        let mut watch = SecretWatch::new(10);
        let prompt = || "[sudo] password for tim: ".to_string();
        // Nothing printed yet: nothing to read.
        assert_eq!(watch.poll(10, prompt), SecretChange::None);
        // The prompt arrives; it is read once the output stays still.
        assert_eq!(watch.poll(40, prompt), SecretChange::None);
        assert_eq!(watch.poll(40, prompt), SecretChange::None);
        assert_eq!(watch.poll(40, prompt), SecretChange::None);
        assert_eq!(
            watch.poll(40, prompt),
            SecretChange::Waiting("[sudo] password for tim:".into())
        );
        assert!(watch.waiting_for().is_some());
        assert_eq!(watch.poll(40, prompt), SecretChange::None);
        // The password went in and the command printed again.
        assert_eq!(watch.poll(60, prompt), SecretChange::Resumed);
        assert!(watch.waiting_for().is_none());
    }

    #[test]
    fn still_output_that_is_no_prompt_is_read_once() {
        let mut watch = SecretWatch::new(0);
        let mut reads = 0;
        for _ in 0..10 {
            watch.poll(5, || {
                reads += 1;
                "building...".to_string()
            });
        }
        assert_eq!(reads, 1);
        assert!(watch.waiting_for().is_none());
    }

    /// The Shell tab finds the wait by these words: both sides must say them.
    #[test]
    fn the_window_reads_the_same_prefix() {
        let window = include_str!("../../../../../src/lib/shell/terminalCommand.ts");
        let said = format!("SECRET_WAIT_PREFIX = '{SECRET_WAIT_PREFIX}';");
        assert!(
            window.contains(&said),
            "terminalCommand.ts must have {said}"
        );
    }

    #[test]
    fn returns_the_prompt_line_itself() {
        assert_eq!(
            secret_prompt("foo\n[sudo] password for tim: ").as_deref(),
            Some("[sudo] password for tim:")
        );
    }
}
