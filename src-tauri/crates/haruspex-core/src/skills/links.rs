//! Links that lead out of a repository.
//!
//! On a server with users, one account reads and writes every user's files.
//! A link in a repository could name another user's file, or one of the
//! server's, so there only what stays in the repository counts.

use std::path::Path;

/// Where a repository keeps what a turn reads.
const INSTRUCTIONS: [&str; 4] = ["AGENTS.md", "CLAUDE.md", ".agents/skills", ".claude/skills"];

/// Whether `path` is inside `folder` with every link followed. A path that
/// isn't there yet goes by the nearest folder that is; a link to nothing may
/// lead anywhere, so it isn't inside.
pub fn stays_in(folder: &Path, path: &Path) -> bool {
    let Ok(folder) = folder.canonicalize() else {
        return false;
    };
    for at in path.ancestors() {
        if let Ok(real) = at.canonicalize() {
            return real.starts_with(&folder);
        }
        if at.symlink_metadata().is_ok() {
            return false;
        }
    }
    false
}

/// Whether the instructions and skills `dir` has, in the repository at
/// `root`, all stay in that repository.
pub fn instructions_stay_in(root: &Path, dir: &Path) -> bool {
    INSTRUCTIONS
        .iter()
        .all(|name| stays_in(root, &dir.join(name)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_path_is_inside_only_with_its_links_followed() {
        let base = temp_dir("links_inside");
        let repo = base.join("repo");
        fs::create_dir_all(repo.join("docs")).unwrap();
        fs::write(repo.join("docs/rules.md"), "x").unwrap();
        fs::write(base.join("other.md"), "x").unwrap();
        symlink("docs/rules.md", repo.join("near.md")).unwrap();
        symlink("../other.md", repo.join("far.md")).unwrap();
        symlink("../gone.md", repo.join("nothing.md")).unwrap();
        symlink("..", repo.join("up")).unwrap();
        for (path, inside) in [
            ("docs/rules.md", true),
            ("near.md", true),
            ("not/there/yet.md", true),
            ("far.md", false),
            ("nothing.md", false),
            ("up/new.md", false),
        ] {
            assert_eq!(stays_in(&repo, &repo.join(path)), inside, "{path}");
        }
        assert!(!stays_in(&base.join("gone"), &base.join("gone/x")));
    }

    #[test]
    fn a_subfolders_instructions_may_link_to_the_repositorys() {
        let base = temp_dir("links_repo");
        let (repo, sub) = (base.join("repo"), base.join("repo/app"));
        fs::create_dir_all(&sub).unwrap();
        fs::write(repo.join("AGENTS.md"), "x").unwrap();
        symlink("../AGENTS.md", sub.join("AGENTS.md")).unwrap();
        assert!(instructions_stay_in(&repo, &repo));
        assert!(instructions_stay_in(&repo, &sub));
        symlink("..", repo.join(".agents")).unwrap();
        assert!(!instructions_stay_in(&repo, &repo));
    }
}
