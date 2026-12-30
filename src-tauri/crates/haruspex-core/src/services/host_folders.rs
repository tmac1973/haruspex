//! The folders on the host, one level at a time, for a folder picker that
//! runs in a browser and so has no native dialog (`host_folder_list`), and
//! a new folder made from it (`host_folder_create`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// More subfolders than this and the listing stops; the picker says so.
const MAX_FOLDERS: usize = 2000;

#[derive(Clone, Debug, Default, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct HostFolderListArgs {
    /// The folder to list. `None` or empty lists the first of `roots`.
    #[ts(optional)]
    pub path: Option<String>,
    /// List folders whose names start with a dot.
    #[ts(optional)]
    pub show_hidden: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct HostFolderListing {
    /// The listed folder, canonical.
    pub path: String,
    /// The folder above it; `None` at a root.
    pub parent: Option<String>,
    /// The names of its subfolders, sorted without regard to case.
    pub folders: Vec<String>,
    /// More than the listing holds.
    pub truncated: bool,
    /// Where a picker can jump to: the user's own folder on a server with
    /// users, the home folder, then `/` or each drive.
    pub roots: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct HostFolderCreateArgs {
    /// The folder to make it in.
    pub parent: String,
    /// The new folder's name: one name, not a path.
    pub name: String,
}

fn home_dir() -> Option<PathBuf> {
    crate::host_util::home_dir().filter(|p| p.is_dir())
}

fn jump_points(own: Option<&Path>) -> Vec<String> {
    let mut out: Vec<String> = own
        .map(Path::to_path_buf)
        .into_iter()
        .chain(home_dir())
        .map(|p| display(&std::fs::canonicalize(&p).unwrap_or(p)))
        .collect();
    out.dedup();
    if cfg!(windows) {
        out.extend(
            (b'A'..=b'Z')
                .map(|d| format!("{}:\\", d as char))
                .filter(|d| Path::new(d).is_dir()),
        );
    } else {
        out.push("/".to_string());
    }
    out
}

/// A path as the user would type it: no `\\?\` prefix on Windows.
fn display(path: &Path) -> String {
    let s = path.to_string_lossy();
    match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_string(),
    }
}

/// List the subfolders of `args.path` (the home folder when it's empty).
pub fn list_host_folders(args: &HostFolderListArgs) -> Result<HostFolderListing, String> {
    list_host_folders_within(args, None, None)
}

/// [`list_host_folders`] for someone held to `roots` (`workspaces`): it
/// starts in the first, lists nothing outside them, and offers them as the
/// places to jump to. Someone held to none starts in `own`, their own folder
/// on a server with users: the home folder there is the server's data folder
/// when it runs as a service or in a container.
pub fn list_host_folders_within(
    args: &HostFolderListArgs,
    roots: Option<&[PathBuf]>,
    own: Option<&Path>,
) -> Result<HostFolderListing, String> {
    let raw = args.path.as_deref().map(str::trim).unwrap_or("");
    let held: Option<Vec<PathBuf>> = roots.map(|roots| {
        roots
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .collect()
    });
    let start = match (raw.is_empty(), &held) {
        (false, _) => PathBuf::from(raw),
        (true, None) => own
            .map(Path::to_path_buf)
            .or_else(home_dir)
            .ok_or("There is no home folder to start from.")?,
        (true, Some(held)) => held
            .first()
            .cloned()
            .ok_or("None of your folders is there yet: ask an admin to make it.")?,
    };
    let dir = std::fs::canonicalize(&start)
        .map_err(|e| format!("Can't open '{}': {e}", start.display()))?;
    if !dir.is_dir() {
        return Err(format!("'{}' is not a folder.", display(&dir)));
    }
    if let Some(roots) = roots {
        if !crate::workspaces::inside(&dir, roots) {
            return Err(format!("'{}' is outside your folders.", display(&dir)));
        }
    }
    let show_hidden = args.show_hidden.unwrap_or(false);
    let entries =
        std::fs::read_dir(&dir).map_err(|e| format!("Can't read '{}': {e}", display(&dir)))?;
    let mut folders: Vec<String> = entries
        .filter_map(Result::ok)
        // `Path::is_dir` follows links, so a linked folder is listed too.
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| show_hidden || !name.starts_with('.'))
        .collect();
    folders.sort_by_key(|a| a.to_lowercase());
    let truncated = folders.len() > MAX_FOLDERS;
    folders.truncate(MAX_FOLDERS);
    Ok(HostFolderListing {
        path: display(&dir),
        parent: dir
            .parent()
            .filter(|p| roots.is_none_or(|roots| crate::workspaces::inside(p, roots)))
            .map(display),
        folders,
        truncated,
        roots: match &held {
            Some(held) => held.iter().map(|r| display(r)).collect(),
            None => jump_points(own),
        },
    })
}

/// Check a new folder's name: one plain name, nothing a path or the
/// operating system would read differently.
pub fn check_folder_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the folder a name.".to_string());
    }
    if name == "." || name == ".." {
        return Err(format!("'{name}' can't be a folder's name."));
    }
    if name.len() > 255 {
        return Err("That name is too long.".to_string());
    }
    // Refused everywhere, not just on Windows, so a name works on any host.
    if let Some(c) = name.chars().find(|c| {
        matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    }) {
        return Err(format!(
            "A folder's name can't contain '{}'.",
            c.escape_default()
        ));
    }
    if cfg!(windows) && name.ends_with('.') {
        return Err("A folder's name can't end with a dot.".to_string());
    }
    Ok(name)
}

/// Make a folder named `args.name` in `args.parent` and give its path.
pub fn create_host_folder(args: &HostFolderCreateArgs) -> Result<String, String> {
    create_host_folder_within(args, None)
}

/// [`create_host_folder`] for someone held to `roots` (`workspaces`): the
/// parent must be inside one of them.
pub fn create_host_folder_within(
    args: &HostFolderCreateArgs,
    roots: Option<&[PathBuf]>,
) -> Result<String, String> {
    let name = check_folder_name(&args.name)?;
    let raw = args.parent.trim();
    if raw.is_empty() {
        return Err("Choose where to make the folder.".to_string());
    }
    let parent = std::fs::canonicalize(raw).map_err(|e| format!("Can't open '{raw}': {e}"))?;
    if !parent.is_dir() {
        return Err(format!("'{}' is not a folder.", display(&parent)));
    }
    if let Some(roots) = roots {
        if !crate::workspaces::inside(&parent, roots) {
            return Err(format!("'{}' is outside your folders.", display(&parent)));
        }
    }
    let dir = parent.join(name);
    std::fs::create_dir(&dir).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("'{name}' is already there."),
        _ => format!("Can't make '{name}' in '{}': {e}", display(&parent)),
    })?;
    Ok(display(&dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(path: &Path, show_hidden: bool) -> HostFolderListArgs {
        HostFolderListArgs {
            path: Some(path.to_string_lossy().into_owned()),
            show_hidden: Some(show_hidden),
        }
    }

    #[test]
    fn lists_subfolders_sorted_and_skips_files_and_hidden_ones() {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["beta", "Alpha", ".git", "gamma"] {
            std::fs::create_dir(tmp.path().join(d)).unwrap();
        }
        std::fs::write(tmp.path().join("notes.txt"), "x").unwrap();
        let out = list_host_folders(&args(tmp.path(), false)).unwrap();
        assert_eq!(out.folders, ["Alpha", "beta", "gamma"]);
        assert!(!out.truncated);
        let canon = std::fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(out.path, display(&canon));
        assert_eq!(out.parent, canon.parent().map(display));

        let hidden = list_host_folders(&args(tmp.path(), true)).unwrap();
        assert_eq!(hidden.folders, [".git", "Alpha", "beta", "gamma"]);
    }

    #[test]
    fn someone_held_to_folders_lists_only_inside_them() {
        let tmp = tempfile::tempdir().unwrap();
        let bob = tmp.path().join("bob");
        std::fs::create_dir_all(bob.join("project")).unwrap();
        std::fs::create_dir_all(tmp.path().join("ann")).unwrap();
        let roots = vec![bob.clone()];
        let canon = std::fs::canonicalize(&bob).unwrap();

        let start =
            list_host_folders_within(&HostFolderListArgs::default(), Some(&roots), None).unwrap();
        assert_eq!(start.path, display(&canon));
        assert_eq!(start.folders, ["project"]);
        assert_eq!(start.parent, None);
        assert_eq!(start.roots, [display(&canon)]);

        let inner =
            list_host_folders_within(&args(&bob.join("project"), false), Some(&roots), None)
                .unwrap();
        assert_eq!(inner.parent, Some(display(&canon)));
        let err =
            list_host_folders_within(&args(tmp.path(), false), Some(&roots), None).unwrap_err();
        assert!(err.contains("outside your folders"), "{err}");
    }

    #[test]
    fn someone_held_to_none_starts_in_their_own_folder_and_can_leave_it() {
        let tmp = tempfile::tempdir().unwrap();
        let ann = tmp.path().join("ann");
        std::fs::create_dir_all(ann.join("project")).unwrap();
        let canon = display(&std::fs::canonicalize(&ann).unwrap());

        let start =
            list_host_folders_within(&HostFolderListArgs::default(), None, Some(&ann)).unwrap();
        assert_eq!(start.path, canon);
        assert_eq!(start.folders, ["project"]);
        assert_eq!(start.roots[0], canon);
        assert_eq!(start.roots[1..], jump_points(None));

        let up = list_host_folders_within(&args(tmp.path(), false), None, Some(&ann)).unwrap();
        assert_eq!(up.folders, ["ann"]);
    }

    #[test]
    fn refuses_a_file_and_a_missing_path() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(list_host_folders(&args(&file, false))
            .unwrap_err()
            .contains("not a folder"));
        assert!(list_host_folders(&args(&tmp.path().join("gone"), false))
            .unwrap_err()
            .starts_with("Can't open"));
    }

    #[test]
    fn a_relative_path_resolves_to_a_canonical_one() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("a")).unwrap();
        let out = list_host_folders(&args(&tmp.path().join("a").join(".."), false)).unwrap();
        assert_eq!(
            out.path,
            display(&std::fs::canonicalize(tmp.path()).unwrap())
        );
    }

    fn create(parent: &Path, name: &str) -> HostFolderCreateArgs {
        HostFolderCreateArgs {
            parent: parent.to_string_lossy().into_owned(),
            name: name.to_string(),
        }
    }

    #[test]
    fn makes_a_folder_and_refuses_one_that_is_there() {
        let tmp = tempfile::tempdir().unwrap();
        let made = create_host_folder(&create(tmp.path(), "  new project ")).unwrap();
        let canon = std::fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(made, display(&canon.join("new project")));
        assert!(canon.join("new project").is_dir());
        let err = create_host_folder(&create(tmp.path(), "new project")).unwrap_err();
        assert!(err.contains("already there"), "{err}");
    }

    #[test]
    fn refuses_a_name_that_is_a_path_or_empty() {
        let tmp = tempfile::tempdir().unwrap();
        for bad in ["", "  ", ".", "..", "a/b", "../x", r"a\b", "a:b", "a\nb"] {
            assert!(
                create_host_folder(&create(tmp.path(), bad)).is_err(),
                "{bad:?} was accepted"
            );
        }
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn someone_held_to_folders_makes_folders_only_inside_them() {
        let tmp = tempfile::tempdir().unwrap();
        let bob = tmp.path().join("bob");
        std::fs::create_dir_all(&bob).unwrap();
        let roots = vec![bob.clone()];
        assert!(create_host_folder_within(&create(&bob, "mine"), Some(&roots)).is_ok());
        let err =
            create_host_folder_within(&create(tmp.path(), "theirs"), Some(&roots)).unwrap_err();
        assert!(err.contains("outside your folders"), "{err}");
        assert!(!tmp.path().join("theirs").exists());
    }

    #[test]
    fn strips_the_verbatim_prefix() {
        assert_eq!(display(Path::new(r"\\?\C:\Users")), r"C:\Users");
        assert_eq!(display(Path::new(r"\\?\UNC\srv\share")), r"\\srv\share");
        assert_eq!(display(Path::new("/home/x")), "/home/x");
    }
}
