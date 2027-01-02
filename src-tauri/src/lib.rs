pub use haruspex_core::{
    db, file_util, gguf, hash_util, model_fit, net_auth, sync_util, text_util, time_util,
};
pub use haruspex_services::{
    command_scope, env_util, http_util, loopback, net_util, process_util, server_util,
};

mod ace;
mod agent_feedback;
mod app_log;
mod app_paths;
mod app_update;
mod app_windows;
mod artifact_frame;
mod audio;
mod audio_cache;
mod audio_line;
mod background;
mod backup_drive;
mod backup_restore;
mod backup_s3;
mod backup_sftp;
mod blob_cache;
mod camera;
#[cfg(test)]
mod capabilities_test;
mod chat_commands;
mod clipboard;
mod code_commands;
mod code_tools;
mod comfy;
mod comfy_models;
#[macro_use]
mod command_groups;
mod command_sandbox;
// Plain data everywhere, so it is tested everywhere; used on Windows.
mod db_commands;
mod desktop;
mod engine;
mod feedback;
mod fs_tools;
mod hardware;
mod host_tools;
mod host_util;
mod image_cache;
mod image_engine;
mod image_gen;
mod image_models;
mod inference;
mod inference_commands;
mod inference_queue;
mod integrations;
mod ipc_util;
mod jobs_commands;
mod lemonade;
mod links;
mod lint;
mod media_commands;
mod media_env;
mod media_http;
mod memory;
mod models;
mod net_commands;
mod notebook_files;
mod notebook_links;
mod notifier;
mod orphans;
mod owner;
mod peers;
mod pocket_tts;
mod power;
mod preview;
mod print;
mod protocol_util;
mod proxy;
mod remote;
mod rerank;
mod rpc_manifest;
mod runtimes;
mod screen_service;
mod secrets;
mod server;
mod settings_commands;
mod shell;
mod shell_commands;
mod sidecar_process;
mod sidecar_util;
mod skills;
mod speech_server;
mod stt;
mod tasks;
#[cfg(test)]
mod test_util;
mod toolchest;
mod tts;
mod video;
mod voice_conversation;
mod voice_listen;
mod voices;
mod webview_delegates;
mod webview_store;
mod whisper;
pub use haruspex_core::wsl_path;

use audio::AudioRecorder;
use db::InstanceDb;
use inference_queue::InferenceQueue;
use integrations::mcp::{McpInstaller, McpSupervisor};
use power::PowerInhibitor;
use server::LlamaServer;
use shell::ShellManager;
use tauri::webview::PageLoadEvent;
use tauri::{Manager, RunEvent, WindowEvent};
use tts::TtsEngine;

/// Run as the command sandbox's helper when started as one (see
/// `haruspex_services::command_sandbox`); `main` calls it before anything
/// else.
pub fn command_sandbox_helper_if_asked() {
    command_sandbox::run_helper_if_asked();
}

#[cfg(all(feature = "e2e-webdriver", not(debug_assertions)))]
compile_error!("e2e-webdriver is for the e2e debug build only, never a release");

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Install our in-memory logger first so any logging during setup is
    // captured for the Log Viewer. The Tauri log plugin in debug builds
    // would clash with this, so we replace it.
    app_log::init();

    let builder = tauri::Builder::default()
        // First, so a second launch hands over to the running one before
        // anything else starts: one process owns the sidecar ports.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            background::show_main(app);
        }));
    // The real-app tests' WebDriver on macOS, which has none for WKWebView
    // (e2e/app). It serves anyone on 127.0.0.1 with no key, so it is never in
    // a release.
    #[cfg(feature = "e2e-webdriver")]
    let builder = builder.plugin(tauri_plugin_wdio_webdriver::init());
    builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![background::HIDDEN_ARG]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(image_cache::protocol::webview_plugin())
        // Serves cached chat images by content hash. Registered as a scheme
        // rather than handed over IPC as data: URLs so a long conversation's
        // images stream from disk instead of sitting in webview memory. See
        // image_cache::protocol for the URL shape and why the hash is in the
        // path rather than the host.
        // Interactive Python artifacts, each served with a CSP of its own so
        // the app window's can stay strict. See artifact_frame.
        .register_uri_scheme_protocol("haruspex-artifact", |ctx, request| {
            ctx.app_handle()
                .state::<artifact_frame::ArtifactFrames>()
                .handle(&request)
        })
        .register_asynchronous_uri_scheme_protocol("haruspex-img", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(image_cache::protocol::handle(&app, request));
            });
        })
        // Notebook attachments and pictures by content hash; see
        // notebook_files::protocol.
        .register_asynchronous_uri_scheme_protocol(
            "haruspex-notebook-file",
            |ctx, request, responder| {
                let app = ctx.app_handle().clone();
                tauri::async_runtime::spawn_blocking(move || {
                    responder.respond(notebook_files::protocol::handle(&app, request));
                });
            },
        )
        // Generated audio by content hash, with Range so a player can seek.
        // See audio_cache::protocol.
        .register_asynchronous_uri_scheme_protocol("haruspex-audio", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(audio_cache::protocol::handle(&app, request));
            });
        })
        // A generated clip: kept in the same cache, named apart so an answer
        // shows a video player for it.
        .register_asynchronous_uri_scheme_protocol("haruspex-video", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(audio_cache::protocol::handle(&app, request));
            });
        })
        .setup(|app| {
            // Loopback streaming for the video players (`media_http.rs`).
            app.manage(media_http::MediaServer::start().unwrap_or_else(|e| {
                log::error!("{e}");
                media_http::MediaServer::disabled()
            }));
            // A failure here ends startup with the reason in the log, rather
            // than a panic backtrace.
            let data_dir = crate::app_paths::data_dir(app)?;
            secrets::use_service(&app.config().identifier);
            secrets::init(data_dir.clone());
            app_log::log_panics_in(&data_dir);
            // A restore the window staged (Settings → General → Restore a
            // backup) runs now, before anything opens the data folder.
            haruspex_services::backup::staged::run_staged(&data_dir);
            let db_path = data_dir.join("haruspex.db");
            // A database Haruspex can't open (one a newer version wrote, a
            // full disk before an upgrade's backup) ends startup with a
            // dialog saying why, not a silent exit. Nothing else has
            // started yet, so the dialog's button just ends the process.
            let database = match InstanceDb::open(&db_path) {
                Ok(db) => db,
                Err(e) => {
                    log::error!("[startup] Failed to initialize database: {e}");
                    use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                    app.dialog()
                        .message(e)
                        .title("Haruspex can't start")
                        .kind(MessageDialogKind::Error)
                        .show(|_| std::process::exit(1));
                    return Ok(());
                }
            };
            if let Err(e) = haruspex_core::settings::migrate_legacy_files(&data_dir, &database) {
                log::warn!("[settings] legacy settings migration warning: {e}");
            }
            if let Err(e) = haruspex_core::settings::seed_music_models(&database) {
                log::warn!("[settings] seeding the music models: {e}");
            }
            // This makes the main window (tauri.conf.json leaves it to us),
            // unless a login start can stay in the tray. See background.
            app.manage(background::Background::from_db(database.clone()));
            let starts_windowless =
                background::on_startup(app.handle(), background::started_hidden(std::env::args()))?;
            // Legacy webview key store (non-settings UI keys only; settings live
            // in SQLite `app_settings`).
            app.manage(std::sync::Arc::new(webview_store::WebviewStore::new(
                app.handle(),
            )));
            let event_bus = haruspex_core::events::EventBus::default();
            inference_commands::spawn_event_bus_bridge(app.handle().clone(), event_bus.clone());
            app.manage(event_bus.clone());
            app.manage(app_update::PendingUpdate::default());
            app.manage(inference_commands::InferenceRuntime::new());
            let model_manager = models::manager(app.handle(), event_bus.clone())?;
            let models_dir = model_manager.models_dir().to_path_buf();
            app.manage(model_manager);
            let core_redactor = haruspex_core::secrets::SecretRedactor::new();
            secrets::attach_core_redactor(core_redactor.clone());
            let core_keep_awake = std::sync::Arc::new(power::OsKeepAwakeGuard::new(
                app.state::<std::sync::Arc<PowerInhibitor>>().inner().clone(),
            ));
            // Sandboxed Python works in the cache folder, apart from the app's
            // data, so the sandbox can hide the data from it.
            let python_root = app
                .path()
                .app_cache_dir()
                .map_err(|e| format!("Failed to resolve app cache dir: {e}"))?
                .join("python");
            for stale in ["python-sandbox", "python-scratch"] {
                // Where 0.3.0's first builds kept them: inside the data folder.
                let old = data_dir.join(stale);
                if old.exists() {
                    tauri::async_runtime::spawn_blocking(move || {
                        if let Err(e) = std::fs::remove_dir_all(&old) {
                            log::warn!("[python] could not remove {}: {e}", old.display());
                        }
                    });
                }
            }
            let mut python_cfg =
                haruspex_core::tools::native::python::PythonSandboxConfig::in_dir(&python_root);
            python_cfg.uv_path = runtimes::uv_path()
                .ok()
                .or_else(haruspex_core::tools::native::python::discover_uv_binary);
            let own_dirs: Vec<std::path::PathBuf> = [
                Some(data_dir.clone()),
                app.path().app_config_dir().ok(),
                app.path().app_log_dir().ok(),
            ]
            .into_iter()
            .flatten()
            .collect();
            command_sandbox::set_hidden_folders(own_dirs.clone());
            python_cfg.command_wrapper = Some(std::sync::Arc::new(
                command_sandbox::OsPythonCommandWrapper::new(own_dirs),
            ));
            let core_python: std::sync::Arc<
                dyn haruspex_core::tools::native::python::PythonSandboxRunner,
            > = std::sync::Arc::new(
                haruspex_core::tools::native::python::UvPythonSandboxRunner::new(python_cfg),
            );
            // Search caches, counters and the one browser for the app's life:
            // launched on demand by browser-assisted search and dropped when
            // idle, so nothing is running unless that mode is in use.
            let web = proxy::WebHandles::new(
                std::sync::Arc::new(database.clone()),
                tauri::async_runtime::handle().inner(),
            );
            app.manage(web.clone());
            let core_facade = std::sync::Arc::new(haruspex_core::HaruspexCore::new(
                haruspex_core::HaruspexCoreConfig {
                    db: std::sync::Arc::new(database.clone()),
                    models_dir,
                    events: event_bus,
                    queue: std::sync::Arc::new(
                        haruspex_core::inference_queue::InferenceQueue::new(),
                    ),
                    secrets: std::sync::Arc::new(secrets::AppSecretStore),
                    redactor: core_redactor,
                    screen: std::sync::Arc::new(screen_service::TauriScreenCaptureService),
                    keep_awake: core_keep_awake,
                    python: Some(core_python),
                    web_research: Some(std::sync::Arc::new(
                        proxy::ProxyWebResearchService::new(
                            database.clone(),
                            web.clone(),
                            proxy::fallback_events(app.handle().clone()),
                        ),
                    )),
                    email: Some(std::sync::Arc::new(
                        integrations::email::commands::ImapEmailService {
                            alert_sender: Some(camera::commands::camera_alert_send_headless),
                        },
                    )),
                    tools: None,
                    // The desktop has one user, in the app's data folder.
                    user_files: haruspex_core::scope::UserFilesMode::Shared,
                },
            ));
            // Runs a previous session left queued or running (a hard close, a
            // crash) can't go on: mark them interrupted, once, before this
            // session's runner takes any. Not the window's job: a webview
            // reload must not touch a run the core is still doing.
            haruspex_core::jobs::recover_orphan_runs(&core_facade.scopes);
            let job_runner =
                std::sync::Arc::new(haruspex_core::jobs::JobRunner::new(core_facade.clone()));
            let job_scheduler = std::sync::Arc::new(haruspex_core::jobs::JobScheduler::new(
                core_facade.clone(),
                job_runner.clone(),
            ));
            let sched_boot = job_scheduler.clone();
            tauri::async_runtime::spawn(async move {
                sched_boot.start();
            });
            let ext_delegate = std::sync::Arc::new(
                webview_delegates::WebViewExternalToolDelegate::new(app.handle().clone()),
            );
            let int_delegate = std::sync::Arc::new(
                webview_delegates::WebViewInteractionDelegate::new(app.handle().clone()),
            );
            // Neither is attached to core yet: a window attaches them once it
            // is listening (`core_attach_webview`), so a turn that starts
            // before then (a job due at launch) is told there is no window
            // rather than waiting on one that cannot hear it.
            let chat_service = std::sync::Arc::new(
                haruspex_core::chat::ChatTurnService::new(core_facade.clone()),
            );
            let shell_service = std::sync::Arc::new(
                haruspex_core::shell::ShellTurnService::new(core_facade.clone()),
            );
            let code_service = std::sync::Arc::new(
                haruspex_core::code::CodeTurnService::new(core_facade.clone()),
            );
            // What a browser's turns ask: the window shows it too, and may answer.
            app.manage(haruspex_core::http_api::WebInteractionDelegate::new(
                core_facade.events.clone(),
            ));
            app.manage(ext_delegate);
            app.manage(int_delegate);
            app.manage(chat_service);
            app.manage(shell_service);
            app.manage(code_service);
            // Grants left on folders whose sessions went while the app was
            // closed, or before it removed them (python_container.rs).
            {
                let core = core_facade.clone();
                tauri::async_runtime::spawn(
                    async move { core.forget_python_sessions(Vec::new()).await },
                );
            }
            // The desktop's one user's tables, for the commands that read
            // their chats (#1782).
            app.manage(core_facade.scopes.local().db);
            app.manage(core_facade.scopes.clone());
            {
                let (scopes, data) = (core_facade.scopes.clone(), data_dir.clone());
                tauri::async_runtime::spawn(async move {
                    haruspex_services::app_toolchest::targets::hide_saved_tokens(&scopes, &data)
                        .await;
                });
            }
            app.manage(core_facade);
            app.manage(job_runner);
            app.manage(job_scheduler);
            app.manage(haruspex_core::http_api::AuthConfig::new());
            // Other clients' way into Code sessions (plan/archive/remote-api/): the
            // owner API switches it on while it runs; the e2e build keeps it on.
            let e2e = app.config().identifier.ends_with(".e2e");
            app.manage(engine::EngineHub::new(e2e));
            let owner_api = owner::OwnerApi::from_db(database.clone());
            owner_api.set_preview(app.state::<preview::BrowserPreviews>().0.clone());
            app.manage(owner_api);
            app.manage(peers::manager::PeerManager::default());
            app.manage(peers::mdns::Mdns::default());
            // Files open in editor windows; nothing is watched until one opens.
            app.manage(fs_tools::editor::editor_watches(app.handle()));
            // Files preview windows have loaded, watched for live reload.
            let preview_watches = preview::watch::PreviewWatches::new(app.handle());
            let hook = preview_watches.clone();
            app.state::<preview::PreviewServer>()
                .on_served(move |session, file| hook.watch(session, file));
            app.manage(preview_watches);
            app.manage(fs_tools::created::CreatedFiles::from_db(database.clone()));
            // The proxy records search stats through the StatSink trait
            // (audit A3); InstanceDb is a cloneable handle to one shared
            // connection, so both managed states hit the same SQLite file.
            app.manage(database);

            // Initialize PDFium for high-quality PDF text extraction.
            // Falls back to pdf-extract if the bundled libpdfium is missing.
            fs_tools::init_pdfium(&sidecar_util::resource_roots(app.handle()));

            // The skills Haruspex ships, copied into the user's skills folder
            // before any window lists skills. See skills::shipped.
            skills::seed_shipped(app.handle());

            // Reap MCP servers left running by a previous launch that never
            // got to clean up (SIGKILL, a crash, a hard power-off). Must run
            // before anything spawns, so a fresh pid is never mistaken for a
            // stale one. See integrations::mcp::orphans.
            orphans::sweep(app.handle(), orphans::MCP);
            // The same for the sidecars: an orphaned image engine otherwise
            // holds its VRAM until the next image is asked for.
            orphans::sweep(app.handle(), orphans::SIDECARS);
            // A render's melt left by a crash; then the registry for this run.
            orphans::sweep(app.handle(), video::tasks::ORPHAN_KIND);
            app.manage(video::tasks::VideoTasks::new(
                orphans::registry_path(app.handle(), video::tasks::ORPHAN_KIND).ok(),
            ));
            // Background tasks, with the ones that died with the last run ended.
            {
                use tauri::Emitter;
                let (changed, cancel) = (app.handle().clone(), app.handle().clone());
                // A browser on Remote control follows them over core's events.
                let bus = app
                    .state::<haruspex_core::events::EventBus>()
                    .inner()
                    .clone();
                app.manage(tasks::BackgroundTasks::new(
                    Some(app.state::<haruspex_core::scope::UserScopes>().inner().clone()),
                    std::sync::Arc::new(move |user, t| {
                        let _ = changed.emit("task://changed", t);
                        if let Ok(task) = serde_json::to_value(t) {
                            bus.for_user(user)
                                .publish(haruspex_core::events::CoreEvent::TaskChanged { task });
                        }
                    }),
                    std::sync::Arc::new(move |id| {
                        let _ = cancel.emit("task://cancel", id);
                    }),
                ));
            }
            // A background task's notice turn, which core gives in its chat or
            // Code session; no window or browser takes it.
            {
                use haruspex_services::host_tools::command_watch::CoreNoticeTurns;
                use haruspex_services::host_tools::task_notices::{CoreOwnerTurns, TaskNoticer};
                use std::sync::Arc;
                let core = app.state::<Arc<haruspex_core::HaruspexCore>>().inner().clone();
                let noticer = TaskNoticer::new(
                    app.state::<tasks::BackgroundTasks>().inner().clone(),
                    Arc::new(CoreOwnerTurns {
                        chat: app
                            .state::<Arc<haruspex_core::chat::ChatTurnService>>()
                            .inner()
                            .clone(),
                        code: CoreNoticeTurns {
                            code: app
                                .state::<Arc<haruspex_core::code::CodeTurnService>>()
                                .inner()
                                .clone(),
                            core,
                            gate_shell: false,
                        },
                    }),
                    // The window's own tasks: its reach, as its turns have it.
                    tasks::TurnPolicy {
                        reach: tasks::SavedReach::Own,
                        ..Default::default()
                    },
                );
                let start = noticer.clone();
                tauri::async_runtime::spawn(async move { start.start() });
                app.manage(noticer);
            }
            // The model's scratch folder: created, and pruned of old sessions.
            if let Ok(cache) = app.path().app_cache_dir() {
                fs_tools::scratch::init(&cache);
            }
            // The coding tools' background processes: kill what a crash left
            // running, then hold the registry for this run.
            {
                use code_tools::background::{self, CodeBgManager};
                let log_dir = app
                    .path()
                    .app_cache_dir()
                    .unwrap_or_else(|_| std::env::temp_dir().join("haruspex"))
                    .join("code-bg");
                let registry = orphans::registry_path(app.handle(), background::ORPHAN_KIND).ok();
                background::sweep_orphans(&log_dir, registry.as_deref());
                let code_bg = CodeBgManager::new(log_dir, registry);
                app.manage(code_bg.clone());
                // A watched command's session gets a turn when it ends. The
                // window with the session open gives it; core gives it to a
                // session open only in a browser, or nowhere.
                use haruspex_services::host_tools::command_watch::{BgWatcher, CoreNoticeTurns};
                use std::sync::Arc;
                let watcher = BgWatcher::new(
                    Arc::new(code_bg),
                    Arc::new(CoreNoticeTurns {
                        code: app
                            .state::<Arc<haruspex_core::code::CodeTurnService>>()
                            .inner()
                            .clone(),
                        core: app.state::<Arc<haruspex_core::HaruspexCore>>().inner().clone(),
                        gate_shell: true,
                    }),
                );
                let start = watcher.clone();
                tauri::async_runtime::spawn(async move { start.start() });
                app.manage(watcher);
            }
            // The supervisor holds the orphan-registry path rather than an
            // AppHandle, which is what lets it be driven in tests; resolving it
            // needs the handle, so it is managed here rather than in the
            // builder chain.
            let mcp_supervisor =
                McpSupervisor::new(orphans::registry_path(app.handle(), orphans::MCP).ok())
                    // A server may add or remove tools while it is running — Godot
                    // reveals a whole toolset when the model enables one — and the
                    // frontend registry has to hear about it or the new tools stay
                    // invisible until a restart.
                    .on_tools_changed(integrations::mcp::commands::spawn_tools_changed_bridge(
                        app.handle().clone(),
                    ));
            // The PR watcher's GitHub client, for Code sessions (#1391).
            app.manage(code_tools::github_pr::pr_api_factory(
                mcp_supervisor.clone(),
            ));
            app.manage(std::sync::Arc::new(
                code_tools::github_pr::watch::PrWatcher::default(),
            ));
            code_tools::github_pr::watch::start(app.handle().clone());
            let mcp_bridge = integrations::mcp::core_bridge::SupervisorMcpBridge::new(
                mcp_supervisor.clone(),
            );
            // A turn no window started reads Settings → MCP servers itself, and
            // the catalog's default tools through the bridge.
            if let Ok(root) = integrations::mcp::install::servers_root(app.handle()) {
                mcp_bridge.set_defaults_source(app.state::<InstanceDb>().inner().clone(), root);
            }
            app.state::<std::sync::Arc<haruspex_core::HaruspexCore>>()
                .tools
                .set_mcp_bridge(mcp_bridge.clone());
            {
                let core = app.state::<std::sync::Arc<haruspex_core::HaruspexCore>>();
                core.tools.set_deploy_host(std::sync::Arc::new(
                    haruspex_services::app_toolchest::rules::DeployRules::new(
                        haruspex_services::app_toolchest::targets::Deploy {
                            scopes: core.scopes.clone(),
                            mcp: mcp_supervisor.clone(),
                            data_dir: data_dir.clone(),
                            user: None,
                            folders: Default::default(),
                        },
                    ),
                ));
            }
            app.state::<std::sync::Arc<haruspex_core::HaruspexCore>>()
                .tools
                .set_shell_pty_executor(std::sync::Arc::new(
                    shell::remote_bridge::ShellPtyBridgeImpl::new(
                        app.state::<ShellManager>().inner().clone(),
                        shell::shell_io(app.handle()),
                    ),
                ));
            {
                let core_arc = app
                    .state::<std::sync::Arc<haruspex_core::HaruspexCore>>()
                    .inner()
                    .clone();
                let host_bridge = std::sync::Arc::new(
                    host_tools::HostTools::new(
                        std::sync::Arc::downgrade(&core_arc),
                        app.state::<ShellManager>().inner().clone(),
                        app.state::<code_tools::background::CodeBgManager>()
                            .inner()
                            .clone(),
                        app.state::<tasks::BackgroundTasks>().inner().clone(),
                    )
                    .with_media(
                        host_tools::media::media_host(app.handle()),
                        app.state::<InstanceDb>().inner().clone(),
                    )
                    .with_check3d(host_tools::check3d::headless(
                        app.handle().clone(),
                        app.state::<InstanceDb>().inner().clone(),
                    ))
                    .with_office(host_tools::office::office_host(app.handle()))
                    .with_preview(app.state::<preview::BrowserPreviews>().0.clone()),
                );
                host_bridge.warm_up();
                // The 3D judge runs in the main window while it is open, and in
                // the headless browser otherwise.
                let window_judges = std::sync::Arc::new(
                    host_tools::check3d::window_judge::WindowJudges::new(Box::new(
                        host_tools::check3d::window_judge::TauriJudgeWindow(app.handle().clone()),
                    )),
                );
                app.manage(window_judges.clone());
                // `check_3d` for a turn no window started runs in the main
                // window while it is open, too.
                if let Some(check3d) = host_bridge.check3d() {
                    check3d.set_window(std::sync::Arc::new(
                        host_tools::check3d::window_judge::MainWindowCheck3d::new(
                            window_judges.clone(),
                            app.state::<std::sync::Arc<webview_delegates::WebViewExternalToolDelegate>>()
                                .inner()
                                .clone(),
                        ),
                    ));
                }
                core_arc.set_model_judges(std::sync::Arc::new(
                    host_tools::check3d::window_judge::PreferWindowJudges::new(
                        window_judges,
                        host_bridge.model_judges(),
                    ),
                ));
                core_arc.tools.set_host_bridge(host_bridge);
                let windows = app.handle().clone();
                core_arc.set_code_write_host(std::sync::Arc::new(
                    code_tools::write_host::OsCodeWriteHost::new(
                        app.state::<code_tools::folders::CodeFolders>()
                            .inner()
                            .clone(),
                        std::sync::Arc::new(move |label: &str| {
                            windows.get_webview_window(label).is_some()
                        }),
                    ),
                ));
                core_arc.set_job_worktree_host(std::sync::Arc::new(
                    code_tools::job_worktree::OsJobWorktreeHost,
                ));
                core_arc.set_subtask_worktree_host(std::sync::Arc::new(
                    code_tools::subtask_git::OsSubtaskWorktreeHost,
                ));
                core_arc.set_notifier(std::sync::Arc::new(notifier::AppNotifier(
                    app.handle().clone(),
                )));
                core_arc.set_job_images(host_tools::media::job_images::host(
                    host_tools::media::media_host(app.handle()),
                    app.state::<InstanceDb>().inner().clone(),
                ));
                core_arc.set_job_video(host_tools::media::job_video::host(
                    host_tools::media::media_host(app.handle()),
                    app.state::<InstanceDb>().inner().clone(),
                ));
                core_arc.set_job_model3d(std::sync::Arc::new(
                    host_tools::media::job_model3d::AppJobModel3d::new(
                        app.state::<InstanceDb>().inner().clone(),
                    ),
                ));
                let (sound, media) = host_tools::media::job_media::hosts(
                    host_tools::media::media_host(app.handle()),
                    app.state::<InstanceDb>().inner().clone(),
                );
                core_arc.set_job_sound(sound);
                core_arc.set_job_media(media);
                match crate::app_paths::data_dir(app) {
                    Ok(data_dir) => {
                        core_arc.set_job_backup(std::sync::Arc::new(
                            haruspex_services::backup::job::OsBackupHost::new(
                                &data_dir,
                                app.state::<InstanceDb>().inner().clone(),
                            ),
                        ));
                        core_arc.set_memory_embedder(std::sync::Arc::new(
                            memory::host::AppMemoryEmbedder::new(&data_dir),
                        ))
                    }
                    Err(e) => log::warn!("memory and backups are off: {e}"),
                }
                core_arc.set_python_linter(std::sync::Arc::new(lint::RuffLinter));
                core_arc.tools.set_command_host(std::sync::Arc::new(
                    host_tools::command_host::command_host(
                        app.handle(),
                        app.state::<InstanceDb>().inner().clone(),
                    ),
                ));
            }
            {
                let mcp_app = app.handle().clone();
                let mcp_db = app.state::<InstanceDb>().inner().clone();
                let mcp_sup = mcp_supervisor.clone();
                let mcp_br = mcp_bridge.clone();
                tauri::async_runtime::spawn(async move {
                    integrations::mcp::commands::auto_start_enabled_servers(
                        mcp_app, mcp_db, mcp_sup, mcp_br,
                    )
                    .await;
                });
            }
            app.manage(mcp_bridge);
            app.manage(mcp_supervisor);

            // Backstop reclaim of inference slots whose holder window hung
            // without releasing or heartbeating.
            inference_queue::spawn_lease_sweeper(app.handle().clone());

            // Old notebook Trash, and files nothing refers to any more: a
            // deleted chat's pictures, say, which the delete itself leaves on
            // disk. Off the main thread: it touches the filesystem and must
            // never delay the window appearing.
            {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    let user = handle.state::<haruspex_core::db::UserDb>();
                    match app_paths::data_dir(&handle) {
                        Ok(dir) => {
                            haruspex_services::housekeeping::run(&user, &dir, time_util::now_ms())
                        }
                        Err(e) => log::warn!("startup housekeeping skipped: {}", e),
                    }
                });
                let srv_app = app.handle().clone();
                let srv_db = app.state::<InstanceDb>().inner().clone();
                // What guests do, for Settings → Guest chat and the sidebar.
                remote::activity::start(app.handle().clone());
                // Guest chat, if Settings has it on: started here, so it is
                // up whether or not a window ever opens.
                tauri::async_runtime::spawn(remote::start_from_settings(app.handle().clone()));
                // And Remote control, for the same reason: a start into the
                // tray is when another device is most likely to be the way in.
                tauri::async_runtime::spawn(net_commands::owner_api_start_from_settings(
                    app.handle().clone(),
                ));
                // With a window, the page starts the model server. A start
                // into the tray has no page, so it is started from here.
                if starts_windowless {
                    tauri::async_runtime::spawn(async move {
                        // The page also starts Research by email's inbox watchers.
                        srv_app
                            .state::<integrations::email::watch::EmailWatch>()
                            .start_from_database(
                                &integrations::email::watch_host::watch_host(&srv_app),
                                &srv_db,
                                &srv_app.state::<haruspex_core::db::UserDb>(),
                                None,
                            );
                        server::auto_start_local_server_if_configured(srv_app, srv_db).await;
                    });
                }
            }

            Ok(())
        })
        // A page that reloads has forgotten the conversation it was running.
        .on_page_load(|webview, load| {
            if load.event() == PageLoadEvent::Started {
                let conversations = webview.state::<voice_conversation::VoiceConversation>();
                conversations.end_in(webview.label());
            }
        })
        .on_window_event(|window, event| {
            // Closing the main window in tray mode destroys the WebView cleanly
            // to free renderer memory; `RunEvent::ExitRequested` keeps the Rust
            // process (`HaruspexCore`, jobs, HTTP/SSE) running in the tray.
            // Primary orphan cleanup: a window that closes (or crashes)
            // forfeits any inference slots/tickets it held, so a detached
            // shell window dying mid-turn can't deadlock the single slot.
            if let WindowEvent::Destroyed = event {
                let queue = window.state::<InferenceQueue>();
                inference_queue::on_window_destroyed(&queue, window.app_handle(), window.label());
                // An editor window's files stop being watched with it.
                if let Some(watches) = window.try_state::<fs_tools::editor::EditorWatches>() {
                    watches.unwatch_label(window.label());
                }
                // And the Code sessions it had open are free to open elsewhere.
                if let Some(claims) = window.try_state::<code_tools::claims::CodeSessionClaims>() {
                    claims.release_window(window.label());
                    code_tools::claims::emit_changed(window.app_handle());
                }
                // A spoken conversation would leave the microphone open.
                window
                    .state::<voice_conversation::VoiceConversation>()
                    .end_in(window.label());
                // A preview window's folder stops being served with it.
                if let Some(session) = preview::session_for_label(window.label()) {
                    preview::stop_session(window.app_handle(), session);
                }
                // And any folder it was writing in.
                if let Some(folders) = window.try_state::<code_tools::folders::CodeFolders>() {
                    folders.release_window(window.label());
                }
                // A tool this window was running for a turn will never answer.
                if let Some(ext) = window
                    .try_state::<std::sync::Arc<webview_delegates::WebViewExternalToolDelegate>>()
                {
                    ext.clear_pending_for_window(window.label());
                }
                // Nor can anybody answer a prompt it was showing.
                if let Some(inter) = window
                    .try_state::<std::sync::Arc<webview_delegates::WebViewInteractionDelegate>>()
                {
                    inter.clear_pending_for_window(window.label());
                }
                if window.label() == "main" {
                    if let Some(judges) = window.try_state::<std::sync::Arc<
                        host_tools::check3d::window_judge::WindowJudges,
                    >>() {
                        judges.detach();
                    }
                    if let Some(ext) =
                        window.try_state::<std::sync::Arc<webview_delegates::WebViewExternalToolDelegate>>()
                    {
                        ext.clear_pending("Main window destroyed");
                    }
                    if let Some(inter) =
                        window.try_state::<std::sync::Arc<webview_delegates::WebViewInteractionDelegate>>()
                    {
                        inter.clear_pending("Main window destroyed");
                    }
                    if let Some(core) = window.try_state::<std::sync::Arc<haruspex_core::HaruspexCore>>() {
                        core.set_external_delegate(None);
                        core.set_desktop_interaction_delegate(None);
                    }
                }
                // The rest is for the main window only: a detached shell or an
                // editor window closing is not the app quitting.
                if window.label() != "main" {
                    return;
                }
                // Editor and detached Code windows go with the main window.
                // `close` (not `destroy`) so a window with unsaved edits, or a
                // Code session with background processes running, asks first.
                for (label, w) in window.app_handle().webview_windows() {
                    if label.starts_with("editor-") || label.starts_with("code-") {
                        let _ = w.close();
                    }
                }
                // Only stop MCP servers when the app is actually exiting — NOT
                // when closing the main window to stay alive in the tray, so
                // scheduled jobs and remote turns keep their MCP tools.
                let staying_in_tray = window
                    .try_state::<background::Background>()
                    .is_some_and(|b| b.stays_in_background_on_close());
                if !staying_in_tray {
                    let app = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        app.state::<McpSupervisor>().stop_all().await;
                    });
                }
            }
        })
        .manage(LlamaServer::new())
        .manage(artifact_frame::ArtifactFrames::default())
        .manage(preview::new_server())
        .manage(preview::BrowserPreviews::default())
        .manage(preview::snapshot::PreviewFrames::default())
        // Nothing starts here: the image engine spawns on demand only.
        .manage(image_engine::ImageEngine::new())
        .manage(McpInstaller::new())
        .manage(InferenceQueue::new())
        .manage(AudioRecorder::new())
        .manage(audio::MicLock::default())
        .manage(voice_listen::VoiceListener::new())
        .manage(voice_conversation::VoiceConversation::default())
        .manage(stt::SpeechToText::new())
        .manage(pocket_tts::PocketTts::new())
        .manage(whisper::WhisperServer::video())
        .manage(camera::watcher::WatcherRegistry::default())
        .manage(integrations::email::watch::EmailWatch::default())
        .manage(TtsEngine::new())
        .manage(ShellManager::new())
        .manage(code_tools::claims::CodeSessionClaims::default())
        .manage(code_tools::folders::CodeFolders::default())
        // Holds off OS idle-sleep while a job run is in flight. Idle until
        // the runner asks; see power.rs.
        .manage(std::sync::Arc::new(PowerInhibitor::new()))
        // Each group of commands is its own function; see command_groups.rs.
        .invoke_handler(command_groups::dispatch)
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            // Keep `HaruspexCore` alive in the tray after the main WebView is
            // closed and destroyed; only explicit tray Quit allows exit.
            if let RunEvent::ExitRequested { ref api, .. } = event {
                if app
                    .state::<background::Background>()
                    .stays_in_background_on_close()
                {
                    api.prevent_exit();
                }
            }
            // The Dock icon brings back (or recreates) the main window.
            #[cfg(target_os = "macos")]
            if let RunEvent::Reopen { .. } = event {
                background::show_main(app);
            }
            if let RunEvent::Exit = event {
                tauri::async_runtime::block_on(stop_app_work(app));
            }
        });
}

/// Stops everything the app runs beside its window: sidecars, MCP servers,
/// terminals, watchers and the owner API. Run at exit, and before an update's
/// installer replaces the files they hold open (`app_update`).
pub(crate) async fn stop_app_work(app: &tauri::AppHandle) {
    let llama = app.state::<LlamaServer>();
    let stt = app.state::<stt::SpeechToText>();
    let tts = app.state::<TtsEngine>();
    let shell_mgr = app.state::<ShellManager>();
    // A headless browser left running holds ~1 GB and a debugging
    // port. Its Drop would handle it, but managed state is not
    // guaranteed to drop at process exit, so it is stopped here
    // alongside the sidecars.
    let browser = app.state::<proxy::WebHandles>().session.clone();
    // Let the machine sleep again if a run was still holding the
    // inhibit when the window closed.
    app.state::<std::sync::Arc<PowerInhibitor>>().shutdown();
    app.state::<voice_conversation::VoiceConversation>()
        .end_all();
    // What ends from here on is told at the next launch.
    app.state::<haruspex_services::host_tools::task_notices::TaskNoticer>()
        .stop();
    // Before the commands themselves are stopped: their end is no news.
    app.state::<haruspex_services::host_tools::command_watch::BgWatcher>()
        .stop();
    // A render's melt is kill_on_drop, but managed state need not
    // drop at exit.
    app.state::<tasks::BackgroundTasks>().cancel_all();
    shell_mgr.shutdown_all();
    app.state::<fs_tools::editor::EditorWatches>().stop_all();
    if let Some(w) = app.try_state::<preview::watch::PreviewWatches>() {
        w.stop_all();
    }
    // A goodbye over mDNS, so other computers drop this one now
    // rather than when its record times out.
    app.state::<peers::mdns::Mdns>().unadvertise();
    app.state::<peers::mdns::Mdns>().browse_stop();
    // MCP children are the ones most likely to outlive us: there
    // can be several, and they are third-party programs that need
    // not honour a closed stdin.
    let mcp = app.state::<McpSupervisor>();
    // Closing the listener matters on exit: a port still bound
    // after the window is gone is the kind of thing that makes
    // the next launch fail to bind.
    app.state::<owner::OwnerApi>().shutdown().await;
    mcp.stop_all().await;
    let _ = llama.stop().await;
    stt.stop().await;
    // Before the video whisper-server: an event being logged
    // holds a lease on it.
    app.state::<camera::watcher::WatcherRegistry>()
        .stop_all()
        .await;
    app.state::<integrations::email::watch::EmailWatch>()
        .stop_all();
    let _ = app.state::<whisper::VideoWhisper>().0.stop().await;
    let _ = tts.stop().await;
    app.state::<pocket_tts::PocketTts>().stop().await;
    // ~7 GB of VRAM for Ming: left behind, it outlived the app.
    app.state::<image_engine::ImageEngine>().stop().await;
    browser.shutdown().await;
    // Background commands never outlive their session.
    app.state::<code_tools::background::CodeBgManager>()
        .stop_all()
        .await;
}

// Every command the window can invoke, in groups by domain. Each group gets
// its own `generate_handler!` in its own function, so no one function holds
// them all (see command_groups.rs). Add a command to the group of its
// domain, by its full module path. build.rs, capabilities_test.rs and
// scripts/check-ipc.mjs read this block as text: keep it to
// `group_fn [ path, … ]` entries, with no comments inside.
command_groups! {
    core_group [
        settings_commands::settings_load_all,
        settings_commands::settings_get_section,
        settings_commands::generation_spend_get,
        settings_commands::generation_spend_record,
        settings_commands::generation_spend_adopt,
        settings_commands::generation_spend_reset,
        settings_commands::settings_update_section,
        settings_commands::settings_reset_defaults,
        inference_commands::inference_complete,
        inference_commands::inference_stream_start,
        inference_commands::inference_stream_cancel,
        inference_commands::inference_resolve_descriptor,
        jobs_commands::jobs_run_now,
        jobs_commands::jobs_cancel_run,
        jobs_commands::jobs_list_active,
        jobs_commands::jobs_scheduler_sync,
        chat_commands::chat_send_turn,
        chat_commands::chat_steer_turn,
        chat_commands::chat_cancel_turn,
        chat_commands::chat_turn_running,
        chat_commands::chat_turns_active,
        chat_commands::chat_turn_live,
        chat_commands::chat_compact,
        chat_commands::core_ephemeral_turn,
        chat_commands::core_ephemeral_cancel,
        chat_commands::notebook_chat_send,
        chat_commands::core_external_tool_reply,
        chat_commands::core_external_tool_progress,
        chat_commands::core_interaction_reply,
        chat_commands::browser_prompts_open,
        chat_commands::core_attach_webview,
        chat_commands::model_judge_reply,
        chat_commands::core_run_python,
        chat_commands::core_reset_python,
        chat_commands::home_snapshot,
        chat_commands::host_folder_list,
        chat_commands::host_folder_create,
        shell_commands::shell_send_turn,
        shell_commands::shell_steer_turn,
        shell_commands::shell_cancel_turn,
        shell_commands::shell_turn_running,
        shell_commands::shell_turn_outcome,
        code_commands::code_send_turn,
        code_commands::code_steer_turn,
        code_commands::code_cancel_turn,
        code_commands::code_turn_outcome,
        code_commands::code_turn_live,
        code_commands::code_subtask_notice_take,
        code_commands::code_notice_follow,
        code_commands::code_cancel_subtask,
        code_commands::code_subtasks_live,
        webview_store::webview_store_load,
        webview_store::webview_store_seed,
        webview_store::webview_store_set,
        server::start_server,
        server::stop_server,
        server::get_server_status,
        server::get_server_logs,
        server::clear_server_logs,
        server::get_cpu_fallback_state,
        server::get_llama_api_key,
        server::get_llama_crash_log,
        server::clear_llama_crash_log,
        models::list_models,
        models::recommended_context_size,
        models::models_wizard_mtp,
        models::models_ram_offload_context,
        models::context_fit_ceiling,
        models::download_model,
        models::cancel_download,
        models::download_status,
        hardware::hardware_detect,
        models::import_model,
        models::get_models_dir,
        models::has_any_model,
        models::get_active_model_path,
        models::delete_model,
        models::whisper_video_model_path,
        models::whisper_video_model_download,
        models::voice_turn_model_path,
        models::voice_turn_model_download,
        proxy::proxy_search,
        proxy::weather_fetch,
        proxy::proxy_fetch,
        proxy::get_search_stats,
        proxy::reset_lifetime_search_stats,
        proxy::detect_browser,
        remote::remote_start,
        remote::remote_stop,
        remote::remote_status,
        remote::remote_trusted_hosts,
        remote::remote_lan_address,
        remote::remote_link_qr,
        remote::remote_sessions,
        remote::remote_disconnect,
        proxy::proxy_image_search,
        proxy::proxy_fetch_url_images,
        inference::probe_inference_server,
        rerank::rerank_run,
        rerank::server_models_list,
        inference_queue::inference_acquire,
        inference_queue::inference_cancel,
        inference_queue::inference_release,
        inference_queue::inference_release_window,
        inference_queue::inference_heartbeat,
        inference_queue::inference_queue_snapshot,
        engine::engine_enabled,
        engine::engine_request,
        engine::engine_reply,
        engine::engine_events,
        net_commands::owner_api_apply,
    ]
    system_group [
        owner::commands::owner_api_status,
        owner::commands::instance_identity,
        peers::commands::peer_probe,
        peers::commands::peers_apply,
        peers::commands::peers_status,
        peers::commands::peers_found,
        peers::commands::peer_lists_get,
        peers::commands::peer_lists_save,
        peers::commands::peer_op,
        peers::commands::peer_upload,
        peers::commands::peer_images_lookup,
        peers::commands::peer_image,
        owner::commands::owner_clients_list,
        owner::commands::owner_client_create,
        owner::commands::owner_client_revoke,
        owner::commands::owner_client_pair,
        owner::commands::owner_trusted_hosts,
        host_util::system_host_name,
        command_sandbox::command_sandbox_probe,
        command_sandbox::command_sandbox_grant_toolchains,
        secrets::secret_available,
        secrets::secret_store_kind,
        secrets::secret_get,
        secrets::secret_set,
        secrets::secret_delete,
        app_log::get_app_logs,
        app_log::clear_app_logs,
        app_log::debug_log_file_path,
        app_log::debug_log_append,
        links::open_url,
        links::folder_open,
        backup_restore::backup_inspect,
        backup_restore::backup_list,
        backup_drive::backup_drive_sign_in,
        backup_drive::backup_drive_sign_in_cancel,
        backup_drive::backup_drive_probe,
        backup_drive::backup_drive_list,
        backup_drive::backup_drive_restore_stage,
        backup_s3::backup_s3_probe,
        backup_s3::backup_s3_list,
        backup_s3::backup_s3_restore_stage,
        backup_sftp::backup_sftp_probe,
        backup_sftp::backup_sftp_list,
        backup_sftp::backup_sftp_restore_stage,
        backup_restore::backup_restore_stage,
        backup_restore::backup_restore_outcome,
        app_windows::app_window_open,
        print::print_open,
        print::print_document,
        print::print_run,
        agent_feedback::agent_feedback_append,
        agent_feedback::agent_feedback_dir,
        agent_feedback::agent_feedback_list,
        agent_feedback::agent_feedback_export,
        agent_feedback::agent_feedback_clear,
        feedback::get_diagnostics,
        feedback::feedback_redact,
        feedback::save_export_file,
        feedback::feedback_save_download,
        clipboard::clipboard_read_text,
        clipboard::clipboard_read_primary,
        runtimes::mcp_runtimes_available,
        app_update::app_update_check,
        app_update::app_update_install,
        app_update::app_update_package_manager,
        background::background_get,
        background::background_set_tray,
        background::background_set_start_at_login,
    ]
    media_group [
        image_cache::commands::image_resolve,
        image_cache::commands::image_sweep,
        image_cache::commands::image_store_bytes,
        image_cache::commands::image_store_upscaled,
        image_cache::commands::image_mask_prepare,
        image_cache::commands::image_mask_finish,
        image_cache::commands::image_mask_change,
        image_cache::commands::image_rehydrate_local,
        image_cache::commands::image_read_bytes,
        image_cache::commands::image_read_rgb,
        image_cache::commands::image_save_as,
        audio_cache::commands::audio_store_url,
        audio_cache::commands::audio_credit,
        audio_cache::commands::audio_score,
        audio_cache::commands::audio_job,
        audio_cache::commands::audio_store_bytes,
        media_commands::audio_store_dropped,
        audio_cache::commands::audio_rehydrate,
        audio_cache::commands::audio_cache_size,
        audio_cache::commands::audio_cache_clear,
        media_commands::audio_cache_import,
        audio_cache::commands::audio_sweep,
        audio_cache::commands::audio_read_bytes,
        audio_cache::commands::audio_save_as,
        audio_cache::commands::audio_save_in_folder,
        image_gen::commands::image_check,
        image_gen::commands::image_palette_spread,
        image_gen::commands::image_contact_sheet,
        image_gen::commands::image_split_sheet,
        image_gen::commands::image_fit_cover,
        image_gen::commands::image_normalize,
        image_gen::commands::image_extract_palette,
        image_gen::commands::image_effective_profile,
        image_gen::commands::image_default_profile,
        image_gen::commands::image_clear_canvas,
        image_gen::commands::image_transparent_fraction,
        image_gen::commands::image_result_check,
        image_gen::commands::image_seam_inputs,
        image_gen::commands::image_seam_finish,
        image_engine::image_engine_start,
        image_engine::image_engine_stop,
        image_engine::image_engine_status,
        image_engine::image_engine_logs,
        image_engine::image_engine_clear_logs,
        image_engine::image_engine_request,
        image_engine::image_engine_upscale,
        comfy::comfy_json,
        comfy::comfy_upload,
        comfy::comfy_bytes,
        comfy::comfy_cancel,
        comfy::comfy_logs,
        comfy::comfy_clear_logs,
        comfy::comfy_subscribe,
        comfy_models::comfy_model_catalogue,
        comfy_models::comfy_can_install_directly,
        comfy_models::comfy_install_direct,
        lemonade::lemonade_json,
        lemonade::lemonade_upload,
        lemonade::lemonade_catalogue,
        lemonade::lemonade_sdcpp_args,
        toolchest::toolchest_json,
        toolchest::toolchest_upload,
        toolchest::toolchest_bytes,
        ace::ace_json,
        ace::ace_upload,
        image_models::image_models,
        image_models::image_model_recommended,
        image_models::image_model_download,
        image_models::image_upscaler,
        image_models::image_upscaler_download,
        image_models::image_upscaler_delete,
        image_models::image_model_delete,
        media_http::media_root_register,
        media_http::media_root_release,
        media_http::media_url,
        media_commands::fs_save_cached_image,
        media_commands::sound_test_generation,
        media_commands::sound_test_stop,
        media_commands::fs_save_cached_audio,
    ]
    camera_video_group [
        camera::commands::camera_snapshot,
        camera::commands::camera_listen,
        camera::commands::camera_probe,
        camera::commands::camera_usb_devices,
        camera::commands::camera_onvif_discover,
        camera::commands::camera_onvif_connect,
        camera::commands::camera_onvif_presets,
        camera::commands::camera_preset_save,
        camera::commands::camera_aim,
        camera::commands::camera_position,
        camera::commands::camera_calibrate,
        camera::commands::camera_uvc_supported,
        camera::commands::camera_watch_set,
        camera::commands::camera_watch_status,
        camera::commands::camera_events_list,
        camera::commands::camera_events_search,
        camera::commands::camera_event_thumb,
        camera::commands::camera_event_set_caption,
        camera::commands::camera_event_set_judgement,
        camera::commands::camera_alert_send,
        camera::commands::camera_reference_set,
        camera::commands::camera_reference_get,
        camera::commands::camera_reference_clear,
        camera::commands::camera_room_shot,
        camera::commands::camera_room_event_add,
        camera::commands::camera_event_dismiss,
        camera::commands::camera_event_hour_counts,
        camera::commands::camera_events_pending,
        camera::commands::camera_event_delete,
        camera::commands::camera_events_clear,
        video::commands::media_shims_set,
        video::commands::video_binaries_status,
        video::commands::video_probe_folder,
        video::commands::video_episode_ensure,
        video::commands::video_probe_file,
        video::commands::video_project_summary,
        video::commands::video_project_cut,
        video::commands::video_project_op,
        video::commands::video_render_start,
        tasks::commands::task_create,
        tasks::commands::task_update,
        tasks::commands::task_list,
        tasks::commands::task_cancel,
        tasks::commands::task_take_notices,
        tasks::commands::task_open,
        video::commands::video_encoders_test,
        video::commands::video_transcribe,
        video::commands::audio_transcribe,
        video::commands::video_transcript_for,
        video::commands::video_mux_audio,
        video::commands::video_cache_webm,
        video::commands::video_upscale_input,
        video::commands::audio_join,
        video::commands::audio_silences,
        video::commands::video_transcribe_cancel,
        video::commands::video_silences,
        video::commands::video_project_transcript,
        video::commands::video_write_captions,
        video::commands::video_write_chapters,
        video::commands::video_scenes,
        video::commands::video_frames,
        video::commands::audio_crossfade_join,
        video::commands::video_still_extract,
        video::commands::video_probe_cached,
        video::commands::video_thumbnail_from_frame,
        video::commands::video_thumbnail_from_image,
    ]
    speech_group [
        whisper::whisper_video_model_delete,
        audio::start_recording,
        voice_listen::voice_listen_start,
        voice_listen::voice_listen_stop,
        voice_listen::voice_listen_hold,
        voice_conversation::voice_conversation_start,
        voice_conversation::voice_conversation_stop,
        voice_conversation::voice_conversation_say,
        voice_conversation::voice_conversation_hush,
        voice_conversation::voice_conversation_resume,
        voice_conversation::voice_conversation_hold,
        audio::stop_recording,
        audio::list_audio_input_devices,
        audio::list_audio_output_devices,
        stt::speech_to_text_ready,
        stt::speech_to_text_transcribe,
        stt::speech_to_text_logs,
        stt::speech_to_text_clear_logs,
        whisper::whisper_video_logs,
        whisper::whisper_video_clear_logs,
        pocket_tts::pocket_tts_status,
        pocket_tts::pocket_tts_download,
        pocket_tts::pocket_tts_cloning_model_add,
        pocket_tts::pocket_tts_voice_copy,
        tts::tts_initialize,
        tts::tts_synthesize_and_play,
        tts::tts_synthesize_to_cache,
        tts::audio_stretch,
        tts::audio_stretch_file,
        speech_server::speech_server_synthesize,
        speech_server::speech_server_models,
        voices::voices_list,
        voices::voice_add_file,
        voices::voice_add_clip,
        voices::voice_set_ref_text,
        voices::voice_delete,
        voices::voice_read_bytes,
        tts::tts_stop_playback,
        tts::tts_is_playing,
        tts::tts_is_initialized,
        tts::get_tts_logs,
        tts::clear_tts_logs,
    ]
    database_group [
        db_commands::db_list_conversations,
        db_commands::db_search_conversations,
        db_commands::db_get_conversation,
        db_commands::db_create_conversation,
        db_commands::db_save_message,
        db_commands::db_update_last_message_steps,
        db_commands::db_rename_conversation,
        db_commands::conversation_set_unread,
        db_commands::conversation_set_working_dir,
        db_commands::conversation_adopt_working_dir,
        db_commands::db_delete_conversation,
        db_commands::db_clear_all_conversations,
        db_commands::code_session_list,
        db_commands::code_project_create,
        code_tools::deploy::deploy_target_get,
        code_tools::deploy::deploy_templates,
        code_tools::deploy::deploy_apps,
        code_tools::deploy::deploy_folder,
        code_tools::deploy::deploy_repository_create,
        code_tools::deploy::deploy_adopt,
        code_tools::deploy::deploy_provision_start,
        code_tools::deploy::deploy_provision_retry,
        code_tools::deploy::deploy_provision_cancel,
        code_tools::deploy::deploy_state,
        code_tools::deploy::deploy_publish,
        code_tools::deploy::deploy_publish_cancel,
        code_tools::deploy::deploy_changes,
        code_tools::deploy::deploy_push,
        code_tools::deploy::deploy_reconnect,
        code_tools::deploy::deploy_target_forget,
        db_commands::code_session_create,
        db_commands::code_session_load,
        db_commands::code_session_save,
        db_commands::code_session_update_meta,
        db_commands::code_session_delete,
        db_commands::code_session_fork,
        db_commands::code_session_set_root,
        db_commands::db_replace_messages,
        db_commands::db_truncate_messages,
        db_commands::db_create_job,
        db_commands::api_key_references,
        db_commands::db_list_jobs,
        db_commands::db_get_job,
        db_commands::db_update_job,
        db_commands::db_set_job_api_key_ref,
        db_commands::db_delete_job,
        db_commands::db_replace_job_steps,
        db_commands::db_create_prompt,
        db_commands::db_list_prompts,
        db_commands::db_delete_prompt,
        db_commands::db_create_job_run,
        db_commands::db_mark_run_started,
        memory::commands::memory_add,
        memory::commands::memory_find_similar,
        memory::commands::memory_similar_pairs,
        memory::commands::memory_merge,
        memory::commands::memory_touch,
        memory::commands::memory_extract_now,
        memory::commands::memory_extract_cancel,
        memory::commands::memory_list,
        memory::commands::memory_count,
        memory::commands::memory_update,
        memory::commands::memory_delete,
        memory::commands::memory_delete_all,
        memory::commands::memory_model_present,
        memory::commands::memory_download_model,
        memory::commands::memory_unload_model,
        memory::commands::conversation_memory_cursor,
        memory::commands::conversation_set_memory_enabled,
        db_commands::db_set_run_environment,
        db_commands::db_mark_run_finished,
        db_commands::db_mark_run_step_started,
        db_commands::db_mark_run_step_finished,
        db_commands::db_list_job_runs,
        db_commands::db_get_job_run,
        db_commands::db_recover_orphan_runs,
        db_commands::db_delete_job_run,
        db_commands::db_delete_all_job_runs,
        db_commands::db_job_runs_list_recent,
        db_commands::db_job_runs_set_result,
        db_commands::db_home_cards_list,
        db_commands::db_home_cards_create,
        db_commands::db_home_cards_update,
        db_commands::db_home_cards_set_result,
        db_commands::db_home_cards_delete,
        db_commands::db_home_cards_reorder,
        db_commands::db_email_requests_get,
        db_commands::db_email_requests_insert,
        db_commands::db_email_requests_update,
        db_commands::db_email_requests_list,
        db_commands::db_email_requests_open,
        db_commands::db_email_requests_thread,
        db_commands::db_email_requests_by_reply_id,
        db_commands::db_email_requests_count_since,
        db_commands::db_email_requests_prune,
        db_commands::db_github_requests_get,
        db_commands::db_github_requests_insert,
        db_commands::db_github_requests_update,
        db_commands::db_github_requests_list,
        db_commands::db_github_requests_open,
        db_commands::db_github_requests_issue,
        db_commands::db_github_requests_by_comment,
        db_commands::db_github_requests_count_since,
        db_commands::db_github_requests_active_for_issue,
        db_commands::db_github_requests_prune,
        db_commands::db_github_request_cursor_get,
        db_commands::db_github_request_cursor_set,
        db_commands::db_set_job_next_due_at,
        db_commands::db_job_set_archived,
        db_commands::db_list_due_jobs,
    ]
    notebooks_group [
        notebook_files::commands::notebook_list,
        notebook_files::commands::notebook_get,
        notebook_files::commands::notebook_create,
        notebook_files::commands::notebook_update,
        notebook_files::commands::notebook_delete,
        notebook_files::commands::notebook_restore,
        notebook_files::commands::notebook_purge,
        notebook_files::commands::notebook_card_get,
        notebook_files::commands::notebook_conversation,
        notebook_files::commands::notebook_work_dir,
        notebook_files::commands::notebook_card_add,
        notebook_files::commands::notebook_card_update,
        notebook_files::commands::notebook_card_move,
        notebook_files::commands::notebook_card_delete,
        notebook_files::commands::notebook_card_restore,
        notebook_files::commands::notebook_card_purge,
        notebook_files::commands::notebook_rows_get,
        notebook_files::commands::notebook_rows_apply,
        notebook_files::commands::notebook_columns_set,
        notebook_files::commands::notebook_card_history,
        notebook_files::commands::notebook_card_revision,
        notebook_files::commands::notebook_card_rollback,
        notebook_files::commands::notebook_search_keyword,
        notebook_files::commands::notebook_search,
        notebook_files::commands::notebook_embed_pending,
        notebook_files::commands::notebook_semantic_status,
        notebook_files::commands::notebook_trash_list,
        notebook_files::notebook_file_store,
        notebook_files::notebook_file_store_path,
        notebook_files::notebook_file_store_agent,
        notebook_files::notebook_file_path,
        notebook_files::notebook_file_save_as,
        notebook_files::backup::notebook_backup_create,
        notebook_files::backup::notebook_backup_inspect,
        notebook_files::backup::notebook_backup_restore,
        notebook_files::transfer::notebook_export_bytes,
        notebook_files::transfer::notebook_import_xlsx,
        notebook_files::transfer::notebook_import_text,
        notebook_links::notebook_links_check,
        notebook_links::notebook_link_status_get,
        notebook_files::notebook_file_open,
        notebook_files::notebook_file_from_image,
    ]
    files_group [
        fs_tools::absolute::fs_read_text_absolute,
        fs_tools::scratch::agent_scratch_root,
        fs_tools::absolute::fs_list_dir_absolute,
        fs_tools::absolute::fs_read_pdf_absolute,
        fs_tools::absolute::fs_write_text_absolute,
        fs_tools::absolute::fs_write_bytes_absolute,
        fs_tools::absolute::fs_read_bytes_absolute,
        fs_tools::absolute::fs_edit_text_absolute,
        fs_tools::path::fs_list_dir,
        fs_tools::bytes::fs_read_bytes,
        fs_tools::bytes::fs_picture_base64,
        fs_tools::bytes::fs_write_bytes,
        fs_tools::bytes::fs_move_in_workdir,
        fs_tools::text::fs_read_text,
        fs_tools::text::fs_read_text_full,
        fs_tools::text::fs_write_text,
        fs_tools::text::fs_edit_text,
        fs_tools::created::fs_created_status,
        fs_tools::created::fs_created_note,
        fs_tools::created::fs_created_delete,
        fs_tools::created::fs_created_move,
        fs_tools::editor::editor_read_file,
        fs_tools::editor::editor_save_file,
        fs_tools::editor::editor_unwatch_file,
        fs_tools::editor::editor_find_open,
        fs_tools::editor::editor_list_files,
        fs_tools::editor::editor_check_files,
        fs_tools::pdf_read::fs_read_pdf,
        fs_tools::docx::fs_read_docx,
        fs_tools::xlsx::fs_read_xlsx,
        fs_tools::images::fs_read_image,
        fs_tools::images::read_dropped_image,
        desktop::screenshot::capture_screen,
        desktop::screenshot::capture_windows_list,
        desktop::screenshot::capture_window,
        desktop::screenshot::capture_window_click,
        desktop::screenshot::capture_region_start,
        desktop::screenshot::capture_region_finish,
        fs_tools::pdf_read::fs_read_pdf_bytes,
        fs_tools::document_write::fs_write_docx,
        fs_tools::xlsx::fs_write_xlsx,
        fs_tools::document_write::fs_write_pdf,
        fs_tools::document_write::fs_write_odt,
        fs_tools::xlsx::fs_write_ods,
        fs_tools::pptx::fs_write_pptx,
        fs_tools::odp::fs_write_odp,
        fs_tools::preview::slides_preview_pdf,
        fs_tools::download::fs_download_url,
        fs_tools::path::fs_path_exists,
        fs_tools::path::fs_find_available_path,
        lint::fs_lint_python,
        lint::lint_python_source,
        artifact_frame::artifact_register,
        preview::preview_serve,
        preview::preview_stop,
        preview::preview_console,
        preview::preview_act,
        preview::snapshot::preview_frame,
        preview::snapshot::preview_snapshot,
    ]
    code_group [
        code_tools::run_command_capture,
        code_tools::run_command_cancel,
        code_tools::code_write_overflow,
        code_tools::app_protected_targets,
        code_tools::search::code_grep,
        code_tools::search::code_glob,
        code_tools::rank::code_search_candidates,
        code_tools::background::code_bg_start,
        code_tools::background::code_bg_status,
        code_tools::background::code_bg_tail,
        code_tools::background::code_bg_stop,
        code_tools::background::code_bg_stop_owner,
        code_tools::claims::code_session_claim,
        code_tools::claims::code_session_release,
        code_tools::claims::code_session_open_ids,
        code_tools::checkout::code_checkout_find,
        code_tools::folders::code_lease_take,
        code_tools::folders::code_lease_release,
        code_tools::checkpoints::code_checkpoint_after,
        code_tools::checkpoints::code_checkpoint_before,
        code_tools::checkpoints::code_checkpoint_plan,
        code_tools::checkpoints::code_checkpoint_rewind,
        code_tools::folders::code_notice_record,
        code_tools::folders::code_notices_take,
        code_tools::folders::code_folder_exists,
        code_tools::wsl::code_wsl_distros,
        code_tools::code_powershell,
        code_tools::wsl::code_resolve_folder,
        code_tools::git::code_git_status,
        code_tools::git::code_git_branches,
        code_tools::git::code_git_switch,
        code_tools::git::code_git_create_branch,
        code_tools::github_pr::commands::code_pr_get,
        code_tools::github_pr::commands::code_pr_link,
        code_tools::github_pr::commands::code_pr_find,
        code_tools::github_pr::commands::code_pr_unlink,
        code_tools::github_pr::commands::code_pr_set_auto_merge,
        code_tools::github_pr::commands::code_pr_set_auto_fix,
        code_tools::github_pr::commands::code_pr_take_fix,
        code_tools::github_pr::commands::code_pr_fix_ended,
        code_tools::github_pr::watch::code_pr_poll_now,
        code_tools::git::code_git_worktree_remove,
        code_tools::subtask_git::code_subtask_worktree_create,
        code_tools::subtask_git::code_subtask_worktree_diff,
        code_tools::subtask_git::code_subtask_apply,
        code_tools::subtask_git::code_subtask_worktree_discard,
        code_tools::subtask_git::code_subtask_worktrees_discard_session,
        code_tools::job_worktree::job_worktree_create,
        code_tools::job_worktree::job_worktree_branch,
        code_tools::job_worktree::job_worktree_remove,
        code_tools::job_worktree::job_worktree_push,
        skills::skills_list,
        skills::skill_read,
        skills::skills_shipped,
        skills::skill_restore_shipped,
        skills::skills_project_root,
        skills::skills_project_info,
        skills::skills_agents_md,
        skills::skill_delete_user,
        skills::skills_user_dir,
        shell::shell_spawn,
        shell::shell_write,
        shell::shell_mark_ready,
        shell::shell_resize,
        shell::shell_kill,
        shell::shell_restart,
        shell::shell_memory_status,
        shell::shell_get_context,
        shell::shell_get_recent_commands,
        shell::shell_pending_command,
        shell::shell_output_since,
        shell::shell_integration_hook,
        shell::shell_get_recent_history,
        shell::shell_get_scrollback,
        shell::shell_stash_chat,
        shell::shell_take_chat,
        shell::shell_stash_scrollback,
        shell::shell_take_scrollback,
        shell::shell_platform_supported,
        shell::shell_list_shells,
    ]
    integrations_group [
        integrations::email::commands::email_list_providers,
        integrations::email::commands::email_test_connection,
        integrations::email::commands::email_list_recent,
        integrations::email::commands::email_read_full,
        integrations::email::commands::email_open,
        integrations::email::commands::email_mark_read,
        integrations::email::commands::email_pictures,
        integrations::email::commands::email_prepare_summary,
        integrations::email::commands::email_cancel,
        integrations::email::commands::email_forget_session,
        integrations::email::commands::email_test_smtp,
        integrations::email::commands::email_send,
        integrations::email::parts::email_part_stage,
        integrations::email::parts::email_part_drop,
        integrations::email::commands::email_trash,
        integrations::email::commands::email_request_scan,
        integrations::email::commands::email_watch_set,
        integrations::email::commands::email_watch_status,
        integrations::email::commands::email_request_sent_has,
        integrations::email::commands::email_request_reply_seen,
        integrations::email::commands::email_request_move,
        integrations::email::commands::email_request_reply,
        integrations::email::commands::email_reply_context,
        integrations::mcp::commands::mcp_start_server,
        integrations::mcp::commands::mcp_stop_server,
        integrations::mcp::commands::mcp_server_status,
        integrations::mcp::commands::mcp_connection_info,
        integrations::mcp::commands::mcp_list_tools,
        integrations::mcp::commands::mcp_call_tool,
        integrations::mcp::commands::mcp_question_next,
        integrations::mcp::commands::mcp_saved_file_stage,
        integrations::mcp::commands::mcp_saved_file_save,
        integrations::mcp::commands::mcp_saved_file_discard,
        integrations::mcp::commands::mcp_outputs_bring,
        integrations::mcp::commands::mcp_server_logs,
        integrations::mcp::commands::mcp_clear_server_logs,
        integrations::mcp::commands::mcp_catalog,
        integrations::mcp::commands::mcp_install_server,
        integrations::mcp::commands::mcp_installed_manifests,
        integrations::mcp::commands::mcp_update_status,
        integrations::mcp::commands::mcp_update_stage,
        integrations::mcp::commands::mcp_update_swap,
        integrations::mcp::commands::mcp_update_commit,
        integrations::mcp::commands::mcp_update_rollback,
        integrations::mcp::commands::mcp_update_recover,
        integrations::mcp::commands::mcp_calls_in_flight,
        integrations::mcp::commands::mcp_existing_dirs,
        integrations::mcp::commands::mcp_cancel_install,
        integrations::mcp::commands::mcp_uninstall_server,
        integrations::mcp::commands::mcp_server_dir,
        integrations::mcp::commands::mcp_connect_remote_server,
        integrations::mcp::commands::app_toolchest_probe,
        integrations::mcp::commands::app_toolchest_status,
        integrations::mcp::commands::mcp_remote_sign_in,
        integrations::mcp::commands::mcp_remote_sign_in_cancel,
        integrations::mcp::commands::mcp_remote_sign_out,
        integrations::mcp::commands::mcp_remote_own_app,
        integrations::mcp::commands::mcp_remote_set_own_app,
        integrations::mcp::commands::mcp_remote_clear_own_app,
        integrations::mcp::commands::mcp_probe_companion,
        integrations::mcp::commands::mcp_companion_status,
        integrations::mcp::commands::mcp_place_setup_file,
        integrations::mcp::commands::mcp_install_addon,
        integrations::mcp::commands::mcp_run_setup_command,
        integrations::dav::commands::dav_discover_collections,
        integrations::dav::google::google_sign_out,
        integrations::dav::commands::dav_search_contacts,
        integrations::dav::commands::dav_get_contact,
        integrations::dav::contact_book::dav_contact_addresses,
        integrations::dav::commands::dav_list_events,
        integrations::dav::commands::dav_search_events,
    ]
}
