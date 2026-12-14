//! Typed Tauri commands for the Rust background job runner and scheduler.

use std::sync::Arc;

use haruspex_core::jobs::{ActiveJobRun, JobRunner, JobScheduler};
use haruspex_core::tools::HeadlessInteractionDelegate;
use haruspex_core::HaruspexCore;

#[tauri::command]
pub async fn jobs_run_now(
    core: tauri::State<'_, Arc<HaruspexCore>>,
    runner: tauri::State<'_, Arc<JobRunner>>,
    job_id: i64,
    trigger: Option<String>,
) -> Result<i64, String> {
    let trig = trigger.as_deref().unwrap_or("manual");
    let delegate = core
        .desktop_interaction_delegate()
        .unwrap_or_else(|| Arc::new(HeadlessInteractionDelegate));
    runner.run_now_with_delegate(&core.scopes.local(), job_id, trig, delegate)
}

#[tauri::command]
pub fn jobs_cancel_run(
    runner: tauri::State<'_, Arc<JobRunner>>,
    run_id: i64,
) -> Result<bool, String> {
    Ok(runner.cancel_run(None, run_id))
}

#[tauri::command]
pub fn jobs_list_active(
    runner: tauri::State<'_, Arc<JobRunner>>,
) -> Result<Vec<ActiveJobRun>, String> {
    Ok(runner.list_active(None))
}

#[tauri::command]
pub fn jobs_scheduler_sync(scheduler: tauri::State<'_, Arc<JobScheduler>>) -> Result<(), String> {
    scheduler.sync();
    Ok(())
}
