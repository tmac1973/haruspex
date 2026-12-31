//! A Code session's folder for a browser, which has no file manager to open
//! it in: one level at a time (`code_session_list_files`), and a file or a
//! folder's zip to download (`/api/v1/code-session/<id>/download`).
//!
//! Every path here is relative to the session's folder and stays inside it.
//! The folder is one a remote client may work in
//! (`haruspex_core::workspaces::check_folder`): never the home folder, say,
//! where a window's own session may be.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::fs_tools::path::{is_staged_tmp_name, resolve_in_workdir};

/// More folders or files than this and the listing stops; the page says so.
const MAX_LISTED: usize = 2000;

/// What a zip calls the list of files it couldn't read.
const LEFT_OUT: &str = "FILES-LEFT-OUT.txt";

#[derive(Clone, Debug, Default, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeFolderListArgs {
    pub session_id: String,
    /// The folder to list, from the session's. `None` or empty is that one.
    #[ts(optional)]
    pub path: Option<String>,
    /// List what starts with a dot too.
    #[ts(optional)]
    pub show_hidden: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct CodeFile {
    pub name: String,
    /// In bytes.
    #[ts(type = "number")]
    pub size: u64,
}

/// One folder of a session's. Sorted without regard to case.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct CodeFolderListing {
    /// From the session's folder, with `/` between names; empty for that one.
    pub path: String,
    pub folders: Vec<String>,
    pub files: Vec<CodeFile>,
    /// More than the listing holds.
    pub truncated: bool,
}

/// `raw` as a path from the session's folder: `/` between names, none of
/// them `.`. A path from anywhere else is refused.
fn relative(raw: &str) -> Result<String, String> {
    if Path::new(raw).is_absolute() || raw.starts_with(['/', '\\']) {
        return Err("Give a path inside the session's folder.".into());
    }
    let sep = |c| c == '/' || (cfg!(windows) && c == '\\');
    Ok(raw
        .split(sep)
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/"))
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}/{name}")
    }
}

/// List `path` in the session folder `root`. A link that leads out of the
/// folder isn't listed: nothing here opens it.
pub fn list(root: &Path, path: &str, show_hidden: bool) -> Result<CodeFolderListing, String> {
    let path = relative(path)?;
    let dir = resolve_in_workdir(root, &path)?;
    if !dir.is_dir() {
        return Err(format!("There is no folder '{path}' here."));
    }
    let entries = std::fs::read_dir(&dir).map_err(|e| format!("Can't read '{path}': {e}"))?;
    let (mut folders, mut files) = (Vec::new(), Vec::new());
    for entry in entries.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if (!show_hidden && name.starts_with('.')) || is_staged_tmp_name(&name) {
            continue;
        }
        let link = entry.file_type().is_ok_and(|t| t.is_symlink());
        if link && resolve_in_workdir(root, &join(&path, &name)).is_err() {
            continue;
        }
        // Follows a link, so a linked folder is listed as one.
        let Ok(meta) = std::fs::metadata(entry.path()) else {
            continue;
        };
        if meta.is_dir() {
            folders.push(name);
        } else if meta.is_file() {
            files.push(CodeFile {
                name,
                size: meta.len(),
            });
        }
    }
    folders.sort_by_key(|n| n.to_lowercase());
    files.sort_by_key(|f| f.name.to_lowercase());
    let truncated = folders.len() > MAX_LISTED || files.len() > MAX_LISTED;
    folders.truncate(MAX_LISTED);
    files.truncate(MAX_LISTED);
    Ok(CodeFolderListing {
        path,
        folders,
        files,
        truncated,
    })
}

/// What a download of `path` sends.
pub enum Download {
    File {
        name: String,
        file: File,
    },
    /// A folder, to stream with [`write_zip`].
    Folder {
        name: String,
        dir: PathBuf,
    },
}

/// Find `path` in the session folder `root`, which is canonical.
pub fn download(root: &Path, path: &str) -> Result<Download, String> {
    let path = relative(path)?;
    let found = resolve_in_workdir(root, &path)?;
    // By the name asked for, not a link's target.
    let name = match path.rsplit('/').next().filter(|n| !n.is_empty()) {
        Some(name) => name.to_string(),
        None => root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "files".into()),
    };
    if found.is_dir() {
        return Ok(Download::Folder { name, dir: found });
    }
    if !found.is_file() {
        return Err(format!("There is no '{path}' here."));
    }
    let file = open_inside(root, &found).map_err(|e| format!("Can't read '{path}': {e}"))?;
    Ok(Download::File { name, file })
}

/// Open the file `path`, inside the folder `root`. A session's own commands
/// can put a link where a file was between the check and the opening, so on
/// Linux, where a server has users to keep apart, what was opened is checked
/// too.
fn open_inside(root: &Path, path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A pipe put there instead would hold the opening up for good.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let opened = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
        if !opened.starts_with(root) {
            return Err(io::Error::other("it is outside the session's folder"));
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = root;
    Ok(file)
}

/// Everything in `dir` but `.git`, and what Git ignores unless `ignored`.
fn walk(dir: &Path, ignored: bool) -> ignore::WalkBuilder {
    let mut walk = ignore::WalkBuilder::new(dir);
    walk.standard_filters(false)
        .parents(!ignored)
        .git_ignore(!ignored)
        .git_exclude(!ignored)
        .git_global(!ignored)
        .follow_links(false)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|e| {
            e.depth() == 0
                || (e.file_name() != ".git"
                    && !is_staged_tmp_name(&e.file_name().to_string_lossy()))
        });
    walk
}

/// Whether Git ignores `dir`, or a folder it is in, up to `root`.
fn is_ignored(root: &Path, dir: &Path) -> bool {
    dir.ancestors()
        .take_while(|d| *d != root && d.starts_with(root))
        .filter_map(|d| d.parent().map(|up| (up, d)))
        .any(|(up, d)| {
            !walk(up, false)
                .max_depth(Some(1))
                .build()
                .filter_map(Result::ok)
                .any(|e| e.path() == d)
        })
}

/// Write `dir`, a folder in the session folder `root`, to `out` as a zip
/// holding one folder, `name`. `.git` and what Git ignores stay out, unless
/// `dir` is itself ignored: whoever picks `dist/` wants what is in it. A link
/// goes in as a link, so nothing outside the folder does. Files that can't be
/// opened are named in [`LEFT_OUT`].
pub fn write_zip<W: Write>(root: &Path, dir: &Path, name: &str, out: W) -> io::Result<W> {
    use zip::write::SimpleFileOptions;
    let mut zip = zip::ZipWriter::new_stream(out);
    let plain = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut left_out: Vec<String> = Vec::new();
    for entry in walk(dir, is_ignored(root, dir)).build() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                left_out.push(e.to_string());
                continue;
            }
        };
        let Ok(rel) = entry.path().strip_prefix(dir) else {
            continue;
        };
        let parts = rel.components().map(|c| c.as_os_str().to_string_lossy());
        let inner = std::iter::once(name.into()).chain(parts);
        let inner = inner.collect::<Vec<_>>().join("/");
        let Some(kind) = entry.file_type() else {
            continue;
        };
        let options = match entry.metadata() {
            Ok(meta) => options_for(plain, &meta),
            Err(_) => plain,
        };
        if kind.is_dir() {
            zip.add_directory(inner, options)?;
        } else if kind.is_symlink() {
            match std::fs::read_link(entry.path()) {
                Ok(to) => zip.add_symlink(inner, to.to_string_lossy(), options)?,
                Err(e) => left_out.push(format!("{}: {e}", rel.display())),
            }
        } else if kind.is_file() {
            match open_inside(root, entry.path()) {
                Ok(mut file) => {
                    zip.start_file(inner, options)?;
                    io::copy(&mut file, &mut zip)?;
                }
                Err(e) => left_out.push(format!("{}: {e}", rel.display())),
            }
        }
    }
    if !left_out.is_empty() {
        zip.start_file(format!("{name}/{LEFT_OUT}"), plain)?;
        writeln!(zip, "Haruspex couldn't read these files:\n")?;
        for line in &left_out {
            writeln!(zip, "{line}")?;
        }
    }
    Ok(zip.finish()?.into_inner())
}

/// `options` with a file's time and permissions, and room for its size.
fn options_for(
    options: zip::write::SimpleFileOptions,
    meta: &std::fs::Metadata,
) -> zip::write::SimpleFileOptions {
    // The file may grow while it is read.
    let mut options = options.large_file(meta.len() > u64::from(u32::MAX / 2));
    if let Some(at) = meta.modified().ok().and_then(zip_time) {
        options = options.last_modified_time(at);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        options = options.unix_permissions(meta.permissions().mode() & 0o777);
    }
    options
}

/// A zip keeps local time, from 1980 on.
fn zip_time(at: std::time::SystemTime) -> Option<zip::DateTime> {
    use chrono::{Datelike, Timelike};
    let at = chrono::DateTime::<chrono::Local>::from(at);
    let small = |n: u32| u8::try_from(n).ok();
    zip::DateTime::from_date_and_time(
        u16::try_from(at.year()).ok()?,
        small(at.month())?,
        small(at.day())?,
        small(at.hour())?,
        small(at.minute())?,
        small(at.second())?,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// A project with a `.gitignore`, inside a folder with a secret beside it.
    fn project() -> (tempfile::TempDir, PathBuf) {
        let outer = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(outer.path()).unwrap().join("game");
        for dir in [".git", "src/lib", "dist/js", "node_modules/x"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for (file, text) in [
            (".gitignore", "dist/\nnode_modules/\n.env\n"),
            (".env", "KEY=1"),
            (".git/config", "[core]"),
            ("README.md", "# Game"),
            ("src/main.js", "main()"),
            ("src/lib/a.js", "a()"),
            ("dist/index.html", "<p>"),
            ("dist/js/app.js", "app()"),
            ("node_modules/x/x.js", "x()"),
            ("../secret.txt", "no"),
        ] {
            std::fs::write(root.join(file), text).unwrap();
        }
        (outer, root)
    }

    fn zip_of(root: &Path, path: &str) -> zip::ZipArchive<io::Cursor<Vec<u8>>> {
        let Download::Folder { name, dir } = download(root, path).unwrap() else {
            panic!("{path} is not a folder");
        };
        let bytes = write_zip(root, &dir, &name, Vec::new()).unwrap();
        zip::ZipArchive::new(io::Cursor::new(bytes)).unwrap()
    }

    fn files_in(zip: &zip::ZipArchive<io::Cursor<Vec<u8>>>) -> Vec<String> {
        zip.file_names()
            .map(|n| n.unwrap().into_owned())
            .filter(|n| !n.ends_with('/'))
            .collect()
    }

    #[test]
    fn lists_folders_and_files_with_the_hidden_ones_on_request() {
        let (_outer, root) = project();
        let top = list(&root, "", false).unwrap();
        assert_eq!(top.path, "");
        assert_eq!(top.folders, ["dist", "node_modules", "src"]);
        assert_eq!(
            top.files,
            [CodeFile {
                name: "README.md".into(),
                size: 6
            }]
        );
        assert!(!top.truncated);

        let all = list(&root, ".", true).unwrap();
        assert_eq!(all.folders, [".git", "dist", "node_modules", "src"]);
        let names: Vec<_> = all.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, [".env", ".gitignore", "README.md"]);

        let inner = list(&root, "src//lib/", false).unwrap();
        assert_eq!(inner.path, "src/lib");
        assert_eq!(inner.files[0].name, "a.js");
    }

    #[test]
    fn nothing_outside_the_folder_is_listed_or_downloaded() {
        let (_outer, root) = project();
        let above = root.parent().unwrap().to_string_lossy().into_owned();
        for path in ["..", "src/../..", "/", above.as_str(), "nope"] {
            assert!(list(&root, path, false).is_err(), "{path}");
            assert!(download(&root, path).is_err(), "{path}");
        }
        assert!(download(&root, "../secret.txt").is_err());
        assert!(list(&root, "README.md", false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leads_out_is_not_followed() {
        use std::os::unix::fs::symlink;
        let (_outer, root) = project();
        symlink(root.join("../secret.txt"), root.join("out.txt")).unwrap();
        symlink("..", root.join("up")).unwrap();
        symlink("src", root.join("code")).unwrap();

        let top = list(&root, "", false).unwrap();
        assert_eq!(top.folders, ["code", "dist", "node_modules", "src"]);
        assert_eq!(top.files.len(), 1);
        assert!(download(&root, "out.txt").is_err());
        // A swap between the check and the opening.
        let swapped = open_inside(&root, &root.join("out.txt"));
        assert_eq!(swapped.is_err(), cfg!(target_os = "linux"));

        // In a zip a link is a link, holding only where it leads.
        let mut zip = zip_of(&root, "");
        let mut link = zip.by_name("game/out.txt").unwrap();
        assert!(link.is_symlink());
        let mut to = String::new();
        link.read_to_string(&mut to).unwrap();
        assert!(to.ends_with("secret.txt"), "{to}");
    }

    #[test]
    fn a_file_downloads_whole_under_its_own_name() {
        let (_outer, root) = project();
        let Download::File { name, mut file } = download(&root, "src/main.js").unwrap() else {
            panic!("not a file");
        };
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!((name.as_str(), text.as_str()), ("main.js", "main()"));
    }

    #[test]
    fn a_folders_zip_leaves_out_what_git_ignores() {
        let (_outer, root) = project();
        let mut zip = zip_of(&root, "");
        assert_eq!(
            files_in(&zip),
            [
                "game/.gitignore",
                "game/README.md",
                "game/src/lib/a.js",
                "game/src/main.js"
            ]
        );
        let mut text = String::new();
        let mut entry = zip.by_name("game/src/main.js").unwrap();
        entry.read_to_string(&mut text).unwrap();
        assert_eq!(text, "main()");
        assert!(entry.last_modified().unwrap().year() > 2000);
    }

    #[test]
    fn an_ignored_folder_downloads_in_full_when_it_is_the_one_picked() {
        let (_outer, root) = project();
        assert_eq!(
            files_in(&zip_of(&root, "dist")),
            ["dist/index.html", "dist/js/app.js"]
        );
        assert_eq!(files_in(&zip_of(&root, "dist/js")), ["js/app.js"]);
        assert_eq!(
            files_in(&zip_of(&root, "src")),
            ["src/lib/a.js", "src/main.js"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_named_in_the_zip() {
        use std::os::unix::fs::PermissionsExt;
        let (_outer, root) = project();
        let locked = root.join("src/locked.js");
        std::fs::write(&locked, "x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        if File::open(&locked).is_ok() {
            return; // root reads anything
        }
        let mut zip = zip_of(&root, "src");
        assert!(!files_in(&zip).iter().any(|n| n == "src/locked.js"));
        let mut text = String::new();
        zip.by_name("src/FILES-LEFT-OUT.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert!(text.contains("locked.js"), "{text}");
    }
}
