//! A new project for a Code session: a folder in the user's projects folder
//! (`codeProjectsFolder`) with an empty git repository in it.
//!
//! The folder is made exclusively, so one that is there is never reused, and
//! only a folder made here is ever removed again.

use haruspex_core::services::host_folders::check_folder_name;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::git::{self, Place, GIT_TIMEOUT};
use crate::command_run::wsl::resolve_location;

/// The branch a new project starts on.
const INIT: &[&str] = &["init", "-q", "-b", "main"];

const NO_GIT: &str = "Git isn't installed, so the new project has no repository.";

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeProjectCreateArgs {
    /// The projects folder.
    pub parent: String,
    /// Windows: the WSL distro `parent` is in; none for This PC.
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
    /// The project's name: one folder name, not a path.
    pub name: String,
}

/// The project `code_project_create` made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeProjectMade {
    pub wsl_distro: Option<String>,
    pub root: String,
    /// What the user should know: it has no repository, say.
    pub notice: Option<String>,
}

/// Make the project `args` names.
pub async fn create(args: &CodeProjectCreateArgs) -> Result<CodeProjectMade, String> {
    let name = check_folder_name(&args.name)?;
    if args.parent.trim().is_empty() {
        return Err("Choose a projects folder first.".to_string());
    }
    let location = resolve_location(args.wsl_distro.as_deref(), &args.parent).await?;
    let place = Place::new(location.wsl_distro.clone());
    let parent = match &place {
        Place::Host => host_folder(&location.root)?,
        Place::Wsl(_) => location.root,
    };
    let git = place.available().await;
    let (root, notice) = create_in(&place, &parent, name, git.then_some(INIT)).await?;
    Ok(CodeProjectMade {
        wsl_distro: location.wsl_distro,
        root,
        notice,
    })
}

/// `path` canonical, when it is a folder on this computer.
fn host_folder(path: &str) -> Result<String, String> {
    let canon = std::fs::canonicalize(path)
        .map_err(|e| format!("Can't open the projects folder '{path}': {e}"))?;
    if !canon.is_dir() {
        return Err(format!("The projects folder '{path}' is not a folder."));
    }
    haruspex_core::file_util::strip_verbatim(&canon)
        .to_str()
        .map(str::to_string)
        .ok_or_else(|| format!("The projects folder '{path}' is not valid UTF-8."))
}

/// Make `name` in `parent` and run `git init…` there; with no `init`, git
/// isn't installed and the folder stays without a repository.
async fn create_in(
    place: &Place,
    parent: &str,
    name: &str,
    init: Option<&[&str]>,
) -> Result<(String, Option<String>), String> {
    let root = place.join(parent, name);
    let on_host = place.host_path(&root);
    std::fs::create_dir(&on_host).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => {
            format!("'{name}' is already in your projects folder. Pick another name.")
        }
        _ => format!("Can't make '{name}' in '{parent}': {e}"),
    })?;
    let Some(init) = init else {
        return Ok((root, Some(NO_GIT.to_string())));
    };
    if let Err(e) = git::run_ok(place, &root, init, GIT_TIMEOUT, true).await {
        // Made just above, so nothing in it is the user's.
        if let Err(left) = std::fs::remove_dir_all(&on_host) {
            log::warn!("[code] {root} was left after git init failed: {left}");
        }
        return Err(format!("Couldn't make a git repository in '{name}': {e}"));
    }
    Ok((root, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn args(parent: &Path, name: &str) -> CodeProjectCreateArgs {
        CodeProjectCreateArgs {
            parent: parent.to_string_lossy().into_owned(),
            wsl_distro: None,
            name: name.to_string(),
        }
    }

    fn entries(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    #[tokio::test]
    async fn makes_a_folder_with_an_empty_repository_on_main() {
        let tmp = tempfile::tempdir().unwrap();
        let made = create(&args(tmp.path(), "  my game ")).await.unwrap();
        assert_eq!((made.wsl_distro, made.notice), (None, None));
        let root = Path::new(&made.root);
        assert!(root.is_absolute() && root.ends_with("my game"));
        assert_eq!(entries(root), 1, "only .git");
        let status = git::status(root).await.unwrap().unwrap();
        assert_eq!(status.branch.as_deref(), Some("main"));
        assert_eq!(status.head, None);
    }

    #[tokio::test]
    async fn a_taken_name_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let taken = tmp.path().join("taken");
        std::fs::create_dir(&taken).unwrap();
        std::fs::write(taken.join("mine.txt"), "x").unwrap();
        std::fs::write(tmp.path().join("file"), "x").unwrap();
        for name in ["taken", "file"] {
            let err = create(&args(tmp.path(), name)).await.unwrap_err();
            assert!(err.contains("already in your projects folder"), "{err}");
        }
        assert_eq!(entries(&taken), 1);
        assert!(taken.join("mine.txt").is_file());
    }

    #[tokio::test]
    async fn refuses_a_name_that_is_a_path() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().join("projects");
        std::fs::create_dir(&parent).unwrap();
        for bad in ["", " ", ".", "..", "a/b", "../x", r"a\b", "/abs"] {
            assert!(
                create(&args(&parent, bad)).await.is_err(),
                "{bad:?} was accepted"
            );
        }
        assert_eq!((entries(&parent), entries(tmp.path())), (0, 1));
    }

    #[tokio::test]
    async fn a_missing_parent_is_not_made() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("gone");
        let err = create(&args(&gone, "x")).await.unwrap_err();
        assert!(err.contains("Can't open the projects folder"), "{err}");
        assert!(!gone.exists());
        let mut unset = args(tmp.path(), "x");
        unset.parent = " ".into();
        let err = create(&unset).await.unwrap_err();
        assert!(err.contains("Choose a projects folder"), "{err}");
    }

    #[tokio::test]
    async fn a_failed_init_takes_its_folder_away() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().to_string_lossy().into_owned();
        let bad: &[&str] = &["init", "--no-such-option"];
        let err = create_in(&Place::Host, &parent, "x", Some(bad))
            .await
            .unwrap_err();
        assert!(err.contains("Couldn't make a git repository"), "{err}");
        assert_eq!(entries(tmp.path()), 0);
    }

    #[tokio::test]
    async fn without_git_the_folder_stays_and_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().to_string_lossy().into_owned();
        let (root, notice) = create_in(&Place::Host, &parent, "x", None).await.unwrap();
        assert_eq!(entries(Path::new(&root)), 0);
        assert_eq!(notice.as_deref(), Some(NO_GIT));
    }

    /// Needs a WSL2 distro: run on the Windows box with `--ignored`.
    #[cfg(windows)]
    #[tokio::test]
    #[ignore]
    async fn makes_a_project_in_a_distro() {
        use crate::command_run::wsl::{distros, wsl_exec};
        let distro = distros().into_iter().next().expect("a WSL2 distro");
        let name = format!("haruspex-project-test-{}", std::process::id());
        let made = create(&CodeProjectCreateArgs {
            parent: "~".into(),
            wsl_distro: Some(distro.clone()),
            name: name.clone(),
        })
        .await
        .unwrap();
        assert!(made.root.starts_with('/') && made.root.ends_with(&name));
        let place = Place::Wsl(distro.clone());
        assert!(place.is_dir(&place.join(&made.root, ".git")));
        let _ = wsl_exec(&distro, &["rm", "-rf", &made.root]).status().await;
    }
}
