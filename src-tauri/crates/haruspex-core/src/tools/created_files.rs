//! Files the agent made, so it may delete or move them again (`fs_delete`,
//! `fs_move`).
//!
//! A scope is one conversation, Code session or job run (`chat:<id>`,
//! `code:<id>`, `job:<run id>`). Each file a scope's writes created is
//! recorded by its canonical path with a sha256 of what was written; the
//! agent's own later writes and edits update the hash. A file is the agent's
//! to remove only while it still holds what the agent last wrote: once the
//! user changes it, it is theirs. Deleting moves the file to the system
//! trash.
//!
//! One record, in the `created_files` settings section, for every writer:
//! core's file tools, a job run's own writes ([`in_run`]), and the window's
//! hosted tools (through the desktop's `fs_created_*` commands). So a chat
//! reopened tomorrow can still tidy what it made today.

use std::collections::HashMap;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use crate::db::InstanceDb;
use crate::settings::{load_typed, save_typed, CreatedFilesRecord, SettingsSection};
use crate::sync_util::LockExt;
use crate::tools::registry::ToolModeProfile;

/// Entries kept before the ones whose files are gone are dropped.
const PRUNE_ABOVE: usize = 5000;

/// Folder a delete falls back to, inside the working folder.
pub const SET_ASIDE: &str = ".haruspex/trash";

/// One read-change-write of the record at a time, in this process.
static RECORD: Mutex<()> = Mutex::new(());

type Store = HashMap<String, HashMap<String, String>>;

/// Where a file stands for a scope.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Status {
    /// Nothing is there.
    Missing,
    /// The scope made it, and it still holds what the scope last wrote.
    Owned,
    /// The scope made it, but it was changed since.
    Changed,
    /// The scope didn't make it.
    Foreign,
}

impl Status {
    pub fn word(&self) -> &'static str {
        match self {
            Status::Missing => "missing",
            Status::Owned => "owned",
            Status::Changed => "changed",
            Status::Foreign => "foreign",
        }
    }
}

/// Where a deleted file went.
#[derive(Debug, PartialEq, Eq)]
pub enum Deleted {
    Trash,
    /// The system trash refused it; it was moved here.
    Folder(PathBuf),
}

/// The scope a tool call's files are kept under: the job run, Code session
/// or conversation. `None` for the Shell and guests, which keep no record.
pub fn scope_for(profile: ToolModeProfile, session_id: &str) -> Option<String> {
    match profile {
        ToolModeProfile::Shell | ToolModeProfile::Guest => None,
        ToolModeProfile::Job => job_run_of(session_id).map(|run| format!("job:{run}")),
        ToolModeProfile::Code if !session_id.is_empty() => Some(format!("code:{session_id}")),
        ToolModeProfile::Chat if !session_id.is_empty() => Some(format!("chat:{session_id}")),
        _ => None,
    }
}

/// The run id in a job turn's session id (`job-<job>-run-<run>`).
pub(crate) fn job_run_of(session_id: &str) -> Option<i64> {
    let rest = session_id.strip_prefix("job-")?;
    let (_, run) = rest.split_once("-run-")?;
    run.parse().ok()
}

fn hash_file(path: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(crate::hash_util::hex(&hasher.finalize()))
}

/// The key a file is recorded under: its canonical path, so two spellings of
/// one file agree.
fn key_of(path: &Path) -> Result<String, String> {
    std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
}

fn load(db: &InstanceDb) -> Store {
    load_typed::<CreatedFilesRecord>(db, SettingsSection::CreatedFiles)
        .map(|r| r.scopes)
        .unwrap_or_default()
}

/// Change the record, and save it.
fn change(db: &InstanceDb, f: impl FnOnce(&mut Store)) {
    let _one = RECORD.lock_or_recover();
    let mut store = load(db);
    f(&mut store);
    // A lost record takes away delete and move on the files it lists, so
    // say when it can't be kept.
    if let Err(e) = save_typed(
        db,
        SettingsSection::CreatedFiles,
        &CreatedFilesRecord { scopes: store },
    ) {
        log::warn!("could not save the created-files record: {e}");
    }
}

/// Where `path` stands for `scope`.
pub fn status(db: &InstanceDb, scope: &str, path: &Path) -> Status {
    if !path.is_file() {
        return Status::Missing;
    }
    let Ok(key) = key_of(path) else {
        return Status::Missing;
    };
    let recorded = {
        let _one = RECORD.lock_or_recover();
        load(db).get(scope).and_then(|m| m.get(&key)).cloned()
    };
    match recorded {
        None => Status::Foreign,
        Some(hash) if hash_file(path).ok().as_deref() == Some(hash.as_str()) => Status::Owned,
        Some(_) => Status::Changed,
    }
}

/// Record `path` as `scope`'s, holding what is in it now.
pub fn note(db: &InstanceDb, scope: &str, path: &Path) -> Result<(), String> {
    let key = key_of(path)?;
    let hash = hash_file(path)?;
    change(db, |s| {
        s.entry(scope.to_string()).or_default().insert(key, hash);
        if s.values().map(HashMap::len).sum::<usize>() > PRUNE_ABOVE {
            for files in s.values_mut() {
                files.retain(|k, _| Path::new(k).is_file());
            }
            s.retain(|_, files| !files.is_empty());
        }
    });
    Ok(())
}

fn forget(db: &InstanceDb, scope: &str, key: &str) {
    change(db, |s| {
        if let Some(files) = s.get_mut(scope) {
            files.remove(key);
        }
    });
}

/// Run `write`, which puts a file at `path`, and keep the record current: a
/// new file becomes `scope`'s, and one `scope` already owned gets its new
/// hash. A file someone else made, or one the user changed, stays theirs.
/// With no `db` or no scope, `write` runs alone.
pub async fn track_write<T, E>(
    db: Option<&InstanceDb>,
    scope: Option<&str>,
    path: &Path,
    write: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let (Some(db), Some(scope)) = (db, scope) else {
        return write.await;
    };
    let before = status(db, scope, path);
    let result = write.await?;
    if matches!(before, Status::Missing | Status::Owned) {
        if let Err(e) = note(db, scope, path) {
            log::debug!("could not record {} as made here: {e}", path.display());
        }
    }
    Ok(result)
}

/// The job run a task is part of: what [`in_run`] gave it.
#[derive(Clone)]
struct RunScope {
    db: Arc<InstanceDb>,
    scope: String,
}

tokio::task_local! {
    static RUN: RunScope;
}

/// Run `fut` as job run `run_id`: the files its pipeline writes itself
/// (asset sheets, models, plans, a sequence's clips) are recorded as the
/// run's, as its tools' are. A task `fut` spawns is not part of the run.
pub async fn in_run<F: Future>(db: Arc<InstanceDb>, run_id: i64, fut: F) -> F::Output {
    RUN.scope(
        RunScope {
            db,
            scope: format!("job:{run_id}"),
        },
        fut,
    )
    .await
}

/// `fut` as part of the job run this task is part of, if any: for a task the
/// run spawns, which [`in_run`] doesn't reach on its own.
pub fn carry_run<F: Future>(fut: F) -> impl Future<Output = F::Output> {
    let run = RUN.try_with(Clone::clone).ok();
    async move {
        match run {
            Some(run) => RUN.scope(run, fut).await,
            None => fut.await,
        }
    }
}

/// [`track_write`] for the job run this task is part of, if any.
pub async fn track_run_write<T, E>(
    path: &Path,
    write: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    match RUN.try_with(Clone::clone) {
        Ok(run) => track_write(Some(&run.db), Some(&run.scope), path, write).await,
        Err(_) => write.await,
    }
}

/// [`track_run_write`] for a write that doesn't wait.
pub fn track_run_write_now<T, E>(
    path: &Path,
    write: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let Ok(run) = RUN.try_with(Clone::clone) else {
        return write();
    };
    let before = status(&run.db, &run.scope, path);
    let result = write()?;
    if matches!(before, Status::Missing | Status::Owned) {
        if let Err(e) = note(&run.db, &run.scope, path) {
            log::debug!("could not record {} as made here: {e}", path.display());
        }
    }
    Ok(result)
}

/// Move `path` to the trash, when it is `scope`'s; where it went.
///
/// When the system trash refuses it (a network share with no trash folder,
/// where making one needs a chmod the share won't do), the file goes to
/// `fallback` instead, so a delete is still never for good.
pub fn delete(
    db: &InstanceDb,
    scope: &str,
    path: &Path,
    shown: &str,
    fallback: &Path,
    to_trash: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Deleted, String> {
    refuse_unless_owned(status(db, scope, path), scope, shown)?;
    let key = key_of(path)?;
    let went = match to_trash(path) {
        Ok(()) => Deleted::Trash,
        Err(why) => Deleted::Folder(set_aside(path, fallback).map_err(|e| {
            format!(
                "{shown} could not be moved to the trash ({why}) or set aside ({e}), so it was left alone."
            )
        })?),
    };
    forget(db, scope, &key);
    Ok(went)
}

/// The system trash.
pub fn system_trash(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

/// Move or rename `from` to `to`, when `from` is `scope`'s. `to` may only
/// replace a file that is `scope`'s too.
pub fn rename(
    db: &InstanceDb,
    scope: &str,
    from: &Path,
    to: &Path,
    shown: (&str, &str),
) -> Result<(), String> {
    refuse_unless_owned(status(db, scope, from), scope, shown.0)?;
    if to.is_dir() {
        return Err(format!(
            "{} is a folder. Give the new file's full path.",
            shown.1
        ));
    }
    match status(db, scope, to) {
        Status::Missing | Status::Owned => {}
        _ => {
            return Err(format!(
                "{} already exists and isn't yours to replace. Pick another name.",
                shown.1
            ))
        }
    }
    let old = key_of(from)?;
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("could not make the folder for {}: {e}", shown.1))?;
    }
    if std::fs::rename(from, to).is_err() {
        // Another file system: copy, then remove the original.
        std::fs::copy(from, to).map_err(|e| format!("could not move {}: {e}", shown.0))?;
        std::fs::remove_file(from).map_err(|e| {
            let _ = std::fs::remove_file(to);
            format!("could not move {}: {e}", shown.0)
        })?;
    }
    forget(db, scope, &old);
    note(db, scope, to)
}

/// Move `path` into `dir` under a name no other file there has.
fn set_aside(path: &Path, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S");
    let mut to = dir.join(format!("{stamp}-{name}"));
    let mut n = 2;
    while to.exists() {
        to = dir.join(format!("{stamp}-{n}-{name}"));
        n += 1;
    }
    if std::fs::rename(path, &to).is_err() {
        crate::file_util::copy_file(path, &to).map_err(|e| e.to_string())?;
        std::fs::remove_file(path).map_err(|e| {
            let _ = std::fs::remove_file(&to);
            e.to_string()
        })?;
    }
    Ok(to)
}

/// What a scope is called to the model: "this run", "this session" or
/// "this conversation".
fn scope_name(scope: &str) -> &'static str {
    match scope.split_once(':').map(|(kind, _)| kind) {
        Some("job") => "this run",
        Some("code") => "this session",
        _ => "this conversation",
    }
}

fn refuse_unless_owned(status: Status, scope: &str, shown: &str) -> Result<(), String> {
    match status {
        Status::Owned => Ok(()),
        Status::Missing => Err(format!("No such file: {shown}")),
        Status::Changed => Err(format!(
            "{shown} was changed after you wrote it, so it is the user's now. Ask them to remove or move it."
        )),
        Status::Foreign => Err(format!(
            "You didn't make {shown} in {}, so you can't remove or move it. Ask the user to.",
            scope_name(scope)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_file_is_the_scopes_while_it_holds_what_it_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let a = dir.path().join("a.md");
        assert_eq!(status(&db, "chat:1", &a), Status::Missing);
        fs::write(&a, "draft").unwrap();
        assert_eq!(status(&db, "chat:1", &a), Status::Foreign);
        note(&db, "chat:1", &a).unwrap();
        assert_eq!(status(&db, "chat:1", &a), Status::Owned);
        assert_eq!(status(&db, "chat:2", &a), Status::Foreign);
        fs::write(&a, "the user's edit").unwrap();
        assert_eq!(status(&db, "chat:1", &a), Status::Changed);
    }

    #[test]
    fn scopes_follow_the_turn() {
        assert_eq!(
            scope_for(ToolModeProfile::Job, "job-3-run-41").as_deref(),
            Some("job:41")
        );
        assert_eq!(scope_for(ToolModeProfile::Job, "job-3"), None);
        assert_eq!(
            scope_for(ToolModeProfile::Code, "s1").as_deref(),
            Some("code:s1")
        );
        assert_eq!(
            scope_for(ToolModeProfile::Chat, "c1").as_deref(),
            Some("chat:c1")
        );
        assert_eq!(scope_for(ToolModeProfile::Chat, ""), None);
        assert_eq!(scope_for(ToolModeProfile::Shell, "t1"), None);
        assert_eq!(scope_for(ToolModeProfile::Guest, "guest-x-0"), None);
    }

    #[tokio::test]
    async fn a_write_records_a_new_file_and_leaves_one_it_didnt_make() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let (a, b) = (dir.path().join("a.md"), dir.path().join("b.md"));
        fs::write(&b, "the user's").unwrap();
        let write = |p: PathBuf, text: &'static str| async move {
            tokio::fs::write(&p, text).await.map_err(|e| e.to_string())
        };
        track_write(Some(&db), Some("job:1"), &a, write(a.clone(), "one"))
            .await
            .unwrap();
        assert_eq!(status(&db, "job:1", &a), Status::Owned);
        // Its own later write keeps it its own.
        track_write(Some(&db), Some("job:1"), &a, write(a.clone(), "two"))
            .await
            .unwrap();
        assert_eq!(status(&db, "job:1", &a), Status::Owned);
        // Writing over the user's file doesn't make it the run's.
        track_write(Some(&db), Some("job:1"), &b, write(b.clone(), "over"))
            .await
            .unwrap();
        assert_eq!(status(&db, "job:1", &b), Status::Foreign);
    }

    #[tokio::test]
    async fn a_runs_own_writes_are_the_runs() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(InstanceDb::open_in_memory());
        let a = dir.path().join("sheet.png");
        let outside = dir.path().join("loose.png");
        in_run(db.clone(), 7, async {
            track_run_write(&a, async {
                fs::write(&a, [1, 2]).map_err(|e| e.to_string())
            })
            .await
            .unwrap();
        })
        .await;
        track_run_write(&outside, async {
            fs::write(&outside, [3]).map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        assert_eq!(status(&db, "job:7", &a), Status::Owned);
        assert_eq!(status(&db, "job:7", &outside), Status::Foreign);
    }

    #[test]
    fn delete_refuses_what_isnt_the_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let a = dir.path().join("a.md");
        fs::write(&a, "theirs").unwrap();
        let aside = dir.path().join(SET_ASIDE);
        let trash = |_: &Path| -> Result<(), String> { panic!("refused before the trash") };
        let err = delete(&db, "chat:1", &a, "a.md", &aside, trash).unwrap_err();
        assert!(
            err.starts_with("You didn't make a.md in this conversation"),
            "{err}"
        );
        note(&db, "chat:1", &a).unwrap();
        fs::write(&a, "changed").unwrap();
        let err = delete(&db, "chat:1", &a, "a.md", &aside, trash).unwrap_err();
        assert!(
            err.starts_with("a.md was changed after you wrote it"),
            "{err}"
        );
        assert!(a.exists());
    }

    #[test]
    fn a_refusal_names_the_run_or_session() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let a = dir.path().join("a.md");
        fs::write(&a, "theirs").unwrap();
        let aside = dir.path().join(SET_ASIDE);
        for (scope, said) in [
            ("job:4", "in this run,"),
            ("code:s1", "in this session,"),
            ("chat:c1", "in this conversation,"),
        ] {
            let err = delete(&db, scope, &a, "a.md", &aside, |_| Ok(())).unwrap_err();
            assert!(err.contains(said), "{scope}: {err}");
        }
    }

    #[test]
    fn delete_uses_the_trash_and_forgets_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let a = dir.path().join("a.md");
        fs::write(&a, "draft").unwrap();
        note(&db, "chat:1", &a).unwrap();
        let went = delete(&db, "chat:1", &a, "a.md", &dir.path().join("aside"), |p| {
            fs::remove_file(p).map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(went, Deleted::Trash);
        assert!(!dir.path().join("aside").exists());
        assert!(load(&db)["chat:1"].is_empty());
    }

    #[test]
    fn delete_sets_the_file_aside_when_the_trash_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let a = dir.path().join("a.md");
        fs::write(&a, "draft").unwrap();
        note(&db, "chat:1", &a).unwrap();
        let aside = dir.path().join(SET_ASIDE);
        let went = delete(&db, "chat:1", &a, "a.md", &aside, |_| {
            Err("no trash here".into())
        })
        .unwrap();
        let Deleted::Folder(to) = went else {
            panic!("not set aside: {went:?}")
        };
        assert!(!a.exists());
        assert!(to.starts_with(&aside), "{}", to.display());
        assert!(to.to_string_lossy().ends_with("-a.md"));
        assert_eq!(fs::read_to_string(&to).unwrap(), "draft");
    }

    #[test]
    fn rename_moves_the_record_with_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let (a, b) = (dir.path().join("a.md"), dir.path().join("sub/b.md"));
        fs::write(&a, "draft").unwrap();
        note(&db, "chat:1", &a).unwrap();
        rename(&db, "chat:1", &a, &b, ("a.md", "sub/b.md")).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(&b).unwrap(), "draft");
        assert_eq!(status(&db, "chat:1", &b), Status::Owned);
    }

    #[test]
    fn rename_wont_replace_a_file_that_isnt_the_scopes() {
        let dir = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let (a, b) = (dir.path().join("a.md"), dir.path().join("b.md"));
        fs::write(&a, "draft").unwrap();
        fs::write(&b, "the user's").unwrap();
        note(&db, "chat:1", &a).unwrap();
        let err = rename(&db, "chat:1", &a, &b, ("a.md", "b.md")).unwrap_err();
        assert!(err.contains("isn't yours to replace"), "{err}");
        assert_eq!(fs::read_to_string(&b).unwrap(), "the user's");
        assert!(a.exists());
    }
}
