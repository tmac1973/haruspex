//! What core calls on that the server provides, as the desktop app's setup
//! hands it over: the host tools (`haruspex_services::host_tools::bridge`)
//! built from the server's own hosts (generation and video tools on its
//! sidecars and servers, the office writers and `check_3d` on the helper
//! scripts of the web client it serves), a job's pictures, clips and music,
//! the MCP servers' tools (starting the ones the user turned on), Code's
//! leases, checkpoints and worktrees, memory's embedder, notebooks' scratch folder and
//! the notifier (the log, and email to the admin when it's set), Research by email's inbox watchers, the cameras' watchers and
//! the PR watcher.

use std::path::PathBuf;
use std::sync::Arc;

use haruspex_core::notify::{BatchPolicy, Batched, FanOut, Notifier};
use haruspex_core::scope::UserScopes;
use haruspex_services::camera::watcher::WatcherHost;
use haruspex_services::camera::CameraConfig;
use haruspex_services::code::folders::CodeFolders;
use haruspex_services::code::github_pr::watch::{self as pr_watch, PrEvent, PrSink};
use haruspex_services::code::job_worktree::OsJobWorktreeHost;
use haruspex_services::code::subtask_git::OsSubtaskWorktreeHost;
use haruspex_services::code::write_host::OsCodeWriteHost;
use haruspex_services::db::CodeSessionPr;
use haruspex_services::email::watch::EmailWatchHost;
use haruspex_services::host_tools::bridge::HostTools;
use haruspex_services::host_tools::check3d::server::HelperAssets;
use haruspex_services::host_tools::check3d::HeadlessCheck3d;
use haruspex_services::host_tools::office::{OfficeHost, SCRIPT};
use haruspex_services::mcp::autostart::{start_enabled, start_where};
use haruspex_services::mcp::server_config::McpServerConfig;
use haruspex_services::owner::host_rpc::HostRpcEnv;
use haruspex_services::owner::mcp_rpc::servers_root_in;
use haruspex_services::video::binaries::BinaryOverrides;

use crate::host::{Folders, ServerHost};

/// A helper script: from the repository's `static/helpers/` in a dev build,
/// which `npm run dev` rebuilds; otherwise from the built web client's
/// `helpers/`.
fn helper_path(folders: &Folders, name: &str) -> Option<PathBuf> {
    if cfg!(debug_assertions) {
        let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../static/helpers")
            .join(name);
        if dev.is_file() {
            return Some(dev);
        }
    }
    let built = folders.web.as_ref()?.join("helpers").join(name);
    built.is_file().then_some(built)
}

/// `check_3d`'s helper scripts, read as [`helper_path`] finds them.
struct WebHelpers(Folders);

impl HelperAssets for WebHelpers {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(helper_path(&self.0, name)?).ok()
    }
}

/// The office writers' host: the cache folder, and the builder run where it
/// lies.
fn office_host(folders: &Folders) -> OfficeHost {
    let script = folders.clone();
    OfficeHost {
        cache_dir: Ok(folders.cache.clone()),
        script: Arc::new(move || helper_path(&script, SCRIPT)),
    }
}

/// Hand core the host tools, and the models job's judge on `check_3d`'s
/// browser.
pub fn wire(host: &ServerHost, notifier: Arc<dyn Notifier>) {
    let s = &host.0;
    let tools = Arc::new(
        HostTools::new(
            Arc::downgrade(&s.core),
            s.terminals.clone(),
            s.code_bg.clone(),
            s.tasks.clone(),
        )
        .with_media(host.media_host(), s.db.clone())
        .with_office(office_host(&s.folders))
        .with_check3d(
            HeadlessCheck3d::new(Arc::new(WebHelpers(s.folders.clone())), s.db.clone())
                .with_playwright(servers_root_in(&s.folders.data)),
        )
        .with_preview(s.preview.clone()),
    );
    tools.warm_up();
    if let Some(judges) = tools.model_judges() {
        s.core.set_model_judges(judges);
    }
    s.core.tools.set_host_bridge(tools);

    // A job's pictures, clips, 3D models, music and speech, as the app makes them with
    // its window closed.
    s.core
        .set_job_images(haruspex_services::host_tools::media::job_images::host(
            host.media_host(),
            s.db.clone(),
        ));
    s.core
        .set_job_video(haruspex_services::host_tools::media::job_video::host(
            host.media_host(),
            s.db.clone(),
        ));
    s.core.set_job_model3d(Arc::new(
        haruspex_services::host_tools::media::job_model3d::AppJobModel3d::new(s.db.clone()),
    ));
    let (sound, media) =
        haruspex_services::host_tools::media::job_media::hosts(host.media_host(), s.db.clone());
    s.core.set_job_sound(sound);
    s.core.set_job_media(media);

    // The running MCP servers' tools, and the catalog's default tools read
    // from Settings → MCP servers.
    let servers_root = s.folders.data.join("mcp").join("servers");
    let mcp = s.mcp_bridge.clone();
    mcp.set_defaults_source(s.db.clone(), servers_root.clone());
    s.core.tools.set_mcp_bridge(mcp.clone());
    s.core.tools.set_deploy_host(Arc::new(
        haruspex_services::app_toolchest::rules::DeployRules::new(s.deploy()),
    ));
    s.core.tools.set_shell_pty_executor(Arc::new(s.shell_pty()));

    // The servers the user turned on start now, as the desktop app starts
    // them, after an update a previous run left half done is put right.
    // Then each server user's own servers connect.
    let (db, supervisor, scopes) = (s.db.clone(), s.mcp.clone(), s.core.scopes.clone());
    let deploy = s.deploy();
    tokio::spawn(async move {
        for id in haruspex_services::mcp::update::recover(&servers_root) {
            log::info!("[mcp] rolled back an interrupted update of {id}");
        }
        start_enabled(&db, &servers_root, &supervisor, &mcp).await;
        haruspex_services::owner::mcp_rpc::start_all_own(&db, &scopes, &supervisor, &mcp).await;
        // What is left to end of apps that were taken from someone, while the
        // server was down too.
        haruspex_services::app_toolchest::takeover::watch(deploy, || async {
            let ours = |c: &McpServerConfig| c.is_app_toolchest();
            start_where(&db, &servers_root, &supervisor, &mcp, ours).await;
        })
        .await;
    });

    // A Code turn's writes take the folder's lease, save files for Rewind and
    // leave notices for other sessions; jobs and writing subtasks get their
    // worktrees. The server has no windows, so only core owns leases here.
    s.core.set_code_write_host(Arc::new(OsCodeWriteHost::new(
        CodeFolders::default(),
        Arc::new(|_| false),
    )));
    s.core.set_job_worktree_host(Arc::new(OsJobWorktreeHost));
    s.core
        .set_subtask_worktree_host(Arc::new(OsSubtaskWorktreeHost));

    s.core.set_memory_embedder(Arc::new(
        haruspex_services::memory::host::AppMemoryEmbedder::new(&s.folders.data),
    ));
    s.core
        .set_job_backup(Arc::new(haruspex_services::backup::job::OsBackupHost::new(
            &s.folders.data,
            s.db.clone(),
        )));
    s.core.set_notifier(notifier);
    // A turn's writes of `.py` files carry ruff's findings; the tarball
    // ships ruff beside the program.
    s.core
        .set_python_linter(Arc::new(haruspex_services::lint::RuffLinter));

    // Research by email's inbox watchers. The app's window syncs them when a
    // job or an account changes; with no window they are synced here, at
    // start and then every minute. A missed hint is caught by the job's own
    // schedule.
    let (watch, db, scopes, runner) = (
        s.email_watch.clone(),
        s.db.clone(),
        s.core.scopes.clone(),
        s.jobs.clone(),
    );
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(EMAIL_WATCH_SYNC);
        loop {
            tick.tick().await;
            watch.sync_all(&scopes, &db, |scope| email_watch_host(&runner, scope));
        }
    });

    // The PR watcher polls the pull requests Code sessions are bound to.
    // Its news goes to the session's user's browsers and the log, and
    // Auto-fix runs the fix turns it holds, starting with any held from
    // before a restart.
    let pr = pr_host(s);
    pr_watch::start(pr.scopes, pr.factory, pr.sink, pr.watcher);
    s.auto_fix.catch_up();

    // The cameras' watchers, which the app's window starts from Settings →
    // Cameras: here they follow the stored settings, checked as often.
    let (cameras, db, host) = (s.cameras.clone(), s.db.clone(), camera_host(s));
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(EMAIL_WATCH_SYNC);
        let mut last: Option<StoredCameras> = None;
        loop {
            tick.tick().await;
            let now = stored_cameras(&db);
            // Nothing to start, and nothing started yet to stop.
            if last.as_ref() == Some(&now) || (last.is_none() && now.configs.is_empty()) {
                continue;
            }
            cameras
                .set(
                    &host,
                    now.configs.clone(),
                    now.retention_days,
                    now.overrides.clone(),
                )
                .await;
            last = Some(now);
        }
    });
}

/// What the PR watcher and a browser's PR commands run over: each user's
/// news goes on core's bus, stamped with them, for their browsers' badges,
/// and to the log; what Auto-fix holds goes to the server's Auto-fix.
pub fn pr_host(s: &crate::host::Server) -> pr_watch::PrHost {
    let fixer = s.auto_fix.clone();
    pr_watch::PrHost {
        scopes: s.core.scopes.clone(),
        factory: s.pr_factory.clone(),
        watcher: s.pr_watcher.clone(),
        sink: Arc::new(move |scope: &haruspex_core::scope::UserScope| {
            let user = scope.user_id().map(str::to_string);
            let bus: Arc<dyn PrSink> = Arc::new(pr_watch::BusPrSink {
                bus: scope.events.clone(),
                inner: Arc::new(LogPrSink { user: user.clone() }),
            });
            fixer.sink(bus, user)
        }),
    }
}

/// The PR watcher's news in the log, with whose session it is.
struct LogPrSink {
    user: Option<String>,
}

impl LogPrSink {
    fn whose(&self) -> &str {
        self.user.as_deref().unwrap_or("-")
    }
}

impl PrSink for LogPrSink {
    fn changed(&self, row: &CodeSessionPr, error: Option<String>) {
        if let Some(error) = error {
            log::warn!("[pr] user {} {}: {error}", self.whose(), row.session_id);
        }
    }
    fn event(&self, row: &CodeSessionPr, event: &PrEvent) {
        log::info!(
            "[pr] user {} {}: {}",
            self.whose(),
            row.session_id,
            pr_event_summary(event)
        );
    }
    fn pending(&self, _row: &CodeSessionPr) {}
}

/// What a PR event was, for the log: its kind and counts. Comment bodies,
/// authors and check URLs stay out of the server log.
fn pr_event_summary(event: &PrEvent) -> String {
    match event {
        PrEvent::ChecksFailed { checks, .. } => format!("checks failed ({})", checks.len()),
        PrEvent::ChecksPassed { .. } => "checks passed".into(),
        PrEvent::Conflict { .. } => "conflict".into(),
        PrEvent::Comments { comments } => format!("{} new comment(s)", comments.len()),
        PrEvent::Merged => "merged".into(),
        PrEvent::Closed => "closed".into(),
    }
}

/// The watchers' host. There is no window to tell of an event; it is in the
/// database for Settings → Cameras and the camera tools.
fn camera_host(s: &crate::host::Server) -> WatcherHost {
    WatcherHost {
        db: s.db.clone(),
        data_dir: Some(s.folders.data.clone()),
        transcriber: s.transcriber(),
        emit: Arc::new(|event, _| log::debug!("[camera] {event}")),
    }
}

/// Settings → Cameras as stored: the cameras, how many days of events to
/// keep (7 unless set), and Settings → Video editing's ffmpeg.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredCameras {
    pub configs: Vec<CameraConfig>,
    pub retention_days: u32,
    pub overrides: BinaryOverrides,
}

pub fn stored_cameras(db: &haruspex_services::db::InstanceDb) -> StoredCameras {
    use haruspex_services::host_tools::media::setting;
    // A camera that doesn't parse is left out, not the whole list.
    let configs = setting(db, "cameras")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect();
    let retention_days = setting(db, "cameraEventRetentionDays")
        .and_then(|v| v.as_u64())
        .and_then(|d| u32::try_from(d).ok())
        .filter(|d| *d > 0)
        .unwrap_or(7);
    StoredCameras {
        configs,
        retention_days,
        overrides: haruspex_services::host_tools::media::job_media::video_overrides(db),
    }
}

/// How often the inbox watchers are matched to the saved jobs and accounts.
const EMAIL_WATCH_SYNC: std::time::Duration = std::time::Duration::from_secs(60);

/// One user's watchers: their status goes to the log, and a hit starts that
/// user's job on the server's job runner.
fn email_watch_host(
    runner: &Arc<haruspex_core::jobs::JobRunner>,
    scope: &haruspex_core::scope::UserScope,
) -> EmailWatchHost {
    let (runner, scope) = (runner.clone(), scope.clone());
    let whose = scope.user_id().unwrap_or("-").to_string();
    EmailWatchHost {
        status: Arc::new(move |status| log::debug!("[email] user {whose} watchers: {status:?}")),
        runner: Arc::new(move || Some((runner.clone(), scope.clone()))),
    }
}

/// A job that ran while nobody watched says how it ended. The server has no
/// desktop to show it on, so it goes to the log, and to the admin's inbox
/// when `--notify-email-to` names one.
struct LogNotifier;

/// Where notices go: always the log, then the admin's inbox when `to` is
/// set, from the admin `account` named (else the first that may send).
/// Web push would join them here.
fn notifiers(
    scopes: &UserScopes,
    to: Option<&str>,
    account: Option<&str>,
) -> Result<Vec<Arc<dyn Notifier>>, String> {
    let mut out: Vec<Arc<dyn Notifier>> = vec![Arc::new(LogNotifier)];
    if let Some(to) = to {
        let mail = haruspex_services::email::notices::NoticeMail::new(
            scopes.clone(),
            account.map(str::to_string),
            to,
        )
        .map_err(|e| format!("notify-email-to: {e}"))?;
        out.push(Arc::new(Batched::spawn(
            Arc::new(mail),
            BatchPolicy::default(),
        )));
        log::info!("[notice] notices are emailed to {to} too");
    }
    Ok(out)
}

/// The notifier [`wire`] hands core: [`notifiers`] together.
pub fn notifier(
    scopes: &UserScopes,
    to: Option<&str>,
    account: Option<&str>,
) -> Result<Arc<dyn Notifier>, String> {
    Ok(Arc::new(FanOut::new(notifiers(scopes, to, account)?)))
}

impl haruspex_core::notify::Notifier for LogNotifier {
    fn notify(&self, title: &str, _body: &str) {
        // The title only: a body can carry what a job read or wrote.
        log::info!("[notice] {title}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::settings::{put_section_value, SettingsSection};
    use haruspex_services::db::InstanceDb;

    const CAMERA: &str = r#"{"id":"c1","name":"Kitchen","permission":"ask","ptz":"none",
        "source":{"kind":"rtsp","url":"rtsp://cam/ch0"}}"#;

    fn scopes() -> UserScopes {
        let db = Arc::new(InstanceDb::open_in_memory());
        UserScopes::new(
            db,
            haruspex_core::events::EventBus::default(),
            std::env::temp_dir(),
        )
    }

    #[tokio::test]
    async fn notices_only_go_to_the_log_unless_an_address_is_set() {
        assert_eq!(notifiers(&scopes(), None, Some("ops")).unwrap().len(), 1);
        assert_eq!(
            notifiers(&scopes(), Some("admin@example.com"), None)
                .unwrap()
                .len(),
            2
        );
        let err = notifiers(&scopes(), Some("nobody"), None).err().unwrap();
        assert!(err.contains("not an email address"), "{err}");
    }

    #[test]
    fn the_cameras_come_from_settings_with_a_week_of_events_by_default() {
        let db = InstanceDb::open_in_memory();
        let none = stored_cameras(&db);
        assert!(none.configs.is_empty());
        assert_eq!(none.retention_days, 7);

        let camera: serde_json::Value = serde_json::from_str(CAMERA).unwrap();
        put_section_value(
            &db,
            SettingsSection::Cameras,
            &serde_json::json!({
                "cameras": [camera, {"id": 3}],
                "cameraEventRetentionDays": 30
            }),
        )
        .unwrap();
        let stored = stored_cameras(&db);
        assert_eq!(
            stored.configs.len(),
            1,
            "a camera that doesn't parse is left out"
        );
        assert_eq!(stored.retention_days, 30);
    }
}
