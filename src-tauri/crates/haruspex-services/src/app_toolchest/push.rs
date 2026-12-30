//! Reading what a shell command pushes. Only plain commands are read: one
//! that could change what is pushed, or that this can't follow, is
//! [`Pushes::Unclear`], and the user is asked.

/// One `git push`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Push {
    /// The folder it runs in, from the command's own; empty for that one.
    /// Each is relative to the one before it, or absolute.
    pub dirs: Vec<String>,
    /// A remote's name or an address; None for the default one.
    pub remote: Option<String>,
    /// What is pushed; empty for the current branch.
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Pushes {
    None,
    Clear(Vec<Push>),
    Unclear,
}

/// Commands that leave the repository's history and remotes as they are.
const HARMLESS: [&str; 14] = [
    "cd", "echo", "printf", "true", ":", "sleep", "pwd", "ls", "cat", "head", "tail", "grep", "wc",
    "date",
];
const HARMLESS_GIT: [&str; 9] = [
    "status",
    "log",
    "diff",
    "show",
    "rev-parse",
    "ls-files",
    "ls-remote",
    "describe",
    "push",
];

/// What `command` pushes, in PowerShell or else in a POSIX shell.
pub(super) fn read(command: &str, powershell: bool) -> Pushes {
    let lower = command.to_lowercase();
    if !lower.contains("git") || !lower.contains("push") {
        return Pushes::None;
    }
    let Some(steps) = steps(command, powershell) else {
        return Pushes::Unclear;
    };
    let mut dirs: Vec<String> = Vec::new();
    let mut found = Vec::new();
    // Something before the push may have changed what it pushes.
    let mut changed = false;
    for step in steps {
        let mut words = step.as_slice();
        let mut set = false;
        while words.first().is_some_and(|w| is_assignment(w)) {
            words = &words[1..];
            set = true;
        }
        let Some((program, rest)) = words.split_first() else {
            changed |= set;
            continue;
        };
        match name_of(program).as_str() {
            "git" => match git(rest) {
                Some(Git::Push(mut push)) => {
                    if changed || set {
                        return Pushes::Unclear;
                    }
                    push.dirs.splice(0..0, dirs.iter().cloned());
                    found.push(push);
                }
                Some(Git::Other(harmless)) => changed |= !harmless,
                None => return Pushes::Unclear,
            },
            cd if cd == "cd" || (powershell && cd == "set-location") => match rest {
                [dir] if !dir.starts_with(['-', '~']) => dirs.push(dir.clone()),
                _ => return Pushes::Unclear,
            },
            program if HARMLESS.contains(&program) => {}
            // `sh -c "git push"`, `sudo git push`, a script given a push.
            _ if step.iter().any(|w| w.to_lowercase().contains("push")) => return Pushes::Unclear,
            _ => changed = true,
        }
    }
    match found.is_empty() {
        true => Pushes::None,
        false => Pushes::Clear(found),
    }
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn name_of(program: &str) -> String {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = name.to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

enum Git {
    Push(Push),
    /// Another git command, and whether it is a [`HARMLESS_GIT`] one.
    Other(bool),
}

/// `git` with `args`; None when it isn't clear what it does.
fn git(mut args: &[String]) -> Option<Git> {
    let mut push = Push::default();
    loop {
        match args {
            [flag, dir, rest @ ..] if flag == "-C" => {
                push.dirs.push(dir.clone());
                args = rest;
            }
            [flag, rest @ ..] if flag == "--no-pager" => args = rest,
            // `-c`, `--git-dir`: may point it anywhere.
            [flag, ..] if flag.starts_with('-') => return None,
            [sub, rest @ ..] if sub == "push" => {
                args = rest;
                break;
            }
            [sub, ..] => return Some(Git::Other(HARMLESS_GIT.contains(&sub.as_str()))),
            [] => return Some(Git::Other(true)),
        }
    }
    let mut plain = Vec::new();
    for arg in args {
        match arg.as_str() {
            "-u"
            | "--set-upstream"
            | "-v"
            | "--verbose"
            | "-q"
            | "--quiet"
            | "--progress"
            | "--porcelain"
            | "-f"
            | "--force"
            | "--force-with-lease"
            | "--force-if-includes"
            | "--no-verify"
            | "--atomic"
            | "--no-follow-tags"
            | "--no-tags" => {}
            // `--all`, `--tags`, `--delete`, `--repo`: more or other than named.
            flag if flag.starts_with('-') => return None,
            word => plain.push(word.to_string()),
        }
    }
    let mut plain = plain.into_iter();
    push.remote = plain.next();
    for spec in plain {
        let spec = spec.strip_prefix('+').unwrap_or(&spec);
        let source = spec.split_once(':').map_or(spec, |(source, _)| source);
        // `:main` deletes, `tag x` and patterns push more than one name.
        if source.is_empty() || source == "tag" || source.contains('*') {
            return None;
        }
        push.sources.push(source.to_string());
    }
    Some(Git::Push(push))
}

/// `command` as its simple commands' words. None when a shell would work
/// something out that this doesn't: a variable, a substitution, a group. A
/// backslash is one of those, but in PowerShell it is part of a path.
fn steps(command: &str, powershell: bool) -> Option<Vec<Vec<String>>> {
    let mut steps = vec![Vec::new()];
    let mut word: Option<String> = None;
    // The word being read is where a redirection goes, not an argument.
    let mut target = false;
    let mut chars = command.trim().chars().peekable();
    fn end(steps: &mut [Vec<String>], word: &mut Option<String>, target: &mut bool) {
        if let Some(word) = word.take() {
            if !std::mem::take(target) {
                if let Some(step) = steps.last_mut() {
                    step.push(word);
                }
            }
        }
    }
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => {
                let word = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        q if q == c => break,
                        '$' | '`' if c == '"' => return None,
                        '\\' if c == '"' && !powershell => return None,
                        other => word.push(other),
                    }
                }
            }
            '$' | '`' | '(' | ')' | '{' | '}' | '<' | '#' => return None,
            '\\' if !powershell => return None,
            '>' => {
                // `2>`: the number is no argument.
                if word.as_deref().is_some_and(|w| w.parse::<u8>().is_ok()) {
                    word = None;
                }
                end(&mut steps, &mut word, &mut target);
                while chars.next_if(|c| matches!(c, '>' | '&' | '|')).is_some() {}
                target = true;
            }
            '&' if chars.peek() == Some(&'>') => {}
            ';' | '&' | '|' | '\n' => {
                end(&mut steps, &mut word, &mut target);
                target = false;
                steps.push(Vec::new());
            }
            c if c.is_whitespace() => end(&mut steps, &mut word, &mut target),
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    end(&mut steps, &mut word, &mut target);
    Some(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(dirs: &[&str], remote: Option<&str>, sources: &[&str]) -> Pushes {
        let own = |list: &[&str]| list.iter().map(|s| s.to_string()).collect();
        Pushes::Clear(vec![Push {
            dirs: own(dirs),
            remote: remote.map(str::to_string),
            sources: own(sources),
        }])
    }

    #[test]
    fn a_plain_push_is_read() {
        let main = push(&[], Some("toolchest"), &["main"]);
        for command in [
            "git push toolchest main",
            "git push -u toolchest main 2>&1 | tail -5",
            "git push toolchest main > /tmp/log 2>&1; echo done",
            "git push 'toolchest' \"main\" &>out",
            "git status && git --no-pager log -1 && git push --force toolchest +main",
            "/usr/bin/git push toolchest main:main && npm test",
        ] {
            assert_eq!(read(command, false), main, "{command}");
        }
        assert_eq!(read("git push", false), push(&[], None, &[]));
        assert_eq!(
            read("git push origin", false),
            push(&[], Some("origin"), &[])
        );
        assert_eq!(
            read(
                "cd app && git -C sub push http://x/git/a.git HEAD:main",
                false
            ),
            push(&["app", "sub"], Some("http://x/git/a.git"), &["HEAD"])
        );
    }

    #[test]
    fn a_command_that_pushes_nothing_is_left_alone() {
        for command in [
            "ls",
            "git status",
            "git commit -m 'push the button'",
            "git log --grep push",
            "echo git push",
            "grep -rn 'git push' docs",
        ] {
            assert_eq!(read(command, false), Pushes::None, "{command}");
        }
    }

    #[test]
    fn a_push_that_is_not_plain_is_unclear() {
        for command in [
            "git commit -am x && git push toolchest main",
            "git merge feature; git push",
            "npm run build && git push toolchest main",
            "git push toolchest $BRANCH",
            "git push toolchest \"$(git branch --show-current)\"",
            "bash -c 'git push toolchest main'",
            "sudo git push",
            "(git push)",
            "git -c remote.toolchest.url=x push",
            "GIT_DIR=other/.git git push",
            "GIT_DIR=other/.git; git push",
            "git push --all toolchest",
            "git push toolchest :main",
            "git push toolchest 'refs/heads/*'",
            "cd - && git push",
            "cd ~/app && git push",
            "git push 'toolchest",
            r"cd C:\app && git push toolchest main",
        ] {
            assert_eq!(read(command, false), Pushes::Unclear, "{command}");
        }
    }

    #[test]
    fn powershells_paths_are_read() {
        let main = push(&[r"C:\my app"], Some("toolchest"), &["main"]);
        for command in [
            r#"cd "C:\my app" && git push toolchest main"#,
            r"cd 'C:\my app'; git push toolchest main",
            r"Set-Location 'C:\my app'; git.exe push toolchest main",
            r#"git -C "C:\my app" push toolchest main"#,
        ] {
            assert_eq!(read(command, true), main, "{command}");
        }
        assert_eq!(
            read(r"cd ..\app; git push", true),
            push(&[r"..\app"], None, &[])
        );
        for command in [
            r"cd $HOME\app; git push",
            r#"cd "$env:USERPROFILE\app"; git push"#,
            r"cd ~\app; git push",
            "git push toolchest `\nmain",
        ] {
            assert_eq!(read(command, true), Pushes::Unclear, "{command}");
        }
    }
}
