pub use haruspex_services::code::github_pr::watch::*;

use crate::db::{CodeSessionPr, CodeSessionPrPatch, UserDb};
use haruspex_services::code::github_pr::PrApiFactory;
use serde::Serialize;
use std::sync::Arc;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangedPayload<'a> {
    session_id: &'a str,
    row: &'a CodeSessionPr,
    error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EventPayload<'a> {
    session_id: &'a str,
    event: &'a PrEvent,
    row: &'a CodeSessionPr,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingPayload<'a> {
    session_id: &'a str,
}

pub struct AppSink(pub tauri::AppHandle);

impl PrSink for AppSink {
    fn changed(&self, row: &CodeSessionPr, error: Option<String>) {
        use tauri::Emitter;
        let _ = self.0.emit(
            "code-pr-changed",
            ChangedPayload {
                session_id: &row.session_id,
                row,
                error,
            },
        );
    }

    fn event(&self, row: &CodeSessionPr, event: &PrEvent) {
        use tauri::Emitter;
        let _ = self.0.emit(
            "code-pr-event",
            EventPayload {
                session_id: &row.session_id,
                event,
                row,
            },
        );
    }

    fn pending(&self, row: &CodeSessionPr) {
        use tauri::Emitter;
        let _ = self.0.emit(
            "code-pr-pending",
            PendingPayload {
                session_id: &row.session_id,
            },
        );
    }
}

/// Start the loop, once. Needs `InstanceDb`, `PrApiFactory` and `PrWatcher`
/// managed first.
pub fn start(app: tauri::AppHandle) {
    use tauri::Manager;
    let watcher = app.state::<Arc<PrWatcher>>().inner().clone();
    let scopes = app
        .state::<Arc<haruspex_core::HaruspexCore>>()
        .scopes
        .clone();
    let factory = app.state::<PrApiFactory>().inner().clone();
    // Setup runs on the main thread, which has no Tokio runtime, and the
    // watcher is `tokio::spawn`ed: start it from Tauri's runtime.
    tauri::async_runtime::spawn(async move {
        haruspex_services::code::github_pr::watch::start(
            scopes,
            factory,
            // The desktop has one user.
            {
                let sink: Arc<dyn PrSink> = Arc::new(AppSink(app));
                Arc::new(move |_: &haruspex_core::scope::UserScope| sink.clone())
            },
            watcher,
        );
    });
}

/// Poll the session's PR now: on window focus, and after a turn that pushed.
#[tauri::command]
pub async fn code_pr_poll_now(
    db: tauri::State<'_, UserDb>,
    watcher: tauri::State<'_, Arc<PrWatcher>>,
    session_id: String,
) -> Result<(), String> {
    let patch = CodeSessionPrPatch {
        next_poll_at: Some(None),
        ..Default::default()
    };
    if db.patch_code_session_pr(&session_id, &patch)?.is_some() {
        watcher.nudge();
    }
    Ok(())
}
