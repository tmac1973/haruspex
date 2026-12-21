//! Owner-only HTTP RPC handlers for Home cards, Jobs, and Job runs.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::Deserialize;
use serde_json::Value;

use crate::db::{JobInput, JobStepInput, StepStats};
use crate::http_api::routes::{redacted_error, HttpApiState};
use crate::http_api::rpc_util::{bad_args, err_500, ok_json, user_db};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeCardCreateArgs {
    id: String,
    card_type: String,
    #[serde(default)]
    job_id: Option<i64>,
    size: String,
    config: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeCardUpdateArgs {
    id: String,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    config: Option<String>,
    #[serde(default)]
    notify: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeCardSetResultArgs {
    id: String,
    last_result: String,
    updated_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StringIdArgs {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeCardReorderArgs {
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecentRunsArgs {
    #[serde(default = "default_recent_limit")]
    limit: i64,
}

fn default_recent_limit() -> i64 {
    20
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobIdArgs {
    #[serde(alias = "id")]
    job_id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunIdArgs {
    #[serde(alias = "id")]
    run_id: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateJobArgs {
    input: JobInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateJobArgs {
    id: i64,
    input: JobInput,
}

/// Hold a job's working folder to its user's folders (`workspaces`), when
/// they are held to some: the folder a run works in.
fn check_job_folder(
    state: &HttpApiState,
    role: &crate::http_api::Role,
    input: &mut JobInput,
) -> Result<(), String> {
    let Some(roots) = state.core.roots_for(role.user_id())? else {
        return Ok(());
    };
    if input.working_dir.trim().is_empty() {
        return Ok(());
    }
    let canon =
        crate::workspaces::check_folder(&input.working_dir, &state.core.data_dir, Some(&roots))?;
    input.working_dir = canon.to_string_lossy().into_owned();
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetArchivedArgs {
    job_id: i64,
    archived: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListDueArgs {
    now_ms: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetNextDueArgs {
    job_id: i64,
    #[serde(default)]
    next_due_at: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplaceJobStepsArgs {
    job_id: i64,
    steps: Vec<JobStepInput>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateRunArgs {
    job_id: i64,
    trigger: String,
    step_prompts: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkRunStartedArgs {
    run_id: i64,
    started_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetRunEnvArgs {
    run_id: i64,
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    model_thinking: Option<bool>,
    #[serde(default)]
    model_effort: Option<String>,
    #[serde(default)]
    context_size: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetRunResultArgs {
    run_id: i64,
    #[serde(alias = "resultJson")]
    json: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkRunFinishedArgs {
    run_id: i64,
    status: String,
    finished_at: i64,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkStepStartedArgs {
    run_id: i64,
    ordering: i64,
    started_at: i64,
    prompt_rendered: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JobIdLimitArgs {
    job_id: i64,
    #[serde(default = "default_recent_limit")]
    limit: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkStepFinishedArgs {
    run_id: i64,
    ordering: i64,
    status: String,
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    error: Option<String>,
    finished_at: i64,
    #[serde(default)]
    stats: Option<StepStats>,
}

/// Dispatch Home cards, Jobs, and Job runs Owner RPCs. Returns `None` if `cmd`
/// is not handled by this module.
pub fn dispatch(
    state: &HttpApiState,
    role: &crate::http_api::Role,
    cmd: &str,
    args: Value,
) -> Option<axum::response::Response> {
    let resp = match cmd {
        // --- Home cards ---
        "db_home_cards_list" => match user_db!(state, role, some).list_home_cards() {
            Ok(v) => ok_json(v),
            Err(e) => err_500(state, &e),
        },
        "db_home_cards_create" => {
            let a: HomeCardCreateArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).create_home_card(
                &a.id,
                &a.card_type,
                a.job_id,
                &a.size,
                &a.config,
            ) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "db_home_cards_update" => {
            let a: HomeCardUpdateArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).update_home_card(
                &a.id,
                a.size.as_deref(),
                a.config.as_deref(),
                a.notify,
            ) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_home_cards_set_result" => {
            let a: HomeCardSetResultArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).set_home_card_result(
                &a.id,
                &a.last_result,
                a.updated_at,
            ) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_home_cards_delete" => {
            let a: StringIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).delete_home_card(&a.id) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_home_cards_reorder" => {
            let a: HomeCardReorderArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).reorder_home_cards(&a.ids) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        // The window's name for it (`db_commands.rs`), and the one core answered first.
        "db_job_runs_list_recent" | "db_recent_runs_list" => {
            let a: RecentRunsArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).list_recent_runs(a.limit) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }

        // --- Jobs ---
        "db_list_jobs" => match user_db!(state, role, some).list_jobs() {
            Ok(v) => ok_json(v),
            Err(e) => err_500(state, &e),
        },
        "db_get_job" => {
            let a: JobIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).get_job(a.job_id) {
                Ok(v) => ok_json(v),
                Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
            }
        }
        "db_create_job" => {
            let mut a: CreateJobArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            if let Err(e) = check_job_folder(state, role, &mut a.input) {
                return Some(
                    redacted_error(&state.core, StatusCode::FORBIDDEN, &e).into_response(),
                );
            }
            match user_db!(state, role, some).create_job(&a.input) {
                Ok(id) => ok_json(id),
                Err(e) => err_500(state, &e),
            }
        }
        "db_update_job" => {
            let mut a: UpdateJobArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            if let Err(e) = check_job_folder(state, role, &mut a.input) {
                return Some(
                    redacted_error(&state.core, StatusCode::FORBIDDEN, &e).into_response(),
                );
            }
            match user_db!(state, role, some).update_job(a.id, &a.input) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_delete_job" => {
            let a: JobIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            let db = user_db!(state, role, some);
            let secrets = state.core.secrets.as_ref();
            match crate::job_backup::delete_job(&db, secrets, role.user_id(), a.job_id) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_job_set_archived" => {
            let a: SetArchivedArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).set_job_archived(a.job_id, a.archived) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_list_due_jobs" => {
            let a: ListDueArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).list_due_jobs(a.now_ms) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "db_set_job_next_due_at" => {
            let a: SetNextDueArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).set_job_next_due_at(a.job_id, a.next_due_at) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_replace_job_steps" => {
            let a: ReplaceJobStepsArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).replace_job_steps(a.job_id, &a.steps) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }

        // --- Job runs ---
        "db_list_job_runs" => {
            let a: JobIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).list_job_runs(a.job_id) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "db_get_job_run" => {
            let a: RunIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).get_job_run(a.run_id) {
                Ok(v) => ok_json(v),
                Err(e) => redacted_error(&state.core, StatusCode::NOT_FOUND, &e).into_response(),
            }
        }
        "db_create_job_run" => {
            let a: CreateRunArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).create_job_run(a.job_id, &a.trigger, &a.step_prompts)
            {
                Ok(id) => ok_json(id),
                Err(e) => err_500(state, &e),
            }
        }
        "db_delete_job_run" => {
            let a: RunIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).delete_job_run(a.run_id) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_delete_all_job_runs" => {
            let a: JobIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).delete_all_job_runs(a.job_id) {
                Ok(n) => ok_json(n),
                Err(e) => err_500(state, &e),
            }
        }
        "db_mark_run_started" => {
            let a: MarkRunStartedArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).mark_run_started(a.run_id, a.started_at) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_set_run_environment" => {
            let a: SetRunEnvArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).set_run_environment(
                a.run_id,
                a.model_id.as_deref(),
                a.model_thinking,
                a.model_effort.as_deref(),
                a.context_size,
            ) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_job_runs_set_result" => {
            let a: SetRunResultArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).set_run_result(a.run_id, &a.json) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_mark_run_finished" => {
            let a: MarkRunFinishedArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).mark_run_finished(
                a.run_id,
                &a.status,
                a.finished_at,
                a.error.as_deref(),
            ) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_mark_run_step_started" => {
            let a: MarkStepStartedArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).mark_run_step_started(
                a.run_id,
                a.ordering,
                a.started_at,
                &a.prompt_rendered,
            ) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_mark_run_step_finished" => {
            let a: MarkStepFinishedArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).mark_run_step_finished(
                a.run_id,
                a.ordering,
                &a.status,
                a.output.as_deref(),
                a.error.as_deref(),
                a.finished_at,
                a.stats.as_ref(),
            ) {
                Ok(()) => ok_json(Value::Null),
                Err(e) => err_500(state, &e),
            }
        }
        "db_recover_orphan_runs" => match user_db!(state, role, some).recover_orphan_runs() {
            Ok(n) => ok_json(n),
            Err(e) => err_500(state, &e),
        },
        "db_email_requests_list" => {
            let a: JobIdLimitArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).email_requests_list(a.job_id, a.limit) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "db_email_requests_open" => {
            let a: JobIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).email_requests_open(a.job_id) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "db_github_requests_list" => {
            let a: JobIdLimitArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).github_requests_list(a.job_id, a.limit) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "db_github_requests_open" => {
            let a: JobIdArgs = match serde_json::from_value(args) {
                Ok(v) => v,
                Err(e) => return Some(bad_args(e)),
            };
            match user_db!(state, role, some).github_requests_open(a.job_id) {
                Ok(v) => ok_json(v),
                Err(e) => err_500(state, &e),
            }
        }
        "jobs_scheduler_sync" => {
            state.jobs.sync_schedule();
            ok_json(Value::Null)
        }
        _ => return None,
    };
    Some(resp)
}
