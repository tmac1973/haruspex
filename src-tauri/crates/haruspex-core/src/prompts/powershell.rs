//! What a model needs told to write commands for PowerShell, which it gets
//! wrong in the same few ways: bash's `&&` on Windows PowerShell 5.1, bash
//! heredocs, a nested `powershell -Command`, `curl` (an alias there), and a
//! handful of parser traps. Shared by the Code prompt (a session in a Windows
//! folder) and the Shell tab's hint (a PowerShell tab).

/// Which PowerShell runs the commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerShell {
    /// Windows PowerShell 5.1 (`powershell.exe`): no `&&` or `||`.
    V5,
    /// PowerShell 7 (`pwsh`).
    V7,
}

impl PowerShell {
    /// The PowerShell a shell name means: `pwsh` is 7, `powershell` is 5.1.
    pub fn from_shell_name(name: &str) -> Option<Self> {
        let base = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(name)
            .to_ascii_lowercase();
        match base.trim_end_matches(".exe") {
            "pwsh" => Some(Self::V7),
            "powershell" => Some(Self::V5),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::V5 => "Windows PowerShell 5.1",
            Self::V7 => "PowerShell 7",
        }
    }
}

/// How commands join and what PowerShell refuses, for `ps`.
pub fn powershell_rules(ps: PowerShell) -> String {
    let chain = match ps {
        PowerShell::V5 => "It has no && or ||, even after a quoted commit message: separate commands with ; and test $? (npm ci; if ($?) { npm test }).",
        PowerShell::V7 => "Chain commands with && and || as in bash.",
    };
    format!(
        "Commands run in {name}, not bash. {chain} Set an environment variable with $env:VAR = 'val'. \
The command already runs in PowerShell: don't wrap it in powershell -Command or powershell -File, since the outer shell would expand $variables first. \
No bash heredocs (<<'EOF'): write a message or script with fs_write_text and pass the file (git commit -F msg.txt, python script.py). \
A here-string's header (@' or @\") must be the last thing on its line, and its closer ('@ or \"@) the first thing on a line. \
Don't put a backslash before a quote; put a search pattern in single quotes (Select-String -Pattern 'mcp|/mcp'). \
curl is an alias of Invoke-WebRequest: call curl.exe for curl's flags (-s, -o). \
A type test is -is, not is. A foreach statement is not a pipeline: use ForEach-Object, or collect into a variable and pipe that. \
Parentheses group an expression, not statements: (git status; $?) is a parse error; use $(git status; $?) or two statements.",
        name = ps.name()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_one_is_told_it_has_no_and_and() {
        let rules = powershell_rules(PowerShell::V5);
        assert!(rules.contains("Windows PowerShell 5.1"));
        assert!(rules.contains("no && or ||"));
        assert!(!rules.contains("Chain commands with &&"));
    }

    #[test]
    fn both_versions_are_warned_off_the_same_traps() {
        for ps in [PowerShell::V5, PowerShell::V7] {
            let rules = powershell_rules(ps);
            for trap in [
                "<<'EOF'",
                "powershell -Command",
                "curl.exe",
                "-is, not is",
                "ForEach-Object",
                "$(git status; $?)",
            ] {
                assert!(rules.contains(trap), "{ps:?}: {trap}");
            }
        }
        assert!(!powershell_rules(PowerShell::V7).contains("no && or ||"));
    }

    #[test]
    fn a_shell_name_says_which_powershell() {
        assert_eq!(PowerShell::from_shell_name("pwsh"), Some(PowerShell::V7));
        assert_eq!(
            PowerShell::from_shell_name(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            Some(PowerShell::V7)
        );
        assert_eq!(
            PowerShell::from_shell_name("powershell"),
            Some(PowerShell::V5)
        );
        assert_eq!(
            PowerShell::from_shell_name("POWERSHELL.EXE"),
            Some(PowerShell::V5)
        );
        assert_eq!(PowerShell::from_shell_name("bash"), None);
    }
}
