//! Does a shell command reach outside its project, into Haruspex itself?
//!
//! On 2026-10-02 an unattended coding run, blocked by art its chain had failed
//! to make, read Haruspex's own database and source to find out why, then made
//! the art itself through the user's ComfyUI. Its diagnosis was right; nothing
//! had stopped it. File tools are confined to the working directory already;
//! this covers `run_command`, whose shell can touch anything the user can.
//!
//! A fence against accidents, not a sandbox: a command that builds a path at
//! run time gets past it. The prompt tells the run where its boundary is; this
//! catches the run that forgets.
//!
//! Ported from `src/lib/shell/boundary.ts`, whose tests these are.

use std::sync::OnceLock;

use regex::Regex;

/// One of the app's own folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtectedPath {
    /// Absolute.
    pub path: String,
    /// "data directory", "source tree", …
    pub label: String,
}

/// One of the app's own services on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtectedPort {
    pub port: u16,
    /// "chat model server", "image engine", …
    pub label: String,
}

/// The app's own folders and local services, which a project's commands
/// leave alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProtectedTargets {
    /// The user's home folder, to expand `~` and `$HOME` with. Empty for none.
    pub home: String,
    pub paths: Vec<ProtectedPath>,
    pub ports: Vec<ProtectedPort>,
    /// The model's own scratch folder. It lies inside a protected folder (the
    /// cache), and a command may use it all the same.
    pub scratch_root: Option<String>,
}

/// Forward slashes, so either spelling compares.
fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

/// `path` ending in exactly one `/`.
fn as_dir(path: &str) -> String {
    format!("{}/", slashes(path).trim_end_matches('/'))
}

/// A Windows path (`C:/…`), or one through WSL's mount of a Windows drive
/// (`/mnt/c/…`): compared without regard to case, as Windows does.
fn is_windows_path(path: &str) -> bool {
    static WINDOWS: OnceLock<Regex> = OnceLock::new();
    WINDOWS
        .get_or_init(|| Regex::new(r"(?i)^([a-z]:/|/mnt/[a-z]/)").expect("valid pattern"))
        .is_match(path)
}

/// The command with the home-directory spellings a shell would expand,
/// expanded; Windows' `APPDATA` and `LOCALAPPDATA` too, at their usual places
/// under the home, where Haruspex keeps its data.
fn expand_home(command: &str, home: &str) -> String {
    static SPELLINGS: OnceLock<[(Regex, &str); 5]> = OnceLock::new();
    if home.is_empty() {
        return command.to_string();
    }
    let home = home.trim_end_matches(['/', '\\']);
    let spellings = SPELLINGS.get_or_init(|| {
        [
            // `~/…` at the start of a word. The `/` is kept by the template.
            (r#"(^|[\s'"=:(])~([\\/])"#, "${1}{HOME}${2}"),
            (r"\$\{HOME\}|\$HOME\b", "{HOME}"),
            (r"(?i)%USERPROFILE%|\$\{?env:USERPROFILE\b\}?", "{HOME}"),
            (
                r"(?i)%APPDATA%|\$\{?env:APPDATA\b\}?",
                r"{HOME}\AppData\Roaming",
            ),
            (
                r"(?i)%LOCALAPPDATA%|\$\{?env:LOCALAPPDATA\b\}?",
                r"{HOME}\AppData\Local",
            ),
        ]
        .map(|(pattern, template)| (Regex::new(pattern).expect("valid pattern"), template))
    });
    spellings
        .iter()
        .fold(command.to_string(), |expanded, (pattern, template)| {
            pattern
                .replace_all(&expanded, |found: &regex::Captures<'_>| {
                    let group = |n: usize| found.get(n).map_or("", |m| m.as_str());
                    template
                        .replace("${1}", group(1))
                        .replace("${2}", group(2))
                        .replace("{HOME}", home)
                })
                .into_owned()
        })
}

/// `command` with each path into the scratch folder taken out. A command with
/// a `..` anywhere keeps them all, since a quoted path with a space in it
/// could climb back out past where the match stops.
fn without_scratch(command: &str, scratch_root: Option<&str>) -> String {
    static CLIMBS: OnceLock<Regex> = OnceLock::new();
    let climbs =
        CLIMBS.get_or_init(|| Regex::new(r#"(^|/)\.\.(/|[\s'"]|$)"#).expect("valid pattern"));
    let Some(root) = scratch_root.filter(|r| !r.is_empty()) else {
        return command.to_string();
    };
    if climbs.is_match(command) {
        return command.to_string();
    }
    let root = as_dir(root);
    let case = if is_windows_path(&root) { "(?i)" } else { "" };
    match Regex::new(&format!(r#"{case}{}[^\s'"]*"#, regex::escape(&root))) {
        Ok(inside) => inside.replace_all(command, " ").into_owned(),
        Err(_) => command.to_string(),
    }
}

/// Whether `haystack` names the folder `dir` (which ends in `/`): something
/// inside it, or the folder itself at the end of a word.
fn names_dir(haystack: &str, dir: &str) -> bool {
    if haystack.contains(dir) {
        return true;
    }
    let bare = &dir[..dir.len() - 1];
    haystack.match_indices(bare).any(|(at, _)| {
        haystack[at + bare.len()..]
            .chars()
            .next()
            .is_none_or(|next| next.is_whitespace() || next == '\'' || next == '"')
    })
}

/// `C:\Users\tim\x\` as a WSL distro sees it: `/mnt/c/Users/tim/x/`. None for
/// any other path.
fn wsl_mount_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let drive = *bytes.first()?;
    if bytes.len() < 3 || !drive.is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    if !matches!(bytes[2], b'\\' | b'/') {
        return None;
    }
    Some(format!(
        "/mnt/{}/{}",
        (drive as char).to_ascii_lowercase(),
        slashes(&path[3..])
    ))
}

/// What to guard for a command that runs inside a WSL distro: each Windows
/// folder also under its `/mnt/<drive>/…` spelling, and no home to expand,
/// since `~` there is the distro's Linux home, not the Windows one.
pub fn wsl_targets(targets: &ProtectedTargets) -> ProtectedTargets {
    let paths = targets
        .paths
        .iter()
        .flat_map(|p| {
            let mount = wsl_mount_path(&p.path).map(|path| ProtectedPath {
                path,
                label: p.label.clone(),
            });
            std::iter::once(p.clone()).chain(mount)
        })
        .collect();
    ProtectedTargets {
        home: String::new(),
        paths,
        ports: targets.ports.clone(),
        scratch_root: targets.scratch_root.clone(),
    }
}

/// Whether `command` runs `git credential` or a `git-credential-*` helper:
/// they print a password without naming the file it is in. Git's own options
/// may come between the two words; a setting such as `credential.helper` and
/// a commit message are something else.
fn reads_git_credentials(command: &str) -> bool {
    static CREDENTIAL: OnceLock<Regex> = OnceLock::new();
    CREDENTIAL
        .get_or_init(|| {
            Regex::new(concat!(
                r#"(?i)(?:^|[\s|&;`(/\\'"])git(?:\.exe)?['"]?"#,
                r#"(?:(?:\s+(?:-c|--git-dir|--work-tree|--namespace|--config-env)\s+(?:"[^"]*"|'[^']*'|\S)+)|(?:\s+--?[a-z](?:"[^"]*"|'[^']*'|[^\s'"])*))*"#,
                r#"(?:\s+|-)["']?credential(?:-[\w-]+)?(?:\.exe)?(?:[\s|&;`)<>'"]|$)"#,
            ))
            .expect("valid pattern")
        })
        .is_match(command)
}

/// Why `command`, run in the project at `root`, reaches into Haruspex: one
/// line per folder or service it names ("touches Haruspex's data directory",
/// "calls Haruspex's image engine (port 8767)"). Empty when it stays out.
pub fn check_boundary(
    command: &str,
    targets: &ProtectedTargets,
    root: Option<&str>,
) -> Vec<String> {
    static LOOPBACK_PORT: OnceLock<Regex> = OnceLock::new();
    let mut reasons: Vec<String> = Vec::new();
    let mut add = |reason: String| {
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    };

    let expanded = slashes(&expand_home(command, &targets.home));
    let cmd = without_scratch(&expanded, targets.scratch_root.as_deref());
    let cmd_lower = cmd.to_lowercase();
    let root = root.map(as_dir);

    /// A protected folder and the project root, in the form they are compared in.
    struct Guarded<'a> {
        dir: String,
        root: Option<String>,
        windows: bool,
        label: &'a str,
    }
    let guarded: Vec<Guarded<'_>> = targets
        .paths
        .iter()
        .map(|p| {
            let dir = as_dir(&p.path);
            let windows = is_windows_path(&dir);
            Guarded {
                dir: if windows { dir.to_lowercase() } else { dir },
                root: root
                    .as_ref()
                    .map(|r| if windows { r.to_lowercase() } else { r.clone() }),
                windows,
                label: &p.label,
            }
        })
        .collect();
    // The user may run a coding job on Haruspex's own repo: then the run's
    // root lies inside a protected directory (the source tree).
    let own_tree = guarded
        .iter()
        .any(|g| g.root.as_ref().is_some_and(|r| r.starts_with(&g.dir)));

    for g in &guarded {
        // A protected directory that contains the root is the project itself,
        // and so is one inside the root when the root is Haruspex's own tree
        // (its build output). A root that is merely an ancestor, such as the
        // home directory, exempts nothing.
        let is_the_project = g
            .root
            .as_ref()
            .is_some_and(|r| r.starts_with(&g.dir) || (own_tree && g.dir.starts_with(r.as_str())));
        if is_the_project {
            continue;
        }
        let haystack = if g.windows { &cmd_lower } else { &cmd };
        if names_dir(haystack, &g.dir) {
            add(format!("touches Haruspex's {}", g.label));
        }
    }

    if reads_git_credentials(command) {
        add("reads git's saved passwords".to_string());
    }

    let loopback_port = LOOPBACK_PORT.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\blocalhost|\b127\.0\.0\.1|\b0\.0\.0\.0|\[::1\])(?::(\d{2,5})|\s+(\d{2,5})\b)",
        )
        .expect("valid pattern")
    });
    for found in loopback_port.captures_iter(command) {
        let port = found
            .get(1)
            .or_else(|| found.get(2))
            .and_then(|m| m.as_str().parse::<u16>().ok());
        if let Some(service) = targets.ports.iter().find(|p| Some(p.port) == port) {
            add(format!(
                "calls Haruspex's {} (port {})",
                service.label, service.port
            ));
        }
    }
    reasons
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_in_a_wsl_distro_is_guarded_by_mount_paths_and_not_the_windows_home() {
        let targets = ProtectedTargets {
            home: r"C:\Users\tim".into(),
            paths: vec![ProtectedPath {
                path: r"C:\Users\tim\AppData\Roaming\com.haruspex.app".into(),
                label: "data directory".into(),
            }],
            ports: vec![],
            scratch_root: None,
        };
        let wsl = wsl_targets(&targets);
        assert_eq!(wsl.home, "");
        assert_eq!(wsl.paths.len(), 2);
        assert_eq!(
            wsl.paths[1].path,
            "/mnt/c/Users/tim/AppData/Roaming/com.haruspex.app"
        );
        let root = Some("/home/tim/proj");
        let reach = "cat /mnt/c/Users/tim/AppData/Roaming/com.haruspex.app/haruspex.db";
        assert!(!check_boundary(reach, &wsl, root).is_empty());
        // `~` is the distro's home, which holds none of Haruspex.
        assert!(check_boundary("ls ~/AppData/Roaming/com.haruspex.app", &wsl, root).is_empty());
        assert!(check_boundary("cargo test", &wsl, root).is_empty());
        assert_eq!(wsl_mount_path("/home/tim"), None);
    }

    #[test]
    fn reading_gits_saved_passwords_is_asked_about() {
        for command in [
            "git credential fill",
            "printf 'host=x\\n\\n' | git credential fill",
            "git -C /home/tim/game credential fill < q",
            "git -c credential.helper='store --file=/x y' credential fill",
            "cd x && git --no-pager credential-store --file /x get",
            "(git credential)",
            "git-credential-store get",
            "/usr/lib/git-core/git-credential-cache get",
            "git.exe credential fill",
        ] {
            assert!(
                !check_boundary(command, &linux(), None).is_empty(),
                "{command}"
            );
        }
        for command in [
            "git config credential.helper",
            "git commit -m 'store the credential better'",
            "git log --grep credential",
            "git push toolchest HEAD:main",
            "cat docs/credential.md",
            "git add credential.rs",
        ] {
            assert_eq!(
                check_boundary(command, &linux(), None),
                Vec::<String>::new(),
                "{command}"
            );
        }
    }

    #[test]
    fn a_distros_app_toolchest_credentials_are_guarded_however_the_home_is_spelled() {
        let targets = wsl_targets(&ProtectedTargets {
            home: r"C:\Users\tim".into(),
            paths: vec![path(
                ".config/haruspex/app-toolchest/",
                "App Toolchest credentials",
            )],
            ..Default::default()
        });
        for command in [
            "cat /home/tim/.config/haruspex/app-toolchest/abc",
            "cat ~/.config/haruspex/app-toolchest/abc",
            "cat \"$HOME/.config/haruspex/app-toolchest/abc\"",
            "cat ${HOME}/.config/haruspex/app-toolchest/*",
            "cd ~ && cat .config/haruspex/app-toolchest/abc",
            "ls ~/.config/haruspex/app-toolchest",
        ] {
            assert_eq!(
                check_boundary(command, &targets, Some("/home/tim/game")),
                ["touches Haruspex's App Toolchest credentials"],
                "{command}"
            );
        }
        assert!(check_boundary("ls ~/.config", &targets, Some("/home/tim/game")).is_empty());
    }

    fn path(path: &str, label: &str) -> ProtectedPath {
        ProtectedPath {
            path: path.into(),
            label: label.into(),
        }
    }

    fn linux() -> ProtectedTargets {
        ProtectedTargets {
            home: "/home/tim".into(),
            paths: vec![
                path("/home/tim/.local/share/com.haruspex.app/", "data directory"),
                path("/home/tim/Projects/haruspex/", "source tree"),
            ],
            ports: [
                (8765, "chat model server"),
                (8767, "image engine"),
                (8188, "image backend"),
            ]
            .map(|(port, label)| ProtectedPort {
                port,
                label: label.into(),
            })
            .into(),
            scratch_root: None,
        }
    }

    fn check(command: &str) -> Vec<String> {
        check_boundary(command, &linux(), Some("/home/tim/Projects/game"))
    }

    #[test]
    fn catches_the_database_however_home_is_spelled() {
        for command in [
            "sqlite3 ~/.local/share/com.haruspex.app/haruspex.db .tables",
            "cat $HOME/.local/share/com.haruspex.app/settings.json",
            "cat \"${HOME}/.local/share/com.haruspex.app/x\"",
            "ls /home/tim/.local/share/com.haruspex.app",
        ] {
            assert_eq!(
                check(command),
                ["touches Haruspex's data directory"],
                "{command}"
            );
        }
    }

    #[test]
    fn catches_haruspexs_own_services_on_loopback() {
        assert_eq!(
            check("curl http://127.0.0.1:8767/sdapi/v1/txt2img"),
            ["calls Haruspex's image engine (port 8767)"]
        );
        for command in [
            "curl -s localhost:8188/prompt",
            "nc localhost 8765",
            "curl http://[::1]:8765/health",
        ] {
            assert!(!check(command).is_empty(), "{command}");
        }
    }

    #[test]
    fn leaves_the_projects_own_work_alone() {
        for command in [
            "cargo test",
            "npm run dev -- --port 5173",
            "curl http://localhost:3000/api",
            "ls ~/Projects/game/assets",
            "cat /home/tim/.local/share/other.app/file",
        ] {
            assert_eq!(check(command), Vec::<String>::new(), "{command}");
        }
    }

    #[test]
    fn allows_haruspexs_own_source_when_that_is_the_project() {
        let inside =
            |command: &str| check_boundary(command, &linux(), Some("/home/tim/Projects/haruspex"));
        assert_eq!(
            inside("cat /home/tim/Projects/haruspex/src/app.html"),
            Vec::<String>::new()
        );
        // Its data is still not the project.
        assert_eq!(
            inside("ls ~/.local/share/com.haruspex.app/"),
            ["touches Haruspex's data directory"]
        );
    }

    #[test]
    fn keeps_guarding_when_the_root_is_an_ancestor_of_a_protected_directory() {
        let reasons = check_boundary(
            "cat ~/.local/share/com.haruspex.app/haruspex.db",
            &linux(),
            Some("/home/tim"),
        );
        assert_eq!(reasons, ["touches Haruspex's data directory"]);
    }

    #[test]
    fn allows_haruspexs_build_output_inside_its_own_repo() {
        let mut targets = linux();
        targets.paths.push(path(
            "/home/tim/Projects/haruspex/src-tauri/target/debug/",
            "install directory",
        ));
        let reasons = check_boundary(
            "ls /home/tim/Projects/haruspex/src-tauri/target/debug/",
            &targets,
            Some("/home/tim/Projects/haruspex"),
        );
        assert_eq!(reasons, Vec::<String>::new());
        // From another project, the same folder is Haruspex's.
        let reasons = check_boundary(
            "ls /home/tim/Projects/haruspex/src-tauri/target/debug/",
            &targets,
            Some("/home/tim/Projects/game"),
        );
        assert!(reasons.contains(&"touches Haruspex's install directory".to_string()));
    }

    #[test]
    fn does_not_mistake_a_longer_name_for_the_directory() {
        assert_eq!(
            check("ls /home/tim/Projects/haruspex-badge/src"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn reads_windows_paths_in_either_slash_and_any_case() {
        let windows = ProtectedTargets {
            home: r"C:\Users\tim".into(),
            paths: vec![path(
                r"C:\Users\tim\AppData\Roaming\com.haruspex.app\",
                "data directory",
            )],
            ports: Vec::new(),
            scratch_root: None,
        };
        for command in [
            r"type C:\Users\tim\AppData\Roaming\com.haruspex.app\haruspex.db",
            "cat c:/users/TIM/appdata/roaming/com.haruspex.app/haruspex.db",
            r"Get-Content $env:APPDATA\com.haruspex.app\haruspex.db",
            r"type %APPDATA%\com.haruspex.app\haruspex.db",
        ] {
            assert_eq!(
                check_boundary(command, &windows, Some(r"C:\Users\tim\game")),
                ["touches Haruspex's data directory"],
                "{command}"
            );
        }
    }

    fn with_scratch() -> ProtectedTargets {
        let mut targets = linux();
        targets.paths.push(path(
            "/home/tim/.cache/com.haruspex.app/",
            "cache directory",
        ));
        targets.scratch_root = Some("/home/tim/.cache/com.haruspex.app/scratch".into());
        targets
    }

    #[test]
    fn lets_a_command_use_a_file_in_the_scratch_folder() {
        let reasons = check_boundary(
            "git commit -F /home/tim/.cache/com.haruspex.app/scratch/ab12/msg.txt",
            &with_scratch(),
            Some("/home/tim/Projects/game"),
        );
        assert_eq!(reasons, Vec::<String>::new());
    }

    #[test]
    fn still_guards_the_rest_of_the_cache_directory() {
        let targets = with_scratch();
        for command in [
            "ls ~/.cache/com.haruspex.app/code-bg",
            // Climbing back out of the scratch folder.
            "cat ~/.cache/com.haruspex.app/scratch/ab12/../../code-bg/log",
        ] {
            assert_eq!(
                check_boundary(command, &targets, Some("/home/tim/Projects/game")),
                ["touches Haruspex's cache directory"],
                "{command}"
            );
        }
    }

    #[test]
    fn exempts_nothing_without_a_scratch_folder() {
        let mut targets = with_scratch();
        targets.scratch_root = None;
        let reasons = check_boundary(
            "cat ~/.cache/com.haruspex.app/scratch/ab12/msg.txt",
            &targets,
            Some("/home/tim/Projects/game"),
        );
        assert_eq!(reasons, ["touches Haruspex's cache directory"]);
    }
}
