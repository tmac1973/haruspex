//! What a Code turn's writes go through: the folder's one-writer lease, the
//! files kept for Rewind, and what other sessions are told changed.
//!
//! A session takes its folder's lease the first time a turn writes a file or
//! runs a command that may, and gives it back when the turn ends. A second
//! session in that folder is refused its writes meanwhile, and told why.
//! Before a file tool changes a file, the file is saved as it was, so "Rewind
//! to here" can put it back. A command's own changes are never recorded.
//!
//! The lease and the saved files belong to the host ([`CodeWriteHost`]): the
//! Desktop app keeps them where its windows and its TypeScript turns keep
//! theirs, so a core turn and a turn run in a window exclude each other.
//! [`LocalCodeWriteHost`] is the lease alone, for a core with no host.
//!
//! The same rules as `createWriteGuard` in `src/lib/code/folders.ts`.

use crate::db::UserDb;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::Value;

use crate::sync_util::LockExt;
use crate::tools::native::skill_copy::{files_of, COPY_SKILL_FILES_TOOL};

/// The text a file may have and still be shown in a diff card.
const MAX_DIFF_TEXT_BYTES: u64 = 1024 * 1024;

/// The host's side of a turn's writes.
#[async_trait]
pub trait CodeWriteHost: Send + Sync {
    /// Take `folder`'s lease for `session_id`, for as long as `owner` (a
    /// window's label, or a name of the host's own) lives. `Err` carries the
    /// title of the session that holds it, empty when that one has none.
    async fn take_folder(
        &self,
        folder: &Path,
        session_id: &str,
        title: &str,
        owner: &str,
    ) -> Result<(), String>;

    /// Give back `session_id`'s lease, if it holds one.
    async fn release_folder(&self, session_id: &str);

    /// Save `paths` as they are, before the turn that opened at message
    /// `turn_at` changes them, in `user`'s tables (the session's owner).
    /// Never fails: a checkpoint must not stop a write.
    async fn save_before(
        &self,
        user: &UserDb,
        session_id: &str,
        turn_at: i64,
        folder: &Path,
        paths: &[String],
    );

    /// Note what `paths` hold after a write.
    async fn note_after(
        &self,
        user: &UserDb,
        session_id: &str,
        turn_at: i64,
        folder: &Path,
        paths: &[String],
    );

    /// Tell `user`'s other sessions in the folder that `session_id`'s turn
    /// changed `files`.
    async fn record_changed(
        &self,
        user: &UserDb,
        folder: &Path,
        session_id: &str,
        title: &str,
        files: &[String],
    );
}

/// Leases kept in memory, and nothing saved: what a core with no host has.
#[derive(Default)]
pub struct LocalCodeWriteHost {
    /// By session: the folder it holds, and its title.
    leases: Mutex<HashMap<String, (PathBuf, String)>>,
}

fn canonical(folder: &Path) -> PathBuf {
    std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf())
}

#[async_trait]
impl CodeWriteHost for LocalCodeWriteHost {
    async fn take_folder(
        &self,
        folder: &Path,
        session_id: &str,
        title: &str,
        _owner: &str,
    ) -> Result<(), String> {
        let folder = canonical(folder);
        let mut leases = self.leases.lock_or_recover();
        // One folder inside another is the same files.
        let holder = leases.iter().find(|(id, (held, _))| {
            id.as_str() != session_id && (held.starts_with(&folder) || folder.starts_with(held))
        });
        if let Some((_, (_, holder_title))) = holder {
            return Err(holder_title.clone());
        }
        leases.insert(session_id.to_string(), (folder, title.to_string()));
        Ok(())
    }

    async fn release_folder(&self, session_id: &str) {
        self.leases.lock_or_recover().remove(session_id);
    }

    async fn save_before(&self, _: &UserDb, _: &str, _: i64, _: &Path, _: &[String]) {}
    async fn note_after(&self, _: &UserDb, _: &str, _: i64, _: &Path, _: &[String]) {}
    async fn record_changed(&self, _: &UserDb, _: &Path, _: &str, _: &str, _: &[String]) {}
}

/// What a write is told while another session has the folder.
pub fn lease_refusal(holder: &str) -> String {
    let who = match holder.trim() {
        "" => "(untitled)".to_string(),
        title => format!("({title})"),
    };
    format!(
        "Error: Another session {who} is editing this folder right now; wait for it to finish, or work in a worktree."
    )
}

/// One file a turn's tool changed, for the session's diff card.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct CodeFileChange {
    /// The path as the tool named it.
    pub path: String,
    /// The text before the write. `None`: the file did not exist.
    #[ts(optional = nullable)]
    pub before: Option<String>,
    /// The text after it. `None`: the file is gone.
    #[ts(optional = nullable)]
    pub after: Option<String>,
    /// The tool call that made it, for its step's card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub call_id: Option<String>,
}

/// What a file held before a tool wrote it, or after: enough to tell whether
/// it changed, and its text when a diff can show it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    text: Option<String>,
    /// What tells a file with no text to show (a picture, a model, a very
    /// long text) from another: its hash, or for a huge one its size and time.
    stamp: Option<String>,
}

/// The largest file hashed to see whether it changed.
const MAX_HASH_BYTES: u64 = 64 * 1024 * 1024;

/// What a tool call writes, as far as its name and arguments say.
#[derive(Debug, PartialEq, Eq)]
pub enum Writes {
    Nothing,
    /// These files, named as the tool was given them.
    Files(Vec<String>),
    /// Whatever a command does.
    Command,
}

/// What a call to the registry's tool `name` with `args` writes.
pub fn writes_of(name: &str, args: &Value) -> Writes {
    let text = |key: &str| args.get(key).and_then(Value::as_str).map(String::from);
    match name {
        "fs_write_text" | "fs_edit_text" | "fs_delete" | "fs_download_url" | "make_asset"
        | "generate_3d_model" | "rig_3d_model" => {
            text("path").map_or(Writes::Nothing, |path| Writes::Files(vec![path]))
        }
        "fs_move" => {
            let paths: Vec<String> = [
                text("from").or_else(|| text("src")),
                text("to").or_else(|| text("dst")),
            ]
            .into_iter()
            .flatten()
            .collect();
            if paths.is_empty() {
                Writes::Nothing
            } else {
                Writes::Files(paths)
            }
        }
        "draw_texture" => match crate::tools::native::draw_texture::files_of(args) {
            files if files.is_empty() => Writes::Nothing,
            files => Writes::Files(files),
        },
        COPY_SKILL_FILES_TOOL => match files_of(args) {
            files if files.is_empty() => Writes::Nothing,
            files => Writes::Files(files),
        },
        "check_3d" => check_3d_writes(args).map_or(Writes::Nothing, |f| Writes::Files(vec![f])),
        "run_command" => match text("command") {
            Some(command) if !super::read_only_command::is_read_only_command(&command) => {
                Writes::Command
            }
            _ => Writes::Nothing,
        },
        // A named Playwright screenshot, or another file a Playwright tool
        // saves by name, is saved into the folder.
        _ => crate::tools::mcp::screenshot_target(name, args)
            .or_else(|| crate::tools::mcp::saved::saved_file_target(name, args))
            .map_or(Writes::Nothing, |file| Writes::Files(vec![file])),
    }
}

/// The GLB a `check_3d` call writes, if any: `out`, or a build module's own
/// name with `.glb`. A `.glb` checked without `out`, and a module inspected
/// with `glb: false`, write nothing (`check3dFile` in
/// `3d_model_checker_core`'s `three/output.ts`).
fn check_3d_writes(args: &Value) -> Option<String> {
    if args.get("glb").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    if let Some(out) = text("out").filter(|o| o.to_ascii_lowercase().ends_with(".glb")) {
        return Some(out.to_string());
    }
    let path = text("path")?;
    let lower = path.to_ascii_lowercase();
    let stem_len = if lower.ends_with(".mjs") {
        path.len() - 4
    } else if lower.ends_with(".js") {
        path.len() - 3
    } else {
        return None;
    };
    Some(format!("{}.glb", &path[..stem_len]))
}

#[derive(Default)]
struct GuardState {
    held: bool,
    /// Files changed, as absolute paths, for the other sessions' notice.
    changed: BTreeSet<String>,
    changes: Vec<CodeFileChange>,
}

/// One turn's use of its session's folder.
pub struct TurnWriteGuard {
    host: Arc<dyn CodeWriteHost>,
    session_id: String,
    title: String,
    owner: String,
    folder: PathBuf,
    user: Option<UserDb>,
    /// The message the turn opened at: its files are saved under it. `None`
    /// keeps no checkpoints (a turn nothing can rewind to).
    turn_at: Option<i64>,
    state: Mutex<GuardState>,
}

impl std::fmt::Debug for TurnWriteGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TurnWriteGuard")
            .field("session_id", &self.session_id)
            .field("folder", &self.folder)
            .field("turn_at", &self.turn_at)
            .finish()
    }
}

/// What a turn's guard is made from.
pub struct TurnWriteGuardOptions {
    pub session_id: String,
    pub title: String,
    pub owner: String,
    pub folder: PathBuf,
    pub turn_at: Option<i64>,
    /// The session owner's tables, where checkpoints and notices go. None
    /// keeps only the lease: nothing is saved.
    pub user: Option<UserDb>,
}

impl TurnWriteGuard {
    pub fn new(host: Arc<dyn CodeWriteHost>, options: TurnWriteGuardOptions) -> Self {
        Self {
            host,
            session_id: options.session_id,
            title: options.title,
            owner: options.owner,
            folder: options.folder,
            user: options.user,
            turn_at: options.turn_at,
            state: Mutex::new(GuardState::default()),
        }
    }

    /// Take the folder for this turn, once. `Err` is what to tell the model.
    async fn acquire(&self) -> Result<(), String> {
        if self.state.lock_or_recover().held {
            return Ok(());
        }
        self.host
            .take_folder(&self.folder, &self.session_id, &self.title, &self.owner)
            .await
            .map_err(|holder| lease_refusal(&holder))?;
        self.state.lock_or_recover().held = true;
        Ok(())
    }

    /// What the file a tool names holds now.
    fn held(&self, path: &str) -> Held {
        let file = crate::tools::native::fs::resolve_path(path, Some(&self.folder)).ok();
        let Some((file, meta)) = file.and_then(|f| std::fs::metadata(&f).ok().map(|m| (f, m)))
        else {
            return Held::default();
        };
        if !meta.is_file() {
            return Held::default();
        }
        let by_time = || Some(format!("{} {:?}", meta.len(), meta.modified().ok()));
        if meta.len() > MAX_HASH_BYTES {
            return Held {
                text: None,
                stamp: by_time(),
            };
        }
        let Ok(bytes) = std::fs::read(&file) else {
            return Held::default();
        };
        if meta.len() <= MAX_DIFF_TEXT_BYTES {
            if let Ok(text) = std::str::from_utf8(&bytes) {
                return Held {
                    text: Some(text.to_string()),
                    stamp: None,
                };
            }
        }
        Held {
            text: None,
            stamp: Some(crate::hash_util::sha256_bytes(&bytes)),
        }
    }

    /// Before a command that may change files: take the folder.
    pub async fn before_command(&self) -> Result<(), String> {
        self.acquire().await
    }

    /// Before a tool writes `paths`: take the folder and save the files.
    /// Returns what each held, for [`Self::after_write`].
    pub async fn before_write(&self, paths: &[String]) -> Result<Vec<Held>, String> {
        self.acquire().await?;
        if let (Some(turn_at), Some(user)) = (self.turn_at, &self.user) {
            self.host
                .save_before(user, &self.session_id, turn_at, &self.folder, paths)
                .await;
        }
        Ok(paths.iter().map(|path| self.held(path)).collect())
    }

    /// After the tool ran, for the call `call_id`: note what the files hold now.
    pub async fn after_write(&self, call_id: Option<String>, paths: &[String], before: Vec<Held>) {
        if let (Some(turn_at), Some(user)) = (self.turn_at, &self.user) {
            self.host
                .note_after(user, &self.session_id, turn_at, &self.folder, paths)
                .await;
        }
        let mut state = self.state.lock_or_recover();
        for (path, before) in paths.iter().zip(before) {
            let after = self.held(path);
            if after == before {
                continue;
            }
            let absolute = crate::tools::native::fs::resolve_path(path, Some(&self.folder))
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| path.clone());
            state.changed.insert(absolute);
            // A picture or a model has no text for a diff card.
            if before.text.is_none() && after.text.is_none() {
                continue;
            }
            state.changes.push(CodeFileChange {
                path: path.clone(),
                before: before.text,
                after: after.text,
                call_id: call_id.clone(),
            });
        }
    }

    /// The files the turn's tools have changed so far, in order.
    pub fn changes(&self) -> Vec<CodeFileChange> {
        self.state.lock_or_recover().changes.clone()
    }

    /// The turn ended: tell the other sessions what changed, and give the
    /// folder back.
    pub async fn finish(&self) {
        let (held, changed) = {
            let mut state = self.state.lock_or_recover();
            let changed: Vec<String> = std::mem::take(&mut state.changed).into_iter().collect();
            (std::mem::take(&mut state.held), changed)
        };
        if let (false, Some(user)) = (changed.is_empty(), &self.user) {
            self.host
                .record_changed(user, &self.folder, &self.session_id, &self.title, &changed)
                .await;
        }
        if held {
            self.host.release_folder(&self.session_id).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn guard(host: &Arc<LocalCodeWriteHost>, session: &str, folder: &Path) -> TurnWriteGuard {
        TurnWriteGuard::new(
            host.clone(),
            TurnWriteGuardOptions {
                session_id: session.into(),
                title: format!("{session}'s session"),
                owner: "test".into(),
                folder: folder.to_path_buf(),
                turn_at: Some(0),
                user: None,
            },
        )
    }

    #[test]
    fn draw_texture_writes_its_variants_or_its_sheet_and_map() {
        let files = |args: Value| writes_of("draw_texture", &args);
        assert_eq!(
            files(json!({ "path": "t/a.png", "variants": 2 })),
            Writes::Files(vec!["t/a.png".into(), "t/a_1.png".into()])
        );
        assert_eq!(
            files(json!({ "kind": "transition", "path": "t/a.png" })),
            Writes::Files(vec!["t/a.png".into(), "t/a.json".into()])
        );
        assert_eq!(files(json!({})), Writes::Nothing);
    }

    #[tokio::test]
    async fn a_changed_picture_is_told_to_the_other_sessions_with_no_diff() {
        let dir = tempfile::tempdir().unwrap();
        let png = |tail: u8| vec![0x89, b'P', b'N', b'G', 0xff, tail];
        std::fs::write(dir.path().join("redrawn.png"), png(1)).unwrap();
        std::fs::write(dir.path().join("kept.png"), png(1)).unwrap();
        let host = Arc::new(LocalCodeWriteHost::default());
        let guard = guard(&host, "one", dir.path());

        let paths: Vec<String> = ["redrawn.png", "kept.png", "new.png"]
            .map(String::from)
            .to_vec();
        let before = guard.before_write(&paths).await.unwrap();
        std::fs::write(dir.path().join("redrawn.png"), png(2)).unwrap();
        std::fs::write(dir.path().join("new.png"), png(3)).unwrap();
        guard.after_write(None, &paths, before).await;

        assert!(guard.changes().is_empty());
        let changed = guard.state.lock_or_recover().changed.clone();
        let names: Vec<_> = changed
            .iter()
            .filter_map(|p| Path::new(p).file_name()?.to_str())
            .collect();
        assert_eq!(names, ["new.png", "redrawn.png"]);
    }

    #[test]
    fn check_3d_writes_its_glb() {
        let files = |args: Value| writes_of("check_3d", &args);
        assert_eq!(
            files(json!({ "path": "models/box.js" })),
            Writes::Files(vec!["models/box.glb".into()])
        );
        assert_eq!(
            files(json!({ "path": "box.MJS", "out": "out/crate.glb" })),
            Writes::Files(vec!["out/crate.glb".into()])
        );
        assert_eq!(
            files(json!({ "path": "box.js", "glb": false })),
            Writes::Nothing
        );
        assert_eq!(files(json!({ "path": "made.glb" })), Writes::Nothing);
        assert_eq!(
            files(json!({ "path": "made.glb", "out": "normal.glb" })),
            Writes::Files(vec!["normal.glb".into()])
        );
    }

    #[test]
    fn a_call_says_what_it_writes() {
        assert_eq!(
            writes_of("fs_write_text", &json!({ "path": "a.txt", "content": "x" })),
            Writes::Files(vec!["a.txt".into()])
        );
        assert_eq!(
            writes_of("fs_move", &json!({ "from": "a.txt", "to": "b.txt" })),
            Writes::Files(vec!["a.txt".into(), "b.txt".into()])
        );
        assert_eq!(
            writes_of(
                "copy_skill_files",
                &json!({ "skill": "s", "files": ["examples/a.js", "b.js"], "to": "src" })
            ),
            Writes::Files(vec!["src/a.js".into(), "src/b.js".into()])
        );
        assert_eq!(
            writes_of("run_command", &json!({ "command": "cargo build" })),
            Writes::Command
        );
        // A command that only reads leaves the folder to whoever has it.
        assert_eq!(
            writes_of("run_command", &json!({ "command": "git status" })),
            Writes::Nothing
        );
        assert_eq!(
            writes_of("fs_read_text", &json!({ "path": "a.txt" })),
            Writes::Nothing
        );
    }

    #[tokio::test]
    async fn one_session_writes_a_folder_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(LocalCodeWriteHost::default());
        let first = guard(&host, "one", dir.path());
        let second = guard(&host, "two", dir.path());

        first.before_command().await.unwrap();
        // Taking it again in the same turn is nothing new.
        first.before_write(&["a.txt".into()]).await.unwrap();

        let refusal = second.before_write(&["a.txt".into()]).await.unwrap_err();
        assert_eq!(
            refusal,
            "Error: Another session (one's session) is editing this folder right now; wait for it to finish, or work in a worktree."
        );
        // A folder inside the held one is the same files.
        let inside = dir.path().join("src");
        std::fs::create_dir(&inside).unwrap();
        assert!(guard(&host, "three", &inside)
            .before_command()
            .await
            .is_err());

        first.finish().await;
        second.before_command().await.unwrap();
    }

    #[tokio::test]
    async fn a_write_is_recorded_with_what_the_file_held_before_and_after() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("kept.txt"), "same").unwrap();
        std::fs::write(dir.path().join("edited.txt"), "old").unwrap();
        let host = Arc::new(LocalCodeWriteHost::default());
        let guard = guard(&host, "one", dir.path());

        let paths: Vec<String> = vec!["kept.txt".into(), "edited.txt".into(), "new.txt".into()];
        let before = guard.before_write(&paths).await.unwrap();
        std::fs::write(dir.path().join("edited.txt"), "new text").unwrap();
        std::fs::write(dir.path().join("new.txt"), "made").unwrap();
        guard.after_write(Some("c1".into()), &paths, before).await;

        // A file the tool left as it was is not a change.
        assert_eq!(
            guard.changes(),
            [
                CodeFileChange {
                    path: "edited.txt".into(),
                    before: Some("old".into()),
                    after: Some("new text".into()),
                    call_id: Some("c1".into()),
                },
                CodeFileChange {
                    path: "new.txt".into(),
                    before: None,
                    after: Some("made".into()),
                    call_id: Some("c1".into()),
                },
            ]
        );
    }
}
