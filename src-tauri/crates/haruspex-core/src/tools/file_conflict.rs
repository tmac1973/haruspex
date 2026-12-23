//! A write whose file is already there, and a second write of one file.
//!
//! In a chat the user is asked: overwrite it, keep both, or cancel. Code
//! sessions, the Shell and jobs replace it, and so does a chat with nobody to
//! ask (the window closed to the tray). A file the same answer wrote is
//! replaced without asking.
//!
//! In a Code session a second whole write of a file in one turn is refused
//! ([`repeat_refusal`]): a model that sends a long file as several writes
//! would keep only the last one. Once a command has run since, or the turn
//! has edited the file, writing it whole again is a fix, and goes through.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::path_util::free_name;
use crate::sync_util::LockExt;
use crate::tools::created_files::job_run_of;
use crate::tools::delegates::{FileConflictDecision, FileConflictRequest};
use crate::tools::registry::{ToolExecContext, ToolModeProfile};
use crate::tools::settings_gates::subtask_parent;

/// Turns remembered before all but the newest are dropped.
const TURNS_KEPT: usize = 256;

type Turn = (String, String);

/// The files a turn wrote; true for one it may write whole again.
type Written = HashMap<PathBuf, bool>;

/// The files each chat and Code turn wrote, by session and turn.
fn written() -> &'static Mutex<HashMap<Turn, Written>> {
    static WRITTEN: OnceLock<Mutex<HashMap<Turn, Written>>> = OnceLock::new();
    WRITTEN.get_or_init(Default::default)
}

fn turn_of(ctx: &ToolExecContext) -> Turn {
    (ctx.session_id.clone(), ctx.turn_id.clone())
}

/// Whether `ctx` is a Code session's turn, or one of its subtasks'. A job's
/// Code turns are not.
fn in_code_session(ctx: &ToolExecContext) -> bool {
    let session = subtask_parent(&ctx.session_id).unwrap_or(&ctx.session_id);
    ctx.profile == ToolModeProfile::Code && job_run_of(session).is_none()
}

/// Change what is kept of the files this Code turn wrote, if it wrote any.
fn change(ctx: &ToolExecContext, f: impl FnOnce(&mut Written)) {
    if !in_code_session(ctx) {
        return;
    }
    if let Some(files) = written().lock_or_recover().get_mut(&turn_of(ctx)) {
        f(files);
    }
}

/// Why this Code turn may not write `target` whole: it already did, and has
/// neither run a command nor edited the file since.
pub fn repeat_refusal(ctx: &ToolExecContext, path: &str, target: &Path) -> Option<String> {
    let mut refused = false;
    change(ctx, |files| refused = files.get(target) == Some(&false));
    refused.then(|| {
        format!(
            "\"{path}\" was already written in this turn, so this write was refused and the file is \
             unchanged: a second write would replace the first rather than add to it. Write each \
             file whole in one call. To change it, use fs_edit_text, copying old_str from the file \
             as it is on disk now, not from this write. To replace it whole, first test what is \
             there with run_command, then write it again."
        )
    })
}

/// A command ran, or a subtask reported: the files this Code turn wrote were
/// tested or reviewed, so each may be written whole once more.
pub fn checked(ctx: &ToolExecContext) {
    change(ctx, |files| {
        files.values_mut().for_each(|again| *again = true)
    });
}

/// This turn edited `target`: if it also wrote it, it may write it whole
/// once more.
pub fn edited(ctx: &ToolExecContext, target: &Path) {
    change(ctx, |files| {
        if let Some(again) = files.get_mut(target) {
            *again = true;
        }
    });
}

/// `from` is gone: deleted, or moved to `to`.
pub fn moved(ctx: &ToolExecContext, from: &Path, to: Option<&Path>) {
    change(ctx, |files| {
        if let (Some(again), Some(to)) = (files.remove(from), to) {
            files.insert(to.to_path_buf(), again);
        }
    });
}

/// Where a write goes.
#[derive(Debug)]
pub struct Destination {
    /// The path as the model should see it.
    pub path: String,
    pub target: PathBuf,
    /// For the model, when the user chose to keep both files.
    pub note: Option<String>,
}

/// Where to write `path`, which resolves to `target`; `Err` is why not to.
/// `resolve` is the tool's own path check, for the name "Keep both" picks.
pub async fn settle(
    ctx: &ToolExecContext,
    path: &str,
    target: PathBuf,
    resolve: impl Fn(&str) -> Result<PathBuf, String> + Send,
) -> Result<Destination, String> {
    let as_asked = |target| Destination {
        path: path.to_string(),
        target,
        note: None,
    };
    let ours = || {
        written()
            .lock_or_recover()
            .get(&turn_of(ctx))
            .is_some_and(|files| files.contains_key(&target))
    };
    if ctx.profile != ToolModeProfile::Chat
        || !target.is_file()
        || ours()
        || !ctx.interaction.can_answer(&ctx.session_id)
    {
        return Ok(as_asked(target));
    }
    let req = FileConflictRequest {
        session_id: ctx.session_id.clone(),
        path: path.to_string(),
        detail: "The file already exists".into(),
    };
    match ctx
        .interaction
        .resolve_file_conflict(req, ctx.cancel.clone())
        .await
    {
        Ok(FileConflictDecision::Overwrite) => Ok(as_asked(target)),
        Ok(FileConflictDecision::KeepBoth) => {
            let free = free_name(path, |name| Ok(resolve(name)?.exists())).map_err(|e| {
                format!(
                    "\"{path}\" already exists and no free name could be found next to it ({e}). \
                     The existing file was left alone. Ask the user for a different filename."
                )
            })?;
            Ok(Destination {
                target: resolve(&free)?,
                note: Some(format!(
                    "{path} already existed and the user chose Keep both, so this was written as \
                     {free}. Leave {path} as it is: don't copy or move the new file onto it."
                )),
                path: free,
            })
        }
        Ok(FileConflictDecision::KeepExisting) => Err(format!(
            "User canceled the write. The file \"{path}\" already exists and the user chose to stop \
             instead of overwriting or renaming. Do NOT retry automatically: briefly explain that \
             the file already exists, and ask how they'd like to proceed (a different filename, \
             overwriting it, or skipping the write)."
        )),
        Err(e) => Err(format!(
            "\"{path}\" already exists and the user couldn't be asked about it ({e}), so nothing \
             was written."
        )),
    }
}

/// Remember that this chat or Code turn wrote `target`.
pub fn wrote(ctx: &ToolExecContext, target: &Path) {
    if ctx.profile != ToolModeProfile::Chat && !in_code_session(ctx) {
        return;
    }
    let turn = turn_of(ctx);
    let mut turns = written().lock_or_recover();
    if turns.len() > TURNS_KEPT {
        turns.retain(|t, _| *t == turn);
    }
    turns
        .entry(turn)
        .or_default()
        .insert(target.to_path_buf(), false);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tools::delegates::{
        ApprovalDecision, ApprovalRequest, InteractionDelegate, UserQuestionRequest,
    };
    use crate::tools::native::fs::tests::ctx_for;
    use async_trait::async_trait;
    use std::sync::Arc;
    use tokio_util::sync::CancellationToken;

    /// A person who gives every conflict one answer, and counts them.
    pub(crate) struct Person {
        pub answer: Result<FileConflictDecision, String>,
        pub asked: Mutex<Vec<String>>,
        /// False once their window is closed.
        pub here: bool,
    }

    impl Person {
        pub(crate) fn who(answer: FileConflictDecision) -> Arc<Self> {
            Arc::new(Self {
                answer: Ok(answer),
                asked: Mutex::default(),
                here: true,
            })
        }
    }

    #[async_trait]
    impl InteractionDelegate for Person {
        fn can_answer(&self, _session_id: &str) -> bool {
            self.here
        }

        async fn ask_user(
            &self,
            _: UserQuestionRequest,
            _: CancellationToken,
        ) -> Result<String, String> {
            Err("not asked here".into())
        }

        async fn request_approval(
            &self,
            _: ApprovalRequest,
            _: CancellationToken,
        ) -> Result<ApprovalDecision, String> {
            Err("not asked here".into())
        }

        async fn resolve_file_conflict(
            &self,
            req: FileConflictRequest,
            _: CancellationToken,
        ) -> Result<FileConflictDecision, String> {
            self.asked.lock_or_recover().push(req.path);
            self.answer.clone()
        }
    }

    async fn settled(ctx: &ToolExecContext, dir: &Path, name: &str) -> Result<Destination, String> {
        settle(ctx, name, dir.join(name), |n| Ok(dir.join(n))).await
    }

    #[tokio::test]
    async fn only_a_chat_with_someone_there_asks() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        std::fs::write(dir.join("a.md"), "mine").unwrap();
        for (profile, here, asks) in [
            (ToolModeProfile::Chat, true, 1),
            (ToolModeProfile::Chat, false, 0),
            (ToolModeProfile::Code, true, 0),
            (ToolModeProfile::Job, true, 0),
        ] {
            let person = Arc::new(Person {
                answer: Ok(FileConflictDecision::Overwrite),
                asked: Mutex::default(),
                here,
            });
            let mut ctx = ctx_for(dir);
            ctx.profile = profile;
            ctx.interaction = person.clone();
            let to = settled(&ctx, dir, "a.md").await.unwrap();
            assert_eq!((to.path.as_str(), to.note), ("a.md", None));
            assert_eq!(
                person.asked.lock_or_recover().len(),
                asks,
                "{profile:?} {here}"
            );
            settled(&ctx, dir, "new.md").await.unwrap();
            assert_eq!(person.asked.lock_or_recover().len(), asks, "a new file");
        }
    }

    #[tokio::test]
    async fn a_file_is_kept_when_the_question_gets_no_answer() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), "mine").unwrap();
        let mut ctx = ctx_for(dir.path());
        ctx.interaction = Arc::new(Person {
            answer: Err("Cancelled".into()),
            asked: Mutex::default(),
            here: true,
        });
        let why = settled(&ctx, dir.path(), "a.md").await.unwrap_err();
        assert!(why.contains("nothing was written"), "{why}");
    }
}
