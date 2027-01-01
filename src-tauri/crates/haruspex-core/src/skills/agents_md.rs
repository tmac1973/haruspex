//! Writing a project's `AGENTS.md` (`/init`), and finding the project a folder
//! is in. Two steps, as for a skill (`write`): `draft` says where it goes and
//! what is there now, and `save` writes the text the user approved.

use std::fs;
use std::path::{Path, PathBuf};

/// The most a turn carries from a project's instructions.
pub const MAX_BYTES: usize = 16 * 1024;

/// The project `cwd` is in: the nearest ancestor (or `cwd` itself) holding a
/// `.git` entry. Outside any repo, the nearest folder with its own `AGENTS.md`
/// or `CLAUDE.md`, below the home folder: a project of plain files has
/// instructions too, but a shell sitting in `~` doesn't treat the home
/// directory's skills as a project's.
pub fn find_project_root(cwd: &Path) -> Option<PathBuf> {
    project_root_in(cwd, crate::host_util::home_dir().as_deref())
}

/// Where `/init` writes for a shell in `cwd`: its project, or outside one the
/// folder itself, unless that is the home folder or above it.
pub fn instructions_root(cwd: &Path) -> Option<PathBuf> {
    let home = crate::host_util::home_dir();
    project_root_in(cwd, home.as_deref())
        .or_else(|| below_home(cwd, cwd, home.as_deref()).then(|| cwd.to_path_buf()))
}

fn project_root_in(cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(repo) = cwd.ancestors().find(|dir| dir.join(".git").exists()) {
        return Some(repo.to_path_buf());
    }
    cwd.ancestors()
        .take_while(|dir| below_home(dir, cwd, home))
        .find(|dir| {
            ["AGENTS.md", "CLAUDE.md"]
                .iter()
                .any(|f| dir.join(f).is_file())
        })
        .map(Path::to_path_buf)
}

/// Whether `dir` is inside the home folder, or anywhere but the home folder
/// and its parents. With no home folder known, only `cwd` itself counts.
fn below_home(dir: &Path, cwd: &Path, home: Option<&Path>) -> bool {
    match home {
        Some(home) => !home.starts_with(dir),
        None => dir == cwd,
    }
}

/// Where `/init` writes, and what is there now.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentsMdDraft {
    pub path: PathBuf,
    /// The file as it is now; None when there isn't one.
    pub current: Option<String>,
}

/// The `AGENTS.md` at the root of the project `cwd` is in: its repo, or
/// outside one the folder itself (see `instructions_root`).
fn target(cwd: &Path) -> Result<PathBuf, String> {
    instructions_root(cwd)
        .map(|root| root.join("AGENTS.md"))
        .ok_or_else(|| "this is the home folder; AGENTS.md goes in a project's folder".into())
}

pub fn draft(cwd: &Path) -> Result<AgentsMdDraft, String> {
    let path = target(cwd)?;
    let current = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    Ok(AgentsMdDraft { path, current })
}

/// Write `text` as the repo's `AGENTS.md`. Text over the cap is refused, since
/// a turn would only read part of it.
pub fn save(cwd: &Path, text: &str) -> Result<PathBuf, String> {
    if text.trim().is_empty() {
        return Err("AGENTS.md is empty".into());
    }
    if text.len() > MAX_BYTES {
        return Err(format!(
            "AGENTS.md is {} KB; turns read only the first {} KB, so shorten it",
            text.len().div_ceil(1024),
            MAX_BYTES / 1024
        ));
    }
    let path = target(cwd)?;
    crate::file_util::write_atomic(&path, text.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn finds_the_repo_root_from_a_subfolder() {
        let base = temp_dir("root");
        fs::create_dir_all(base.join("repo/.git")).unwrap();
        fs::create_dir_all(base.join("repo/src/deep")).unwrap();
        assert_eq!(
            find_project_root(&base.join("repo/src/deep")),
            Some(base.join("repo"))
        );
        // A worktree's .git is a file, not a folder.
        fs::create_dir_all(base.join("wt/src")).unwrap();
        fs::write(base.join("wt/.git"), "gitdir: elsewhere").unwrap();
        assert_eq!(
            find_project_root(&base.join("wt/src")),
            Some(base.join("wt"))
        );
        fs::create_dir_all(base.join("plain")).unwrap();
        assert_eq!(find_project_root(&base.join("plain")), None);
    }

    #[test]
    fn a_folder_of_plain_files_is_a_project_once_it_has_instructions() {
        let home = temp_dir("plain_home");
        let project = home.join("songs/examples");
        fs::create_dir_all(&project).unwrap();
        assert_eq!(project_root_in(&project, Some(home.as_path())), None);
        fs::write(home.join("songs/AGENTS.md"), "rules").unwrap();
        assert_eq!(
            project_root_in(&project, Some(home.as_path())),
            Some(home.join("songs"))
        );
        // The home folder's own file doesn't make every folder in it a project.
        fs::write(home.join("CLAUDE.md"), "mine").unwrap();
        fs::create_dir_all(home.join("other")).unwrap();
        assert_eq!(
            project_root_in(&home.join("other"), Some(home.as_path())),
            None
        );
        assert_eq!(project_root_in(&home, Some(home.as_path())), None);
    }

    #[test]
    fn without_a_home_folder_only_the_folder_itself_counts() {
        let base = temp_dir("plain_nohome");
        fs::create_dir_all(base.join("a/b")).unwrap();
        fs::write(base.join("a/AGENTS.md"), "rules").unwrap();
        assert_eq!(project_root_in(&base.join("a/b"), None), None);
        assert_eq!(project_root_in(&base.join("a"), None), Some(base.join("a")));
    }

    #[test]
    fn drafts_and_saves_the_root_file_from_a_subfolder() {
        let base = temp_dir("write");
        fs::create_dir_all(base.join(".git")).unwrap();
        fs::create_dir_all(base.join("src/deep")).unwrap();
        let cwd = base.join("src/deep");
        let d = draft(&cwd).unwrap();
        assert_eq!(d.path, base.join("AGENTS.md"));
        assert_eq!(d.current, None);
        save(&cwd, "# Build\n").unwrap();
        assert_eq!(draft(&cwd).unwrap().current.as_deref(), Some("# Build\n"));
        assert!(!base.join(".AGENTS.md.tmp").exists());
    }

    #[test]
    fn writes_in_a_folder_that_is_not_a_repo() {
        let base = temp_dir("write_plain");
        let d = draft(&base).unwrap();
        assert_eq!(d.path, base.join("AGENTS.md"));
        save(&base, "# Songs\n").unwrap();
        // Saved, it makes the folder a project, found from below too.
        fs::create_dir_all(base.join("examples")).unwrap();
        assert_eq!(
            draft(&base.join("examples")).unwrap().current.as_deref(),
            Some("# Songs\n")
        );
    }

    #[test]
    fn refuses_to_write_past_the_cap() {
        let base = temp_dir("write_refused");
        fs::create_dir_all(base.join(".git")).unwrap();
        assert!(save(&base, " ").unwrap_err().contains("empty"));
        let long = "x".repeat(MAX_BYTES + 1);
        assert!(save(&base, &long).unwrap_err().contains("shorten it"));
        assert!(!base.join("AGENTS.md").exists());
    }
}
