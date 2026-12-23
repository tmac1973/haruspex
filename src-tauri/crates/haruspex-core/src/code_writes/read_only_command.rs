//! Commands that can't change files, so a Code session runs them without
//! taking its folder's writer lease (`code::turn_writes`).
//!
//! Deliberately narrow: a command is read-only only when every part of it is
//! a known reading program and nothing redirects output into a file. Anything
//! else — a build, a test run, `npm install`, an unknown script — is treated
//! as a writer, which only costs waiting for the folder.
//!
//! Ported from `src/lib/code/readOnlyCommand.ts`, whose test cases these are.

/// Programs that only read, whatever their arguments.
const READERS: &[&str] = &[
    "ls",
    "cat",
    "head",
    "tail",
    "wc",
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "pwd",
    "echo",
    "printf",
    "which",
    "type",
    "file",
    "stat",
    "du",
    "df",
    "diff",
    "cmp",
    "cut",
    "tr",
    "nl",
    "basename",
    "dirname",
    "realpath",
    "readlink",
    "date",
    "uname",
    "whoami",
    "id",
    "true",
    "false",
    "test",
    "[",
    "cd",
    "pushd",
    "popd",
    "read",
    "jq",
    "tac",
    "rev",
    "paste",
    "comm",
    "column",
    "seq",
    "md5sum",
    "sha256sum",
];

/// git subcommands that only read. Some take extra checks below.
const GIT_READERS: &[&str] = &[
    "status",
    "log",
    "diff",
    "show",
    "rev-parse",
    "ls-files",
    "ls-tree",
    "blame",
    "describe",
    "shortlog",
    "grep",
    "cat-file",
    "branch",
    "tag",
    "remote",
];

/// Flags that keep `git branch` / `tag` / `remote` to listing.
const GIT_LIST_FLAGS: &[&str] = &[
    "-a",
    "-r",
    "-v",
    "-vv",
    "-l",
    "--list",
    "--all",
    "--remotes",
    "--verbose",
    "--show-current",
    "--no-color",
    "--color",
];

/// PowerShell's cmdlets and aliases that only read, in lower case: a Windows
/// shell's names for `ls`, `cat` and `grep`. Each can also take a script
/// block (`Sort-Object { … }`, a calculated property), which runs anything,
/// so one with a brace in its arguments isn't counted as reading.
const POWERSHELL_READERS: &[&str] = &[
    "get-childitem",
    "get-content",
    "select-string",
    "select-object",
    "sort-object",
    "measure-object",
    "group-object",
    "compare-object",
    "get-unique",
    "get-item",
    "get-itemproperty",
    "get-location",
    "test-path",
    "resolve-path",
    "split-path",
    "join-path",
    "get-filehash",
    "get-command",
    "get-date",
    "format-table",
    "format-list",
    "format-wide",
    "out-string",
    "out-host",
    "convertfrom-json",
    "convertto-json",
    "write-output",
    "write-host",
    "dir",
    "gci",
    "gc",
    "sls",
    "select",
    "measure",
    "group",
    "gi",
    "gl",
    "gu",
    "ft",
    "fl",
    "fw",
    "findstr",
];

/// `find` actions that change or write files.
const FIND_WRITERS: &[&str] = &[
    "-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls",
];

/// Shell words that wrap a command without running anything themselves.
const KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "while", "until", "do", "done", "time", "!", "{", "}",
];

/// xargs options that take a value.
const XARGS_WITH_VALUE: &[&str] = &["-n", "-I", "-d", "-P", "-L", "-s", "-E", "-a"];

/// sed long options that change nothing.
const SED_LONG: &[&str] = &[
    "--quiet",
    "--silent",
    "--regexp-extended",
    "--separate",
    "--unbuffered",
    "--null-data",
    "--posix",
    "--debug",
    "--sandbox",
];

/// sed commands that only print, drop lines from the output, or move text between buffers.
const SED_PLAIN: &str = "pdqQ=lnNPDgGhHxz";

/// Whether `command` only reads.
pub fn is_read_only_command(command: &str) -> bool {
    split_command(command).is_some_and(|parts| parts.iter().all(|words| words_read(words)))
}

/// `FOO=1` before a command: the assignment changes nothing on disk.
fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The length of a redirection at the start of `rest` that writes nowhere:
/// `2>/dev/null`, `&>/dev/null`, `2>&1`.
fn harmless_redirect(rest: &[char]) -> Option<usize> {
    let mut i = 0;
    if rest
        .first()
        .is_some_and(|c| c.is_ascii_digit() || *c == '&')
    {
        i += 1;
    }
    if rest.get(i) != Some(&'>') {
        return None;
    }
    i += 1;
    if rest.get(i) == Some(&'&') && rest.get(i + 1).is_some_and(char::is_ascii_digit) {
        return Some(i + 2);
    }
    while rest.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    // `/dev/null`, or PowerShell's `$null`, and not a file that starts so.
    ["/dev/null", "$null"].iter().find_map(|target| {
        let target: Vec<char> = target.chars().collect();
        let end = i + target.len();
        let ends_there = rest
            .get(end)
            .is_none_or(|c| c.is_whitespace() || ";|&)\n".contains(*c));
        (rest[i..].starts_with(&target) && ends_there).then_some(end)
    })
}

/// The simple commands in `command`, each as its unquoted words. `None` when
/// it redirects into a file or runs a command inside another one. Separators
/// and redirections inside quotes are text, as in the shell: `grep -E "a|b"`.
fn split_command(command: &str) -> Option<Vec<Vec<String>>> {
    let chars: Vec<char> = command.chars().collect();
    let mut parts: Vec<Vec<String>> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;

    fn end_word(words: &mut Vec<String>, word: &mut String, in_word: &mut bool) {
        if *in_word {
            words.push(std::mem::take(word));
        }
        word.clear();
        *in_word = false;
    }

    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if quote == Some('\'') {
            if c == '\'' {
                quote = None;
            } else {
                word.push(c);
            }
            i += 1;
            continue;
        }
        // Double quotes still expand `$(…)` and backticks.
        if c == '`' || (c == '$' && next == Some('(')) {
            return None;
        }
        if quote == Some('"') {
            if c == '"' {
                quote = None;
            } else if c == '\\' && next.is_some() {
                i += 1;
                word.push(chars[i]);
            } else {
                word.push(c);
            }
            i += 1;
            continue;
        }
        if c == '\\' {
            if let Some(escaped) = next {
                word.push(escaped);
            }
            i += 1;
            in_word = true;
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            in_word = true;
        } else if c == ' ' || c == '\t' {
            end_word(&mut words, &mut word, &mut in_word);
        } else if c == '>' || (next == Some('>') && !in_word && (c == '&' || c.is_ascii_digit())) {
            let length = harmless_redirect(&chars[i..])?;
            end_word(&mut words, &mut word, &mut in_word);
            i += length - 1;
        } else if c == '<' && next == Some('(') {
            return None;
        } else if ";|&()\n".contains(c) {
            end_word(&mut words, &mut word, &mut in_word);
            if !words.is_empty() {
                parts.push(std::mem::take(&mut words));
            }
        } else {
            word.push(c);
            in_word = true;
        }
        i += 1;
    }
    if quote.is_some() {
        return None;
    }
    end_word(&mut words, &mut word, &mut in_word);
    if !words.is_empty() {
        parts.push(words);
    }
    Some(parts)
}

/// Whether one simple command, as its words, only reads.
fn words_read(all: &[String]) -> bool {
    let skip = all
        .iter()
        .take_while(|w| KEYWORDS.contains(&w.as_str()) || is_assignment(w))
        .count();
    let Some((program, args)) = all[skip..].split_first() else {
        return true;
    };
    match program.as_str() {
        // `for f in a b` only names the words the loop's body sees.
        "for" => true,
        "sort" => sort_reads(args),
        "uniq" => uniq_reads(args),
        "tree" => tree_reads(args),
        "find" => !args.iter().any(|a| FIND_WRITERS.contains(&a.as_str())),
        "git" => git_reads(args),
        "sed" => sed_reads(args),
        "xargs" => xargs_reads(args),
        other if POWERSHELL_READERS.contains(&other.to_ascii_lowercase().as_str()) => {
            !args.iter().any(|a| a.contains('{') || a.contains('}'))
        }
        other => READERS.contains(&other),
    }
}

/// The flags of a short-option word (`-uo` is `uo`); none for any other word.
fn short_flags(word: &str) -> &str {
    word.strip_prefix('-')
        .filter(|flags| !flags.starts_with('-'))
        .unwrap_or("")
}

/// sort without `-o` in any spelling (`-uo f`, `-of`, `--outp=f`), or a
/// program of its own to run (`--compress-program`).
fn sort_reads(args: &[String]) -> bool {
    !args.iter().any(|a| {
        // The rest of the word is the value of the first flag that takes one.
        let writes = short_flags(a).chars().find(|c| "okStT".contains(*c)) == Some('o');
        writes || a.starts_with("--o") || a.starts_with("--co")
    })
}

/// uniq with one file at most: it writes to a second one.
fn uniq_reads(args: &[String]) -> bool {
    let mut files = 0;
    let mut i = 0;
    while i < args.len() {
        let flags = short_flags(&args[i]);
        match flags.find(['f', 's', 'w']) {
            // `-f 1`: the count is the next word.
            Some(at) if at + 1 == flags.len() => i += 1,
            Some(_) => {}
            None if args[i].starts_with('-') && args[i] != "-" => {}
            None => files += 1,
        }
        i += 1;
    }
    files < 2
}

/// tree without `-o file`, or `-R`, which writes a page in each folder.
fn tree_reads(args: &[String]) -> bool {
    !args
        .iter()
        .any(|a| short_flags(a).contains(['o', 'R']) || a.starts_with("--output"))
}

fn git_reads(args: &[String]) -> bool {
    // Global options before the subcommand (`-C dir`, `--no-pager`).
    let mut i = 0;
    while i < args.len() && args[i].starts_with('-') {
        i += if args[i] == "-C" || args[i] == "-c" {
            2
        } else {
            1
        };
    }
    let Some(sub) = args.get(i) else {
        return false;
    };
    if !GIT_READERS.contains(&sub.as_str()) {
        return false;
    }
    let rest = &args[i + 1..];
    if matches!(sub.as_str(), "branch" | "tag" | "remote") {
        return rest.iter().all(|a| GIT_LIST_FLAGS.contains(&a.as_str()));
    }
    !rest
        .iter()
        .any(|a| a == "--output" || a.starts_with("--output="))
}

/// `xargs cmd` reads when `cmd` does; bare `xargs` only echoes.
fn xargs_reads(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() && args[i].starts_with('-') {
        i += if XARGS_WITH_VALUE.contains(&args[i].as_str()) {
            2
        } else {
            1
        };
    }
    i >= args.len() || words_read(&args[i..])
}

/// sed without `-i`, `-f`, or a script that writes (`w`) or runs (`e`) anything.
fn sed_reads(args: &[String]) -> bool {
    let mut scripts: Vec<String> = Vec::new();
    let mut operands: Vec<&String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--expression" {
            let Some(script) = args.get(i + 1) else {
                return false;
            };
            scripts.push(script.clone());
            i += 1;
        } else if let Some(script) = a.strip_prefix("--expression=") {
            scripts.push(script.to_string());
        } else if a == "-l" || a == "--line-length" {
            i += 1;
        } else if a.starts_with("--") {
            if !SED_LONG.contains(&a.as_str()) {
                return false;
            }
        } else if a.starts_with('-') && a.len() > 1 {
            // A cluster of short flags; `e` takes the rest of it, or the next word.
            let flags: Vec<char> = a.chars().skip(1).collect();
            for (j, flag) in flags.iter().enumerate() {
                if "nErsuz".contains(*flag) {
                    continue;
                }
                if *flag != 'e' {
                    return false;
                }
                let rest: String = flags[j + 1..].iter().collect();
                if !rest.is_empty() {
                    scripts.push(rest);
                } else if let Some(script) = args.get(i + 1) {
                    scripts.push(script.clone());
                    i += 1;
                } else {
                    return false;
                }
                break;
            }
        } else {
            operands.push(a);
        }
        i += 1;
    }
    if scripts.is_empty() {
        let Some(first) = operands.first() else {
            return false;
        };
        scripts.push((*first).clone());
    }
    scripts.iter().all(|script| sed_script_reads(script))
}

/// A cursor over a sed script.
struct SedScript {
    chars: Vec<char>,
    at: usize,
}

impl SedScript {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn skip_while(&mut self, keep: impl Fn(char) -> bool) {
        while self.peek().is_some_and(&keep) {
            self.at += 1;
        }
    }

    /// Past text ending at an unescaped `delimiter`; false when it never ends.
    fn delimited(&mut self, delimiter: char) -> bool {
        while let Some(c) = self.peek() {
            if c == delimiter {
                break;
            }
            self.at += if c == '\\' { 2 } else { 1 };
        }
        if self.at >= self.chars.len() {
            return false;
        }
        self.at += 1;
        true
    }

    fn address(&mut self) -> bool {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => self.skip_while(|c| c.is_ascii_digit() || c == '~'),
            Some('$') => self.at += 1,
            Some(c @ ('/' | '\\')) => {
                let delimiter = if c == '/' {
                    self.at += 1;
                    '/'
                } else {
                    let Some(d) = self.chars.get(self.at + 1).copied() else {
                        return false;
                    };
                    self.at += 2;
                    d
                };
                if !self.delimited(delimiter) {
                    return false;
                }
                self.skip_while(|c| c == 'I' || c == 'M');
            }
            _ => {}
        }
        true
    }
}

/// Whether a sed script only prints and edits the stream: addresses, `s` and
/// `y` without the `w` or `e` flags, and the commands in [`SED_PLAIN`].
/// Anything else (`w file`, `e cmd`, `r`, a flag we don't know) counts as a writer.
fn sed_script_reads(script: &str) -> bool {
    let mut s = SedScript {
        chars: script.chars().collect(),
        at: 0,
    };
    let separator = |c: char| c.is_whitespace() || c == ';';
    s.skip_while(separator);
    while s.at < s.chars.len() {
        if !s.address() {
            return false;
        }
        if s.peek() == Some(',') {
            s.at += 1;
            if matches!(s.peek(), Some('+' | '~')) {
                s.at += 1;
            }
            if !s.address() {
                return false;
            }
        }
        s.skip_while(|c| c == ' ' || c == '!');
        let command = s.peek();
        s.at += 1;
        match command {
            Some(c @ ('s' | 'y')) => {
                let delimiter = s.peek();
                s.at += 1;
                let Some(delimiter) = delimiter.filter(|d| *d != '\\' && *d != '\n') else {
                    return false;
                };
                if !s.delimited(delimiter) || !s.delimited(delimiter) {
                    return false;
                }
                if c == 's' {
                    s.skip_while(|c| "gpiImM".contains(c) || c.is_ascii_digit());
                }
            }
            Some('{') => {
                s.skip_while(separator);
                continue;
            }
            Some(c) if c == '}' || SED_PLAIN.contains(c) => {}
            _ => return false,
        }
        s.skip_while(|c| c == ' ' || c == '\t');
        if s.peek().is_some_and(|c| !";\n}".contains(c)) {
            return false;
        }
        s.skip_while(separator);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::is_read_only_command;

    #[test]
    fn reads() {
        for command in [
            "ls -la",
            "cat README.md | head -20",
            "git status --porcelain",
            "git -C sub log --oneline -5",
            "git diff HEAD~1 -- src",
            "git branch -a",
            "grep -rn foo src 2>/dev/null",
            "rg foo && wc -l a.ts",
            "find . -name \"*.ts\"",
            "FOO=1 ls",
            "echo hi 2>&1",
            "ls &>/dev/null",
            "cd /p/lantern && git status --short && git log --oneline -3",
            "grep -n \"\" src/game.ts | sed -n '110,180p'",
            "sed -n '/start/,/end/p' a.txt",
            "sed -e 's/a/b/g' -e '3d' a.txt",
            "sed -E 's|/usr|/opt|2' a.txt",
            "sed -n \"1~2{p;=}\" a.txt",
            "for f in src/*.test.ts; do echo \"== $f\"; grep -nE \"^\\s*it(\\.each)?\\(\" \"$f\" | wc -l; done",
            "if [ -f a ]; then cat a; fi",
            "while read l; do echo \"$l\"; done",
            "grep -E \"FAIL|Error\" log.txt | head -40",
            "grep -n '=>' src/a.ts",
            "echo '$(not run)'",
            "find . -name \"*.ts\" | xargs grep -l foo",
            "git ls-files | xargs -n 1 wc -l",
            "(cd sub && ls)",
            "sort -u in.txt",
            "sort -t o -k2,2n in.txt",
            "sort -to -k 2 in.txt",
            "uniq -c in.txt",
            "uniq -cf 1 in.txt",
            "sort a.txt | uniq -c | sort -rn",
            "tree -L 2 src",
            "tree --noreport src",
            "Get-ChildItem",
            "get-content notes.txt -TotalCount 2",
            "Get-Content C:\\Users\\tim\\notes.txt | Select-Object -First 3",
            "Select-String -Path notes.txt -Pattern an",
            "gci -Recurse -Filter *.rs | Measure-Object",
            "dir; git log --oneline",
            "Get-Content a.txt 2>$null",
            "findstr /n apple notes.txt",
        ] {
            assert!(is_read_only_command(command), "reads: {command}");
        }
    }

    #[test]
    fn may_write() {
        for command in [
            "npm install",
            "cargo build",
            "echo x > a.txt",
            "cat a >> b",
            "ls; rm -rf build",
            "find . -name \"*.o\" -delete",
            "find . -exec rm {} ;",
            "git checkout main",
            "git branch new-thing",
            "git tag v1",
            "sort -o out.txt in.txt",
            "sort -uo notes.txt notes.txt",
            "sort in.txt -onotes.txt",
            "sort --outp=o.txt in.txt",
            "sort --compress-program=./x in.txt",
            "uniq in.txt notes.txt",
            "uniq -c -f 1 in.txt notes.txt",
            "tree -o out.txt",
            "tree -ao out.txt",
            "tree -R -L 2 -H .",
            "ls $(touch x)",
            "sed -i s/a/b/ f",
            "sed -ni p f",
            "sed --in-place s/a/b/ f",
            "sed -f script.sed f",
            "sed 's/a/b/w out.txt' f",
            "sed 's/a/date/e' f",
            "sed -n '1w out.txt' f",
            "sed '1e touch x' f",
            "sed 'r other.txt' f",
            "./script.sh",
            "CI=1 npx vitest run --reporter=dot 2>&1 | tail -20",
            "npm test 2>&1 | tail -40",
            "cd sub && npm install",
            "echo hi 1>out.txt",
            "echo \"$(touch x)\"",
            "cat `touch x`",
            "diff <(ls a) <(ls b)",
            "find . | xargs rm",
            "for f in *.o; do rm \"$f\"; done",
            "if true; then git checkout main; fi",
            "echo 'unclosed",
            "New-Item made.txt",
            "Remove-Item notes.txt",
            "Get-ChildItem | Remove-Item",
            "Get-Content a.txt | Set-Content b.txt",
            "Get-Content a.txt | Out-File b.txt",
            "Sort-Object { Remove-Item x }",
            "Get-ChildItem | Select-Object @{n='x';e={Remove-Item a}}",
            "Get-ChildItem | ForEach-Object { $_ }",
            "Get-Content (Remove-Item x)",
            "gc a.txt | iex",
            "echo hi >/dev/nullfile",
            "echo hi > $nullfile",
        ] {
            assert!(!is_read_only_command(command), "may write: {command}");
        }
    }
}
