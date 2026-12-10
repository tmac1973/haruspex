//! Finding the bundled runtimes (`haruspex-node`, `haruspex-uv`, ffmpeg and
//! the rest) beside the running executable, or in a debug build in
//! `src-tauri/binaries/`. The desktop app's `runtimes` re-exports this and
//! adds what needs its resource directory (npm).

use crate::process_util::exe_name;
use std::path::{Path, PathBuf};

/// The file name a tool is bundled under, from the name it is known by.
///
/// Every `bundle.externalBin` entry carries this prefix; see the module docs
/// on why `node` and `uv` cannot be shipped under their own names.
pub fn bundled_stem(tool: &str) -> String {
    format!("haruspex-{tool}")
}

/// Look for a Tauri-staged sidecar directly inside `dir`. Tauri strips the
/// target triple when it copies `externalBin`, so the name is the bare stem.
pub fn binary_in(dir: &Path, stem: &str) -> Option<PathBuf> {
    let candidate = dir.join(exe_name(stem));
    candidate.is_file().then_some(candidate)
}

/// Look for the un-staged, triple-suffixed copy the fetch scripts write into
/// `src-tauri/binaries/`. Only used as a debug fallback: it covers `cargo run`
/// and `cargo test` outside `tauri dev`, where nothing has staged the sidecars.
///
/// Directories are skipped rather than matched. `node-modules` no longer
/// shares a prefix with `haruspex-node-`, but a bundled stem that happens to
/// prefix a sibling directory must not be handed back as an interpreter.
///
/// Gated to match its only callers. A release build stages every sidecar beside
/// the executable, so reaching back into the source tree there would mean
/// reading a developer's checkout on a user's machine — and without the gate it
/// is dead code that warns on every release build.
#[cfg(any(debug_assertions, test))]
pub fn binary_in_source_tree(binaries_dir: &Path, stem: &str) -> Option<PathBuf> {
    let prefix = format!("{stem}-");
    let mut matches: Vec<PathBuf> = std::fs::read_dir(binaries_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        // `is_file` follows links: a dev worktree's binaries are often
        // symlinks to the main checkout's (`cp -as`).
        .filter(|p| p.is_file())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix))
        })
        .collect();
    // Sorted so a machine holding several cross-compiled copies resolves the
    // same one every run instead of following readdir order.
    matches.sort();
    matches.into_iter().next()
}

/// `npm/bin/npm-cli.js` beneath a candidate `node-modules` parent, if present.
///
/// Without Windows' verbatim prefix: Tauri's `resource_dir()` is `\\?\C:\…`
/// there, and Node cannot start a script named that way — it lstats `C:` and
/// dies with EISDIR before npm runs at all.
pub fn npm_cli_under(node_modules_dir: &Path) -> Option<PathBuf> {
    let candidate = crate::file_util::strip_verbatim(
        &node_modules_dir.join("npm").join("bin").join("npm-cli.js"),
    );
    candidate.is_file().then_some(candidate)
}

/// The directory Tauri staged the sidecars into: the running executable's own.
pub fn staged_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()?
        .parent()
        .map(|p| p.to_path_buf())
}

/// `src-tauri/binaries/` in the source tree.
pub fn source_binaries_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../binaries")
}

/// Absolute path to the bundled `haruspex-<tool>`: beside the executable, or in
/// a debug build the fetched copy in `src-tauri/binaries/`. The video tools
/// find their bundled ffmpeg and ffprobe through this too.
pub fn resolve_binary(tool: &str) -> Result<PathBuf, String> {
    let stem = bundled_stem(tool);
    if let Some(dir) = staged_dir() {
        if let Some(found) = binary_in(&dir, &stem) {
            return Ok(found);
        }
    }
    #[cfg(debug_assertions)]
    if let Some(found) = binary_in_source_tree(&source_binaries_dir(), &stem) {
        return Ok(found);
    }
    Err(format!(
        "bundled {tool} not found — run ./scripts/dev-setup.sh --skip-build --skip-models, \
         or reinstall the app"
    ))
}

/// Absolute path to the bundled Node interpreter.
///
/// Takes no `AppHandle`: externalBin sidecars sit next to the running
/// executable, which `current_exe()` already knows. Only `npm_cli_path` needs
/// the handle, because the npm tree is a bundle *resource*.
pub fn node_path() -> Result<PathBuf, String> {
    resolve_binary("node")
}

/// Absolute path to the bundled `uv`. See [`node_path`] on the missing handle.
pub fn uv_path() -> Result<PathBuf, String> {
    resolve_binary("uv")
}

/// Point `link` at `target`, cheaply and idempotently.
///
/// A symlink where there is one to be had: Node is ~110 MB, and duplicating
/// that into the user's data directory to work around a naming rule is not a
/// trade worth making. Windows needs privileges for symlinks, so it gets a
/// hard link and falls back to a copy across volumes. The image engine links
/// its libraries the same way (see `image_engine::stage`).
#[cfg(unix)]
pub fn place_shim(target: &Path, link: &Path) -> std::io::Result<()> {
    if std::fs::read_link(link).is_ok_and(|current| current == target) {
        return Ok(());
    }
    let _ = std::fs::remove_file(link);
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub fn place_shim(target: &Path, link: &Path) -> std::io::Result<()> {
    // Size, as `image_engine::stage` does: enough to notice that an app upgrade replaced
    // the interpreter this link was made from.
    let same = match (std::fs::metadata(target), std::fs::metadata(link)) {
        (Ok(a), Ok(b)) => a.len() == b.len(),
        _ => false,
    };
    if same {
        return Ok(());
    }
    let _ = std::fs::remove_file(link);
    std::fs::hard_link(target, link).or_else(|_| std::fs::copy(target, link).map(|_| ()))
}
