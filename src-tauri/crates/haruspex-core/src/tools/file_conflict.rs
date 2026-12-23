//! A write whose file is already there.
//!
//! In a chat the user is asked: overwrite it, keep both, or cancel. Code
//! sessions, the Shell and jobs replace it, and so does a chat with nobody to
//! ask (the window closed to the tray). A file the same answer wrote is
//! replaced without asking.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::path_util::free_name;
use crate::sync_util::LockExt;
use crate::tools::delegates::{FileConflictDecision, FileConflictRequest};
use crate::tools::registry::{ToolExecContext, ToolModeProfile};

/// Turns remembered before all but the newest are dropped.
const TURNS_KEPT: usize = 256;

type Turn = (String, String);

/// The files each chat turn wrote, by session and turn.
fn written() -> &'static Mutex<HashMap<Turn, HashSet<PathBuf>>> {
    static WRITTEN: OnceLock<Mutex<HashMap<Turn, HashSet<PathBuf>>>> = OnceLock::new();
    WRITTEN.get_or_init(Default::default)
}

fn turn_of(ctx: &ToolExecContext) -> Turn {
    (ctx.session_id.clone(), ctx.turn_id.clone())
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
            .is_some_and(|files| files.contains(&target))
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

/// Remember that this chat turn wrote `target`.
pub fn wrote(ctx: &ToolExecContext, target: &Path) {
    if ctx.profile != ToolModeProfile::Chat {
        return;
    }
    let turn = turn_of(ctx);
    let mut turns = written().lock_or_recover();
    if turns.len() > TURNS_KEPT {
        turns.retain(|t, _| *t == turn);
    }
    turns.entry(turn).or_default().insert(target.to_path_buf());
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
