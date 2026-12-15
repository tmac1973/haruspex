pub use haruspex_services::code::github_pr::watch::*;

use crate::db::CodeSessionPr;
use haruspex_services::code::github_pr::ops;
use haruspex_services::code::github_pr::PrApiFactory;
use serde::Serialize;
use std::sync::Arc;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingPayload<'a> {
    session_id: &'a str,
}

/// What reaches the window beside core's bus: Auto-fix holds events for a
/// session, so the window that has it takes them once it is idle. A row's
/// changes and events go on the bus (`BusPrSink`), which the window and a
/// browser on Remote control both follow.
pub struct AppSink(pub tauri::AppHandle);

impl PrSink for AppSink {
    fn changed(&self, _row: &CodeSessionPr, _error: Option<String>) {}

    fn event(&self, _row: &CodeSessionPr, _event: &PrEvent) {}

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

/// What the PR commands and the watcher run over in the app. Needs
/// `PrApiFactory`, `PrWatcher` and core managed first.
pub fn pr_host(app: &tauri::AppHandle) -> PrHost {
    use tauri::Manager;
    let window: Arc<dyn PrSink> = Arc::new(AppSink(app.clone()));
    PrHost {
        scopes: app
            .state::<Arc<haruspex_core::HaruspexCore>>()
            .scopes
            .clone(),
        factory: app.state::<PrApiFactory>().inner().clone(),
        watcher: app.state::<Arc<PrWatcher>>().inner().clone(),
        sink: Arc::new(move |scope: &haruspex_core::scope::UserScope| {
            Arc::new(BusPrSink {
                bus: scope.events.clone(),
                inner: window.clone(),
            }) as Arc<dyn PrSink>
        }),
    }
}

/// Start the loop, once.
pub fn start(app: tauri::AppHandle) {
    let host = pr_host(&app);
    // Setup runs on the main thread, which has no Tokio runtime, and the
    // watcher is `tokio::spawn`ed: start it from Tauri's runtime.
    tauri::async_runtime::spawn(async move {
        haruspex_services::code::github_pr::watch::start(
            host.scopes,
            host.factory,
            host.sink,
            host.watcher,
        );
    });
}

/// Poll the session's PR now: on window focus, and after a turn that pushed.
#[tauri::command]
pub async fn code_pr_poll_now(app: tauri::AppHandle, session_id: String) -> Result<(), String> {
    ops::poll_now(&pr_host(&app), None, &session_id)
}
