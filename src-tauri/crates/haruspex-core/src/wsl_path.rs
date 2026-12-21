//! WSL2 share paths: parsing `\\wsl.localhost\<distro>\…`, and resolving a
//! file tool's path inside a WSL Code session's folder through that share,
//! checked as a Linux path.
//!
//! A leaf: core's file tools and the app's (`fs_tools`, `code_tools::wsl`)
//! all use it.

/// A distro name safe to pass to `wsl.exe -d` and to put in a share path.
/// WSL itself allows letters, digits, `.`, `-` and `_`.
pub fn valid_distro(d: &str) -> bool {
    !d.is_empty()
        && !d.starts_with(['.', '-'])
        && d.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Split a path on a distro's share — `\\wsl.localhost\Ubuntu\home\tim`,
/// `\\wsl$\Ubuntu\…` or the verbatim `\\?\UNC\wsl.localhost\…`, with either
/// slash — into the distro and the Linux path. `None` for anything else.
/// The Linux path is not canonical; `..` is left for `realpath`.
pub fn parse_wsl_unc(path: &str) -> Option<(String, String)> {
    let s = path.replace('/', "\\");
    let rest = s
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| s.strip_prefix(r"\\"))?;
    let (host, rest) = rest.split_once('\\')?;
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let (distro, tail) = rest.split_once('\\').unwrap_or((rest, ""));
    if !valid_distro(distro) {
        return None;
    }
    let tail: Vec<&str> = tail.split('\\').filter(|c| !c.is_empty()).collect();
    Some((distro.to_string(), format!("/{}", tail.join("/"))))
}

/// The share path of `linux` in `distro`: `\\wsl.localhost\Ubuntu\home\tim`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn share_path(distro: &str, linux: &str) -> std::path::PathBuf {
    let tail = linux.trim_start_matches('/').replace('/', "\\");
    std::path::PathBuf::from(format!(r"\\wsl.localhost\{distro}\{tail}"))
}

/// A WSL folder's key, as leases, notices and repo trust compare folders:
/// `wsl:<distro>:<linux path>`, without a trailing `/`.
pub fn wsl_key(distro: &str, linux: &str) -> String {
    let linux = linux.trim_end_matches('/');
    format!(
        "wsl:{distro}:{}",
        if linux.is_empty() { "/" } else { linux }
    )
}

/// [`wsl_key`] of a share path; None for anything else.
pub fn share_key(path: &std::path::Path) -> Option<String> {
    let (distro, linux) = parse_wsl_unc(&path.to_string_lossy())?;
    Some(wsl_key(&distro, &linux))
}

/// The folder a Code session works in, as this computer's file calls reach
/// it: a WSL session's Linux `root` as its distro's share, any other root as
/// it is. A WSL root must be an absolute Linux path in a valid distro.
pub fn session_folder(root: &str, wsl_distro: Option<&str>) -> Result<std::path::PathBuf, String> {
    match wsl_distro {
        None => Ok(std::path::PathBuf::from(root)),
        Some(d) if valid_distro(d) && root.starts_with('/') => Ok(share_path(d, root)),
        Some(d) => Err(format!("{root} is not a folder in the WSL distro {d}")),
    }
}

/// `path` is `dir` or inside it, comparing Linux paths by component.
pub fn linux_within(path: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches('/');
    dir.is_empty() || path == dir || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
}

/// `path` without `.` components or doubled slashes. `..` is refused before this.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn tidy_linux(path: &str) -> String {
    let parts: Vec<&str> = path
        .split('/')
        .filter(|c| !c.is_empty() && *c != ".")
        .collect();
    format!("/{}", parts.join("/"))
}

#[cfg_attr(not(windows), allow(dead_code))]
pub const ESCAPES: &str = "path escapes working directory";

/// Resolve a file tool's path inside a WSL session's `root` (a canonical
/// Linux path in `distro`) to the share path to read or write. `rel` may be
/// relative to the root, an absolute Linux path inside it, or a share path
/// of the same distro; `..`, a Windows path and anything outside the root
/// are refused. A path through a symlink is resolved inside the distro and
/// must still land inside the root.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn resolve_in_share(distro: &str, root: &str, rel: &str) -> Result<std::path::PathBuf, String> {
    resolve_in_share_with(distro, root, rel, probe_share, realpath_lenient)
}

/// [`resolve_in_share`] with no limit on where the path leads, for a tool
/// call let out of its folder (`path_util::with_folder_unconfined`): a
/// relative `rel` is taken from `root`, `..` is worked out by name, and the
/// result may be anywhere in the distro. A Windows path is still refused.
pub fn resolve_in_distro(
    distro: &str,
    root: &str,
    rel: &str,
) -> Result<std::path::PathBuf, String> {
    let linux = match parse_wsl_unc(rel) {
        Some((d, p)) if d.eq_ignore_ascii_case(distro) => p,
        Some(_) => return Err(ESCAPES.to_string()),
        None if (rel.len() >= 2 && rel.as_bytes()[1] == b':') || rel.starts_with(r"\\") => {
            return Err(ESCAPES.to_string())
        }
        None => {
            let rel = rel.replace('\\', "/");
            if rel.starts_with('/') {
                rel
            } else {
                format!("{root}/{rel}")
            }
        }
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in linux.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    resolve_in_share(distro, "/", &format!("/{}", parts.join("/")))
}

/// What a share path is, as [`resolve_in_share`] needs to know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// Not there: nothing below it can be a symlink.
    Missing,
    /// A file or folder that is not a symlink.
    Plain,
    /// A symlink, or something that couldn't be read.
    Unsure,
}

fn probe_share(share: &std::path::Path) -> Entry {
    match std::fs::symlink_metadata(share) {
        Ok(m) if !m.file_type().is_symlink() => Entry::Plain,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Entry::Missing,
        _ => Entry::Unsure,
    }
}

/// [`resolve_in_share`] with the file probe and `realpath` passed in.
///
/// Every component below the root is probed, nearest first, and not just
/// the last one: a symlinked folder on the way out of the root (`root/link
/// -> /etc`, `rel` = `link/passwd`) must be resolved even if the share
/// would follow it and report the file it leads to as a plain one.
fn resolve_in_share_with(
    distro: &str,
    root: &str,
    rel: &str,
    probe: impl Fn(&std::path::Path) -> Entry,
    realpath: impl Fn(&str, &str) -> Result<String, String>,
) -> Result<std::path::PathBuf, String> {
    let linux = lexical_in_share(distro, root, rel)?;
    let base = root.trim_end_matches('/');
    let mut cur = base.to_string();
    for part in linux[base.len()..].split('/').filter(|c| !c.is_empty()) {
        cur.push('/');
        cur.push_str(part);
        match probe(&share_path(distro, &cur)) {
            Entry::Plain => continue,
            // A new file or folder to write: no symlink below it.
            Entry::Missing => break,
            Entry::Unsure => {
                let real = realpath(distro, &linux)?;
                if !linux_within(&real, root) {
                    return Err(ESCAPES.to_string());
                }
                return Ok(share_path(distro, &real));
            }
        }
    }
    Ok(share_path(distro, &linux))
}

/// The Linux path `rel` names in `root`, tidied, before any symlink is
/// looked at; [`ESCAPES`] for `..`, a Windows path, another distro's share
/// or anything outside the root.
fn lexical_in_share(distro: &str, root: &str, rel: &str) -> Result<String, String> {
    if rel.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(ESCAPES.to_string());
    }
    let linux = if rel.is_empty() || rel == "." {
        root.to_string()
    } else if let Some((d, p)) = parse_wsl_unc(rel) {
        if !d.eq_ignore_ascii_case(distro) {
            return Err(ESCAPES.to_string());
        }
        p
    } else if (rel.len() >= 2 && rel.as_bytes()[1] == b':') || rel.starts_with(r"\\") {
        // C:\…, or another share: not in this distro.
        return Err(ESCAPES.to_string());
    } else {
        let rel = rel.replace('\\', "/");
        if rel.starts_with('/') {
            rel
        } else {
            format!("{root}/{rel}")
        }
    };
    let linux = tidy_linux(&linux);
    if !linux_within(&linux, root) {
        return Err(ESCAPES.to_string());
    }
    Ok(linux)
}

/// `realpath -m` inside `distro`: symlinks resolved, missing components
/// allowed. Blocking.
#[cfg_attr(not(windows), allow(dead_code))]
fn realpath_lenient(distro: &str, linux: &str) -> Result<String, String> {
    let mut cmd = std::process::Command::new("wsl.exe");
    cmd.args(["-d", distro, "--exec", "realpath", "-m", "--", linux])
        .env("WSL_UTF8", "1")
        .stdin(std::process::Stdio::null());
    crate::no_window::apply(&mut cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("Couldn't run wsl.exe: {e}"))?;
    let real = String::from_utf8_lossy(&out.stdout)
        .trim_end_matches('\n')
        .to_string();
    if !out.status.success() || !real.starts_with('/') {
        return Err(format!(
            "Couldn't resolve {linux} in {distro}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(real)
}

/// `path` with a final symlink followed, when it is on a WSL distro's share:
/// Windows can't read through a Linux symlink there, so a repo whose
/// `CLAUDE.md` links to its `AGENTS.md`, or whose `.claude/skills` links to
/// `.agents/skills`, would look empty. Asks the distro's `realpath` only
/// for a symlink; anything else, or a path it can't resolve, comes back as
/// it is. Blocking.
pub fn follow_share_link(path: &std::path::Path) -> std::path::PathBuf {
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    if !is_link {
        return path.to_path_buf();
    }
    let Some((distro, linux)) = parse_wsl_unc(&path.to_string_lossy()) else {
        return path.to_path_buf();
    };
    match realpath_lenient(&distro, &linux) {
        Ok(real) => share_path(&distro, &real),
        Err(e) => {
            log::warn!("Couldn't follow {linux} in {distro}: {e}");
            path.to_path_buf()
        }
    }
}

/// A resolved share path as the model should see it: relative to the root,
/// with `/`. None when `resolved` isn't on the share of `workdir`.
pub fn share_display(workdir: &std::path::Path, resolved: &std::path::Path) -> Option<String> {
    let (d1, root) = parse_wsl_unc(&workdir.to_string_lossy())?;
    let (d2, path) = parse_wsl_unc(&resolved.to_string_lossy())?;
    if !d1.eq_ignore_ascii_case(&d2) || !linux_within(&path, &root) {
        return None;
    }
    let rel = path[root.trim_end_matches('/').len()..].trim_start_matches('/');
    Some(if rel.is_empty() {
        ".".to_string()
    } else {
        rel.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    const ROOT: &str = "/home/tim/proj";

    fn share(linux: &str) -> PathBuf {
        share_path("Ubuntu", linux)
    }

    /// A fake distro: Linux paths that are symlinks, with what `realpath`
    /// gives for them, and paths that are there. Anything else is missing.
    struct Distro {
        plain: Vec<&'static str>,
        links: HashMap<&'static str, &'static str>,
        asked: RefCell<Vec<String>>,
    }

    impl Distro {
        fn new(plain: &[&'static str], links: &[(&'static str, &'static str)]) -> Self {
            Distro {
                plain: plain.to_vec(),
                links: links.iter().copied().collect(),
                asked: RefCell::new(Vec::new()),
            }
        }

        fn resolve(&self, rel: &str) -> Result<PathBuf, String> {
            resolve_in_share_with(
                "Ubuntu",
                ROOT,
                rel,
                |p: &Path| {
                    let (_, linux) = parse_wsl_unc(&p.to_string_lossy()).unwrap();
                    if self.links.contains_key(linux.as_str()) {
                        Entry::Unsure
                    } else if self.plain.contains(&linux.as_str()) {
                        Entry::Plain
                    } else {
                        Entry::Missing
                    }
                },
                |d: &str, linux: &str| {
                    assert_eq!(d, "Ubuntu");
                    self.asked.borrow_mut().push(linux.to_string());
                    // `realpath -m`: swap the first symlinked prefix.
                    for (link, target) in &self.links {
                        if let Some(rest) = linux.strip_prefix(link) {
                            if rest.is_empty() || rest.starts_with('/') {
                                return Ok(format!("{target}{rest}"));
                            }
                        }
                    }
                    Ok(linux.to_string())
                },
            )
        }
    }

    #[test]
    fn a_path_leaving_the_root_is_refused_before_any_file_is_touched() {
        let fs = Distro::new(&[], &[]);
        for rel in [
            "..",
            "../x",
            "src/../../x",
            r"src\..\..\x",
            "src/..",
            "/home/tim/other/x",
            "/home/tim/projects/x",
            "/home/tim",
            "/etc/passwd",
            "/",
            r"C:\Users\tim\x",
            "c:/x",
            "C:",
            r"\\server\share\x",
            r"\\?\C:\x",
            r"\\.\pipe\x",
            r"\\wsl.localhost\Debian\home\tim\proj\x",
            r"\\?\UNC\wsl.localhost\Debian\home\tim\proj\x",
            "//wsl.localhost/Debian/home/tim/proj/x",
            r"\\wsl$\Ubuntu\etc\passwd",
            r"\\wsl.localhost\Ubuntu\home\tim\projx",
            r"\\wsl.localhost\-d\home\tim\proj",
        ] {
            assert_eq!(fs.resolve(rel), Err(ESCAPES.to_string()), "{rel}");
        }
        assert!(fs.asked.borrow().is_empty());
    }

    #[test]
    fn a_path_inside_the_root_maps_to_its_share_path() {
        let fs = Distro::new(&["/home/tim/proj/src"], &[]);
        let ok = |rel: &str, linux: &str| assert_eq!(fs.resolve(rel), Ok(share(linux)), "{rel}");
        ok("", ROOT);
        ok(".", ROOT);
        ok("./", ROOT);
        ok("src/a.ts", "/home/tim/proj/src/a.ts");
        ok(r"src\a.ts", "/home/tim/proj/src/a.ts");
        ok("./src//./a.ts", "/home/tim/proj/src/a.ts");
        ok("/home/tim/proj/src/a.ts", "/home/tim/proj/src/a.ts");
        ok("/home/tim/proj", ROOT);
        ok("/home/tim/proj/", ROOT);
        ok(
            r"\\wsl.localhost\Ubuntu\home\tim\proj\src\a.ts",
            "/home/tim/proj/src/a.ts",
        );
        ok(r"\\WSL$\ubuntu\home\tim\proj\a", "/home/tim/proj/a");
        ok(
            r"\\?\UNC\wsl.localhost\Ubuntu\home\tim\proj\a",
            "/home/tim/proj/a",
        );
        ok("//wsl.localhost/Ubuntu/home/tim/proj/a", "/home/tim/proj/a");
        // `..` inside a name is just a name.
        ok("a..b/...", "/home/tim/proj/a..b/...");
        // No symlink on the way: realpath is never asked.
        assert!(fs.asked.borrow().is_empty());
    }

    #[test]
    fn a_root_of_slash_takes_any_linux_path() {
        let fs = |rel: &str| {
            resolve_in_share_with(
                "Ubuntu",
                "/",
                rel,
                |_: &Path| Entry::Missing,
                |_: &str, _: &str| unreachable!(),
            )
        };
        assert_eq!(fs("etc/hosts"), Ok(share("/etc/hosts")));
        assert_eq!(fs("/etc/hosts"), Ok(share("/etc/hosts")));
        assert_eq!(fs("../etc"), Err(ESCAPES.to_string()));
    }

    #[test]
    fn a_symlink_leading_outside_the_root_is_refused() {
        let fs = Distro::new(
            &["/home/tim/proj/src"],
            &[
                ("/home/tim/proj/etc", "/etc"),
                ("/home/tim/proj/src/key", "/home/tim/.ssh/id_ed25519"),
                ("/home/tim/proj/sibling", "/home/tim/projects"),
            ],
        );
        for rel in [
            "etc",
            "etc/passwd",
            "etc/new-file",
            "src/key",
            "/home/tim/proj/etc/passwd",
            r"\\wsl.localhost\Ubuntu\home\tim\proj\etc\passwd",
            "sibling/x",
        ] {
            assert_eq!(fs.resolve(rel), Err(ESCAPES.to_string()), "{rel}");
        }
    }

    #[test]
    fn a_symlink_staying_inside_the_root_resolves_to_its_target() {
        let fs = Distro::new(
            &["/home/tim/proj/docs", "/home/tim/proj/src"],
            &[
                ("/home/tim/proj/CLAUDE.md", "/home/tim/proj/AGENTS.md"),
                ("/home/tim/proj/lib", "/home/tim/proj/src"),
            ],
        );
        assert_eq!(
            fs.resolve("CLAUDE.md"),
            Ok(share("/home/tim/proj/AGENTS.md"))
        );
        assert_eq!(fs.resolve("lib/a.ts"), Ok(share("/home/tim/proj/src/a.ts")));
        assert_eq!(
            fs.resolve("docs/a.md"),
            Ok(share("/home/tim/proj/docs/a.md"))
        );
    }

    #[test]
    fn a_folder_on_the_way_is_checked_even_when_the_file_looks_plain() {
        // A share that follows `etc` and reports `etc/passwd` as a plain
        // file must not let it through: `etc` itself is probed first.
        let fs = Distro::new(
            &["/home/tim/proj/etc/passwd"],
            &[("/home/tim/proj/etc", "/etc")],
        );
        assert_eq!(fs.resolve("etc/passwd"), Err(ESCAPES.to_string()));
        assert_eq!(fs.asked.borrow().as_slice(), ["/home/tim/proj/etc/passwd"]);
    }

    #[test]
    fn a_realpath_that_fails_is_an_error_not_a_pass() {
        let r = resolve_in_share_with(
            "Ubuntu",
            ROOT,
            "link/x",
            |_: &Path| Entry::Unsure,
            |_: &str, _: &str| Err("Couldn't resolve".to_string()),
        );
        assert_eq!(r, Err("Couldn't resolve".to_string()));
    }

    #[test]
    fn share_paths_are_parsed_in_every_spelling() {
        let p = |s: &str| parse_wsl_unc(s);
        let ub = |l: &str| Some(("Ubuntu".to_string(), l.to_string()));
        assert_eq!(p(r"\\wsl.localhost\Ubuntu\home\tim"), ub("/home/tim"));
        assert_eq!(p(r"\\wsl$\Ubuntu\home\tim"), ub("/home/tim"));
        assert_eq!(p(r"\\WSL.LOCALHOST\Ubuntu\home"), ub("/home"));
        assert_eq!(p(r"\\?\UNC\wsl.localhost\Ubuntu\home\tim"), ub("/home/tim"));
        assert_eq!(p("//wsl.localhost/Ubuntu/home/tim/"), ub("/home/tim"));
        assert_eq!(p(r"\\wsl.localhost\Ubuntu"), ub("/"));
        assert_eq!(p(r"\\wsl.localhost\Ubuntu\"), ub("/"));
        assert_eq!(p(r"\\wsl.localhost\Ubuntu\\a\\b"), ub("/a/b"));
        // `..` is kept for realpath; resolve_in_share refuses it first.
        assert_eq!(p(r"\\wsl.localhost\Ubuntu\a\..\b"), ub("/a/../b"));
        assert_eq!(
            p(r"\\wsl.localhost\Ubuntu-24.04\x"),
            Some(("Ubuntu-24.04".to_string(), "/x".to_string()))
        );
        for not in [
            r"C:\Users\tim",
            r"\\server\share\x",
            r"\\wsl.localhost",
            r"\\wsl.localhost\",
            r"\\wsl.localhost\..\x",
            r"\\wsl.localhost\-d\x",
            r"\\wsl.localhost\a b\x",
            r"\\?\C:\x",
            "/home/tim",
            "relative",
            "",
        ] {
            assert_eq!(p(not), None, "{not}");
        }
    }

    #[test]
    fn linux_within_compares_by_component() {
        assert!(linux_within("/a/b", "/a"));
        assert!(linux_within("/a", "/a"));
        assert!(linux_within("/a", "/a/"));
        assert!(linux_within("/a/b", "/a/"));
        assert!(!linux_within("/ab", "/a"));
        assert!(!linux_within("/a", "/a/b"));
        assert!(!linux_within("/", "/a"));
        assert!(linux_within("/anything", "/"));
        assert!(linux_within("/", "/"));
    }

    #[test]
    fn tidy_linux_drops_dots_and_doubled_slashes() {
        assert_eq!(tidy_linux("/home//tim/./proj/"), "/home/tim/proj");
        assert_eq!(tidy_linux("/"), "/");
        assert_eq!(tidy_linux(""), "/");
        assert_eq!(tidy_linux("."), "/");
        assert_eq!(tidy_linux("a/b"), "/a/b");
        assert_eq!(tidy_linux("/a/.../b"), "/a/.../b");
    }

    #[test]
    fn share_paths_and_display_paths_map_both_ways() {
        assert_eq!(
            share_path("Ubuntu", "/home/tim/a b"),
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\tim\a b")
        );
        let root = Path::new(r"\\wsl.localhost\Ubuntu\home\tim\proj");
        let d = |p: &str| share_display(root, Path::new(p));
        assert_eq!(
            d(r"\\wsl.localhost\Ubuntu\home\tim\proj\src\a.ts").as_deref(),
            Some("src/a.ts")
        );
        assert_eq!(
            d(r"\\wsl.localhost\Ubuntu\home\tim\proj").as_deref(),
            Some(".")
        );
        assert_eq!(d(r"\\wsl$\ubuntu\home\tim\proj\a").as_deref(), Some("a"));
        assert_eq!(d(r"\\wsl.localhost\Ubuntu\home\tim\projx"), None);
        assert_eq!(d(r"\\wsl.localhost\Debian\home\tim\proj\a"), None);
        assert_eq!(d(r"C:\home\tim\proj\a"), None);
    }

    #[test]
    fn keys_and_session_folders() {
        assert_eq!(wsl_key("Ubuntu", "/home/tim/"), "wsl:Ubuntu:/home/tim");
        assert_eq!(wsl_key("Ubuntu", "/"), "wsl:Ubuntu:/");
        assert_eq!(
            share_key(Path::new(r"\\wsl$\Ubuntu\home\tim\")).as_deref(),
            Some("wsl:Ubuntu:/home/tim")
        );
        assert_eq!(share_key(Path::new("/home/tim")), None);
        assert_eq!(
            session_folder("/home/tim", Some("Ubuntu")),
            Ok(share("/home/tim"))
        );
        assert_eq!(session_folder("/x", None), Ok(PathBuf::from("/x")));
        assert!(session_folder("home/tim", Some("Ubuntu")).is_err());
        assert!(session_folder("/x", Some("-d")).is_err());
    }

    #[test]
    fn distro_names_are_checked() {
        assert!(valid_distro("Ubuntu-24.04"));
        assert!(valid_distro("my_distro"));
        assert!(!valid_distro(""));
        assert!(!valid_distro("-d"));
        assert!(!valid_distro(".."));
        assert!(!valid_distro("a b"));
        assert!(!valid_distro("a\\b"));
        assert!(!valid_distro("a;b"));
        assert!(!valid_distro("a/b"));
    }
}
