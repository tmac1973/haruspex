//! `run_command` outside a terminal for the app: services' `OsCommandHost`
//! with the app's folders, its background processes, and who follows a
//! watched command: the window that has its session open, else core.

use std::sync::Arc;

use haruspex_core::db::InstanceDb;
use haruspex_services::command_run::background::BgWatch;
use haruspex_services::host_tools::command::{OsCommandHost, WatchSink};
use haruspex_services::host_tools::command_watch::BgWatcher;
use tauri::{AppHandle, Emitter, Manager};

use crate::code_tools::background::{CodeBgManager, BG_WATCH_EVENT};
use crate::code_tools::claims::CodeSessionClaims;

/// The app's command host.
pub fn command_host(app: &AppHandle, db: InstanceDb) -> OsCommandHost {
    let bg = app.state::<CodeBgManager>().inner().clone();
    let core = app.state::<BgWatcher>().sink();
    let window = app.clone();
    OsCommandHost::new(
        db,
        bg,
        crate::code_tools::app_own_dirs(app),
        app.path().home_dir().ok(),
        watch_sink(move |watch| tell_window(&window, watch), core),
    )
}

/// Hands a watched command to one follower, so its session gets one turn when
/// it ends: `window` when that takes it, else `core`.
fn watch_sink(
    window: impl Fn(&BgWatch) -> bool + Send + Sync + 'static,
    core: WatchSink,
) -> WatchSink {
    Arc::new(move |watch| window(&watch) || core(watch))
}

/// Tell the window that has the watch's session open. False when none has:
/// the session is open in a browser only, or was closed.
fn tell_window(app: &AppHandle, watch: &BgWatch) -> bool {
    let open = app
        .state::<CodeSessionClaims>()
        .owner_of(&watch.owner, |label| {
            app.get_webview_window(label).is_some()
        })
        .is_some();
    if !open {
        return false;
    }
    match app.emit(BG_WATCH_EVENT, watch) {
        Ok(()) => true,
        Err(e) => {
            log::warn!("[run_command] the watch was not sent to the window: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_watch_has_one_follower_the_window_when_it_has_the_session_open() {
        let followed = Arc::new(Mutex::new(Vec::new()));
        let by_core = followed.clone();
        let sink = watch_sink(
            |watch| watch.owner == "in a window",
            Arc::new(move |watch: BgWatch| {
                by_core.lock().unwrap().push(watch.owner);
                true
            }),
        );
        let watch = |owner: &str| BgWatch {
            owner: owner.into(),
            process_id: "p1".into(),
            command: "make".into(),
            log_path: String::new(),
            started_at_ms: 0,
            user: None,
            denied_tools: Default::default(),
            reach: haruspex_core::agent::CommandReach::Own,
        };
        assert!(sink(watch("in a window")));
        assert!(followed.lock().unwrap().is_empty());
        assert!(sink(watch("in a browser")));
        assert_eq!(*followed.lock().unwrap(), ["in a browser"]);
    }
}
