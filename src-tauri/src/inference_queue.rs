//! Thin Tauri adapter over [`haruspex_core::inference_queue`].
//!
//! Bridges Tauri window-destroyed events, periodic lease sweeping, snapshot
//! emission (`inference://queue`), and the six `inference_*` Tauri commands.

pub use haruspex_core::inference_queue::{
    Admission, InferenceQueue, Priority, TicketDto, QUEUE_EVENT, SWEEP_INTERVAL,
};

use haruspex_core::time_util::now_ms_u64 as now_ms;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

fn emit_snapshot(queue: &InferenceQueue, app: &AppHandle) {
    let _ = app.emit(QUEUE_EVENT, queue.snapshot());
}

/// Called from the window-destroyed listener in `lib.rs`.
pub fn on_window_destroyed(queue: &InferenceQueue, app: &AppHandle, label: &str) {
    if queue.release_owner(label) {
        emit_snapshot(queue, app);
    }
}

/// Background task: periodically reclaim expired leases. Spawned once at
/// startup.
pub fn spawn_lease_sweeper(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(SWEEP_INTERVAL).await;
            let queue = app.state::<InferenceQueue>();
            if queue.sweep_expired_at(now_ms()) {
                emit_snapshot(&queue, &app);
            }
        }
    });
}

// ---- Tauri commands -------------------------------------------------------

/// Wait for a slot in `lane`. `front` is for a turn taking back a slot it
/// gave up while a long tool ran: it goes ahead of the lane's waiting turns,
/// and `replaces` names the request it released. `priority` is
/// `"background"` for a Home card's job, which waits for the user's waiting
/// turns and takes a slot only when one stays free after it, or `"prompt"` for
/// a camera event being judged, which waits only for foreground turns and goes
/// before background ones.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn inference_acquire(
    app: AppHandle,
    state: tauri::State<'_, InferenceQueue>,
    req_id: String,
    consumer: Value,
    lane: String,
    max_parallel: Option<u32>,
    window_label: String,
    front: Option<bool>,
    priority: Option<String>,
    replaces: Option<String>,
) -> Result<TicketDto, String> {
    let rx = state.enqueue_with(
        req_id.clone(),
        consumer,
        lane,
        max_parallel,
        window_label,
        Admission {
            front: front.unwrap_or(false),
            priority: Priority::parse(priority.as_deref()),
            replaces,
            // The desktop's window has one user.
            user: None,
        },
    )?;
    emit_snapshot(&state, &app);

    match rx.await {
        Ok(()) => state
            .ticket_dto(&req_id)
            .ok_or_else(|| "ticket vanished after admit".to_string()),
        Err(_) => Err("inference request cancelled".to_string()),
    }
}

#[tauri::command]
pub fn inference_cancel(app: AppHandle, state: tauri::State<'_, InferenceQueue>, req_id: String) {
    if state.cancel(&req_id) {
        emit_snapshot(&state, &app);
    }
}

/// Release a slot. `reserve` is for a turn giving its slot back while a long
/// tool runs: background tickets stay out until it takes it back or ends.
#[tauri::command]
pub fn inference_release(
    app: AppHandle,
    state: tauri::State<'_, InferenceQueue>,
    req_id: String,
    reserve: Option<bool>,
) {
    if state.release_with(&req_id, reserve.unwrap_or(false)) {
        emit_snapshot(&state, &app);
    }
}

/// Reclaim every ticket attributed to `window_label`. Called by the frontend
/// on startup so a renderer that crashed/reloaded doesn't leave a phantom
/// "running" ticket blocking the slot until the lease expires.
#[tauri::command]
pub fn inference_release_window(
    app: AppHandle,
    state: tauri::State<'_, InferenceQueue>,
    window_label: String,
) {
    if state.release_owner(&window_label) {
        emit_snapshot(&state, &app);
    }
}

#[tauri::command]
pub fn inference_heartbeat(state: tauri::State<'_, InferenceQueue>, req_id: String) {
    state.heartbeat(&req_id);
}

#[tauri::command]
pub fn inference_queue_snapshot(state: tauri::State<'_, InferenceQueue>) -> Vec<TicketDto> {
    state.snapshot()
}
