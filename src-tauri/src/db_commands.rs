use crate::code_tools::git::{self, CodeForkMode};
use crate::db::*;
use haruspex_services::code::project::{self, CodeProjectCreateArgs, CodeProjectMade};

/// Run a database operation on the blocking thread pool.
///
/// Sync `#[tauri::command]`s execute on the main thread, where SQLite
/// work (worst case: deserializing a conversation's `steps` artifacts)
/// stalls the webview. `InstanceDb` is a cloneable handle over the shared
/// connection, so each command clones it and does the real work off-thread.
pub(crate) async fn on_pool<D, T, F>(db: D, f: F) -> Result<T, String>
where
    D: Send + 'static,
    T: Send + 'static,
    F: FnOnce(D) -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || f(db))
        .await
        .map_err(|e| format!("db task panicked: {e}"))?
}

#[tauri::command]
pub async fn db_list_conversations(
    state: tauri::State<'_, UserDb>,
) -> Result<Vec<ConversationSummary>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.list_conversations()).await
}

/// The chats whose messages match `query`; see `InstanceDb::search_conversations`.
#[tauri::command]
pub async fn db_search_conversations(
    state: tauri::State<'_, UserDb>,
    query: String,
) -> Result<Vec<String>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.search_conversations(&query)).await
}

#[tauri::command]
pub async fn db_get_conversation(
    state: tauri::State<'_, UserDb>,
    id: String,
) -> Result<ConversationWithMessages, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.get_conversation(&id)).await
}

#[tauri::command]
pub async fn db_create_conversation(
    state: tauri::State<'_, UserDb>,
    id: String,
    title: String,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.create_conversation(&id, &title)).await
}

#[tauri::command]
pub async fn db_save_message(
    state: tauri::State<'_, UserDb>,
    conversation_id: String,
    role: String,
    content: String,
    tool_calls: Option<String>,
    tool_call_id: Option<String>,
    steps: Option<String>,
) -> Result<i64, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.save_message(
            &conversation_id,
            &role,
            &content,
            tool_calls.as_deref(),
            tool_call_id.as_deref(),
            steps.as_deref(),
        )
    })
    .await
}

/// Update the `steps` JSON for the most recently inserted message in
/// a conversation. Used after the agent loop finishes to attach
/// captured artifacts to the assistant message that was already
/// persisted at the start of streaming.
#[tauri::command]
pub async fn db_update_last_message_steps(
    state: tauri::State<'_, UserDb>,
    conversation_id: String,
    steps: Option<String>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.update_last_message_steps(&conversation_id, steps.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn db_rename_conversation(
    state: tauri::State<'_, UserDb>,
    id: String,
    title: String,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.rename_conversation(&id, &title)).await
}

#[tauri::command]
pub async fn conversation_set_unread(
    state: tauri::State<'_, UserDb>,
    id: String,
    unread: bool,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.set_conversation_unread(&id, unread)).await
}

#[tauri::command]
pub async fn conversation_set_working_dir(
    state: tauri::State<'_, UserDb>,
    id: String,
    path: String,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.set_conversation_working_dir(&id, &path)).await
}

#[tauri::command]
pub async fn conversation_adopt_working_dir(
    state: tauri::State<'_, UserDb>,
    path: String,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.adopt_conversation_working_dir(&path)).await
}

#[tauri::command]
pub async fn db_delete_conversation(
    state: tauri::State<'_, UserDb>,
    core: tauri::State<'_, std::sync::Arc<haruspex_core::HaruspexCore>>,
    tasks: tauri::State<'_, crate::tasks::BackgroundTasks>,
    id: String,
) -> Result<(), String> {
    // Its background tasks go with it.
    tasks.remove_owner(&format!("chat:{id}"));
    let db = state.inner().clone();
    let key = id.clone();
    on_pool(db, move |db| db.delete_conversation(&id)).await?;
    forget_python_sessions(&core, vec![key]);
    Ok(())
}

/// Its Python scratch files, and the sandbox's hold on a working folder no
/// session names any more, go with a deleted session (python_container.rs).
fn forget_python_sessions(core: &std::sync::Arc<haruspex_core::HaruspexCore>, ids: Vec<String>) {
    let core = core.clone();
    tauri::async_runtime::spawn(async move { core.forget_python_sessions(ids).await });
}

#[tauri::command]
pub async fn db_clear_all_conversations(
    state: tauri::State<'_, UserDb>,
    core: tauri::State<'_, std::sync::Arc<haruspex_core::HaruspexCore>>,
    tasks: tauri::State<'_, crate::tasks::BackgroundTasks>,
) -> Result<(), String> {
    tasks.remove_owners_with_prefix("chat:");
    let db = state.inner().clone();
    let ids = on_pool(db.clone(), |db| db.list_conversations())
        .await?
        .into_iter()
        .map(|c| c.id)
        .collect();
    on_pool(db, move |db| db.clear_all_conversations()).await?;
    forget_python_sessions(&core, ids);
    Ok(())
}

#[tauri::command]
pub async fn db_replace_messages(
    state: tauri::State<'_, UserDb>,
    conversation_id: String,
    messages: Vec<MessageInput>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.replace_messages(&conversation_id, &messages)
    })
    .await
}

#[tauri::command]
pub async fn db_truncate_messages(
    state: tauri::State<'_, UserDb>,
    conversation_id: String,
    keep: i64,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.truncate_messages(&conversation_id, keep)).await
}

#[tauri::command]
pub async fn db_create_job(
    state: tauri::State<'_, UserDb>,
    input: JobInput,
) -> Result<i64, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.create_job(&input)).await
}

/// Jobs and Code sessions with their own remote server, and the key each
/// names: Settings → API keys' "Used by".
#[tauri::command]
pub async fn api_key_references(
    state: tauri::State<'_, UserDb>,
) -> Result<Vec<ApiKeyReference>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.api_key_references()).await
}

#[tauri::command]
pub async fn db_list_jobs(state: tauri::State<'_, UserDb>) -> Result<Vec<JobSummary>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.list_jobs()).await
}

#[tauri::command]
pub async fn db_get_job(state: tauri::State<'_, UserDb>, id: i64) -> Result<JobWithSteps, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.get_job(id)).await
}

#[tauri::command]
pub async fn db_update_job(
    state: tauri::State<'_, UserDb>,
    id: i64,
    input: JobInput,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.update_job(id, &input)).await
}

/// Replace a job's inline API key with a reference to one in the key list,
/// leaving every other column alone. Used once, to move legacy inline keys
/// out of the database.
#[tauri::command]
pub async fn db_set_job_api_key_ref(
    state: tauri::State<'_, UserDb>,
    id: i64,
    key_id: String,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.set_job_api_key_ref(id, &key_id)).await
}

#[tauri::command]
pub async fn db_delete_job(
    state: tauri::State<'_, UserDb>,
    core: tauri::State<'_, std::sync::Arc<haruspex_core::HaruspexCore>>,
    id: i64,
) -> Result<(), String> {
    let db = state.inner().clone();
    let secrets = core.secrets.clone();
    on_pool(db, move |db| {
        haruspex_core::job_backup::delete_job(&db, secrets.as_ref(), None, id)
    })
    .await
}

#[tauri::command]
pub async fn db_replace_job_steps(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    steps: Vec<JobStepInput>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.replace_job_steps(job_id, &steps)).await
}

#[tauri::command]
pub async fn db_create_prompt(
    state: tauri::State<'_, UserDb>,
    input: SavedPromptInput,
) -> Result<i64, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.create_prompt(&input)).await
}

#[tauri::command]
pub async fn db_list_prompts(state: tauri::State<'_, UserDb>) -> Result<Vec<SavedPrompt>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.list_prompts()).await
}

#[tauri::command]
pub async fn db_delete_prompt(state: tauri::State<'_, UserDb>, id: i64) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.delete_prompt(id)).await
}

#[tauri::command]
pub async fn db_create_job_run(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    trigger: String,
    step_prompts: Vec<String>,
) -> Result<i64, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.create_job_run(job_id, &trigger, &step_prompts)
    })
    .await
}

#[tauri::command]
pub async fn db_mark_run_started(
    state: tauri::State<'_, UserDb>,
    run_id: i64,
    started_at: i64,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.mark_run_started(run_id, started_at)).await
}

#[tauri::command]
pub async fn db_set_run_environment(
    state: tauri::State<'_, UserDb>,
    run_id: i64,
    model_id: Option<String>,
    model_thinking: Option<bool>,
    model_effort: Option<String>,
    context_size: Option<i64>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.set_run_environment(
            run_id,
            model_id.as_deref(),
            model_thinking,
            model_effort.as_deref(),
            context_size,
        )
    })
    .await
}

#[tauri::command]
pub async fn db_mark_run_finished(
    state: tauri::State<'_, UserDb>,
    run_id: i64,
    status: String,
    finished_at: i64,
    error: Option<String>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.mark_run_finished(run_id, &status, finished_at, error.as_deref())
    })
    .await
}

#[tauri::command]
pub async fn db_mark_run_step_started(
    state: tauri::State<'_, UserDb>,
    run_id: i64,
    ordering: i64,
    started_at: i64,
    prompt_rendered: String,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.mark_run_step_started(run_id, ordering, started_at, &prompt_rendered)
    })
    .await
}

/// Flat parameters because that is the IPC boundary's shape: Tauri passes
/// named args from the JS side, and nesting them behind a struct would change
/// the wire contract for no gain on either side.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn db_mark_run_step_finished(
    state: tauri::State<'_, UserDb>,
    run_id: i64,
    ordering: i64,
    status: String,
    output: Option<String>,
    error: Option<String>,
    finished_at: i64,
    // Token/timing totals for the step. `None` when it ran no model calls,
    // which reads back as "not recorded" rather than as zeros.
    stats: Option<StepStats>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.mark_run_step_finished(
            run_id,
            ordering,
            &status,
            output.as_deref(),
            error.as_deref(),
            finished_at,
            stats.as_ref(),
        )
    })
    .await
}

#[tauri::command]
pub async fn db_list_job_runs(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
) -> Result<Vec<JobRunSummary>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.list_job_runs(job_id)).await
}

#[tauri::command]
pub async fn db_job_runs_set_result(
    state: tauri::State<'_, UserDb>,
    run_id: i64,
    json: String,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.set_run_result(run_id, &json)).await
}

#[tauri::command]
pub async fn db_get_job_run(
    state: tauri::State<'_, UserDb>,
    run_id: i64,
) -> Result<JobRunWithSteps, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.get_job_run(run_id)).await
}

#[tauri::command]
pub async fn db_recover_orphan_runs(state: tauri::State<'_, UserDb>) -> Result<i64, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.recover_orphan_runs()).await
}

#[tauri::command]
pub async fn db_delete_job_run(state: tauri::State<'_, UserDb>, run_id: i64) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.delete_job_run(run_id)).await
}

#[tauri::command]
pub async fn db_delete_all_job_runs(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
) -> Result<i64, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.delete_all_job_runs(job_id)).await
}

#[tauri::command]
pub async fn db_set_job_next_due_at(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    next_due_at: Option<i64>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.set_job_next_due_at(job_id, next_due_at)).await
}

#[tauri::command]
pub async fn db_job_set_archived(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    archived: bool,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.set_job_archived(job_id, archived)).await
}

#[tauri::command]
pub async fn db_list_due_jobs(
    state: tauri::State<'_, UserDb>,
    now_ms: i64,
) -> Result<Vec<JobSummary>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.list_due_jobs(now_ms)).await
}

// --- Code-tab sessions ---------------------------------------------------
// Keyed by id; see db/code_sessions.rs.

#[tauri::command]
pub async fn code_session_list(
    state: tauri::State<'_, haruspex_core::db::UserDb>,
) -> Result<Vec<CodeSessionSummary>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.list_code_sessions()).await
}

/// `wsl_distro` is the picker's distro on Windows (a `\\wsl.localhost\…`
/// root names its own); see `code_tools::wsl::resolve_location`. With
/// `worktree`, the session works in a new git worktree of `root`'s
/// repository instead, as a worktree fork does.
#[tauri::command]
pub async fn code_session_create(
    state: tauri::State<'_, haruspex_core::db::UserDb>,
    root: String,
    wsl_distro: Option<String>,
    backend: Option<String>,
    effort: Option<String>,
    worktree: Option<bool>,
) -> Result<CodeSessionRow, String> {
    let location = crate::code_tools::wsl::resolve_location(wsl_distro.as_deref(), &root).await?;
    let db = state.inner().clone();
    if worktree != Some(true) {
        return on_pool(db, move |db| {
            db.create_code_session_at(&location, backend.as_deref(), effort.as_deref())
        })
        .await;
    }
    // Same as a worktree fork: a new branch at HEAD, beside the repository.
    let place = git::Place::new(location.wsl_distro.clone());
    let wt = git::add_fork_worktree_in(&place, &location.root, NEW_SESSION_BRANCH).await?;
    let inside = crate::code_tools::wsl::CodeLocation {
        wsl_distro: location.wsl_distro,
        root: wt.root.clone(),
    };
    let path = wt.path.clone();
    let made = on_pool(db, move |db| {
        db.create_code_session_in(&inside, Some(&path), backend.as_deref(), effort.as_deref())
    })
    .await;
    if made.is_err() {
        git::discard_worktree(&wt).await;
    }
    made
}

/// A new project folder with an empty git repository, for a new session
/// (`haruspex_services::code::project`).
#[tauri::command]
pub async fn code_project_create(
    parent: String,
    wsl_distro: Option<String>,
    name: String,
) -> Result<CodeProjectMade, String> {
    project::create(&CodeProjectCreateArgs {
        parent,
        wsl_distro,
        name,
    })
    .await
}

/// The branch a new session's worktree starts as, numbered when taken. A
/// new session has no title yet to name it from.
const NEW_SESSION_BRANCH: &str = "session";

#[tauri::command]
pub async fn code_session_load(
    state: tauri::State<'_, haruspex_core::db::UserDb>,
    id: String,
) -> Result<CodeSessionRow, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.load_code_session(&id)).await
}

/// Write the thread after a turn. `notices_seen_at` and `agent_branch` are
/// what the turn told the agent (see `CodeSessionRow`); absent leaves them.
/// With `base`, only while the session is still at that version (see
/// `UserDb::save_code_session_from`).
#[tauri::command]
pub async fn code_session_save(
    state: tauri::State<'_, haruspex_core::db::UserDb>,
    id: String,
    thread: String,
    title: Option<String>,
    notices_seen_at: Option<i64>,
    agent_branch: Option<String>,
    base: Option<i64>,
) -> Result<CodeSessionSaved, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        let saved = db.save_code_session_from(&id, &thread, title.as_deref(), base)?;
        if saved.saved {
            db.set_code_session_seen(&id, notices_seen_at, agent_branch.as_deref())?;
        }
        Ok(saved)
    })
    .await
}

/// Point a session whose folder is gone at another one. See
/// [`InstanceDb::set_code_session_root`].
#[tauri::command]
pub async fn code_session_set_root(
    state: tauri::State<'_, haruspex_core::db::UserDb>,
    id: String,
    root: String,
    wsl_distro: Option<String>,
) -> Result<CodeSessionRow, String> {
    let location = crate::code_tools::wsl::resolve_location(wsl_distro.as_deref(), &root).await?;
    let db = state.inner().clone();
    on_pool(db, move |db| db.set_code_session_location(&id, &location)).await
}

#[tauri::command]
pub async fn code_session_update_meta(
    state: tauri::State<'_, haruspex_core::db::UserDb>,
    id: String,
    patch: CodeSessionMetaPatch,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.update_code_session_meta(&id, &patch)).await
}

#[tauri::command]
pub async fn code_session_delete(
    state: tauri::State<'_, haruspex_core::db::UserDb>,
    core: tauri::State<'_, std::sync::Arc<haruspex_core::HaruspexCore>>,
    tasks: tauri::State<'_, crate::tasks::BackgroundTasks>,
    id: String,
) -> Result<(), String> {
    // Its background tasks go with it.
    tasks.remove_owner(&format!("code:{id}"));
    let key = id.clone();
    let db = state.inner().clone();
    on_pool(db, move |db| db.delete_code_session(&id)).await?;
    forget_python_sessions(&core, vec![key]);
    Ok(())
}

/// Fork `id` at message `at`. `ReadOnly` shares the source's folder and may
/// only read; `Worktree` first makes a git worktree on a new branch beside
/// the repository (see `code_tools::git::add_fork_worktree`) and roots the
/// fork there, writable. A worktree whose session row then fails to save is
/// removed again, branch and all.
#[tauri::command]
pub async fn code_session_fork(
    state: tauri::State<'_, haruspex_core::db::UserDb>,
    id: String,
    at: usize,
    mode: CodeForkMode,
) -> Result<CodeSessionRow, String> {
    let db = state.inner().clone();
    if mode == CodeForkMode::ReadOnly {
        return on_pool(db, move |db| db.fork_code_session(&id, at)).await;
    }
    let source = {
        let id = id.clone();
        on_pool(db.clone(), move |db| db.load_code_session(&id)).await?
    };
    // A WSL session's worktree is made by the distro's git, beside the repo there.
    let place = git::Place::new(source.wsl_distro.clone());
    let wt = git::add_fork_worktree_in(
        &place,
        &source.root,
        &crate::db::code_sessions::fork_title(&source.title),
    )
    .await?;
    let (root, path) = (wt.root.clone(), wt.path.clone());
    let made = on_pool(db, move |db| {
        db.fork_code_session_into(&id, at, Some((&root, &path)))
    })
    .await;
    if made.is_err() {
        git::discard_worktree(&wt).await;
    }
    made
}

#[tauri::command]
pub async fn db_job_runs_list_recent(
    state: tauri::State<'_, UserDb>,
    limit: i64,
) -> Result<Vec<RecentRun>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.list_recent_runs(limit)).await
}

#[tauri::command]
pub async fn db_home_cards_list(state: tauri::State<'_, UserDb>) -> Result<Vec<HomeCard>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.list_home_cards()).await
}

#[tauri::command]
pub async fn db_home_cards_create(
    state: tauri::State<'_, UserDb>,
    id: String,
    card_type: String,
    job_id: Option<i64>,
    size: String,
    config: String,
) -> Result<HomeCard, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.create_home_card(&id, &card_type, job_id, &size, &config)
    })
    .await
}

#[tauri::command]
pub async fn db_home_cards_update(
    state: tauri::State<'_, UserDb>,
    id: String,
    size: Option<String>,
    config: Option<String>,
    notify: Option<bool>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.update_home_card(&id, size.as_deref(), config.as_deref(), notify)
    })
    .await
}

#[tauri::command]
pub async fn db_home_cards_set_result(
    state: tauri::State<'_, UserDb>,
    id: String,
    last_result: String,
    updated_at: i64,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.set_home_card_result(&id, &last_result, updated_at)
    })
    .await
}

#[tauri::command]
pub async fn db_home_cards_delete(
    state: tauri::State<'_, UserDb>,
    id: String,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.delete_home_card(&id)).await
}

#[tauri::command]
pub async fn db_home_cards_reorder(
    state: tauri::State<'_, UserDb>,
    ids: Vec<String>,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.reorder_home_cards(&ids)).await
}

#[tauri::command]
pub async fn db_email_requests_get(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    message_id: String,
) -> Result<Option<EmailRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.email_request_get(job_id, &message_id)).await
}

/// Record a request the job hasn't seen. Returns whether it was added.
#[tauri::command]
pub async fn db_email_requests_insert(
    state: tauri::State<'_, UserDb>,
    row: NewEmailRequest,
) -> Result<bool, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.email_request_insert(&row)).await
}

#[tauri::command]
pub async fn db_email_requests_update(
    state: tauri::State<'_, UserDb>,
    id: i64,
    patch: EmailRequestPatch,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.email_request_update(id, &patch)).await
}

#[tauri::command]
pub async fn db_email_requests_list(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    limit: i64,
) -> Result<Vec<EmailRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.email_requests_list(job_id, limit)).await
}

#[tauri::command]
pub async fn db_email_requests_open(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
) -> Result<Vec<EmailRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.email_requests_open(job_id)).await
}

#[tauri::command]
pub async fn db_email_requests_thread(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    thread_id: String,
) -> Result<Vec<EmailRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.email_requests_thread(job_id, &thread_id)).await
}

/// The row whose reply has this Message-ID, in any job.
#[tauri::command]
pub async fn db_email_requests_by_reply_id(
    state: tauri::State<'_, UserDb>,
    reply_message_id: String,
) -> Result<Option<EmailRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.email_request_by_reply_id(&reply_message_id)
    })
    .await
}

#[tauri::command]
pub async fn db_email_requests_count_since(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    since_ms: i64,
) -> Result<i64, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.email_requests_count_since(job_id, since_ms)
    })
    .await
}

#[tauri::command]
pub async fn db_email_requests_prune(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
) -> Result<usize, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.email_requests_prune(job_id)).await
}

#[tauri::command]
pub async fn db_github_requests_get(
    state: tauri::State<'_, UserDb>,
    id: i64,
) -> Result<Option<GitHubRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.github_request_get(id)).await
}

/// Record a trigger the job hasn't seen. Returns the new row's id, or null
/// when it already had that comment.
#[tauri::command]
pub async fn db_github_requests_insert(
    state: tauri::State<'_, UserDb>,
    row: NewGitHubRequest,
) -> Result<Option<i64>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.github_request_insert(&row)).await
}

#[tauri::command]
pub async fn db_github_requests_update(
    state: tauri::State<'_, UserDb>,
    id: i64,
    patch: GitHubRequestPatch,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.github_request_update(id, &patch)).await
}

#[tauri::command]
pub async fn db_github_requests_list(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    limit: i64,
) -> Result<Vec<GitHubRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.github_requests_list(job_id, limit)).await
}

#[tauri::command]
pub async fn db_github_requests_open(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
) -> Result<Vec<GitHubRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.github_requests_open(job_id)).await
}

#[tauri::command]
pub async fn db_github_requests_issue(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    repo: String,
    issue_number: i64,
) -> Result<Vec<GitHubRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.github_requests_issue(job_id, &repo, issue_number)
    })
    .await
}

#[tauri::command]
pub async fn db_github_requests_by_comment(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    comment_id: i64,
) -> Result<Option<GitHubRequestRow>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.github_request_by_comment(job_id, comment_id)
    })
    .await
}

#[tauri::command]
pub async fn db_github_requests_count_since(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    since_ms: i64,
) -> Result<i64, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.github_requests_count_since(job_id, since_ms)
    })
    .await
}

#[tauri::command]
pub async fn db_github_requests_active_for_issue(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    repo: String,
    issue_number: i64,
) -> Result<bool, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.github_requests_active_for_issue(job_id, &repo, issue_number)
    })
    .await
}

#[tauri::command]
pub async fn db_github_requests_prune(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
) -> Result<GitHubRequestPruned, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.github_requests_prune(job_id)).await
}

#[tauri::command]
pub async fn db_github_request_cursor_get(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    repo: String,
) -> Result<Option<i64>, String> {
    let db = state.inner().clone();
    on_pool(db, move |db| db.github_request_cursor_get(job_id, &repo)).await
}

#[tauri::command]
pub async fn db_github_request_cursor_set(
    state: tauri::State<'_, UserDb>,
    job_id: i64,
    repo: String,
    polled_at: i64,
) -> Result<(), String> {
    let db = state.inner().clone();
    on_pool(db, move |db| {
        db.github_request_cursor_set(job_id, &repo, polled_at)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> InstanceDb {
        InstanceDb::open_in_memory()
    }

    #[test]
    fn on_pool_runs_the_work_against_the_shared_connection() {
        let db = test_db();
        tauri::async_runtime::block_on(async {
            on_pool(db.clone(), |db| {
                db.user().create_conversation("c1", "Hello")
            })
            .await
            .unwrap();
            let list = on_pool(db.clone(), |db| db.user().list_conversations())
                .await
                .unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].id, "c1");
            assert_eq!(list[0].title, "Hello");
        });
        // The clone wrote through to the original handle.
        assert_eq!(db.user().list_conversations().unwrap().len(), 1);
    }

    #[test]
    fn on_pool_passes_the_work_error_through_unchanged() {
        let db = test_db();
        let out = tauri::async_runtime::block_on(on_pool(db, |_db| {
            Err::<(), _>("no such conversation".to_string())
        }));
        assert_eq!(out, Err("no such conversation".to_string()));
    }

    #[test]
    fn on_pool_turns_a_panic_into_an_error_instead_of_unwinding() {
        let db = test_db();
        let out: Result<(), String> =
            tauri::async_runtime::block_on(on_pool(db, |_db| panic!("boom")));
        let err = out.unwrap_err();
        assert!(err.starts_with("db task panicked"), "{err}");
    }
}
