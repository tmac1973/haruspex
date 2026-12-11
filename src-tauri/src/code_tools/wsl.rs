//! WSL sessions' commands and folders live in `haruspex-services`
//! (`command_run::wsl`). The app keeps its Tauri commands, and a test that
//! drives its own search through a distro's share.

pub use haruspex_services::command_run::wsl::*;

/// The installed WSL2 distros, for the folder picker and the tab gate.
#[tauri::command]
pub async fn code_wsl_distros() -> Vec<String> {
    tokio::task::spawn_blocking(distros)
        .await
        .unwrap_or_default()
}

/// Resolve a picked folder without creating anything (see
/// [`resolve_location`]); the picker shows the canonical form or the error.
#[tauri::command]
pub async fn code_resolve_folder(
    wsl_distro: Option<String>,
    path: String,
) -> Result<CodeLocation, String> {
    resolve_location(wsl_distro.as_deref(), &path).await
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::*;
    #[cfg(windows)]
    use crate::wsl_path::{resolve_in_share, ESCAPES};

    /// Needs a WSL2 distro: run on the Windows box with `--ignored`.
    #[cfg(windows)]
    #[tokio::test]
    #[ignore]
    async fn files_resolve_through_the_share_and_symlinks_stay_inside() {
        let distro = distros().into_iter().next().expect("a WSL2 distro");
        let home = realpath_in(&distro, "~").await.unwrap();
        let base = format!("{home}/.haruspex-share-test-{}", std::process::id());
        let root = format!("{base}/proj");
        let setup = format!(
            "rm -rf '{base}' && mkdir -p '{root}/sub' && cd '{base}' && echo secret > outside.txt \
             && echo inner > proj/sub/a.txt && ln -s ../outside.txt proj/out \
             && ln -s /etc proj/etc && ln -s sub proj/in && ln -s sub/a.txt proj/a-link"
        );
        assert!(wsl_exec(&distro, &["bash", "-c", &setup])
            .status()
            .await
            .unwrap()
            .success());
        let r = |rel: &str| resolve_in_share(&distro, &root, rel);
        let read = |p: std::path::PathBuf| std::fs::read_to_string(p).map(|s| s.trim().to_string());

        // A plain file, relative or absolute.
        assert_eq!(read(r("sub/a.txt").unwrap()).unwrap(), "inner");
        assert_eq!(
            read(r(&format!("{root}/sub/a.txt")).unwrap()).unwrap(),
            "inner"
        );
        // A new file: its folder exists, so no distro call; one in a new folder too.
        assert_eq!(
            r("sub/new.txt").unwrap(),
            share_path(&distro, &format!("{root}/sub/new.txt"))
        );
        assert_eq!(
            r("new/deep/x.txt").unwrap(),
            share_path(&distro, &format!("{root}/new/deep/x.txt"))
        );
        // Symlinks inside the root are followed, through the distro.
        assert_eq!(read(r("in/a.txt").unwrap()).unwrap(), "inner");
        assert_eq!(read(r("a-link").unwrap()).unwrap(), "inner");
        assert!(r("in").unwrap().is_dir());
        // Symlinks out of it are refused.
        assert_eq!(r("out"), Err(ESCAPES.to_string()));
        assert_eq!(r("etc/hostname"), Err(ESCAPES.to_string()));
        assert_eq!(r("etc"), Err(ESCAPES.to_string()));

        // Search reports Linux-style paths relative to the root.
        let found = crate::code_tools::search::code_glob(
            root.clone(),
            "**/*.txt".into(),
            None,
            Some(distro.clone()),
        )
        .await
        .unwrap();
        assert_eq!(found.paths, vec!["sub/a.txt".to_string()]);
        let hits = crate::code_tools::search::code_grep(
            root.clone(),
            "inner".into(),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(distro.clone()),
        )
        .await
        .unwrap();
        assert_eq!(hits.matches[0].path, "sub/a.txt");

        let _ = wsl_exec(&distro, &["rm", "-rf", &base]).status().await;
    }
}
