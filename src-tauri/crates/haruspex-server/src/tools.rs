//! What core calls on that the server provides, as the desktop app's setup
//! hands it over: the host tools (`haruspex_services::host_tools::bridge`)
//! built from the server's own hosts (generation and video tools on its
//! sidecars and servers, the office writers and `check_3d` on the helper
//! scripts of the web client it serves), a job's pictures, clips and music,
//! the MCP servers' tools (starting the ones the user turned on), Code's
//! leases, checkpoints and worktrees, memory's embedder, notebooks' scratch folder and
//! a notifier, and Research by email's inbox watchers.

use std::path::PathBuf;
use std::sync::Arc;

use haruspex_services::code::folders::CodeFolders;
use haruspex_services::code::job_worktree::OsJobWorktreeHost;
use haruspex_services::code::subtask_git::OsSubtaskWorktreeHost;
use haruspex_services::code::write_host::OsCodeWriteHost;
use haruspex_services::email::watch::EmailWatchHost;
use haruspex_services::host_tools::bridge::HostTools;
use haruspex_services::host_tools::check3d::server::HelperAssets;
use haruspex_services::host_tools::check3d::HeadlessCheck3d;
use haruspex_services::host_tools::office::{OfficeHost, SCRIPT};
use haruspex_services::owner::host_rpc::HostRpcEnv;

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
pub fn wire(host: &ServerHost) {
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
        .with_check3d(HeadlessCheck3d::new(
            Arc::new(WebHelpers(s.folders.clone())),
            s.db.clone(),
        )),
    );
    tools.warm_up();
    if let Some(judges) = tools.model_judges() {
        s.core.set_model_judges(judges);
    }
    s.core.tools.set_host_bridge(tools);

    // A job's pictures, clips, music and speech, as the app makes them with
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
    let (sound, media) =
        haruspex_services::host_tools::media::job_media::hosts(host.media_host(), s.db.clone());
    s.core.set_job_sound(sound);
    s.core.set_job_media(media);

    // The running MCP servers' tools, and the catalog's default tools read
    // from Settings → MCP servers.
    let servers_root = s.folders.data.join("mcp").join("servers");
    let mcp = haruspex_services::mcp::core_bridge::SupervisorMcpBridge::new(s.mcp.clone());
    mcp.set_defaults_source(s.db.clone(), servers_root.clone());
    s.core.tools.set_mcp_bridge(mcp.clone());
    s.core.tools.set_shell_pty_executor(Arc::new(s.shell_pty()));

    // The servers the user turned on start now, as the desktop app starts
    // them, after an update a previous run left half done is put right.
    let (db, supervisor) = (s.db.clone(), s.mcp.clone());
    tokio::spawn(async move {
        for id in haruspex_services::mcp::update::recover(&servers_root) {
            log::info!("[mcp] rolled back an interrupted update of {id}");
        }
        haruspex_services::mcp::autostart::start_enabled(&db, &servers_root, &supervisor, &mcp)
            .await;
    });

    // A Code turn's writes take the folder's lease, save files for Rewind and
    // leave notices for other sessions; jobs and writing subtasks get their
    // worktrees. The server has no windows, so only core owns leases here.
    s.core.set_code_write_host(Arc::new(OsCodeWriteHost::new(
        s.db.clone(),
        CodeFolders::default(),
        Arc::new(|_| false),
    )));
    s.core.set_job_worktree_host(Arc::new(OsJobWorktreeHost));
    s.core
        .set_subtask_worktree_host(Arc::new(OsSubtaskWorktreeHost));

    s.core.set_memory_embedder(Arc::new(
        haruspex_services::memory::host::AppMemoryEmbedder::new(&s.folders.data),
    ));
    match haruspex_services::blob_cache::cache_dir_in(
        &s.folders.data,
        "notebook_work",
        "notebook work",
    ) {
        Ok(root) => s.core.set_notebook_work_root(root),
        Err(e) => log::warn!("[server] notebook work folder unavailable: {e}"),
    }
    s.core.set_notifier(Arc::new(LogNotifier));

    // Research by email's inbox watchers. The app's window syncs them when a
    // job or an account changes; with no window they are synced here, at
    // start and then every minute. A missed hint is caught by the job's own
    // schedule.
    let (watch, db, host) = (s.email_watch.clone(), s.db.clone(), email_watch_host(s));
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(EMAIL_WATCH_SYNC);
        loop {
            tick.tick().await;
            watch.sync_from_database(&host, &db);
        }
    });
}

/// How often the inbox watchers are matched to the saved jobs and accounts.
const EMAIL_WATCH_SYNC: std::time::Duration = std::time::Duration::from_secs(60);

/// Watchers' status goes to the log; a hit starts the server's job runner.
fn email_watch_host(s: &crate::host::Server) -> EmailWatchHost {
    let runner = s.jobs.clone();
    EmailWatchHost {
        status: Arc::new(|status| log::debug!("[email] watchers: {status:?}")),
        runner: Arc::new(move || Some(runner.clone())),
    }
}

/// A job that ran while nobody watched says how it ended. The server has no
/// desktop to show it on, so it goes to the log.
struct LogNotifier;

impl haruspex_core::notify::Notifier for LogNotifier {
    fn notify(&self, title: &str, body: &str) {
        log::info!("[notice] {title}: {body}");
    }
}
