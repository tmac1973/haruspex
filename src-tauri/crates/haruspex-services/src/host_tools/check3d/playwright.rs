//! The Chromium that the Browser (Playwright) MCP server downloads, for a
//! machine with no browser of its own: `haruspex-server` in its container.
//!
//! Its setup puts Chromium in the server's own folder, as
//! `<servers root>/<id>/chromium-<build>/`, and marks it with
//! `INSTALLATION_COMPLETE` once it is all there. An update or a removal takes
//! the folder away, so it is looked for on every use.

use std::path::{Path, PathBuf};

/// Written last by Playwright: a folder without it is still downloading.
const COMPLETE: &str = "INSTALLATION_COMPLETE";

/// Where the program is under `chromium-<build>/`, by system.
const PROGRAMS: &[&str] = &[
    "chrome-linux64/chrome",
    "chrome-linux-arm64/chrome",
    "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "chrome-win64/chrome.exe",
];

/// The newest Chromium downloaded under `servers_root` (`<data>/mcp/servers`).
pub fn find(servers_root: &Path) -> Option<PathBuf> {
    subfolders(servers_root)
        .flat_map(|server| subfolders(&server))
        .filter_map(|dir| {
            let build: u32 = dir
                .file_name()?
                .to_str()?
                .strip_prefix("chromium-")?
                .parse()
                .ok()?;
            if !dir.join(COMPLETE).is_file() {
                return None;
            }
            let program = PROGRAMS.iter().map(|p| dir.join(p)).find(|p| p.is_file())?;
            Some((build, program))
        })
        .max()
        .map(|(_, program)| program)
}

fn subfolders(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download(root: &Path, server: &str, build: &str, complete: bool) -> PathBuf {
        let dir = root.join(server).join(build);
        let program = dir.join(PROGRAMS[0]);
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::write(&program, "").unwrap();
        if complete {
            std::fs::write(dir.join(COMPLETE), "").unwrap();
        }
        program
    }

    #[test]
    fn the_newest_finished_download_is_found() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        assert_eq!(find(&root.join("missing")), None);
        assert_eq!(find(root), None);

        download(root, "a", "chromium-999", true);
        let newest = download(root, "b", "chromium-1254", true);
        download(root, "b", "chromium-1300", false);
        download(root, "b", "chromium_headless_shell-1400", true);
        assert_eq!(find(root), Some(newest));
    }

    #[test]
    fn a_finished_folder_without_the_program_is_passed_over() {
        let root = tempfile::tempdir().unwrap();
        let program = download(root.path(), "a", "chromium-1254", true);
        std::fs::remove_file(program).unwrap();
        assert_eq!(find(root.path()), None);
    }
}
