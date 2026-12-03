//! Typed Tauri commands for the Rust background job runner and scheduler.

use std::sync::Arc;

use haruspex_core::jobs::{ActiveJobRun, JobRunner, JobScheduler};

#[tauri::command]
pub fn jobs_run_now(
    runner: tauri::State<'_, Arc<JobRunner>>,
    job_id: i64,
    trigger: Option<String>,
) -> Result<i64, String> {
    let trig = trigger.as_deref().unwrap_or("manual");
    runner.run_now(job_id, trig)
}

#[tauri::command]
pub fn jobs_cancel_run(
    runner: tauri::State<'_, Arc<JobRunner>>,
    run_id: i64,
) -> Result<bool, String> {
    Ok(runner.cancel_run(run_id))
}

#[tauri::command]
pub fn jobs_list_active(
    runner: tauri::State<'_, Arc<JobRunner>>,
) -> Result<Vec<ActiveJobRun>, String> {
    Ok(runner.list_active())
}

#[tauri::command]
pub fn jobs_scheduler_sync(scheduler: tauri::State<'_, Arc<JobScheduler>>) -> Result<(), String> {
    scheduler.sync();
    Ok(())
}
