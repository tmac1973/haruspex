//! Desktop notifications the core asks for (a job that ran while nobody
//! watched says how it ended), shown through the notification plugin, so
//! they arrive with the window closed to the tray too.

use tauri_plugin_notification::NotificationExt;

pub struct AppNotifier(pub tauri::AppHandle);

impl haruspex_core::notify::Notifier for AppNotifier {
    fn notify(&self, title: &str, body: &str) {
        // A convenience, never a requirement: one that can't be shown is dropped.
        if let Err(e) = self
            .0
            .notification()
            .builder()
            .title(title)
            .body(body)
            .show()
        {
            log::warn!("notification not shown: {e}");
        }
    }
}
