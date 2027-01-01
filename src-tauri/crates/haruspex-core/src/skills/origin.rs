//! Which repo a folder holds, by its `origin` remote, so trust given to one
//! repo doesn't pass to another cloned into the same path later.
//!
//! Read straight from git's config file rather than by running `git`: this is
//! asked on every Shell turn, and the answer is one line of a small file.

use std::fs;
use std::path::{Path, PathBuf};

/// The `origin` URL of the repo at `root`, or None when it has none (or the
/// config can't be read).
pub fn origin_url(root: &Path) -> Option<String> {
    let config = fs::read_to_string(common_dir(root)?.join("config")).ok()?;
    origin_in(&config)
}

/// Whether two `origin`s are one address, whoever signs in there: a browser
/// is given one without its password or token (`without_credentials`), so an
/// answer given in a page is recorded without them. `address` in
/// `src/lib/skills/project.ts` is the window's half of this.
pub fn same_address(a: Option<&str>, b: Option<&str>) -> bool {
    a.map(address) == b.map(address)
}

/// `url` as its scheme and what follows the sign-in.
fn address(url: &str) -> (&str, &str) {
    match split_sign_in(url) {
        Some((scheme, _, rest)) => (scheme, rest),
        None => url.split_once("://").unwrap_or(("", url)),
    }
}

/// `url` without a name, password or token in it. An `ssh://` user is part of
/// the address, and not a secret.
pub fn without_credentials(url: &str) -> String {
    let Some((scheme, who, rest)) = split_sign_in(url) else {
        return url.to_string();
    };
    match who.split(':').next() {
        Some(name) if scheme.eq_ignore_ascii_case("ssh") => format!("{scheme}://{name}@{rest}"),
        _ => format!("{scheme}://{rest}"),
    }
}

/// A `scheme://who@host/path` as its scheme, who signs in, and the rest; None
/// for a URL with nobody in it, or an address of another form.
fn split_sign_in(url: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let at = rest[..end].rfind('@')?;
    Some((scheme, &rest[..at], &rest[at + 1..]))
}

/// The folder holding the repo's shared config. `.git` is that folder in a
/// plain checkout; in a worktree or submodule it is a file pointing at the
/// worktree's own git dir, whose `commondir` points back at the shared one.
fn common_dir(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let pointer = fs::read_to_string(&dot_git).ok()?;
    let git_dir = root.join(pointer.trim().strip_prefix("gitdir:")?.trim());
    match fs::read_to_string(git_dir.join("commondir")) {
        Ok(common) => Some(git_dir.join(common.trim())),
        Err(_) => Some(git_dir),
    }
}

/// `url` under `[remote "origin"]`. Section and key names are
/// case-insensitive in git; the subsection name is not.
fn origin_in(config: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[') {
            let header = header.trim_end_matches(']').trim();
            in_origin = match header.split_once(char::is_whitespace) {
                Some((section, sub)) => {
                    section.eq_ignore_ascii_case("remote") && sub.trim() == "\"origin\""
                }
                None => false,
            };
            continue;
        }
        if !in_origin {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim().eq_ignore_ascii_case("url") {
                let url = value.trim().trim_matches('"');
                return (!url.is_empty()).then(|| url.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn reads_the_origin_url_and_nothing_else() {
        let config = "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = up\n\
                      [Remote \"origin\"]\n\tfetch = +refs/heads/*\n\tURL = git@github.com:a/b.git\n";
        assert_eq!(origin_in(config).as_deref(), Some("git@github.com:a/b.git"));
        assert_eq!(origin_in("[remote \"upstream\"]\n\turl = up\n"), None);
        assert_eq!(origin_in(""), None);
    }

    #[test]
    fn a_browser_never_gets_an_origins_password() {
        for (url, shown) in [
            (
                "https://tok@github.com/a/b.git",
                "https://github.com/a/b.git",
            ),
            ("https://me:p@ss@h:8443/a@b", "https://h:8443/a@b"),
            ("ssh://git:pw@h/a.git", "ssh://git@h/a.git"),
            ("git@github.com:a/b.git", "git@github.com:a/b.git"),
            ("https://github.com/a/b.git", "https://github.com/a/b.git"),
            ("/srv/git/a.git", "/srv/git/a.git"),
        ] {
            assert_eq!(without_credentials(url), shown);
            // What the page was given is still the repo's.
            assert!(same_address(Some(url), Some(shown)), "{url}");
        }
    }

    #[test]
    fn an_address_is_the_same_only_by_what_follows_the_sign_in() {
        let same = |a, b| same_address(Some(a), Some(b));
        assert!(same("https://old@h/r.git", "https://me:new@h/r.git"));
        for other in [
            "https://h/other.git",
            "https://elsewhere/r.git",
            "http://h/r.git",
            "git@h:r.git",
            // The `@` is in the path: nobody signs in here.
            "https://evil/@h/r.git",
        ] {
            assert!(!same("https://tok@h/r.git", other), "{other}");
        }
        assert!(same_address(None, None));
        assert!(!same_address(None, Some("https://h/r.git")));
    }

    #[test]
    fn finds_the_config_in_a_checkout_and_in_a_worktree() {
        let base = temp_dir("dirs");
        let main = base.join("main");
        fs::create_dir_all(main.join(".git/worktrees/wt")).unwrap();
        fs::write(
            main.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://example.com/r.git\n",
        )
        .unwrap();
        assert_eq!(
            origin_url(&main).as_deref(),
            Some("https://example.com/r.git")
        );

        let wt = base.join("wt");
        fs::create_dir_all(&wt).unwrap();
        fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", main.join(".git/worktrees/wt").display()),
        )
        .unwrap();
        fs::write(main.join(".git/worktrees/wt/commondir"), "../..\n").unwrap();
        assert_eq!(
            origin_url(&wt).as_deref(),
            Some("https://example.com/r.git")
        );

        assert_eq!(origin_url(&base.join("nowhere")), None);
    }
}
