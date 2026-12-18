//! Editor windows: read, save and watch the files open in them.
//!
//! Every file open in an editor window is watched, so a change made by
//! anything else (the agent, a formatter, `git checkout`) reaches the window.
//! The watch is on the file's directory, not the file: editors and our own
//! `write_atomic` replace a file by renaming over it, which an inode watch on
//! the old file would miss.
//!
//! Each (file, window) pair remembers the content hash that window last read
//! or saved. After a burst of events settles (`DEBOUNCE`), the file is hashed
//! once and only windows whose hash differs hear about it — so a window's own
//! save, which records the new hash before writing, never comes back to it as
//! a change, while another window showing the same file does get told.
//!
//! Paths are resolved through `resolve_in_workdir`, so a window can't read,
//! write or watch anything outside its folder.
//!
//! A file in a WSL distro (a Windows Code session's, reached through the
//! distro's `\\wsl.localhost\…` share) is polled instead: the OS watcher
//! doesn't hear changes made inside Linux. Saving still checks the hash, so a
//! change the poll hasn't seen yet can't be overwritten unasked. A folder
//! that can't be watched at all is reported (`EditorFile::live`).

use crate::sync_util::LockExt;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{EventKind, PollWatcher, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use tauri::{Emitter, Manager};

use super::path::{
    resolve_in_workdir, workdir_path, workdir_path_for_write, write_bytes_to_workdir,
    MAX_READ_LOAD_BYTES, MAX_WRITE_BYTES,
};

/// The event a window hears when a file it has open changes on disk.
pub const FILE_CHANGED_EVENT: &str = "editor://file-changed";

/// Quiet time before a burst of events counts as one change. A save is
/// several events (create the temp file, write, rename); a `git checkout`
/// is many more.
const DEBOUNCE: Duration = Duration::from_millis(150);
/// A file written to non-stop is still checked this often.
const MAX_WAIT: Duration = Duration::from_secs(1);
/// How often a folder in a WSL distro is looked at for changes.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// The content hash a window last saw: `None` when the file didn't exist.
type Known = Option<String>;

/// What `editor_read_file` returns.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct EditorFile {
    /// The resolved absolute path: the file's identity in change events.
    pub path: String,
    /// `None` when the file doesn't exist (yet, or any more).
    pub content: Option<String>,
    /// Content hash, `None` when the file doesn't exist.
    pub hash: Option<String>,
    /// Changes made by something else will reach the window. False when its
    /// folder couldn't be watched: the window says so.
    pub live: bool,
}

/// What `editor_save_file` returns.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[serde(tag = "status", rename_all = "snake_case")]
#[ts(export)]
pub enum EditorSave {
    /// Written; `hash` is the new content's.
    Saved { hash: String },
    /// Not written: the file on disk is no longer what the window loaded.
    /// `hash` is what is there now (`None`: deleted).
    Conflict { hash: Option<String> },
}

/// The payload of `editor://file-changed`.
#[derive(Clone, Debug, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct EditorFileChanged {
    pub path: String,
    /// `None`: the file was deleted.
    pub hash: Option<String>,
}

/// Hash file content. Only compared within one run, so std's hasher (fixed
/// keys) is enough; the length rules out the cheap collisions.
pub fn content_hash(bytes: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:016x}-{:x}", h.finish(), bytes.len())
}

/// The file's hash on disk now, `None` if it isn't there or isn't readable.
pub(crate) fn disk_hash(path: &Path) -> Known {
    std::fs::read(path).ok().map(|b| content_hash(&b))
}

type EmitFn = dyn Fn(&str, EditorFileChanged) + Send + Sync;

#[derive(Default)]
struct State {
    /// file → window label → the hash that window last saw.
    files: HashMap<PathBuf, HashMap<String, Known>>,
    /// directory → how many watched files are in it.
    dirs: HashMap<PathBuf, usize>,
    watcher: Option<RecommendedWatcher>,
    /// Polls the folders in WSL distros (see the module docs).
    poller: Option<PollWatcher>,
    /// Watched folders whose watch failed.
    failed: HashSet<PathBuf>,
    /// Feeds the debounce thread; dropping it ends the thread.
    events: Option<Sender<PathBuf>>,
}

/// The watches for every editor window. Managed state; cheap to clone.
#[derive(Clone)]
pub struct EditorWatches {
    state: Arc<Mutex<State>>,
    emit: Arc<EmitFn>,
    debounce: Duration,
    /// `MAX_WAIT`, or longer for a long test debounce: a cap no longer than
    /// the debounce would split one burst whenever a write stalls.
    max_wait: Duration,
}

impl EditorWatches {
    /// Watches that report to `emit(window_label, change)`.
    pub fn new(emit: impl Fn(&str, EditorFileChanged) + Send + Sync + 'static) -> Self {
        Self::with_debounce(emit, DEBOUNCE)
    }

    pub(crate) fn with_debounce(
        emit: impl Fn(&str, EditorFileChanged) + Send + Sync + 'static,
        debounce: Duration,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            emit: Arc::new(emit),
            debounce,
            max_wait: MAX_WAIT.max(debounce * 5),
        }
    }

    /// Watch `path` for `label`, which has just seen `known`. Returns whether
    /// changes to it will be heard (false when its folder can't be watched).
    pub fn watch(&self, label: &str, path: &Path, known: Known) -> bool {
        let mut st = self.state.lock_or_recover();
        let new_file = !st.files.contains_key(path);
        st.files
            .entry(path.to_path_buf())
            .or_default()
            .insert(label.to_string(), known);
        let Some(dir) = path.parent().map(Path::to_path_buf) else {
            return false;
        };
        if !new_file {
            return !st.failed.contains(&dir);
        }
        let count = st.dirs.entry(dir.clone()).or_insert(0);
        *count += 1;
        if *count > 1 {
            return !st.failed.contains(&dir);
        }
        if let Err(e) = self.watch_dir(&mut st, &dir) {
            // A file in a folder that doesn't exist yet: no reloads for it.
            log::warn!("editor: can't watch {}: {e}", dir.display());
            st.failed.insert(dir);
            return false;
        }
        true
    }

    /// Start watching `dir`: polled when it is in a WSL distro, else the OS
    /// watcher. Both feed the one debounce thread.
    fn watch_dir(&self, st: &mut State, dir: &Path) -> notify::Result<()> {
        let tx = self.events(st)?;
        if crate::wsl_path::parse_wsl_unc(&dir.to_string_lossy()).is_some() {
            if st.poller.is_none() {
                let config = notify::Config::default().with_poll_interval(POLL_INTERVAL);
                st.poller = Some(PollWatcher::new(forwarder(tx), config)?);
            }
            return st
                .poller
                .as_mut()
                .expect("just made")
                .watch(dir, RecursiveMode::NonRecursive);
        }
        if st.watcher.is_none() {
            st.watcher = Some(notify::recommended_watcher(forwarder(tx))?);
        }
        st.watcher
            .as_mut()
            .expect("just made")
            .watch(dir, RecursiveMode::NonRecursive)
    }

    /// Record what `label` just wrote, so the change doesn't come back to it.
    pub fn set_known(&self, label: &str, path: &Path, known: Known) {
        let mut st = self.state.lock_or_recover();
        if let Some(labels) = st.files.get_mut(path) {
            if let Some(k) = labels.get_mut(label) {
                *k = known;
            }
        }
    }

    /// What `label` last saw of `path`, if it watches it.
    pub fn known(&self, label: &str, path: &Path) -> Option<Known> {
        let st = self.state.lock_or_recover();
        st.files.get(path).and_then(|l| l.get(label)).cloned()
    }

    /// Stop watching `path` for `label`.
    pub fn unwatch(&self, label: &str, path: &Path) {
        let mut st = self.state.lock_or_recover();
        Self::unwatch_locked(&mut st, label, path);
    }

    /// Stop every watch `label` holds: its window closed.
    pub fn unwatch_label(&self, label: &str) {
        let mut st = self.state.lock_or_recover();
        let paths: Vec<PathBuf> = st
            .files
            .iter()
            .filter(|(_, labels)| labels.contains_key(label))
            .map(|(p, _)| p.clone())
            .collect();
        for p in paths {
            Self::unwatch_locked(&mut st, label, &p);
        }
    }

    /// Drop every watch and the watchers: the app is exiting.
    pub fn stop_all(&self) {
        let mut st = self.state.lock_or_recover();
        st.files.clear();
        st.dirs.clear();
        st.failed.clear();
        st.watcher = None;
        st.poller = None;
        st.events = None;
    }

    /// The windows that have `path` open.
    pub fn labels_for(&self, path: &Path) -> Vec<String> {
        let st = self.state.lock_or_recover();
        let mut labels: Vec<String> = st
            .files
            .get(path)
            .map(|l| l.keys().cloned().collect())
            .unwrap_or_default();
        labels.sort();
        labels
    }

    /// Directories under watch (tests).
    #[cfg(test)]
    fn watched_dirs(&self) -> Vec<PathBuf> {
        let st = self.state.lock().unwrap();
        st.dirs.keys().cloned().collect()
    }

    fn unwatch_locked(st: &mut State, label: &str, path: &Path) {
        let Some(labels) = st.files.get_mut(path) else {
            return;
        };
        labels.remove(label);
        if !labels.is_empty() {
            return;
        }
        st.files.remove(path);
        let Some(dir) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        let Some(count) = st.dirs.get_mut(&dir) else {
            return;
        };
        *count -= 1;
        if *count > 0 {
            return;
        }
        st.dirs.remove(&dir);
        st.failed.remove(&dir);
        if let Some(w) = st.watcher.as_mut() {
            let _ = w.unwatch(&dir);
        }
        if let Some(w) = st.poller.as_mut() {
            let _ = w.unwatch(&dir);
        }
        if st.files.is_empty() {
            // Nothing left open anywhere: let the watchers and thread go.
            st.watcher = None;
            st.poller = None;
            st.events = None;
        }
    }

    /// The sender into the debounce thread, starting the thread the first time.
    fn events(&self, st: &mut State) -> notify::Result<Sender<PathBuf>> {
        if let Some(tx) = &st.events {
            return Ok(tx.clone());
        }
        let (tx, rx) = mpsc::channel::<PathBuf>();
        let this = self.clone();
        std::thread::Builder::new()
            .name("editor-watch".into())
            .spawn(move || this.debounce_loop(rx))
            .map_err(|e| notify::Error::generic(&e.to_string()))?;
        st.events = Some(tx.clone());
        Ok(tx)
    }

    fn debounce_loop(&self, rx: mpsc::Receiver<PathBuf>) {
        // Blocks until the first event of a burst, then collects until it
        // goes quiet. Ends when every sender is dropped.
        while let Ok(first) = rx.recv() {
            let started = Instant::now();
            let mut pending: HashSet<PathBuf> = HashSet::from([first]);
            loop {
                if started.elapsed() >= self.max_wait {
                    break;
                }
                match rx.recv_timeout(self.debounce) {
                    Ok(p) => {
                        pending.insert(p);
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            for p in pending {
                self.flush(&p);
            }
        }
    }

    /// Hash `path` and tell each window whose last-seen hash differs.
    fn flush(&self, path: &Path) {
        if !self.state.lock_or_recover().files.contains_key(path) {
            return;
        }
        let now = disk_hash(path);
        let mut tell = Vec::new();
        {
            let mut st = self.state.lock_or_recover();
            let Some(labels) = st.files.get_mut(path) else {
                return;
            };
            for (label, known) in labels.iter_mut() {
                if *known != now {
                    *known = now.clone();
                    tell.push(label.clone());
                }
            }
        }
        for label in tell {
            (self.emit)(
                &label,
                EditorFileChanged {
                    path: path.to_string_lossy().into_owned(),
                    hash: now.clone(),
                },
            );
        }
    }
}

/// A watcher callback that forwards changed paths to the debounce thread. It
/// never takes the state lock: `watch()` is called with the lock held and
/// waits on the watcher's own thread.
fn forwarder(tx: Sender<PathBuf>) -> impl FnMut(notify::Result<notify::Event>) + Send + 'static {
    move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        // Opening or reading a file is not a change, and our own read in
        // `flush` would otherwise trigger the next one. A close after
        // writing is.
        if let EventKind::Access(kind) = event.kind {
            if kind != notify::event::AccessKind::Close(notify::event::AccessMode::Write) {
                return;
            }
        }
        for p in event.paths {
            let _ = tx.send(p);
        }
    }
}

/// Build the managed state, emitting to the window that watches the file.
pub fn editor_watches(app: &tauri::AppHandle) -> EditorWatches {
    let app = app.clone();
    EditorWatches::new(move |label, change| {
        if let Err(e) = app.emit_to(label, FILE_CHANGED_EVENT, change) {
            log::warn!("editor: emit to {label} failed: {e}");
        }
    })
}

/// The file's text and hash, `None` for both when it doesn't exist.
async fn read_file(path: &Path) -> Result<(Option<String>, Known), String> {
    let bytes = match tokio::fs::metadata(path).await {
        Ok(meta) if !meta.is_file() => return Err("Not a file".to_string()),
        Ok(meta) if meta.len() > MAX_READ_LOAD_BYTES => {
            return Err(format!(
                "File too large to open ({} bytes, max {} MB).",
                meta.len(),
                MAX_READ_LOAD_BYTES / 1_048_576
            ))
        }
        Ok(_) => tokio::fs::read(path)
            .await
            .map_err(|e| format!("Failed to read file: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(e) => return Err(format!("Failed to stat file: {e}")),
    };
    let hash = content_hash(&bytes);
    let text = String::from_utf8(bytes).map_err(|_| "Not a text file.".to_string())?;
    Ok((Some(text), Some(hash)))
}

/// Read a file into an editor window and watch it from now on. A file that
/// doesn't exist reads as `content: None`; saving creates it.
#[tauri::command]
pub async fn editor_read_file(
    window: tauri::Window,
    workdir: String,
    rel_path: String,
) -> Result<EditorFile, String> {
    let root = workdir_path(&workdir)?;
    let path = resolve_in_workdir(&root, &rel_path)?;
    let (content, hash) = read_file(&path).await?;
    let live = window
        .state::<EditorWatches>()
        .watch(window.label(), &path, hash.clone());
    Ok(EditorFile {
        path: path.to_string_lossy().into_owned(),
        content,
        hash,
        live,
    })
}

/// Save from an editor window. Unless `force`, refuses with `Conflict` when
/// the file on disk isn't the one the window loaded (`expected_hash`, `None`
/// for a file that didn't exist).
#[tauri::command]
pub async fn editor_save_file(
    window: tauri::Window,
    workdir: String,
    rel_path: String,
    content: String,
    expected_hash: Option<String>,
    force: bool,
) -> Result<EditorSave, String> {
    let root = workdir_path_for_write(&workdir)?;
    let path = resolve_in_workdir(&root, &rel_path)?;
    let watches = window.state::<EditorWatches>();
    save_file(
        &watches,
        window.label(),
        &path,
        &content,
        expected_hash,
        force,
    )
    .await
}

async fn save_file(
    watches: &EditorWatches,
    label: &str,
    path: &Path,
    content: &str,
    expected_hash: Option<String>,
    force: bool,
) -> Result<EditorSave, String> {
    if content.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "Content too large ({} bytes). Maximum write is {} bytes.",
            content.len(),
            MAX_WRITE_BYTES
        ));
    }
    if path.is_dir() {
        return Err("Not a file".to_string());
    }
    let on_disk = disk_hash(path);
    if !force && on_disk != expected_hash {
        return Ok(EditorSave::Conflict { hash: on_disk });
    }
    // CodeMirror joins lines with \n; a CRLF file stays CRLF. Hashed as
    // written, so the watcher knows the bytes.
    let content = super::fuzzy::like_existing(path, content.to_string());
    let hash = content_hash(content.as_bytes());
    // Recorded first, so the watcher sees our own write as nothing new.
    let before = watches.known(label, path);
    let _ = watches.watch(label, path, Some(hash.clone()));
    if let Err(e) = write_bytes_to_workdir(path, content.as_bytes()).await {
        watches.set_known(label, path, before.unwrap_or(on_disk));
        return Err(e);
    }
    Ok(EditorSave::Saved { hash })
}

/// Stop watching a file for this window: its tab closed. `path` is the one
/// `editor_read_file` returned; only this window's own watch is dropped.
#[tauri::command]
pub fn editor_unwatch_file(window: tauri::Window, path: String) {
    window
        .state::<EditorWatches>()
        .unwatch(window.label(), Path::new(&path));
}

/// For each of `rel_paths`, the label of an editor window that has it open,
/// if any, so opening it again focuses that window's tab.
#[tauri::command]
pub fn editor_find_open(
    app: tauri::AppHandle,
    workdir: String,
    rel_paths: Vec<String>,
) -> Result<Vec<Option<String>>, String> {
    let root = workdir_path(&workdir)?;
    let watches = app.state::<EditorWatches>();
    Ok(rel_paths
        .iter()
        .map(|rel| {
            resolve_in_workdir(&root, rel)
                .ok()
                .and_then(|p| watches.labels_for(&p).into_iter().next())
        })
        .collect())
}

/// The files under an editor window's folder, for the window's file list.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct FileListing {
    /// Relative to the folder, `/`-separated, sorted.
    pub files: Vec<String>,
    /// More than `MAX_LISTED` of one sort were found; `files` has the first ones.
    pub truncated: bool,
}

/// Per sort: models, images and sounds, then text files.
const MAX_LISTED: usize = 2000;
const MAX_LISTED_DEPTH: usize = 8;
/// What a viewer tab shows (`viewerFor` in `editor/document.svelte.ts`).
const VIEWABLE_EXTS: &[&str] = &[
    "glb", "png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "wav", "mp3", "ogg", "oga", "opus",
    "flac", "m4a", "aac", "mp4", "mov", "mkv", "webm", "m4v",
];
/// How much of a file is read to tell text from binary.
const SNIFF_BYTES: usize = 8192;

fn is_viewable(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| VIEWABLE_EXTS.iter().any(|v| e.eq_ignore_ascii_case(v)))
}

/// Opens as text: small enough to load, no NUL in its first bytes.
fn looks_like_text(path: &Path) -> bool {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    if file
        .metadata()
        .map_or(true, |m| m.len() > MAX_READ_LOAD_BYTES)
    {
        return false;
    }
    let mut head = Vec::with_capacity(SNIFF_BYTES);
    if file
        .take(SNIFF_BYTES as u64)
        .read_to_end(&mut head)
        .is_err()
    {
        return false;
    }
    !head.contains(&0)
}

/// The files under `root` that pass `keep`, relative and `/`-separated, at
/// most `MAX_LISTED + 1` of them. Hidden folders and `node_modules` are
/// skipped; `.gitignore` only when `gitignore` is set.
fn walk_files(root: &Path, gitignore: bool, keep: impl Fn(&Path) -> bool) -> Vec<String> {
    ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .hidden(true)
        .git_ignore(gitignore)
        .git_exclude(gitignore)
        .require_git(false)
        .max_depth(Some(MAX_LISTED_DEPTH))
        .filter_entry(|d| d.file_name() != "node_modules")
        .build()
        .filter_map(|d| d.ok())
        .filter(|d| d.file_type().is_some_and(|t| t.is_file()))
        .filter(|d| keep(d.path()))
        .filter_map(|d| {
            let rel = d.path().strip_prefix(root).ok()?;
            Some(rel.to_string_lossy().replace('\\', "/"))
        })
        .take(MAX_LISTED + 1)
        .collect()
}

/// Every model, image, sound and text file under `root`, so the window can
/// step through a folder of them. Models, images and sounds ignore
/// `.gitignore`, since generated files are usually ignored; text files
/// honour it, or a repository's build output would fill the list.
fn list_files(root: &Path) -> FileListing {
    let mut media = walk_files(root, false, is_viewable);
    let mut text = walk_files(root, true, |p| !is_viewable(p) && looks_like_text(p));
    let truncated = media.len() > MAX_LISTED || text.len() > MAX_LISTED;
    media.truncate(MAX_LISTED);
    text.truncate(MAX_LISTED);
    let mut files = media;
    files.append(&mut text);
    files.sort();
    FileListing { files, truncated }
}

#[tauri::command]
pub async fn editor_list_files(workdir: String) -> Result<FileListing, String> {
    let root = workdir_path(&workdir)?;
    tokio::task::spawn_blocking(move || list_files(&root))
        .await
        .map_err(|e| format!("Listing files failed: {e}"))
}

/// Why an editor window can't open a dropped file, `None` when it can: a
/// viewer's kind, or text small enough to load.
fn refusal(path: &Path) -> Option<String> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Some("not found".into());
    };
    if meta.is_dir() {
        return Some("a folder".into());
    }
    if is_viewable(path) {
        return None;
    }
    if meta.len() > MAX_READ_LOAD_BYTES {
        return Some("too large".into());
    }
    (!looks_like_text(path)).then(|| "not text".into())
}

/// For files dropped on an editor window: per path, why it can't open
/// (`None` when it can). Reads no more than the first bytes of each.
#[tauri::command]
pub async fn editor_check_files(paths: Vec<String>) -> Result<Vec<Option<String>>, String> {
    tokio::task::spawn_blocking(move || paths.iter().map(|p| refusal(Path::new(p))).collect())
        .await
        .map_err(|e| format!("Checking files failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn refusal_names_what_a_window_cannot_open() {
        let dir = temp_dir("check_files");
        let root: &Path = &dir;
        for (rel, body) in [
            ("model.glb", &b"glTF\0"[..]),
            ("notes.md", b"# hi"),
            ("report.pdf", b"%PDF-1.7\0\x01"),
        ] {
            std::fs::write(root.join(rel), body).unwrap();
        }
        std::fs::create_dir_all(root.join("sub")).unwrap();
        assert_eq!(refusal(&root.join("model.glb")), None);
        assert_eq!(refusal(&root.join("notes.md")), None);
        assert_eq!(
            refusal(&root.join("report.pdf")).as_deref(),
            Some("not text")
        );
        assert_eq!(refusal(&root.join("sub")).as_deref(), Some("a folder"));
        assert_eq!(
            refusal(&root.join("gone.txt")).as_deref(),
            Some("not found")
        );
    }

    #[test]
    fn list_files_finds_nested_media_and_text_and_skips_hidden_and_binary() {
        let dir = temp_dir("file_list");
        let root: &Path = &dir;
        for (rel, body) in [
            ("b.glb", &b"glTF\0"[..]),
            ("a/x.GLB", b"glTF"),
            ("a/attempts/create-01/x.glb", b"glTF"),
            (".cache/y.glb", b"glTF"),
            ("node_modules/z.glb", b"glTF"),
            ("a/x.gltf", b"{}"),
            ("a/sheet.png", b"png"),
            ("song.MP3", b"mp3"),
            ("notes.txt", b"hello"),
            ("blob.bin", b"\0\x01\x02"),
            (".gitignore", b"out/\n"),
            ("out/build.log", b"ignored text"),
            ("out/render.png", b"kept media"),
        ] {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
        }
        let listing = list_files(root);
        assert_eq!(
            listing.files,
            vec![
                "a/attempts/create-01/x.glb",
                "a/sheet.png",
                "a/x.GLB",
                "a/x.gltf",
                "b.glb",
                "notes.txt",
                "out/render.png",
                "song.MP3"
            ]
        );
        assert!(!listing.truncated);
    }
    use std::sync::mpsc::Receiver;

    fn recorder(debounce: Duration) -> (EditorWatches, Receiver<(String, EditorFileChanged)>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let w = EditorWatches::with_debounce(
            move |label, change| {
                let _ = tx.lock().unwrap().send((label.to_string(), change));
            },
            debounce,
        );
        (w, rx)
    }

    /// Everything emitted within `wait`.
    fn drain(
        rx: &Receiver<(String, EditorFileChanged)>,
        wait: Duration,
    ) -> Vec<(String, EditorFileChanged)> {
        let end = Instant::now() + wait;
        let mut out = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(e) => out.push(e),
                Err(_) => break,
            }
        }
        out
    }

    const SETTLE: Duration = Duration::from_millis(1200);

    /// Needs a WSL2 distro: run on the Windows box with `--ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn a_change_made_inside_wsl_reaches_the_window_by_polling() {
        use crate::code_tools::wsl;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let distro = wsl::distros().into_iter().next().expect("a WSL2 distro");
        let home = rt.block_on(wsl::realpath_in(&distro, "~")).unwrap();
        let dir = format!("{home}/.haruspex-editor-test-{}", std::process::id());
        let script = format!("mkdir -p '{dir}' && echo one > '{dir}/f.txt'");
        assert!(rt
            .block_on(wsl::wsl_exec(&distro, &["bash", "-c", &script]).status())
            .unwrap()
            .success());
        let file = wsl::share_path(&distro, &format!("{dir}/f.txt"));
        let (w, rx) = recorder(Duration::from_millis(100));
        assert!(
            w.watch("editor-1", &file, disk_hash(&file)),
            "polled watch failed"
        );

        // The poller's first scan is the baseline; change the file after it.
        std::thread::sleep(POLL_INTERVAL + Duration::from_millis(500));
        // Changed from Linux, which the OS watcher would never hear. The
        // same size, so only the time (or content) can tell.
        let script = format!("echo two > '{dir}/f.txt'");
        rt.block_on(wsl::wsl_exec(&distro, &["bash", "-c", &script]).status())
            .unwrap();
        let got = drain(&rx, POLL_INTERVAL * 3);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1.hash, Some(content_hash(b"two\n")));

        w.stop_all();
        let _ = rt.block_on(wsl::wsl_exec(&distro, &["rm", "-rf", &dir]).status());
    }

    #[test]
    fn a_folder_that_cant_be_watched_is_reported() {
        let dir = temp_dir("unwatchable");
        let file = dir.join("missing").join("f.txt");
        let (w, _rx) = recorder(Duration::from_millis(100));
        assert!(!w.watch("editor-1", &file, None));
        // Asked again (another window): still not live.
        assert!(!w.watch("editor-2", &file, None));
        let ok = dir.join("g.txt");
        assert!(w.watch("editor-1", &ok, None));
    }

    #[test]
    fn emits_when_something_else_changes_the_file() {
        let dir = temp_dir("change");
        let file = dir.join("a.txt");
        std::fs::write(&file, "one").unwrap();
        let (w, rx) = recorder(Duration::from_millis(100));
        w.watch("editor-1", &file, disk_hash(&file));

        std::fs::write(&file, "two").unwrap();
        let got = drain(&rx, SETTLE);
        assert_eq!(
            got,
            vec![(
                "editor-1".to_string(),
                EditorFileChanged {
                    path: file.to_string_lossy().into_owned(),
                    hash: Some(content_hash(b"two")),
                }
            )]
        );

        std::fs::remove_file(&file).unwrap();
        let got = drain(&rx, SETTLE);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1.hash, None, "a deletion reports no hash");
    }

    #[test]
    fn a_windows_own_save_does_not_come_back_but_reaches_the_other_window() {
        let dir = temp_dir("own_save");
        let file = dir.join("b.txt");
        std::fs::write(&file, "start").unwrap();
        let (w, rx) = recorder(Duration::from_millis(100));
        w.watch("editor-a", &file, disk_hash(&file));
        w.watch("editor-b", &file, disk_hash(&file));

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let saved = rt
            .block_on(save_file(
                &w,
                "editor-a",
                &file,
                "mine",
                Some(content_hash(b"start")),
                false,
            ))
            .unwrap();
        assert!(matches!(saved, EditorSave::Saved { .. }));

        let got = drain(&rx, SETTLE);
        let labels: Vec<&str> = got.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, vec!["editor-b"], "only the other window hears it");
    }

    #[test]
    fn a_burst_of_writes_is_one_change() {
        let dir = temp_dir("burst");
        let file = dir.join("c.txt");
        std::fs::write(&file, "0").unwrap();
        // The writes are one burst only while each gap stays under the
        // debounce. A loaded CI runner once stalled a 20 ms gap past 200 ms,
        // so the debounce here is far longer than any gap should take, and
        // the cap on a burst (`max_wait`) grows with it.
        let debounce = Duration::from_secs(1);
        let (w, rx) = recorder(debounce);
        w.watch("editor-1", &file, disk_hash(&file));
        for i in 1..=5 {
            std::fs::write(&file, i.to_string()).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        let got = drain(&rx, debounce + SETTLE);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1.hash, Some(content_hash(b"5")));
    }

    #[test]
    fn unwatch_stops_events_and_releases_the_directory() {
        let dir = temp_dir("unwatch");
        let file = dir.join("d.txt");
        let other = dir.join("e.txt");
        std::fs::write(&file, "x").unwrap();
        std::fs::write(&other, "x").unwrap();
        let (w, rx) = recorder(Duration::from_millis(100));
        w.watch("editor-1", &file, disk_hash(&file));
        w.watch("editor-2", &other, disk_hash(&other));
        assert_eq!(w.watched_dirs(), vec![dir.clone()]);

        w.unwatch("editor-1", &file);
        assert_eq!(w.watched_dirs(), vec![dir.clone()], "e.txt still needs it");
        std::fs::write(&file, "changed").unwrap();
        assert!(drain(&rx, SETTLE).is_empty());

        w.unwatch_label("editor-2");
        assert!(w.watched_dirs().is_empty());
        assert!(w.labels_for(&other).is_empty());
        std::fs::write(&other, "changed").unwrap();
        assert!(drain(&rx, SETTLE).is_empty());
    }

    #[test]
    fn save_refuses_when_the_file_changed_since_it_was_loaded() {
        let dir = temp_dir("conflict");
        let file = dir.join("f.txt");
        std::fs::write(&file, "theirs").unwrap();
        let (w, _rx) = recorder(Duration::from_millis(100));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let res = rt
            .block_on(save_file(
                &w,
                "e",
                &file,
                "mine",
                Some(content_hash(b"old")),
                false,
            ))
            .unwrap();
        match res {
            EditorSave::Conflict { hash } => assert_eq!(hash, Some(content_hash(b"theirs"))),
            other => panic!("expected a conflict, got {other:?}"),
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs");

        // Overwrite.
        rt.block_on(save_file(&w, "e", &file, "mine", None, true))
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");

        // A deleted file, expected missing: saving recreates it.
        std::fs::remove_file(&file).unwrap();
        let res = rt
            .block_on(save_file(&w, "e", &file, "again", None, false))
            .unwrap();
        assert!(matches!(res, EditorSave::Saved { .. }));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "again");
        w.stop_all();
    }

    #[test]
    fn a_save_keeps_a_crlf_file_crlf_and_hashes_what_it_wrote() {
        let dir = temp_dir("crlf");
        let file = dir.join("f.txt");
        std::fs::write(&file, "a\r\nb\r\n").unwrap();
        let (w, _rx) = recorder(Duration::from_millis(100));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let res = rt
            .block_on(save_file(&w, "e", &file, "a\nc\n", None, true))
            .unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"a\r\nc\r\n");
        match res {
            EditorSave::Saved { hash } => assert_eq!(Some(hash), disk_hash(&file)),
            other => panic!("expected a save, got {other:?}"),
        }
        w.stop_all();
    }

    #[test]
    fn read_file_reports_a_missing_file_as_none() {
        let dir = temp_dir("missing");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (content, hash) = rt.block_on(read_file(&dir.join("nope.md"))).unwrap();
        assert_eq!((content, hash), (None, None));
        std::fs::write(dir.join("bin"), [0xff, 0xfe, 0x00]).unwrap();
        assert!(rt.block_on(read_file(&dir.join("bin"))).is_err());
    }
}
