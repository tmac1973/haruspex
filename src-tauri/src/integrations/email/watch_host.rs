//! The app's host for Research by email's inbox watchers: status goes to the
//! window as `email://watch-status`, and a hit starts the app's job runner.

use std::sync::Arc;

use haruspex_services::email::watch::EmailWatchHost;
use tauri::{AppHandle, Emitter, Manager};

pub fn watch_host(app: &AppHandle) -> EmailWatchHost {
    let (emitter, states) = (app.clone(), app.clone());
    EmailWatchHost {
        status: Arc::new(move |status| {
            let _ = emitter.emit("email://watch-status", status);
        }),
        // The desktop's one user.
        runner: Arc::new(move || {
            let runner = states.try_state::<Arc<haruspex_core::jobs::JobRunner>>()?;
            let core = states.try_state::<Arc<haruspex_core::HaruspexCore>>()?;
            Some((runner.inner().clone(), core.scopes.local()))
        }),
    }
}
