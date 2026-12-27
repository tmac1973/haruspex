//! Writing subtasks: with Settings → Code → Subtasks at Read and write, a
//! `delegate` call in mode `write` hands a change to a child agent that works
//! in its own copy of the project: a git worktree made from the session's
//! folder as it is right then, uncommitted changes included, with the
//! folder's ignored dependency folders shared. Git runs on the host
//! (`code_tools/subtask_git.rs` in the app), which also knows WSL; core asks
//! through [`SubtaskWorktreeHost`].
//!
//! When the child finishes, its changes come back as one patch, applied to
//! the folder one subtask at a time per session, under the parent turn's
//! write guard (the folder's lease, and the files saved for Rewind): as it
//! is, or through a three-way merge when the folder changed meanwhile, and
//! not at all on a conflict, which keeps the copy for the parent to work
//! from. A subtask that stops or fails has its changes dropped. Mirrors the
//! window's `subtaskApply.ts` and `subtaskRun.ts` before #1607 removed them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

pub use crate::subtask_worktree::{
    SubtaskApplied, SubtaskPatch, SubtaskWorktree, SubtaskWorktreeHost,
};

use crate::code_writes::TurnWriteGuard;
use crate::events::SubtaskApplyCard;
use crate::sync_util::LockExt;
use crate::tools::{ApprovalDecision, ApprovalRequest, InteractionDelegate, UserQuestionRequest};

/// The session's folder as git sees it: the WSL distro, if any, and the path.
pub fn git_folder(workdir: &Path) -> (Option<String>, String) {
    let text = workdir.to_string_lossy();
    match crate::wsl_path::parse_wsl_unc(&text) {
        Some((distro, linux)) => (Some(distro), linux),
        None => (None, text.into_owned()),
    }
}

/// A git path as the tools reach it: through the distro's share in WSL.
pub fn host_folder(path: &str, wsl: Option<&str>) -> PathBuf {
    crate::wsl_path::session_folder(path, wsl).unwrap_or_else(|_| PathBuf::from(path))
}

/// Why a worktree couldn't be made, as the parent is told.
pub fn worktree_refusal(why: &str) -> String {
    let lower = why.to_lowercase();
    if lower.contains("not in a git repository")
        || lower.contains("not a git repository")
        || lower.contains("git is not installed")
    {
        format!(
            "Write subtasks need a git repository ({why}). Use mode \"read\", or make the change yourself."
        )
    } else {
        format!("Couldn't make a copy of the folder for the subtask: {why}")
    }
}

/// The session folder's repository top, from where the worktree put that
/// folder: a patch's paths are relative to the top.
pub fn repo_top_of(session_root: &str, wt: &SubtaskWorktree) -> String {
    let trim = |p: &str| p.trim_end_matches(['/', '\\']).to_string();
    let top = trim(&wt.path);
    let root = trim(&wt.root);
    let here = trim(session_root);
    if root == top || !root.starts_with(&top) {
        return here;
    }
    let rel = &root[top.len()..];
    match here.strip_suffix(rel) {
        Some(prefix) => prefix.to_string(),
        None => here,
    }
}

/// `file` (relative to the repository top) under `top`.
pub fn repo_file(top: &str, file: &str) -> String {
    let sep = if top.contains('\\') && !top.contains('/') {
        "\\"
    } else {
        "/"
    };
    format!(
        "{top}{sep}{}",
        file.split('/').collect::<Vec<_>>().join(sep)
    )
}

/// A task that says to leave the files alone ("Do not touch any files.").
pub fn leaves_files(task: &str) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)\b(?:do not|don't|never|without)\s+(?:touch|chang|modif|edit|writ)\w*\s+(?:any\s+|the\s+)?files?\b",
        )
        .expect("leave-files pattern")
    })
    .is_match(task)
}

/// What a writer that ended without changing a file is told, once.
pub const NO_CHANGE_NUDGE: &str = "You stopped before doing the task: you haven't changed any files yet. Make the change now with fs_write_text / fs_edit_text — don't describe it, do it — run the project's tests for what you changed, then give your report. If the task truly needs no change, give your whole report again and say why. Only your next reply is passed on.";

/// What a writing subtask may do in its folder.
pub fn write_rules(linked: &[String]) -> String {
    let shared = match linked.len() {
        0 => " Dependencies may not be installed here; if a build needs them, say so in the report rather than installing.".to_string(),
        1 => format!(
            " {} is shared with the original folder: use what is installed, but don't install, upgrade or delete anything in it.",
            linked[0]
        ),
        _ => format!(
            " {} are shared with the original folder: use what is installed, but don't install, upgrade or delete anything in them.",
            linked.join(", ")
        ),
    };
    format!(
        "This folder is your own copy of the project, made for this task from the original as it was when you started. Edit files and run commands here; when you finish, your changes are applied to the original for you. Don't commit, and don't touch anything outside this folder.{shared} A command may need the user's approval; if it is denied, take another way or say so in the report."
    )
}

/// A writing subtask's commands go to the parent's user, named as the
/// subtask's; its questions get no answer. `waiting` hears when a command
/// waits for the user and when it no longer does.
pub struct WritingSubtask {
    pub parent: Arc<dyn InteractionDelegate>,
    pub parent_session: String,
    pub label: String,
    pub waiting: Arc<dyn Fn(bool) + Send + Sync>,
}

#[async_trait]
impl InteractionDelegate for WritingSubtask {
    fn can_ask(&self) -> bool {
        false
    }

    async fn ask_user(
        &self,
        req: UserQuestionRequest,
        cancel: CancellationToken,
    ) -> Result<String, String> {
        crate::tools::HeadlessInteractionDelegate
            .ask_user(req, cancel)
            .await
    }

    async fn request_approval(
        &self,
        mut req: ApprovalRequest,
        cancel: CancellationToken,
    ) -> Result<ApprovalDecision, String> {
        // Asked as the parent's session, whose "Allow for this session" and
        // dialog it is, with the subtask named.
        req.session_id = self.parent_session.clone();
        if let Some(payload) = req.payload.as_object_mut() {
            payload.insert("subtask".into(), self.label.clone().into());
        }
        (self.waiting)(true);
        let decision = self.parent.request_approval(req, cancel).await;
        (self.waiting)(false);
        decision
    }
}

/// How long to wait between asks while another session holds the folder.
pub const LEASE_RETRY: Duration = Duration::from_secs(2);

/// One apply at a time per session, in the order subtasks finish.
fn apply_lock(session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut map = LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock_or_recover();
    map.retain(|_, lock| Arc::strong_count(lock) > 1);
    map.entry(session_id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// What became of a writer's changes, and the patch when they weren't applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BroughtBack {
    pub card: SubtaskApplyCard,
    pub patch: Option<String>,
}

fn card(status: &str, files: Vec<String>) -> SubtaskApplyCard {
    SubtaskApplyCard {
        status: status.into(),
        files,
        worktree: None,
        message: None,
    }
}

/// Where a writer's changes go back to.
pub struct ApplyTarget<'a> {
    pub host: &'a dyn SubtaskWorktreeHost,
    pub session_id: &'a str,
    /// The session's folder, as git names it.
    pub folder: &'a str,
    pub wsl: Option<&'a str>,
    /// The parent turn's write guard.
    pub guard: Option<Arc<TurnWriteGuard>>,
    /// The subtask's own stop: it ends a wait for the folder.
    pub stop: CancellationToken,
}

async fn discard_quietly(target: &ApplyTarget<'_>, wt: &SubtaskWorktree) {
    if let Err(e) = target.host.discard(&wt.path, target.wsl).await {
        log::warn!("[code] discarding a subtask worktree failed: {e}");
    }
}

/// A writer's changes: applied to the folder when it finished (`done`),
/// dropped when it stopped or failed.
pub async fn bring_back(target: &ApplyTarget<'_>, wt: &SubtaskWorktree, done: bool) -> BroughtBack {
    if !done {
        discard_quietly(target, wt).await;
        return BroughtBack {
            card: card("discarded", Vec::new()),
            patch: None,
        };
    }
    match apply_changes(target, wt).await {
        Ok(back) => back,
        Err(message) => BroughtBack {
            card: SubtaskApplyCard {
                worktree: Some(wt.path.clone()),
                message: Some(message),
                ..card("kept", Vec::new())
            },
            patch: None,
        },
    }
}

async fn apply_changes(
    target: &ApplyTarget<'_>,
    wt: &SubtaskWorktree,
) -> Result<BroughtBack, String> {
    let SubtaskPatch { patch, files } = target.host.diff(&wt.path, &wt.base, target.wsl).await?;
    if patch.trim().is_empty() {
        discard_quietly(target, wt).await;
        return Ok(BroughtBack {
            card: card("none", Vec::new()),
            patch: None,
        });
    }
    let lock = apply_lock(target.session_id);
    let _turn = lock.lock().await;
    let top = repo_top_of(target.folder, wt);
    let paths: Vec<String> = files
        .iter()
        .map(|f| {
            host_folder(&repo_file(&top, f), target.wsl)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    // Another session may be writing in the folder: wait for it.
    let before = match &target.guard {
        None => None,
        Some(guard) => loop {
            match guard.before_write(&paths).await {
                Ok(before) => break Some(before),
                Err(_) if target.stop.is_cancelled() => {
                    return Ok(BroughtBack {
                        card: SubtaskApplyCard {
                            worktree: Some(wt.path.clone()),
                            ..card("kept", files)
                        },
                        patch: Some(patch),
                    });
                }
                Err(_) => {
                    tokio::select! {
                        () = tokio::time::sleep(LEASE_RETRY) => {}
                        () = target.stop.cancelled() => {}
                    }
                }
            }
        },
    };
    let applied = target.host.apply(target.folder, &patch, target.wsl).await?;
    if let (Some(guard), Some(before)) = (&target.guard, before) {
        guard
            .after_write(
                crate::agent::iteration::current_tool_call_id(),
                &paths,
                before,
            )
            .await;
    }
    match applied {
        SubtaskApplied::Conflict { files, message } => Ok(BroughtBack {
            card: SubtaskApplyCard {
                worktree: Some(wt.path.clone()),
                message: Some(message),
                ..card("conflict", files)
            },
            patch: Some(patch),
        }),
        SubtaskApplied::Applied { files } => {
            discard_quietly(target, wt).await;
            Ok(BroughtBack {
                card: card("applied", files),
                patch: None,
            })
        }
    }
}

/// The most of a conflicting patch the parent is shown.
pub const CONFLICT_PATCH_BYTES: usize = 16_000;

/// The parent's account of what became of a writer's changes.
pub fn apply_text(back: &BroughtBack) -> String {
    let c = &back.card;
    let files = c.files.join(", ");
    let worktree = c.worktree.as_deref().unwrap_or("");
    match c.status.as_str() {
        "none" => "\n\nIt changed no files.".into(),
        "applied" => format!(
            "\n\nIts changes are applied to the folder: {files}. Check them before building on them."
        ),
        "discarded" => "\n\nIts changes were not applied.".into(),
        "kept" => match &c.message {
            Some(why) => format!("\n\nIts changes were not applied ({why}). They are in {worktree}."),
            None => format!(
                "\n\nIts changes were not applied: stopped while waiting for the folder. They are in {worktree}."
            ),
        },
        _ => {
            let why = c.message.as_deref().map(|m| format!(" {m}")).unwrap_or_default();
            let patch = back.patch.as_deref().unwrap_or("");
            let shown = crate::text_util::truncate_with_note(patch, CONFLICT_PATCH_BYTES)
                .unwrap_or_else(|| patch.to_string());
            format!(
                "\n\nIts changes were NOT applied: they conflict with changes made in the folder meanwhile ({files}).{why}\nIts copy is kept at {worktree}. Make the change yourself; its patch:\n{shown}"
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(path: &str, root: &str) -> SubtaskWorktree {
        SubtaskWorktree {
            path: path.into(),
            root: root.into(),
            base: "abc".into(),
            linked: Vec::new(),
        }
    }

    #[test]
    fn the_repository_top_comes_from_where_the_worktree_put_the_folder() {
        let tree = wt(
            "/r-worktrees/.subtasks/s-1",
            "/r-worktrees/.subtasks/s-1/app/web",
        );
        assert_eq!(repo_top_of("/home/t/r/app/web", &tree), "/home/t/r");
        assert_eq!(repo_top_of("/home/t/r/", &wt("/w", "/w")), "/home/t/r");
        assert_eq!(repo_file("/home/t/r", "src/a.ts"), "/home/t/r/src/a.ts");
        assert_eq!(repo_file(r"C:\r", "src/a.ts"), r"C:\r\src\a.ts");
    }

    #[test]
    fn a_task_can_say_to_leave_the_files_alone() {
        assert!(leaves_files("Review the parser. Do not touch any files."));
        assert!(leaves_files("check it without changing the files"));
        assert!(!leaves_files("Add a high-score table."));
    }

    #[test]
    fn no_repository_is_named_as_such() {
        assert!(worktree_refusal("fatal: not a git repository")
            .starts_with("Write subtasks need a git repository"));
        assert!(worktree_refusal("disk full").starts_with("Couldn't make a copy"));
    }

    #[test]
    fn the_rules_name_the_shared_folders() {
        assert!(write_rules(&[]).contains("Dependencies may not be installed here"));
        assert!(write_rules(&["node_modules".into()]).contains("node_modules is shared"));
        assert!(write_rules(&["node_modules".into(), ".venv".into()])
            .contains("node_modules, .venv are shared"));
    }

    #[test]
    fn the_parent_reads_what_became_of_the_changes() {
        let back = |status: &str, files: &[&str], worktree: Option<&str>, message: Option<&str>| {
            BroughtBack {
                card: SubtaskApplyCard {
                    status: status.into(),
                    files: files.iter().map(|f| f.to_string()).collect(),
                    worktree: worktree.map(Into::into),
                    message: message.map(Into::into),
                },
                patch: Some("diff --git a/x b/x".into()),
            }
        };
        assert_eq!(
            apply_text(&back("none", &[], None, None)),
            "\n\nIt changed no files."
        );
        assert!(apply_text(&back("applied", &["a.ts", "b.ts"], None, None))
            .contains("applied to the folder: a.ts, b.ts."));
        assert!(apply_text(&back("kept", &[], Some("/w"), None))
            .ends_with("stopped while waiting for the folder. They are in /w."));
        let conflict = apply_text(&back("conflict", &["a.ts"], Some("/w"), Some("CONFLICT")));
        assert!(conflict.contains("NOT applied"));
        assert!(conflict.contains("(a.ts). CONFLICT"));
        assert!(conflict.ends_with("its patch:\ndiff --git a/x b/x"));
    }

    /// Applies a patch that is `<file>\n<text>` by writing the file.
    struct OneFile;

    #[async_trait]
    impl SubtaskWorktreeHost for OneFile {
        async fn create(
            &self,
            _: &str,
            _: &str,
            _: Option<&str>,
        ) -> Result<SubtaskWorktree, String> {
            unreachable!()
        }
        async fn diff(&self, _: &str, _: &str, _: Option<&str>) -> Result<SubtaskPatch, String> {
            Ok(SubtaskPatch {
                patch: "a.txt\nnew".into(),
                files: vec!["a.txt".into()],
            })
        }
        async fn apply(
            &self,
            folder: &str,
            patch: &str,
            _: Option<&str>,
        ) -> Result<SubtaskApplied, String> {
            let (file, text) = patch.split_once('\n').unwrap();
            std::fs::write(Path::new(folder).join(file), text).unwrap();
            Ok(SubtaskApplied::Applied {
                files: vec![file.into()],
            })
        }
        async fn discard(&self, _: &str, _: Option<&str>) -> Result<(), String> {
            Ok(())
        }
    }

    fn guard_for(
        host: &Arc<crate::code_writes::LocalCodeWriteHost>,
        session: &str,
        folder: &Path,
    ) -> Arc<TurnWriteGuard> {
        Arc::new(TurnWriteGuard::new(
            host.clone(),
            crate::code_writes::TurnWriteGuardOptions {
                session_id: session.into(),
                title: session.into(),
                owner: "core".into(),
                folder: folder.to_path_buf(),
                turn_at: None,
                user: None,
            },
        ))
    }

    #[tokio::test(start_paused = true)]
    async fn the_changes_wait_for_the_folder_and_count_as_the_parent_turns() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().to_path_buf();
        std::fs::write(folder.join("a.txt"), "old").unwrap();
        let leases = Arc::new(crate::code_writes::LocalCodeWriteHost::default());
        // Another session is writing in the folder.
        let other = guard_for(&leases, "other", &folder);
        other.before_command().await.unwrap();
        let parent = guard_for(&leases, "code-1", &folder);
        let folder_text = folder.to_string_lossy().into_owned();
        let target = ApplyTarget {
            host: &OneFile,
            session_id: "code-1",
            folder: &folder_text,
            wsl: None,
            guard: Some(parent.clone()),
            stop: CancellationToken::new(),
        };
        let tree = wt("/w", "/w");
        let applying = bring_back(&target, &tree, true);
        tokio::pin!(applying);
        // It waits while the other session holds the folder.
        tokio::select! {
            _ = &mut applying => panic!("applied while another session held the folder"),
            () = tokio::time::sleep(LEASE_RETRY * 3) => {}
        }
        assert_eq!(
            std::fs::read_to_string(folder.join("a.txt")).unwrap(),
            "old"
        );
        other.finish().await;
        let back = applying.await;
        assert_eq!(back.card.status, "applied");
        assert_eq!(
            std::fs::read_to_string(folder.join("a.txt")).unwrap(),
            "new"
        );
        // The parent turn's own change, with the text it had before.
        let changes = parent.changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].before.as_deref(), Some("old"));
        assert_eq!(changes[0].after.as_deref(), Some("new"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stop_while_waiting_for_the_folder_keeps_the_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().to_path_buf();
        let leases = Arc::new(crate::code_writes::LocalCodeWriteHost::default());
        let other = guard_for(&leases, "other", &folder);
        other.before_command().await.unwrap();
        let stop = CancellationToken::new();
        let folder_text = folder.to_string_lossy().into_owned();
        let target = ApplyTarget {
            host: &OneFile,
            session_id: "code-2",
            folder: &folder_text,
            wsl: None,
            guard: Some(guard_for(&leases, "code-2", &folder)),
            stop: stop.clone(),
        };
        let stopper = stop.clone();
        tokio::spawn(async move {
            tokio::time::sleep(LEASE_RETRY).await;
            stopper.cancel();
        });
        let back = bring_back(&target, &wt("/w/s-1", "/w/s-1"), true).await;
        assert_eq!(back.card.status, "kept");
        assert_eq!(back.card.worktree.as_deref(), Some("/w/s-1"));
        assert!(back.patch.is_some());
        assert!(apply_text(&back)
            .ends_with("stopped while waiting for the folder. They are in /w/s-1."));
    }

    #[tokio::test]
    async fn a_writer_that_stopped_has_its_changes_dropped() {
        let target = ApplyTarget {
            host: &OneFile,
            session_id: "code-3",
            folder: "/nowhere",
            wsl: None,
            guard: None,
            stop: CancellationToken::new(),
        };
        let back = bring_back(&target, &wt("/w", "/w"), false).await;
        assert_eq!(back.card.status, "discarded");
        assert_eq!(apply_text(&back), "\n\nIts changes were not applied.");
    }
}
